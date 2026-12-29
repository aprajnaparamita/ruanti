#!/usr/bin/env node
// Drives the page in Chromium for tests by hand: opens it, plays a list of steps, and prints
// the page's console output, errors and failed requests as they come.
//
//   node crates/ruanti-client/tools/drive.mjs <url> <out-prefix> [options] step...
//
// Options:
//   --gpu            use the graphics card (as tools/shot.mjs --gpu); without it, software GL
//   --size WxH       size of the page, 1280x720 if not given
//   --real-dpr N     a screen with N device pixels per CSS pixel
//   --dpr N          the same, but emulated: the canvas then keeps one device pixel per CSS
//                    pixel, because the emulation does not change the device pixel box
//
// Steps, played in order:
//   ready[:ms]       wait until the loading screen is gone or shows a failure
//   wait:ms
//   shot:name        screenshot to <out-prefix><name>.png
//   stats            print window.__ruanti_stats
//   samples:ms       watch the stats for a time: average and worst frame, most draw calls
//   text             print what the loading screen says
//   eval:js          print the value of an expression
//   key:code         press a key (KeyW, Space, ...)       hold:code:ms   hold it down
//   click[:button]   click in the middle of the page      button:button  click where the pointer is
//   move:dx,dy       move the pointer to the middle plus this
//   mdown[:button]   press a mouse button and keep it down     mup[:button]  let it go
//   wheel:dy
//   type:text        fill:selector=value                  press:selector  (click an element)
//   write:path=text  write a line to a file, once nobody else's file of that name is left:
//                    orders for the test mod of crates/ruanti-bot/server.sh
//   mark:path        make an empty file           await:path[:ms]  wait until it is there
//                    (two drivers that play two players keep in step with these)

