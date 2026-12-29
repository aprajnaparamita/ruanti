// The context must stay silent until a click, then run. Muted throughout.
import { createRequire } from 'node:module';
const require = createRequire(new URL('../../../tools/package.json', import.meta.url));
const { chromium } = require('playwright');

const browser = await chromium.launch({
  headless: true,
  args: ['--mute-audio', '--autoplay-policy=document-user-activation-required'],
});
let ok = false;
try {
  const page = await browser.newPage();
  page.on('pageerror', (e) => console.log(`[pageerror] ${e.message}`));
  await page.goto(`${process.argv[2]}#live`);
  await page.waitForTimeout(1000);
  const before = await page.title();
  await page.mouse.click(10, 10);
  await page.waitForTimeout(1000);
  const after = await page.title();
  ok = before === 'voices 0' && after === 'voices 1';
  console.log(`${ok ? 'ok  ' : 'FAIL'} before a click: ${before}, after: ${after}`);
} finally {
  await browser.close();
}
process.exit(ok ? 0 : 1);
