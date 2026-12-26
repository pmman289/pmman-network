import { createRequire } from "node:module";
import { mkdir } from "node:fs/promises";
import assert from "node:assert/strict";

const require = createRequire(
  new URL("../../admin/package.json", import.meta.url),
);
const { chromium } = require("playwright-core");
const target = new URL(
  process.env.PMMAN_ADMIN_TEST_URL ?? "http://127.0.0.1:18339",
);
const password = process.env.PMMAN_ADMIN_TEST_PASSWORD;
delete process.env.PMMAN_ADMIN_TEST_PASSWORD;
const owner = process.env.PMMAN_ADMIN_TEST_USERNAME ?? "admin";
assert.ok(
  target.hostname === "127.0.0.1" &&
    !target.password &&
    !target.username &&
    process.env.PMMAN_ADMIN_TEST_ISOLATED === "1" &&
    password,
  "requires a loopback-only temporary test master",
);
const out = "output/playwright/rebuild/console";
await mkdir(out, { recursive: true });
const browser = await chromium.launch({
  channel: process.env.PMMAN_BROWSER_CHANNEL ?? "chrome",
  headless: true,
});
const context = await browser.newContext({
  viewport: { width: 1440, height: 960 },
  locale: "zh-CN",
  reducedMotion: "reduce",
});
await context.route("**/*", (route) =>
  new URL(route.request().url()).origin === target.origin
    ? route.continue()
    : route.abort(),
);
const page = await context.newPage();
page.setDefaultTimeout(8000);
const issues = [];
let pages = 0;
page.on("pageerror", () => issues.push({ problem: "uncaught page error" }));
async function audit(path, frame, shot = false) {
  if (!(await page.evaluate(() => !!window.axe))) {
    await page.addScriptTag({ path: "node_modules/axe-core/axe.min.js" });
  }
  await page.evaluate(() => document.fonts.ready);
  const failures = await page.evaluate(async () => {
    const { violations } = await window.axe.run(document, {
      runOnly: {
        type: "tag",
        values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"],
      },
    });
    return violations.map((v) => ({
      id: v.id,
      targets: v.nodes.slice(0, 3).map((n) => n.target.join(" ")),
    }));
  });
  if (failures.length) issues.push({ path, frame, failures });
  if (shot)
    await page.screenshot({
      path: out + "/" + frame + "-" + path + ".png",
      fullPage: true,
    });
  pages++;
}
const url = (path) => target.origin + "/admin/#/" + path;
try {
  await page.goto(url("login"));
  await page.getByRole("button", { name: "登录控制台" }).waitFor();
  await audit("login", "light", true);
  await page.locator("input[autocomplete=username]").fill(owner);
  await page.locator("input[autocomplete=current-password]").fill(password);
  await page.getByRole("button", { name: "登录控制台" }).click();
  await page.waitForURL("**/#/overview");
  const paths = [
    "overview",
    "nodes",
    "devices",
    "address-pools",
    "settings",
    "users",
    "invitations",
    "invitation-registrations",
    "port-forward-entries",
    "port-forward-policies",
    "port-forwards",
    "client-releases",
    "diagnostics",
    "account",
  ];
  for (const [width, height, scheme] of [
    [1440, 960, "light"],
    [390, 844, "dark"],
  ]) {
    await page.setViewportSize({ width, height });
    await page.emulateMedia({ colorScheme: scheme });
    for (const path of paths) {
      await page.goto(url(path));
      await page.waitForURL("**/#/" + path);
      await page.locator(".main-content h1").waitFor();
      await page.waitForLoadState("networkidle");
      await audit(
        path,
        scheme,
        ["overview", "users", "nodes", "address-pools", "settings"].includes(
          path,
        ),
      );
    }
  }
  await page.goto(url("users"));
  await page.locator(".user-identity").first().waitFor();
  await page.locator(".el-table__expand-icon").first().click();
  await page.locator(".user-summary").first().waitFor();
  await audit("user-details", "dark", true);
  await page.goto(target.origin + "/register");
  await page.getByRole("heading").first().waitFor();
  await audit("register", "dark", true);
} finally {
  await context.close();
  await browser.close();
}
console.log(JSON.stringify({ pages, issues }));
if (issues.length) process.exitCode = 1;
