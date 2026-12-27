// node scripts/qa/console-visual.mjs [overview users nodes ...]
// Local rendering only. No master, credentials or existing browser profile.
import assert from "node:assert/strict";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { empty, now, resources, scarce, session } from "./console-fixture.mjs";

const root = fileURLToPath(new URL("../../admin/", import.meta.url));
const require = createRequire(join(root, "package.json"));
const { chromium } = require("playwright-core");
const { build, preview } = require("vite");
const scenarios = {
  overview: "华南主站",
  "overview-empty": "尚未接入节点",
  "overview-scarce": "主池暂无可用地址",
  "overview-error": "节点列表暂时无法读取",
  users: "studio.design",
  devices: "studio.design",
  nodes: "西南备站",
  "client-releases": "v0.3.6",
  login: "登录控制台",
  register: "使用邀请码注册",
};
const names =
  process.argv.length > 2
    ? [...new Set(process.argv.slice(2))]
    : Object.keys(scenarios);
assert.ok(
  names.every((name) => Object.hasOwn(scenarios, name)),
  Object.keys(scenarios).join(" "),
);

const base = fileURLToPath(
  new URL("../../output/playwright/redesign/console/", import.meta.url),
);
await mkdir(base, { recursive: true });
const out = await mkdtemp(join(base, "run-"));
assert.equal(dirname(out), resolve(base));
const dist = join(out, ".preview");
console.log(out);
const issues = [];
let browser, server;

async function capture(origin, name, viewport, colorScheme, frame) {
  const page = await browser.newPage({
    viewport,
    colorScheme,
    locale: "zh-CN",
    timezoneId: "Asia/Shanghai",
    acceptDownloads: false,
    serviceWorkers: "block",
  });
  const file = `${frame}-${colorScheme}-${name}.png`;
  const path = name.startsWith("overview-") ? "overview" : name;
  const fixtures =
    name === "overview-empty"
      ? empty
      : name === "overview-scarce"
        ? scarce
        : resources;
  const failedPath = name === "overview-error" ? "/v1/admin/nodes" : null;
  page.setDefaultTimeout(12000);
  page.on("pageerror", () => issues.push(file + " uncaught page error"));
  page.on("response", (response) => {
    const url = new URL(response.url());
    if (
      url.origin === origin &&
      url.pathname !== failedPath &&
      response.status() >= 400
    )
      issues.push(file + " unexpected HTTP " + response.status());
  });
  try {
    await page.clock.setFixedTime(now);
    await page.context().routeWebSocket("**/*", (socket) => socket.close());
    await page.context().route("**/*", (route) => {
      const request = route.request();
      const url = new URL(request.url());
      if (url.origin !== origin) return route.abort();
      if (request.method() !== "GET") {
        issues.push(file + " blocked write");
        return route.abort();
      }
      if (!url.pathname.startsWith("/v1/")) return route.continue();
      if (url.pathname === failedPath) {
        return route.fulfill({ status: 503, json: { error: scenarios[name] } });
      }
      if (!Object.hasOwn(fixtures, url.pathname)) {
        issues.push(file + " unhandled API request");
        return route.abort();
      }
      return route.fulfill({ json: fixtures[url.pathname] });
    });
    if (path !== "login" && path !== "register") {
      await page.addInitScript((value) => {
        sessionStorage.setItem("pmman-admin-session-v1", JSON.stringify(value));
      }, session);
    }
    await page.goto(
      origin + (path === "register" ? "/register" : "/admin/#/" + path),
    );
    await page.getByRole("heading", { level: 1 }).first().waitFor();
    await page.getByText(scenarios[name], { exact: true }).first().waitFor();
    if (name === "overview-scarce") {
      await page.getByText(">99.9%", { exact: true }).waitFor();
      await page
        .getByText("18,446,744,073,709,551,597", { exact: true })
        .first()
        .waitFor();
    }
    await page
      .locator(".el-loading-mask:visible")
      .first()
      .waitFor({ state: "hidden" });
    // Vue applies transition classes over two frames. Capturing before then
    // can leave Element Plus tags at their initial scale of zero.
    await page.evaluate(async () => {
      await document.fonts.ready;
      await new Promise((done) =>
        requestAnimationFrame(() => requestAnimationFrame(done)),
      );
    });
    await page.waitForFunction(() =>
      document
        .getAnimations()
        .every(
          (animation) =>
            animation.playState !== "running" ||
            !Number.isFinite(animation.effect?.getComputedTiming().endTime),
        ),
    );
    await page.screenshot({
      path: join(out, file),
      fullPage: true,
      animations: "disabled",
      caret: "hide",
    });
    const layout = await page.evaluate(() => ({
      dark: document.documentElement.classList.contains("dark"),
      overflow: document.documentElement.scrollWidth - innerWidth,
      clipped: [
        ...document.querySelectorAll(
          ".el-table__body-wrapper .el-scrollbar__wrap",
        ),
      ].some((el) => el.scrollWidth - el.clientWidth > 1),
    }));
    if (layout.dark !== (colorScheme === "dark"))
      issues.push(file + " incorrect theme");
    if (layout.overflow > 1)
      issues.push(file + " overflow " + layout.overflow + "px");
    if (layout.clipped) issues.push(file + " table has horizontal overflow");
  } catch (error) {
    throw new Error("无法完成截图 " + file, { cause: error });
  } finally {
    await page.close();
  }
}

try {
  // Build into this run's private directory so a cold Vite optimizer or an HMR
  // reload cannot change the application between two captures.
  const config = {
    root,
    envFile: false,
    logLevel: "error",
    build: {
      outDir: dist,
      emptyOutDir: false,
      rollupOptions: {
        input: {
          admin: join(root, "index.html"),
          register: join(root, "register.html"),
        },
      },
    },
    // Never inherit the development API proxy.
    preview: {
      host: "127.0.0.1",
      port: 0,
      proxy: {},
      cors: false,
      open: false,
    },
  };
  await build(config);
  server = await preview(config);
  assert.deepEqual(server.config.preview.proxy, {});
  const { address, port } = server.httpServer.address();
  assert.equal(address, "127.0.0.1");
  browser = await chromium.launch({
    channel:
      process.env.PMMAN_BROWSER_CHANNEL ??
      (process.platform === "win32" ? "chrome" : "chromium"),
    headless: true,
    args: ["--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1"],
  });
  for (const [frame, width, height] of [
    ["desktop", 1440, 960],
    ["mobile", 390, 844],
  ]) {
    for (const scheme of ["light", "dark"]) {
      for (const name of names) {
        await capture(
          `http://${address}:${port}`,
          name,
          { width, height },
          scheme,
          frame,
        );
      }
    }
  }
} finally {
  try {
    await Promise.all([browser?.close(), server?.close()]);
  } finally {
    await rm(dist, { recursive: true, force: true, maxRetries: 3 });
  }
}
console.log(JSON.stringify({ screenshots: names.length * 4, issues }));
if (issues.length) process.exitCode = 1;
