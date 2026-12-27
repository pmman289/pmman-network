// Run after pnpm build. This exercises the built Vue UI with local IPC fixtures only.
import assert from "node:assert/strict";
import { createRequire } from "node:module";

const fromAdmin = createRequire(
  new URL("../../admin/package.json", import.meta.url),
);
const { chromium } = fromAdmin("playwright-core");
const origin = "http://127.0.0.1:18338/";
const failures = [];

async function prepareFixture() {
  const f = window.__PMMAN_UI_FIXTURE__;
  const invoke = window.__TAURI_INTERNALS__.invoke;
  f.delay = 0;
  await invoke("login");
  f.writes = [];
  f.reads = 0;
  // Hold the actual command promise open while normal get_status polling runs.
  window.__TAURI_INTERNALS__.invoke = async (command, args) => {
    if (["connect", "disconnect", "cancel_connect"].includes(command)) {
      f.writes.push(command);
      if (command === "cancel_connect") return;
      return new Promise((resolve) => {
        f.complete = (snapshot) => {
          if (snapshot) f.set(snapshot);
          resolve(snapshot ? invoke("get_status") : invoke(command, args));
        };
      });
    }
    const result = await invoke(command, args);
    if (command === "get_status") f.reads++;
    return result;
  };

  // Track each animation object once. A long-running spinner may span many
  // status reads, whereas a remounted component creates new animation objects.
  const seen = new WeakSet();
  f.starts = [];
  requestAnimationFrame(function sample() {
    for (const animation of document.getAnimations()) {
      if (animation.playState !== "running" || seen.has(animation)) continue;
      seen.add(animation);
      const duration = animation.effect.getComputedTiming().activeDuration;
      if (duration <= 1) continue;
      const target = animation.effect.target;
      const owner = target.closest("dialog,.connection,main");
      f.starts.push({
        area: owner?.matches(".connection") ? "connection" : owner?.localName,
        loop: duration === Infinity,
        control:
          animation instanceof CSSTransition && !!target.closest("button"),
        name:
          animation.animationName || animation.transitionProperty || "WAAPI",
      });
    }
    requestAnimationFrame(sample);
  });
  document.dispatchEvent(new Event("visibilitychange"));
}

