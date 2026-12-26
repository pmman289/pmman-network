// Reuse the same checked-in callback as playwright-cli run-code. That file is a
// function expression rather than an ES module. No remote input is evaluated.
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { Script } from "node:vm";

const fromAdmin = createRequire(
  new URL("../../admin/package.json", import.meta.url),
);
const { chromium } = fromAdmin("playwright-core");
const browser = await chromium.launch({
  channel: process.env.PMMAN_BROWSER_CHANNEL || "chromium",
  headless: true,
});
try {
  for (const flow of ["desktop", "cleanup-retry", "firewall-warning"]) {
    const filename = "scripts/ui/verify-" + flow + ".js";
    const verify = new Script(readFileSync(filename, "utf8"), {
      filename,
    }).runInThisContext();
    const page = await browser.newPage();
    try {
      const result = await verify(page);
      if (flow === "desktop") {
        if (!result?.passed || !result.visualChecks || result.errors !== 0) {
          throw new Error("Incomplete desktop browser checks");
        }
        console.log(`Desktop browser checks passed: ${result.visualChecks}`);
      } else if (typeof result === "string" && result.startsWith("PASS:")) {
        console.log(flow, result);
      } else {
        throw new Error("Incomplete workflow: " + flow);
      }
    } finally {
      await page.close();
    }
  }
} finally {
  await browser.close();
}
