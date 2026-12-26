// Reuse the same checked-in callback as playwright-cli run-code. That file is a
// function expression rather than an ES module. No remote input is evaluated.
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { Script } from 'node:vm';

const fromAdmin = createRequire(new URL('../../admin/package.json', import.meta.url));
const { chromium } = fromAdmin('playwright-core');
const filename = 'scripts/ui/verify-desktop.js';
const verify = new Script(readFileSync(filename, 'utf8'), { filename }).runInThisContext();
const browser = await chromium.launch({ channel: 'chromium', headless: true });
try {
  const result = await verify(await browser.newPage());
  if (!result?.passed || !result.visualChecks || result.errors !== 0) {
    throw new Error('Incomplete desktop browser checks');
  }
  console.log(`Desktop browser checks passed: ${result.visualChecks}`);
} finally {
  await browser.close();
}