async function exercise(browser, reducedMotion, viewport) {
  const reduced = reducedMotion === "reduce";
  const context = await browser.newContext({
    viewport,
    reducedMotion,
    locale: "zh-CN",
    colorScheme: "light",
    serviceWorkers: "block",
  });
  const scenario = `${reducedMotion} at ${viewport.width}×${viewport.height}`;
  const issue = (text) => failures.push(`${scenario}: ${text}`);
  try {
    await context.route("**/*", (route) => {
      const request = route.request();
      const file = request.url().slice(origin.length) || "index.html";
      if (
        request.method() === "GET" &&
        request.url().startsWith(origin) &&
        /^(index\.html|pmman\.svg|assets\/[\w-]+\.(js|css|svg|png|webp|woff2))$/.test(
          file,
        )
      )
        return route.fulfill({ path: "dist/" + file });
      issue("unexpected network request");
      return route.abort();
    });
    await context.routeWebSocket("**/*", (socket) => {
      issue("unexpected WebSocket");
      return socket.close();
    });
    const page = await context.newPage();
    page.setDefaultTimeout(8500);
    page.on("pageerror", (error) => issue(error.name));
    page.on("console", (msg) => {
      if (msg.type() === "error") issue("console error");
    });
    const button = (name, parent = page) =>
      parent.getByRole("button", { name, exact: true });
    const status = page.locator(".connection [role=status]");
    const heading = (name) =>
      status.getByRole("heading", { name, exact: true }).waitFor();
    const complete = (snapshot) =>
      page.evaluate(
        (value) => window.__PMMAN_UI_FIXTURE__.complete(value),
        snapshot,
      );
    const navigate = async (name, source) => {
      const nav = button(name, page.getByRole("navigation"));
      await (source ?? nav).press("Enter");
      await page.locator("h1:focus").filter({ hasText: name }).waitFor();
      assert.equal(await nav.getAttribute("aria-current"), "page");
    };
    const repeat = async (name, pending) => {
      await button(name).and(page.locator(":enabled")).press("Enter");
      await page.keyboard.press("Enter");
      await button(pending).waitFor();
      assert(await button(pending).isDisabled(), pending + " still enabled");
    };

    // Wait for the browser's render cycle and finite effects, never a guessed
    // animation duration. Reduced motion is checked across the whole document.
    async function collect() {
      await page.evaluate(
        () =>
          new Promise((done) =>
            requestAnimationFrame(() => requestAnimationFrame(() => done())),
          ),
      );
      await page.waitForFunction(() =>
        document
          .getAnimations()
          .every(
            (a) =>
              a.playState !== "running" ||
              a.effect.getComputedTiming().activeDuration === Infinity,
          ),
      );
      const starts = await page.evaluate(() =>
        window.__PMMAN_UI_FIXTURE__.starts.splice(0),
      );
      if (reduced && starts.length)
        issue("unexpected motion " + starts.map((a) => a.name).join(", "));
      return starts;
    }
    async function motion(label, area, loop = false) {
      const starts = await collect();
      if (
        !reduced &&
        !starts.some((a) => a.area === area && a.loop === loop && !a.control)
      )
        issue("missing motion on " + label);
    }
    async function stablePoll(label, count) {
      await collect();
      const reads = await page.evaluate(
        () => window.__PMMAN_UI_FIXTURE__.reads,
      );
      await page.waitForFunction(
        (end) => window.__PMMAN_UI_FIXTURE__.reads >= end,
        reads + count,
      );
      if (
        (await collect()).some((a) => ["main", "connection"].includes(a.area))
      )
        issue("polling replayed " + label + " motion");
    }

    await page.addInitScript({ path: "scripts/ui/client-fixture.js" });
    await page.goto(origin);
    await page.getByRole("heading", { name: "登录", exact: true }).waitFor();
    await page.evaluate(prepareFixture);
    await heading("未连接");
    await collect();

    // Sampling the rendered transform catches a broken timing function even
    // when a CSS animation object was successfully created.
    const light = page.locator(".wave-lights .path-x").first();
    const start = await light.evaluate((el) => getComputedStyle(el).transform);
    if (!reduced) {
      await page.waitForFunction(
        (value) =>
          getComputedStyle(document.querySelector(".wave-lights .path-x"))
            .transform !== value,
        start,
      );
    }

    await repeat("连接内网", "连接中…");
    await heading("正在连接");
    await motion("connecting", "connection", true);
    const waiting = "正在切换地址，等待旧连接清理…";
    await page.evaluate(
      (message) =>
        window.__PMMAN_UI_FIXTURE__.set({
          state: "connecting",
          connectionWaitingCleanup: true,
          message,
        }),
      waiting,
    );
    await status.getByText(waiting).waitFor();
    await heading("正在连接");
    assert(
      await button("取消连接").evaluate((el) => el === document.activeElement),
      "focus lost while establishing the connection",
    );
    assert.doesNotMatch(await status.innerText(), /\d+\s*%/);
    assert.equal(
      await status
        .locator("progress[value], [role=progressbar][aria-valuenow]")
        .count(),
      0,
    );
    await stablePoll("waiting", 2);
    await navigate("连接节点", page.locator(".node-choice"));
    assert(await button("刷新节点").isDisabled());
    await motion("page change", "main");
    for (const name of ["偏好设置", "设备互联", "偏好设置"])
      await navigate(name);
    assert(await page.locator("#ipv4-mode").isDisabled());
    await button("外观").press("Enter");
    const motionSwitch = page.getByRole("switch", { name: "减少动态效果" });
    assert.equal(await motionSwitch.isDisabled(), reduced);
    if (!reduced) {
      await motionSwitch.press("Space");
      await page.locator("html[data-reduce-motion]").waitFor();
      assert.equal(
        await page.evaluate(() => document.getAnimations().length),
        0,
      );
      await motionSwitch.press("Space");
      await page.locator("html:not([data-reduce-motion])").waitFor();
    }
    await button("深色").press("Enter");
    await page.locator('html[data-theme="dark"]').waitFor();
    await button("跟随系统").press("Enter");
    await page.locator('html[data-theme="light"]').waitFor();
    await navigate("网络连接");
    await status.getByText(waiting).waitFor();
    await repeat("取消连接", "正在取消…");
    await status.getByText(/正在取消连接/).waitFor();
    await complete({
      state: "disconnected",
      message: "已取消连接",
      connectionWaitingCleanup: false,
    });
    await heading("未连接");
    assert.equal(await page.getByRole("alert").count(), 0);

    await repeat("连接内网", "连接中…");
    await collect();
    const pendingBox = await button("连接中…").boundingBox();
    await complete({ state: "error", message: "握手失败" });
    await heading("连接失败");
    assert(
      await button("重新连接").evaluate((el) => el === document.activeElement),
      "focus lost on failure",
    );
    await page.getByRole("alert").filter({ hasText: /重试/ }).waitFor();
    await motion("failure", "connection");
    const retryBox = await button("重新连接").boundingBox();
    assert.ok(
      Math.abs(pendingBox.y - retryBox.y) < 2,
      "error notice displaced the primary control",
    );
    await repeat("重新连接", "连接中…");
    await collect();
    await complete();
    await heading("内部网络已就绪");
    assert(
      await button("断开连接").evaluate((el) => el === document.activeElement),
      "focus lost on success",
    );
    assert.equal(await page.getByRole("alert").count(), 0);
    await motion("success", "connection");
    await stablePoll("connected", 1);

    const opener = button("连接详情");
    const dialog = page.getByRole("dialog");
    await opener.press("Enter");
    await dialog.locator(":focus").waitFor();
    await motion("dialog open", "dialog");
    await page.keyboard.press("Escape");
    await dialog.waitFor({ state: "detached" });
    assert(await opener.evaluate((el) => el === document.activeElement));
    await repeat("断开连接", "断开中…");
    await heading("正在断开");
    await complete();
    await heading("未连接");
    await collect();
    // A palette reveal must leave the real UI clickable.
    const destination = button("偏好设置", page.getByRole("navigation"));
    const bounds = await destination.boundingBox();
    await button("切换深色主题").click();
    await page.locator('html[data-theme="dark"]').waitFor();
    await page.mouse.click(
      bounds.x + bounds.width / 2,
      bounds.y + bounds.height / 2,
    );
    await page.locator("h1:focus").filter({ hasText: "偏好设置" }).waitFor();
    await collect();
    assert.deepEqual(
      await page.evaluate(() => window.__PMMAN_UI_FIXTURE__.writes),
      ["connect", "cancel_connect", "connect", "connect", "disconnect"],
    );
    if (reduced && viewport.width === 760) await exerciseLongList(page);
    console.log("Checked " + scenario);
  } finally {
    await context.close();
  }
}

