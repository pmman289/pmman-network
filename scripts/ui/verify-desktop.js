// Load production files in an isolated, browser-local origin. The fixture implements the Tauri
// boundary only. No network, firewall or installer acceptance is implied.
// pnpm build
// playwright-cli -s=desktop open about:blank --browser=chrome
// playwright-cli -s=desktop run-code --filename=scripts/ui/verify-desktop.js
async (page) => {
  const origin = "http://127.0.0.1:18338/";
  const context = await page
    .context()
    .browser()
    .newContext({
      viewport: { width: 1040, height: 760 },
      colorScheme: "light",
      locale: "zh-CN",
      reducedMotion: "reduce",
    });
  const errors = [];
  const audits = [];
  const assert = (ok, message) => {
    if (!ok) throw new Error(message);
  };
  const browserTab = async (ctx, fixture) => {
    const tab = await ctx.newPage();
    tab.setDefaultTimeout(5000);
    tab.on("pageerror", (error) => errors.push(error.name));
    tab.on("console", (event) => {
      if (event.type() === "error") errors.push("console error");
    });
    await tab.route("**/*", (route) => {
      const url = route.request().url();
      const file = url.slice(origin.length) || "index.html";
      if (
        !url.startsWith(origin) ||
        !/(?:^index\.html$|^pmman\.svg$|^assets\/[a-zA-Z0-9_-]+\.(js|css)$)/.test(
          file,
        )
      ) {
        errors.push("unexpected request");
        return route.abort();
      }
      return route.fulfill({ path: "dist/" + file });
    });
    await tab.addInitScript({ path: "scripts/ui/" + fixture });
    await tab.goto(origin);
    await tab.addScriptTag({ path: "node_modules/axe-core/axe.min.js" });
    return tab;
  };
  const capture = async (tab, name) => {
    // Even the high-DPI run with motion enabled should audit the settled UI.
    await tab.waitForFunction(() => document.getAnimations().every(
      (animation) => animation.playState !== "running" ||
        !Number.isFinite(animation.effect?.getComputedTiming().endTime)
    ));
    const issues = await tab.evaluate(async () => {
      const areas = [
        document.documentElement,
        ...document.querySelectorAll("main,dialog[open],.modal-body"),
      ];
      const failures = areas
        .filter((el) => el.scrollWidth > el.clientWidth + 1)
        .map(
          (el) => `overflow: ${el.tagName} ${el.scrollWidth}/${el.clientWidth}`,
        );
      const results = await window.axe.run(document, {
        runOnly: {
          type: "tag",
          values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"],
        },
      });
      return failures.concat(
        results.violations.map(
          (v) => v.id + " " + v.nodes.map((n) => n.target).join(", "),
        ),
      );
    });
    audits.push({ name, issues });
    await tab.screenshot({
      path: `output/playwright/rebuild/desktop/${name}.png`,
    });
  };
  const button = (tab, name) => tab.getByRole("button", { name, exact: true });
  const nav = (tab, name) => button(tab.getByRole("navigation"), name).click();
  const heading = (tab, name) =>
    tab.getByRole("heading", { name, exact: true }).waitFor();
  const secret = async (field) =>
    field.evaluate((el) => {
      el.value = crypto.randomUUID();
      el.dispatchEvent(new Event("input", { bubbles: true }));
    });
  const login = async (tab) => {
    await tab.getByLabel("用户名", { exact: true }).fill("tester");
    await secret(tab.locator("#password"));
    await tab.locator("#password").press("Enter");
    await heading(tab, "未连接");
  };
  const exercise = async () => {
    const tab = await browserTab(context, "client-fixture.js");
    await heading(tab, "登录");
    await capture(tab, "login");
    await tab.evaluate(() => {
      const f = window.__PMMAN_UI_FIXTURE__;
      const invoke = window.__TAURI_INTERNALS__.invoke;
      f.delay = 15;
      f.failNext = "login";
      const nodes = [
        {
          nodeId: "node-1",
          entryId: "east-udp",
          name: "上海 · 主入口",
          physicalNodeId: "east",
          healthy: true,
          probeMode: "udp",
          region: "华东",
          sortOrder: 1,
          wireguardEndpoint: "192.0.2.8:51820",
          rateLimit: { uploadMbps: 100, downloadMbps: 200 },
          latencyMs: 21,
        },
        {
          nodeId: "node-1",
          entryId: "east-icmp",
          name: "上海 · 专线",
          physicalNodeId: "east",
          healthy: true,
          probeMode: "icmp",
          region: "华东",
          sortOrder: 2,
          wireguardEndpoint: "[2001:db8::1]:51820",
          rateLimit: { uploadMbps: 0, downloadMbps: 0 },
          latencyMs: 9,
        },
        {
          nodeId: "node-2",
          entryId: "south-1",
          name: "广州 · 备用入口",
          physicalNodeId: "south",
          healthy: true,
          probeMode: "udp",
          region: "华南",
          sortOrder: 3,
        },
        {
          nodeId: "node-3",
          entryId: "north-1",
          name: "北京 · 维护中",
          physicalNodeId: "north",
          healthy: false,
          region: "华北",
          sortOrder: 4,
        },
      ];
      const pool = {
        node_id: "east",
        enabled: true,
        node_healthy: true,
        available_ports: 180,
        public_address: "2001:db8::4",
      };
      const entries = [
        {
          ...pool,
          name: "华东公网 IPv4",
          entry_id: "ipv4-main",
          family: "ipv4",
          protocols: ["tcp"],
        },
        {
          ...pool,
          name: "华东公网 IPv6",
          entry_id: "ipv6-main",
          family: "ipv6",
          protocols: ["tcp", "udp"],
        },
      ];
      window.__TAURI_INTERNALS__.invoke = async (cmd, args = {}) => {
        const response = await invoke(cmd, args);
        if (cmd === "login" || cmd === "list_nodes") {
          Object.assign(response, {
            nodes,
            username: "tester",
            userId: "owner",
            allowIpv6Global: false,
            portForwardQuota: {
              enabled: true,
              limit: 3,
              used: 0,
              available: 3,
            },
            portForwardEntries: entries,
          });
        }
        if (cmd === "connect") {
          Object.assign(response, {
            username: "tester",
            selectedNodeId: response.selectedNodeId || "east-icmp",
            deviceId: "d1",
            ipv4: "192.0.2.123/32",
            ipv6: "2001:db8:abcd:1234:5678:9999:ffff:1234/128",
            dnsSplitEnabled: true,
            nodeDnsServers: ["192.0.2.1"],
            dnsServers: ["127.0.0.2"],
            allowedIps: ["192.0.2.0/24", "2001:db8::/32"],
            p2pPeers: ["idle", "probing", "direct", "relay"].map(
              (path, index) => ({
                path,
                username: ["设计工作站", "开发机", "文件服务器", "远程终端"][
                  index
                ],
                deviceId: String(index),
                ipv4: "192.0.2." + (index + 1),
                ipv6: "2001:db8::" + (index + 1),
                latencyMs: index >= 2 ? 21 : null,
              }),
            ),
            trafficStats: {
              nodeTxBytes: 2048,
              nodeRxBytes: 262144,
              p2pRelayTxBytes: 8192,
              p2pRelayRxBytes: 1536,
              p2pDirectTxBytes: 2048,
              p2pDirectRxBytes: 8192,
            },
          });
        }
        if (cmd === "create_port_forward") {
          if (
            args.entryId !== "ipv6-main" ||
            args.protocols.length !== 2 ||
            args.targetPort !== 8080
          )
            throw new Error("wrong forwarding arguments");
          response.portForwards = [
            {
              forward_id: "lease",
              device_id: "d1",
              user_id: "owner",
              username: "tester",
              entry_id: args.entryId,
              node_id: "east",
              public_address: "2001:db8::4",
              public_port: 20555,
              target_address: "2001:db8::1234/128",
              target_port: args.targetPort,
              protocols: args.protocols,
              state: "active",
              created_at: "",
              updated_at: "",
            },
          ];
          response.portForwardQuota = {
            enabled: true,
            limit: 3,
            used: 1,
            available: 2,
          };
        }
        if (cmd === "release_port_forward") {
          response.portForwards = [];
          response.portForwardQuota = {
            enabled: true,
            limit: 3,
            used: 0,
            available: 3,
          };
        }
        if (cmd === "upload_diagnostics")
          Object.assign(response, {
            diagnosticUploadState: "uploaded",
            diagnosticUploadId: "demo-report",
            diagnosticUploadMessage: "日志已上报，报告编号 demo-report",
          });
        if (cmd === "check_update" && response.authenticated)
          response.clientUpdate = {
            state: "available",
            availableVersion: "1.2.3",
            releaseNotes: ["改进连接恢复和诊断。"],
          };
        if (cmd === "download_update")
          response.clientUpdate = {
            ...response.clientUpdate,
            state: "ready",
            ready: true,
          };
        if (cmd === "install_update") throw new Error("此测试不会启动安装器。");
        if (cmd !== "get_status") f.set(response);
        return response;
      };
    });
    await tab.getByLabel("用户名", { exact: true }).fill("tester");
    await secret(tab.locator("#password"));
    await button(tab, "登录").click();
    await tab.getByRole("alert").waitFor();
    await button(tab, "关闭提示").click();
    await login(tab);
    await capture(tab, "home");
    await nav(tab, "连接节点");
    await heading(tab, "连接节点");
    assert(await tab.locator("h1:focus").count(), "navigation focus");
    await tab.getByRole("searchbox").fill("east-icmp");
    assert(
      (await tab.locator(".entry-group .entry").count()) === 1,
      "filter by access id",
    );
    await button(tab, "清除搜索").click();
    const manual = tab.getByRole("button", { name: /选择节点 上海 · 专线/ });
    await manual.click();
    await tab.locator('.entry-group .entry[aria-pressed="true"]').waitFor();
    await capture(tab, "nodes");
    await tab.locator(".entry.automatic").click();
    await tab.locator('.automatic[aria-pressed="true"]').waitFor();
    await manual.click();
    await nav(tab, "偏好设置");
    assert(
      (await tab.locator("#ipv6-mode option").count()) === 2,
      "unsupported IPv6 mode exposed",
    );
    await tab.evaluate(
      () => (window.__PMMAN_UI_FIXTURE__.failNext = "set_traffic_mode"),
    );
    await tab.locator("#ipv4-mode").selectOption("global");
    await tab.getByRole("alert").waitFor();
    assert(
      (await tab.locator("#ipv4-mode").inputValue()) === "internal",
      "select did not roll back",
    );
    await tab.locator("#ipv4-mode").selectOption("split");
    await tab.getByText(/指定境外网段/).waitFor();
    await capture(tab, "settings");
    await button(tab, "外观").click();
    await button(tab, "深色").click();
    await capture(tab, "appearance-dark");
    await button(tab, "跟随系统").click();
    await nav(tab, "网络连接");
    await button(tab, "连接内网").click();
    await heading(tab, "内部网络已就绪");
    await capture(tab, "connected");
    await tab.setViewportSize({ width: 390, height: 844 });
    await capture(tab, "connected-mobile");
    await button(tab, "连接详情").click();
    await capture(tab, "details-mobile");
    await tab.locator(".diagnostics>summary").click();
    await button(tab, "上报诊断日志").click();
    await tab.getByText(/报告编号 demo-report/).waitFor();
    await tab.keyboard.press("Escape");
    await tab.getByRole("dialog").waitFor({ state: "detached" });
    await nav(tab, "设备互联");
    await tab.getByText(/中转承载/).waitFor();
    const toggle = tab.getByRole("switch");
    await toggle.click();
    await tab.locator('[role="switch"][aria-checked="false"]').waitFor();
    await toggle.click();
    await tab.locator(".peer>summary").first().click();
    await capture(tab, "peers-mobile");
    await tab.setViewportSize({ width: 760, height: 620 });
    await capture(tab, "peers-min");
    await nav(tab, "端口转发");
    await button(tab, "创建转发").click();
    const port = tab.getByRole("spinbutton");
    await port.fill("65536");
    const submit = button(tab.locator("form"), "创建转发");
    assert(await submit.isDisabled(), "excessive port accepted");
    await port.fill("8080");
    await tab.getByRole("checkbox", { name: "UDP", exact: true }).check();
    await capture(tab, "forward-form");
    await submit.click();
    const address = tab.getByText("[2001:db8::4]:20555", { exact: true });
    await address.waitFor();
    await tab.setViewportSize({ width: 390, height: 844 });
    await capture(tab, "forward-mobile");
    await button(tab, "释放").click();
    const releaseDialog=tab.getByRole("dialog",{name:"释放端口转发"});
    await releaseDialog.waitFor();
    await capture(tab,"release-confirm");
    await button(releaseDialog,"取消").click();
    await address.waitFor();
    await button(tab,"释放").click();
    await button(releaseDialog,"确认释放").click();
    await address.waitFor({ state: "detached" });
    await nav(tab, "偏好设置");
    await button(tab, "网络").click();
    assert(
      await tab.locator("#ipv4-mode").isDisabled(),
      "mode editable while connected",
    );
    await button(tab, "关于").click();
    await button(tab, "检查更新").click();
    await heading(tab, "发现客户端更新");
    await capture(tab, "update-mobile");
    await button(tab, "下载更新").click();
    await heading(tab, "更新包已准备好");
    assert(
      await button(tab, "退出并更新").isDisabled(),
      "installer enabled while connected",
    );
    await tab.keyboard.press("Escape");
    await nav(tab, "网络连接");
    await button(tab, "断开连接").click();
    await heading(tab, "未连接");
    await button(tab, "查看客户端更新").click();
    await button(tab, "退出并更新").click();
    await tab.getByRole("alert").waitFor();
    await tab.keyboard.press("Escape");
    await button(tab, "查看网络账户").click();
    await button(tab, "修改密码").click();
    await capture(tab, "password-mobile");
    await tab.evaluate(() => {
      const fields = document.querySelectorAll("#password-change input");
      const generated = crypto.randomUUID();
      for (const field of fields) {
        field.value =
          field.autocomplete === "new-password"
            ? generated
            : crypto.randomUUID();
        field.dispatchEvent(new Event("input", { bubbles: true }));
      }
    });
    await button(tab, "保存新密码").click();
    await tab
      .getByText(/密码已修改/)
      .first()
      .waitFor();
    await button(tab, "退出登录").click();
    await heading(tab, "登录");
    assert(
      (await tab.locator("#password").inputValue()) === "",
      "password not cleared",
    );
    assert(
      await tab.evaluate(() =>
        Object.keys(localStorage).every((name) => name === "pmman.appearance"),
      ),
      "unexpected local storage",
    );
    await tab.close();
  };
  const invite = async () => {
    const tab = await browserTab(context, "invitations-client-fixture.js");
    await heading(tab, "登录");
    await button(tab, "使用邀请码注册").click();
    await capture(tab, "registration");
    await tab.evaluate(() => {
      const generated = crypto.randomUUID();
      const code = (crypto.randomUUID() + crypto.randomUUID()).replaceAll(
        "-",
        "",
      );
      const values = {
        "register-code": code,
        "register-username": "tester",
        "register-password": generated,
        "register-confirm": generated,
      };
      for (const [id, value] of Object.entries(values)) {
        const input = document.getElementById(id);
        input.value = value;
        input.dispatchEvent(new Event("input", { bubbles: true }));
      }
    });
    await button(tab, "注册").click();
    await heading(tab, "登录");
    assert(
      (await tab.locator("#username").inputValue()) === "tester",
      "prefill missing",
    );
    await login(tab);
    await button(tab, "查看网络账户").click();
    await button(tab, "邀请用户").click();
    await heading(tab, "邀请用户");
    await tab.getByText("暂无邀请码").waitFor();
    await capture(tab, "invitations");
    await button(tab, "生成邀请码").click();
    await tab.locator("#created-invitation").waitFor();
    await button(tab, "已保存，关闭").click();
    assert(
      (await tab.locator("#created-invitation").count()) === 0,
      "one-time code retained",
    );
    await button(tab, "撤销").click();
    await button(tab, "确认撤销").click();
    await tab.getByText(/已撤销/).waitFor();
    await button(tab, "邀请记录").click();
    await tab.getByText("暂无邀请记录").waitFor();
    await tab.keyboard.press("Escape");
    await tab.getByRole("dialog").waitFor({ state: "detached" });
    await tab.close();
  };
  const highDpi = async () => {
    const ctx = await page
      .context()
      .browser()
      .newContext({
        viewport: { width: 760, height: 620 },
        deviceScaleFactor: 1.5,
        colorScheme: "dark",
      });
    try {
      const tab = await browserTab(ctx, "cleanup-retry-fixture.js");
      await heading(tab, "未连接");
      await capture(tab, "dark-150pct");
      await tab.setViewportSize({ width: 320, height: 568 });
      for (const name of [
        "网络连接",
        "偏好设置",
        "设备互联",
        "端口转发",
        "连接节点",
      ]) {
        await nav(tab, name);
        await capture(tab, "compact-" + name);
      }
    } finally {
      await ctx.close();
    }
  };
  try {
    await exercise();
    await invite();
    await highDpi();
    const failures = audits.filter((a) => a.issues.length);
    if (failures.length || errors.length)
      throw new Error(JSON.stringify({ errors, failures }));
    return { passed: true, visualChecks: audits.length, errors: errors.length };
  } finally {
    await context.close();
  }
}