import { existsSync, renameSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';

// Playwright is installed for the tools at the top of the repository.
const { chromium } = createRequire(new URL('../../../tools/', import.meta.url))('playwright');

const args = process.argv.slice(2);
const url = args.shift();
const prefix = args.shift();
if (!url || prefix === undefined) {
  console.error('usage: node drive.mjs <url> <out-prefix> [--gpu] [--size WxH] [--real-dpr N] step...');
  process.exit(2);
}
let gpu = false;
let dpr = 1;
let realDpr = 0;
let size = { width: 1280, height: 720 };
const steps = [];
for (let i = 0; i < args.length; i++) {
  if (args[i] === '--gpu') gpu = true;
  else if (args[i] === '--dpr') dpr = Number(args[++i]);
  else if (args[i] === '--real-dpr') realDpr = Number(args[++i]);
  else if (args[i] === '--size') {
    const [w, h] = args[++i].split('x').map(Number);
    size = { width: w, height: h };
  } else steps.push(args[i]);
}

const extra = realDpr ? [`--force-device-scale-factor=${realDpr}`, `--window-size=${size.width},${size.height}`] : [];
const browser = await chromium.launch(
  gpu
    ? { channel: 'chromium', headless: true, args: ['--headless=new', '--use-angle=metal', '--enable-gpu', '--mute-audio', ...extra] }
    : { headless: true, args: ['--mute-audio', ...extra] },
);
// Lines that only say that all is well. Warnings and errors of the page are shown.
const quiet = /^%c(INFO|DEBUG|TRACE)%c/;
// What the logger adds to a line of the page's own code: where it is from, and how to colour it.
const extras = /^log\.(target|module_path|file|line) = |^\s*color: /;
const bootText = "document.getElementById('boot').className + ' | ' + document.getElementById('boot-text').textContent";
let failed = false;
try {
  const page = await browser.newPage(realDpr ? { viewport: null } : { viewport: size, deviceScaleFactor: dpr });
  page.on('console', (message) => {
    const lines = message.text().split('\n');
    if (!quiet.test(lines[0])) {
      lines[0] = lines[0].replace(/ log\.target = .*$/, '').replace(/%c/g, '').replace(/ color: \w+; background: .*$/, '');
      console.log(`[${message.type()}] ${lines.filter((line) => !extras.test(line)).join('\n').slice(0, 1500)}`);
    }
  });
  page.on('pageerror', (error) => console.log(`[pageerror] ${error.message}`));
  page.on('crash', () => console.log('[crash]'));
  page.on('requestfailed', (request) => console.log(`[requestfailed] ${request.url()} ${request.failure()?.errorText}`));
  page.on('response', (response) => {
    if (response.status() >= 400) console.log(`[http ${response.status()}] ${response.url()}`);
  });
  const started = Date.now();
  await page.goto(url, { waitUntil: 'load', timeout: 120000 });
  for (const step of steps) {
    const [kind, ...rest] = step.split(':');
    const arg = rest.join(':');
    if (kind === 'wait') await page.waitForTimeout(Number(arg));
    else if (kind === 'key') await page.keyboard.press(arg);
    else if (kind === 'hold') {
      const [code, ms] = arg.split(':');
      await page.keyboard.down(code);
      await page.waitForTimeout(Number(ms));
      await page.keyboard.up(code);
    } else if (kind === 'shot') {
      await page.screenshot({ path: `${prefix}${arg}.png` });
      console.log(`[shot] ${prefix}${arg}.png`);
    } else if (kind === 'stats') console.log(`[stats] ${await page.evaluate('window.__ruanti_stats')}`);
    else if (kind === 'click') await page.mouse.click(size.width / 2, size.height / 2, { button: arg || 'left' });
    else if (kind === 'button') {
      await page.mouse.down({ button: arg || 'left' });
      await page.waitForTimeout(60);
      await page.mouse.up({ button: arg || 'left' });
    } else if (kind === 'mdown') await page.mouse.down({ button: arg || 'left' });
    else if (kind === 'mup') await page.mouse.up({ button: arg || 'left' });
    else if (kind === 'wheel') await page.mouse.wheel(0, Number(arg));
    else if (kind === 'move') {
      const [dx, dy] = arg.split(',').map(Number);
      await page.mouse.move(size.width / 2 + dx, size.height / 2 + dy, { steps: 8 });
    } else if (kind === 'eval') console.log(`[eval] ${JSON.stringify(await page.evaluate(arg))}`);
    else if (kind === 'ready') {
      // A function, not a string: the page's content security policy forbids eval.
      await page.waitForFunction(
        () => {
          const boot = document.getElementById('boot');
          return boot.classList.contains('done') || boot.classList.contains('failed');
        },
        null,
        { timeout: Number(arg) || 120000 },
      );
      console.log(`[ready] after ${Date.now() - started} ms: ${await page.evaluate(bootText)}`);
    } else if (kind === 'text') console.log(`[text] ${await page.evaluate(bootText)}`);
    else if (kind === 'type') await page.keyboard.type(arg);
    else if (kind === 'fill') {
      const at = arg.indexOf('=');
      await page.fill(arg.slice(0, at), arg.slice(at + 1));
    } else if (kind === 'press') await page.click(arg);
    else if (kind === 'write') {
      const at = arg.indexOf('=');
      const path = arg.slice(0, at);
      // The reader removes the file when it has read it.
      for (let i = 0; i < 250 && existsSync(path); i++) await page.waitForTimeout(20);
      writeFileSync(`${path}.new`, `${arg.slice(at + 1)}\n`);
      renameSync(`${path}.new`, path);
    }
    else if (kind === 'mark') writeFileSync(arg, '');
    else if (kind === 'await') {
      const [path, ms] = arg.split(':');
      const end = Date.now() + (Number(ms) || 120000);
      while (!existsSync(path) && Date.now() < end) await page.waitForTimeout(50);
      if (!existsSync(path)) {
        console.log(`[await] ${path} did not come`);
        failed = true;
      }
    } else if (kind === 'samples') {
      // The page publishes its numbers twice a second; each holds the worst frame since the
      // one before.
      const end = Date.now() + Number(arg);
      let worst = 0;
      let sum = 0;
      let count = 0;
      let calls = 0;
      let slowest = Infinity;
      while (Date.now() < end) {
        await page.waitForTimeout(500);
        const stats = JSON.parse((await page.evaluate('window.__ruanti_stats')) || '{}');
        if (!stats.frame_max_ms) continue;
        worst = Math.max(worst, stats.frame_max_ms);
        sum += stats.frame_avg_ms;
        count += 1;
        calls = Math.max(calls, stats.draw_calls);
        slowest = Math.min(slowest, stats.fps);
      }
      console.log(
        `[samples] ${count} samples over ${arg} ms: avg frame ${(sum / count).toFixed(2)} ms, ` +
          `worst frame ${worst} ms, lowest fps ${slowest}, most draw calls ${calls}`,
      );
    } else {
      console.log(`[unknown step] ${step}`);
      failed = true;
    }
  }
} catch (error) {
  console.log(`[error] ${error.message}`);
  failed = true;
} finally {
  await browser.close();
}
process.exit(failed ? 1 : 0);
