#!/usr/bin/env node
// Open a page in Chromium, print its console output and page errors, and
// save a screenshot.
//
//   node tools/shot.mjs <url> <out.png> [--wait ms] [--gpu] [--eval js] [--size WxH]
//
// Exits 1 when the page crashes or the script fails; page errors alone do
// not change the exit code.

import { chromium } from 'playwright';

const USAGE =
  'usage: node tools/shot.mjs <url> <out.png> [--wait ms] [--gpu] [--eval js] [--size WxH]';

function fail(message) {
  console.error(message);
  console.error(USAGE);
  process.exit(2);
}

function parseArgs(argv) {
  const positional = [];
  const opts = { wait: 2000, gpu: false, eval: null, size: { width: 1280, height: 720 } };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    switch (arg) {
      case '--wait': {
        const value = Number(argv[++i]);
        if (!Number.isFinite(value) || value < 0) fail(`--wait needs milliseconds, got ${argv[i]}`);
        opts.wait = value;
        break;
      }
      case '--gpu':
        opts.gpu = true;
        break;
      case '--eval':
        if (argv[i + 1] === undefined) fail('--eval needs a JavaScript expression');
        opts.eval = argv[++i];
        break;
      case '--size': {
        const match = /^(\d+)x(\d+)$/.exec(argv[++i] ?? '');
        if (!match) fail('--size needs WxH, for example 1280x720');
        opts.size = { width: Number(match[1]), height: Number(match[2]) };
        break;
      }
      default:
        if (arg.startsWith('--')) fail(`unknown option ${arg}`);
        positional.push(arg);
    }
  }
  if (positional.length !== 2) fail('need a url and an output path');
  return { url: positional[0], out: positional[1], ...opts };
}

const opts = parseArgs(process.argv.slice(2));

// Headless mode with GPU: Playwright's 'chromium' channel runs the full
// browser in new-headless mode, which keeps Metal-backed ANGLE available.
const launchOptions = opts.gpu
  ? {
      channel: 'chromium',
      headless: true,
      args: ['--headless=new', '--use-angle=metal', '--enable-gpu'],
    }
  : { headless: true };

const browser = await chromium.launch(launchOptions);
let exitCode = 0;
try {
  const page = await browser.newPage({ viewport: opts.size });

  page.on('console', (msg) => {
    console.log(`[console.${msg.type()}] ${msg.text()}`);
  });
  page.on('pageerror', (err) => {
    console.log(`[pageerror] ${err.stack || err.message}`);
  });
  page.on('crash', () => {
    console.log('[crash] renderer process crashed');
    exitCode = 1;
  });

  const response = await page.goto(opts.url, { waitUntil: 'load', timeout: 60000 });
  if (response) console.log(`[status] ${response.status()} ${response.url()}`);

  await page.waitForTimeout(opts.wait);

  if (opts.eval !== null) {
    try {
      const result = await page.evaluate(opts.eval);
      console.log(`[eval] ${typeof result === 'string' ? result : JSON.stringify(result)}`);
    } catch (err) {
      console.log(`[eval-error] ${err.message}`);
      exitCode = 1;
    }
  }

  if (exitCode === 0) {
    await page.screenshot({ path: opts.out, fullPage: false });
    console.log(`[screenshot] ${opts.out}`);
  }
} catch (err) {
  console.log(`[error] ${err.message}`);
  exitCode = 1;
} finally {
  await browser.close();
}
process.exit(exitCode);