async function exerciseLongList(page) {
  await page.evaluate(async () => {
    const f = window.__PMMAN_UI_FIXTURE__;
    const invoke = window.__TAURI_INTERNALS__.invoke;
    const [node] = (await invoke("get_status")).nodes;
    f.entries = Array.from({ length: 120 }, (_, i) => ({
      ...node,
      nodeId: "physical-" + i,
      entryId: "entry-" + i,
      physicalNodeId: "long-node-identifier-for-a-private-network-" + i,
      name: "香港公共网络企业专线" + i,
      latencyMs: 1200 + i,
    }));
    window.__TAURI_INTERNALS__.invoke = async (...args) => ({
      ...(await invoke(...args)),
      nodes: f.entries,
    });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await page
    .getByRole("navigation")
    .getByRole("button", { name: "连接节点" })
    .click();
  const rows = page.locator(".node-group .entry");
  await rows.nth(119).waitFor();
  const first = rows.first();
  await first.hover();
  await page.evaluate(() => {
    window.__PMMAN_UI_FIXTURE__.entries[0].latencyMs = 2000;
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await first.getByText("2000 ms", { exact: true }).waitFor();
  await page.mouse.move(1, 1);
  await rows.last().getByText("2000 ms", { exact: true }).waitFor();
  await page.setViewportSize({ width: 390, height: 745 });
  await rows.last().scrollIntoViewIfNeeded();
  const aligned = await rows.last().evaluate((row) => {
    const [label, latency, mark] = [
      ".grow",
      ".entry-latency",
      ".choice-mark",
    ].map((selector) => row.querySelector(selector).getBoundingClientRect());
    return label.right <= latency.left && latency.right <= mark.left;
  });
  assert.ok(aligned, "latency or check overlaps a long node identifier");
  await page.evaluate(
    () => (window.__PMMAN_UI_FIXTURE__.failNext = "select_node"),
  );
  await rows.last().press("Enter");
  const alert = page.getByRole("alert");
  await alert.waitFor();
  assert(
    await alert.evaluate((el) => {
      const area = el.closest("main").getBoundingClientRect();
      const rect = el.getBoundingClientRect();
      return rect.top >= area.top && rect.bottom <= area.bottom;
    }),
    "node selection failure is outside the scroll viewport",
  );
  assert(await rows.last().evaluate((el) => el === document.activeElement));
  await page.keyboard.press("Enter");
  await page.locator('.node-group .entry[aria-pressed="true"]').waitFor();
  await alert.waitFor({ state: "detached" });
}

const browser = await chromium.launch({
  channel:
    process.env.PMMAN_BROWSER_CHANNEL ??
    (process.platform === "win32" ? "chrome" : "chromium"),
  headless: true,
});
try {
  for (const viewport of [
    { width: 1040, height: 760 },
    { width: 760, height: 620 },
  ]) {
    await exercise(browser, "no-preference", viewport);
    await exercise(browser, "reduce", viewport);
  }
  assert.deepEqual(failures, []);
} finally {
  await browser.close();
}
