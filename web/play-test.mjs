#!/usr/bin/env node
// Plays the game in a real Chromium and asks the game server what came of it.
//
//   crates/ruanti-bot/server.sh start mineclonia514 31514
//   echo 'max_per_player = 20' > /tmp/gateway.toml
//   ruanti-gateway --config /tmp/gateway.toml --serve-dir dist --listen 127.0.0.1:8611 \
//     --any-server --allow-private
//   node web/play-test.mjs http://127.0.0.1:8611/ruanti/ mineclonia514 31514 [options] [part]...
//
// Options:
//   --shots DIR   where pictures go (.run/play-shots if not given)
//   --software    without the graphics card
//   --browser N   firefox or webkit instead of chromium; for `world`, `forms`, `menus`,
//                 `typing` and `sounds`
//   --parts FILE  a module with parts of your own, for a server with mods that are not here. Its
//                 default export gets the tools of this file and returns the parts
//   --dist DIR    the built page, for the gateways of `outages` (dist if not given)
//   --only TEXT   of `outages`, only those whose name contains this
//
// Parts, all of them if none is given; they run at the same time, each with a player and a
// browser of its own:
//   world     walking, looking, digging, placing, dropping, the hotbar
//   forms     a chest, the inventory, chat, the menu and its settings
//   life      dying and coming back, a hidden tab
//   sounds    a tone, measured where it leaves the page, which is silent: direction, distance, pitch,
//             loop, fade, stop, volume
//   media     the server's files from a web server of which some are missing or damaged, which is
//             gone, never answers, stops on the way, always fails or is not allowed by the gateway;
//             kept files, a full disk, a browser without storage.
//             Starts servers and gateways of its own on ports from 31620 and 8730 on; .run/play-media must hold the files
//             of 5.14.0 Mineclonia: ruanti-bot ... --save-media .run/play-media
//   menus     settings that are kept, changing the password, leaving, links, the clipboard
//   typing    accents, the emoji picker and input methods: in the chat, a form and for passwords
//   keys      fly, fast, noclip, zoom, camera, minimap, HUD, see further; another language
//   far       joining over a line with a delay of 25 and 75 ms each way; with the network worker held
//             up and with the tab hidden on the way. Starts a gateway of its own on port 8720.
//             Only runs if it is named
//   soak      five minutes of walking and turning in natural terrain: frame times, memory of the page
//             and of its workers, corrections by the server. Only runs if it is named
//   endings   wrong password, name in use, being kicked, banned, leaving, closing the tab
//   outages   server stopped or killed, gateway killed, network gone: while connecting, while
//             loading, while preparing and while playing; a server that pauses. Starts servers and gateways of its
//             own, on ports from 31600 and 8700 on
//
// The server must be one of crates/ruanti-bot/server.sh: its test mod takes orders from a file
// and writes what players do into the log.
import { randomBytes } from 'node:crypto';
import { createServer } from 'node:http';
import { connect, createServer as createTcpServer } from 'node:net';
import { appendFileSync, existsSync, mkdirSync, readFileSync, readdirSync, renameSync, statSync, writeFileSync } from 'node:fs';
import { execFileSync, spawn } from 'node:child_process';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const browsers = createRequire(join(ROOT, 'tools/'))('playwright');
const { chromium } = browsers;

const args = process.argv.slice(2);
const option = (name) => {
  const at = args.indexOf(name);
  return at < 0 ? undefined : args.splice(at, 2)[1];
};
const shots = option('--shots') ?? join(ROOT, '.run/play-shots');
const dist = option('--dist') ?? join(ROOT, 'dist');
const only = option('--only') ?? '';
const extra = option('--parts');
const engine = option('--browser') ?? 'chromium';
const software = args.includes('--software') && args.splice(args.indexOf('--software'), 1).length > 0;
const [site, game, port, ...wanted] = args;
if (!port) {
  console.error('usage: node web/play-test.mjs <page> <game> <port> [--shots DIR] [--software] [part]...');
  process.exit(2);
}
mkdirSync(shots, { recursive: true });

const home = join(ROOT, `.run/bot-${game}-${port}`);
const logFile = join(home, 'debug.txt');
const orderFile = join(home, 'world/ruanti_orders.txt');
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function until(what, test, ms = 10000) {
  const end = Date.now() + ms;
  for (;;) {
    const result = await test();
    if (result) return result;
    if (Date.now() > end) throw new Error(`waited ${ms} ms for: ${what}`);
    await sleep(50);
  }
}

const logSince = (from) => readFileSync(logFile).subarray(from).toString();

// Orders of all players go through one file, which the server takes away when it has read it.
let waiting = [];
let isWriting = false;
async function giveOrder(line) {
  waiting.push(line);
  if (isWriting) return;
  isWriting = true;
  while (waiting.length) {
    if (existsSync(orderFile)) {
      await sleep(20);
      continue;
    }
    const lines = waiting;
    waiting = [];
    appendFileSync(`${orderFile}.new`, `${lines.join('\n')}\n`);
    renameSync(`${orderFile}.new`, orderFile);
  }
  isWriting = false;
}

const DEBUG_PORT = 9334;
let checks = 0;
const failures = [];

class Player {
  // `at` is the page that joins, with its query.
  constructor(name, at = `${site}?address=127.0.0.1:${port}`) {
    this.name = name;
    this.at = at;
    // The warnings of the page that were shown already.
    this.warned = new Set();
    // What the server writes about it.
    this.log = logFile;
    this.mark = existsSync(logFile) ? statSync(logFile).size : 0;
  }

  check(what, ok, detail = '') {
    checks += 1;
    if (!ok) failures.push(`${this.name}: ${what} ${detail}`);
    console.log(`${ok ? 'ok  ' : 'FAIL'} ${this.name}: ${what} ${detail}`);
  }

  async open(browser, options = {}) {
    this.context = await browser.newContext({ viewport: { width: 1280, height: 720 }, ...options });
    this.page = await this.context.newPage();
    await this.page.addInitScript(() => {
      // What a browser does to a hidden tab, for the part `life`: no animation frames.
      window.__hidden = false;
      Object.defineProperty(document, 'hidden', { get: () => window.__hidden });
      const ask = window.requestAnimationFrame.bind(window);
      let held = [];
      window.requestAnimationFrame = (callback) => {
        if (!window.__hidden) return ask(callback);
        held.push(callback);
        return 0;
      };
      window.__show = () => {
        window.__hidden = false;
        held.forEach(ask);
        held = [];
      };
      // What goes to the loudspeakers also goes to two meters.
      const connect = AudioNode.prototype.connect;
      AudioNode.prototype.connect = function (target, ...rest) {
        if (target instanceof AudioDestinationNode && window.__silence?.context !== this.context) {
          const { context } = this;
          const both = new GainNode(context, { channelCount: 2, channelCountMode: 'explicit' });
          const split = new ChannelSplitterNode(context, { numberOfOutputs: 2 });
          connect.call(this, both);
          connect.call(both, split);
          window.__meters = [0, 1].map((side) => {
            const meter = new AnalyserNode(context, { fftSize: 4096, smoothingTimeConstant: 0 });
            connect.call(split, meter, side);
            return meter;
          });
        }
        if (target instanceof AudioDestinationNode) {
          // Nothing may be heard, and not every browser can be started without sound.
          // Joining again makes another context.
          if (window.__silence?.context !== this.context) window.__silence = new GainNode(this.context, { gain: 0 });
          connect.call(window.__silence, target);
          connect.call(this, window.__silence);
          return target;
        }
        return connect.call(this, target, ...rest);
      };
      // Loudness left and right, 1 for a sine wave at full level, and the loudest pitch.
      window.__hear = () => {
        const [left, right] = window.__meters.map((meter) => {
          // What is closed plays nothing, though its meter keeps the last thing it heard.
          if (meter.context.state === 'closed') return 0;
          const wave = new Float32Array(meter.fftSize);
          meter.getFloatTimeDomainData(wave);
          return Math.sqrt((2 * wave.reduce((sum, x) => sum + x * x, 0)) / wave.length);
        });
        const meter = window.__meters[left > right ? 0 : 1];
        const bins = new Float32Array(meter.frequencyBinCount);
        meter.getFloatFrequencyData(bins);
        const pitch = (bins.indexOf(Math.max(...bins)) * meter.context.sampleRate) / meter.fftSize;
        return { left, right, pitch };
      };
      window.__worst_frame = 0;
      let last = performance.now();
      const frame = (now) => {
        window.__worst_frame = Math.max(window.__worst_frame, now - last);
        last = now;
        requestAnimationFrame(frame);
      };
      requestAnimationFrame(frame);
    });
    if (engine === 'webkit') {
      // WebKit catches the pointer only in a window that has the focus, and here is no window. So
      // the page is told that the pointer is caught. The movements are those of the browser.
      await this.page.addInitScript(() => {
        let owner = null;
        const change = (element) => {
          owner = element;
          document.dispatchEvent(new Event('pointerlockchange'));
        };
        Object.defineProperty(document, 'pointerLockElement', { get: () => owner });
        document.exitPointerLock = () => setTimeout(change, 0, null);
        Element.prototype.requestPointerLock = function () {
          setTimeout(change, 0, this);
          return Promise.resolve();
        };
      });
    }
    this.page.on('pageerror', (error) => this.mayBreak || this.check('no errors in the page', false, error.message.slice(0, 400)));
    this.page.on('console', (message) => {
      // What `media` breaks on purpose is no news.
      const isMissing = /status of (404|502)/.test(message.text());
      // The client writes its own warnings as plain lines.
      const isWarning = message.type() === 'error' || /^%c(WARN|ERROR)/.test(message.text());
      const line = message.text().replaceAll('%c', '').split(' log.target')[0].slice(0, 300);
      if (isWarning && !this.mayBreak && !isMissing && !this.warned.has(line)) {
        this.warned.add(line);
        console.log(`     ${this.name} console: ${line}`);
      }
    });
    return this;
  }

  async login(password = 'secret') {
    const { page } = this;
    await page.goto(this.at);
    this.joining = existsSync(this.log) ? statSync(this.log).size : 0;
    await page.fill('#join-name', this.name);
    await page.fill('#join-password', password);
    await page.evaluate(() => (window.__worst_frame = 0));
    this.started = Date.now();
    await page.click('#join-play');
  }

  // What the page says: "done" when the world is there, or the reason of a failure.
  bootState() {
    return this.page.evaluate(() => {
      const boot = document.getElementById('boot');
      const state = ['done', 'failed'].find((name) => boot.classList.contains(name));
      const button = document.getElementById('boot-retry');
      const text = document.getElementById('boot-text').textContent;
      return state && { state, text, button: button.hidden ? '' : button.textContent };
    });
  }

  async join(password) {
    await this.login(password);
    const boot = await until('the world', () => this.bootState(), 90000);
    this.check('joins', boot.state === 'done', boot.state === 'done' ? `after ${Date.now() - this.started} ms` : boot.text);
    if (boot.state !== 'done') throw new Error('did not join');
    const worst = await this.page.evaluate(() => window.__worst_frame);
    console.log(`     ${this.name}: longest frame while loading ${worst.toFixed(0)} ms`);
    // The page may be quicker than the server.
    const joined = () => readFileSync(this.log).subarray(this.joining).includes(`${this.name} [127.0.0.1] joins game`);
    await until('the server to let the player in', joined, 10000);
    // The numbers of the page come twice a second.
    await until('numbers', async () => (await this.stats()).playing > 0);
  }

  async stats() {
    return JSON.parse((await this.page.evaluate(() => window.__ruanti_stats)) || '{}');
  }

  // The answer to an order, or something the server noticed, as an object.
  async heard(topic, ms = 6000, test = () => true) {
    const start = `RB ${this.name} ${topic} `;
    return until(`the server to say "${topic}"`, () => {
      for (const line of logSince(this.mark).split('\n')) {
        const at = line.indexOf(start);
        if (at < 0) continue;
        const pairs = line.slice(at + start.length).trim().split(' ').map((pair) => pair.split(/=(.*)/s));
        const values = Object.fromEntries(pairs);
        if (test(values)) return values;
      }
      return null;
    }, ms);
  }

  forget() {
    this.mark = statSync(logFile).size;
  }

  async order(line, topic = line.split(' ')[0]) {
    this.forget();
    await giveOrder(`${this.name} ${line}`);
    return topic && this.heard(topic, 20000);
  }

  // The same as a check instead of an exception.
  async sees(what, topic, test, ms) {
    try {
      const values = await this.heard(topic, ms, test);
      this.check(what, true, JSON.stringify(values));
      return values;
    } catch (error) {
      const heard = logSince(this.mark).split('\n').filter((line) => line.includes(`RB ${this.name} `));
      this.check(what, false, `${error.message}; the server said: ${heard.map((l) => l.slice(l.indexOf('RB'))).join(' | ')}`);
      return null;
    }
  }

  // Says something in the chat, or gives a command.
  async say(text) {
    await this.page.keyboard.press('KeyT');
    await until('the chat', async () => (await this.stats()).open & CHAT, 4000);
    await this.page.keyboard.type(text);
    await this.page.keyboard.press('Enter');
    await until('the chat to close', async () => !((await this.stats()).open & CHAT), 4000);
  }

  async shot(name) {
    await this.page.screenshot({ path: join(shots, `${game}${engine === 'chromium' ? '' : `-${engine}`}-${name}.png`) });
  }

  async hold(key, ms) {
    await this.page.keyboard.down(key);
    await sleep(ms);
    await this.page.keyboard.up(key);
  }

  async press(button, ms) {
    await this.page.mouse.down({ button });
    await sleep(ms);
    await this.page.mouse.up({ button });
  }

  // Ctrl, or the command key on a Mac, with another key.
  async chord(key) {
    await this.page.keyboard.down('ControlOrMeta');
    await sleep(50);
    await this.page.keyboard.press(key, { delay: 40 });
    await sleep(50);
    await this.page.keyboard.up('ControlOrMeta');
  }

  isLocked() {
    return this.page.evaluate(() => document.pointerLockElement !== null);
  }

  // Catches the pointer with a click, as a player does.
  async grab() {
    if (await this.isLocked()) return;
    await this.page.mouse.click(640, 360);
    await until('the pointer to be caught', () => this.isLocked(), 5000);
    await sleep(100);
  }

  async isOpen(what, bit, wantedState = true) {
    try {
      await until(what, async () => ((await this.stats()).open & bit) !== 0 === wantedState, 4000);
      this.check(what, true);
    } catch (error) {
      this.check(what, false, `open=${(await this.stats()).open}`);
    }
  }
}

const FORM = 1;
const MENU = 2;
const CHAT = 4;

const parts = {
  async world(browser) {
    const p = await new Player('botworld').open(browser);
    await p.join();
    await p.shot('world-joined');
    await p.order('arena 0 -12');
    await p.order('items');
    await p.order('go 0 0.5 -12');
    await sleep(1500);
    await p.grab();
    let before = await p.order('state');
    const page = await p.stats();
    const apart = Math.hypot(page.x - before.x, page.y - before.y, page.z - before.z);
    p.check('stands where the server thinks', apart < 0.6, `${apart.toFixed(2)} nodes apart`);

    await p.hold('KeyW', 1000);
    await sleep(400);
    let after = await p.order('state');
    p.check('walks', after.z - before.z > 2.5 && after.z - before.z < 6, `${(after.z - before.z).toFixed(2)} nodes in a second`);
    await p.hold('KeyD', 500);
    await sleep(400);
    let side = await p.order('state');
    p.check('walks sideways', side.x - after.x > 1, `${(side.x - after.x).toFixed(2)} nodes`);
    await p.shot('world-arena');

    before = side;
    await p.page.mouse.move(740, 360, { steps: 5 });
    await sleep(400);
    after = await p.order('state');
    const turned = ((Number(before.yaw) - Number(after.yaw) + 540) % 360) - 180;
    p.check('turns right with the mouse', Math.abs(turned - 20) < 3, `${turned.toFixed(1)} degrees for 100 pixels`);

    // A block straight ahead, three nodes away.
    await p.order('put 0 2 -9 ruanti_test:block');
    await p.order('go 0 0.5 -12');
    await sleep(600);
    p.forget();
    await p.press('left', 900);
    await p.sees('digs', 'dug', (v) => v.pos === '(0,102,-9)');

    await p.order('put 0 2 -8 ruanti_test:block');
    await p.order('go 0 0.5 -12');
    await p.page.keyboard.press('Digit1');
    await sleep(600);
    p.forget();
    await p.press('right', 80);
    await p.sees('places', 'placed', (v) => v.pos === '(0,102,-9)' && v.node === 'ruanti_test:block');
    await p.shot('world-placed');

    // Holding a button. The server writes down what it digs and what is placed.
    const count = (topic) => logSince(p.mark).split('\n').filter((line) => line.includes(`RB ${p.name} ${topic} `)).length;
    await p.order('put 0 2 -8 ruanti_test:block');
    await p.order('put 0 2 -9 air');
    await sleep(400);
    p.forget();
    await p.press('right', 700);
    await sleep(300);
    p.check('places again while the button is held', count('placed') >= 2, `${count('placed')} times`);
    for (const z of [-10, -11]) await p.order(`put 0 2 ${z} air`);
    for (const z of [-9, -8]) await p.order(`put 0 2 ${z} ruanti_test:hard`);
    await p.page.keyboard.press('Digit8');
    await sleep(600);
    p.forget();
    await p.press('left', 500);
    await sleep(900);
    p.check('digs nothing if the button is let go too early', count('dug') === 0);
    p.forget();
    await p.page.mouse.down({ button: 'left' });
    await sleep(500);
    await p.shot('world-digging');
    await sleep(2300);
    await p.page.mouse.up({ button: 'left' });
    await sleep(300);
    p.check('digs what takes a second, and then what is behind it', count('dug') === 2, `${count('dug')} nodes`);
    await p.page.keyboard.press('Digit1');
    await sleep(200);

    await p.page.mouse.wheel(0, 100);
    await sleep(500);
    p.check('the wheel goes to the next slot', (await p.order('state')).wield === '2');
    await p.hold('KeyQ', 60);
    await sleep(500);
    let main = (await p.order('list main')).items.split(',');
    p.check('drops the stack', main[1] === '-', main.slice(0, 3).join(','));
    await p.page.keyboard.press('Digit3');
    await sleep(200);
    await p.page.keyboard.down('ShiftLeft');
    await p.hold('KeyQ', 60);
    await p.page.keyboard.up('ShiftLeft');
    await sleep(500);
    main = (await p.order('list main')).items.split(',');
    p.check('drops one with sneak', main[2] === 'ruanti_test:chest:1', main.slice(0, 3).join(','));

    before = await p.order('go 0 0.5 -12');
    await p.page.keyboard.down('KeyW');
    await sleep(400);
    const walked = (await p.order('state')).z - -12;
    await p.page.evaluate(() => document.getElementById('ruanti').blur());
    await sleep(600);
    before = await p.order('state');
    await sleep(700);
    after = await p.order('state');
    p.check('lets go of the keys when it loses the focus', walked > 0.5 && Math.abs(after.z - before.z) < 0.3, `${walked.toFixed(2)}, then ${(after.z - before.z).toFixed(2)} nodes`);
    await p.page.keyboard.up('KeyW');
    const cheated = logSince(0).split('\n').filter((line) => line.includes(`RB ${p.name} cheat`));
    p.check('the server saw no cheating', cheated.length === 0, cheated.slice(-3).join(' | '));
    const end = await p.stats();
    p.check('no packet was broken or unknown', end.broken_packets === 0 && end.unknown_packets === 0);
    console.log(`     ${p.name}: ${end.fps} fps, worst frame ${end.frame_max_ms} ms, ${end.draw_calls} draw calls`);
  },

  async forms(browser) {
    const p = await new Player('botforms').open(browser);
    await p.join();
    await p.order('arena 4 -12');
    await p.order('items');
    await p.order('put 4 2 -9 ruanti_test:chest');
    await p.order('go 4 0.5 -12');
    await sleep(1500);
    await p.grab();
    await p.press('right', 80);
    await p.isOpen('the chest opens', FORM);
    p.check('the pointer is free in a form', !(await p.isLocked()));
    await sleep(300);
    await p.shot('forms-chest');
    // size[8,5] without a version: the form is centred, and its slots have these places.
    const slot = (column, row) => slotPlace(8, 5, column, row);
    await p.page.mouse.click(...slot(0, 3));
    await p.page.mouse.click(...slot(2, 0));
    await p.sees('moves items into the chest', 'node_put', (v) => v.item === 'ruanti_test:block' && v.count === '20' && v.index === '3');
    // The chest's contents only change when the server says so.
    await sleep(500);
    p.forget();
    await p.page.mouse.click(...slot(2, 0), { button: 'right' });
    await sleep(100);
    await p.page.mouse.click(...slot(0, 3));
    await p.sees('takes half of them back', 'node_take', (v) => v.count === '10');
    await p.shot('forms-chest-after');
    p.forget();
    await p.page.mouse.click(...slotPlace(8, 5, 1.5, 1.95));
    await sleep(100);
    await p.page.keyboard.type('some text');
    await sleep(100);
    await p.page.mouse.click(...slotPlace(8, 5, 4.5, 1.9));
    await p.sees('sends the text of a field', 'node_fields', (v) => v.text === 'some_text');
    await p.page.keyboard.press('Escape');
    await p.isOpen('Escape closes it', FORM, false);
    await sleep(300);
    p.check('the mouse turns the view again without a click', await p.isLocked());

    await p.page.keyboard.press('KeyI');
    await p.isOpen('the inventory opens', FORM);
    await sleep(500);
    await p.shot('forms-inventory');
    // Two parts side by side make two wholes. The places are those of the game's own inventory form.
    const at = game.startsWith('mineclonia')
      ? { parts: [440, 603], grid: [[704, 144], [771, 144]], result: [904, 152], free: [638, 603] }
      : { parts: [473, 367], grid: [[606, 153], [672, 153]], result: [873, 214], free: [672, 367] };
    const stock = async (list) => (await p.order(`list ${list}`)).items;
    await p.page.mouse.click(...at.parts);
    await sleep(150);
    // The right button puts down one at a time.
    for (const place of at.grid) {
      await p.page.mouse.click(...place, { button: 'right' });
      await sleep(150);
    }
    await p.page.mouse.click(...at.parts);
    await sleep(500);
    const laid = await stock('craft');
    p.check('lays out what to craft', laid.startsWith('ruanti_test:part:1,ruanti_test:part:1,-'), laid);
    await p.shot('forms-crafting');
    p.forget();
    await p.page.mouse.click(...at.result);
    await p.sees('crafts', 'crafted', (v) => v.item === 'ruanti_test:whole' && v.count === '2');
    await sleep(300);
    await p.page.mouse.click(...at.free);
    await sleep(500);
    const [used, made] = [await stock('craft'), await stock('main')];
    p.check('what was crafted is in the inventory, what it took is gone', !used.includes('part') && made.includes('ruanti_test:part:4') && made.includes('ruanti_test:whole:2'), `${used} / ${made}`);
    await p.page.keyboard.press('KeyI');
    await p.isOpen('its key closes it again', FORM, false);

    p.forget();
    await p.page.keyboard.press('KeyT');
    await p.isOpen('the chat opens', CHAT);
    await p.page.keyboard.type('hello, this is me');
    await p.shot('forms-chat');
    await p.page.keyboard.press('Enter');
    await p.sees('says something', 'heard', (v) => v.message === 'hello,_this_is_me');
    await p.isOpen('the chat closes', CHAT, false);
    // On a slow computer all of it comes within one frame. None of it is meant for the world.
    const before = await p.order('state');
    const had = (await p.order('list main')).items;
    await p.page.keyboard.press('KeyT');
    await p.isOpen('the chat opens again', CHAT);
    p.forget();
    const stall = p.page.evaluate(() => {
      const end = performance.now() + 600;
      while (performance.now() < end);
    });
    await p.page.keyboard.type('quit 25');
    await p.page.keyboard.press('Enter');
    await stall;
    await p.sees('says it from a slow frame too', 'heard', (v) => v.message === 'quit_25');
    await p.isOpen('and the chat closes', CHAT, false);
    await sleep(300);
    const has = (await p.order('list main')).items;
    const { wield } = await p.order('state');
    p.check('letters of the chat do nothing in the world', wield === before.wield && has === had, `slot ${before.wield}, then ${wield}; ${has}`);

    await p.page.keyboard.press('Escape');
    // In a visible window the browser itself takes the pointer away; both ways lead here.
    await p.isOpen('Escape opens the menu', MENU);
    await sleep(300);
    await p.shot('forms-menu');
    await p.page.mouse.click(640, 305);
    await sleep(600);
    await p.shot('forms-settings');
    await p.page.keyboard.press('Escape');
    await p.isOpen('Escape closes the menu', MENU, false);
  },

  async life(browser) {
    const p = await new Player('botlife').open(browser);
    await p.join();
    await p.order('arena -14 -12');
    await p.order('go -14 0.5 -12');
    await sleep(500);
    await p.grab();
    await p.order('hp 0', 'died');
    await p.isOpen('the death screen opens', FORM);
    await sleep(400);
    await p.shot('life-dead');
    p.forget();
    await p.page.mouse.click(640, 385);
    await p.sees('comes back', 'respawned');
    await p.isOpen('the death screen is gone', FORM, false);
    await until('health', async () => (await p.stats()).hp > 0, 5000).then(
      () => p.check('has health again', true),
      (error) => p.check('has health again', false, error.message),
    );
    await p.shot('life-back');

    // A window that nobody can see gets no frames. The connection must survive that.
    // Chromium without a window never hides a page, so the page is made to believe it.
    await p.page.evaluate(() => (window.__hidden = true));
    const framesBefore = (await p.stats()).playing;
    await sleep(35000);
    const state = await p.order('state');
    p.check(`is still there after 35 s as a hidden tab`, state.hp > 0);
    p.check('drew no frames in that time', (await p.stats()).playing - framesBefore < 2);
    await p.page.evaluate(() => window.__show());
    await sleep(1500);
    p.check('draws again afterwards', (await p.stats()).playing - framesBefore > 30);
    await p.shot('life-after-hiding');
  },

  async menus(browser) {
    const p = await new Player(`botmenus${randomBytes(2).toString('hex')}`).open(browser, engine === 'chromium' ? { permissions: ['clipboard-read', 'clipboard-write'] } : {});
    // Other browsers might use the clipboard of whoever works on this machine.
    if (engine !== 'chromium') {
      await p.page.addInitScript(() => {
        let kept = '';
        const clipboard = { writeText: async (text) => void (kept = text), readText: async () => kept };
        Object.defineProperty(navigator, 'clipboard', { value: clipboard });
      });
    }
    const paste = () => {
      if (engine === 'chromium') return p.chord('KeyV');
      return p.page.evaluate(async () => {
        const clipboardData = new DataTransfer();
        clipboardData.setData('text/plain', await navigator.clipboard.readText());
        const event = new ClipboardEvent('paste', { bubbles: true, cancelable: true });
        // Firefox does not take it from the constructor.
        Object.defineProperty(event, 'clipboardData', { value: clipboardData });
        document.activeElement.dispatchEvent(event);
      });
    };
    await p.join('first');
    await p.order('arena 8 -12');
    await p.order('go 8 0.5 -12');
    await p.grab();
    const at = (...place) => p.page.mouse.click(...menuPlace(...place));
    const kept = () => p.page.evaluate(() => localStorage.getItem('ruanti-settings') ?? '');
    const level = () => p.page.evaluate(() => window.__hear().left);
    const menu = async () => {
      await p.page.keyboard.press('Escape');
      await p.isOpen('the menu opens', MENU);
      await sleep(200);
    };

    await p.order('tone loop 1 1');
    await sleep(400);
    const loud = await level();
    await menu();
    await at(6, 7.4, 3, 2.45);
    await sleep(400);
    // The check box "Sound off", and the slider for the field of view.
    await at(11, 10.6, 0.8, 6.3);
    await sleep(200);
    const [x, y] = menuPlace(11, 10.6, 7.5, 3.6);
    await p.page.mouse.click(x, y);
    await sleep(300);
    await p.shot('menus-settings');
    await p.page.keyboard.press('Escape');
    await p.isOpen('Escape closes it', MENU, false);
    const settings = await kept();
    p.check('keeps the settings', /muted=true/.test(settings) && !/fov=72/.test(settings), settings.replaceAll('\n', ' '));
    p.check('the sound is off', loud > 0.2 && (await level()) < 0.001, `${loud.toFixed(3)} before`);

    await p.join('first');
    await p.order('tone loop 1 1');
    await sleep(400);
    p.check('they hold for the next visit', (await kept()) === settings && (await level()) < 0.001);
    await p.grab();
    await p.page.keyboard.press('KeyM');
    await sleep(400);
    const [again, after] = [await level(), await kept()];
    p.check('the key M turns the sound on again', again > 0.2 && /muted=false/.test(after), `level ${again.toFixed(3)}, ${/muted=\w+/.exec(after)}`);
    await p.order('tone stop');

    // Copying and pasting in the chat.
    await p.page.keyboard.press('KeyT');
    await p.isOpen('the chat opens', CHAT);
    await p.page.keyboard.type('take this');
    await p.chord('KeyA');
    await p.chord('KeyC');
    await sleep(300);
    await p.shot('menus-chat');
    const copied = await p.page.evaluate(() => navigator.clipboard.readText());
    p.check('copies from the chat', copied === 'take this', copied);
    await p.page.evaluate(() => navigator.clipboard.writeText('and that'));
    await p.page.keyboard.press('End');
    await paste();
    await sleep(300);
    p.forget();
    await p.page.keyboard.press('Enter');
    await p.sees('pastes into the chat', 'heard', (v) => v.message === 'take_thisand_that');

    // A link never opens without a question.
    const tabs = [];
    p.context.on('page', (tab) => tabs.push(tab));
    await p.order('link');
    await p.isOpen('a form with a link opens', FORM);
    await sleep(300);
    await at(8, 4, 4, 1.5);
    await p.isOpen('the page asks about it', MENU);
    await sleep(200);
    await p.shot('menus-link');
    p.check('opens nothing before the answer', tabs.length === 0);
    await at(12, 7, 8.4, 6.1);
    await p.isOpen('the question can be denied', MENU, false);
    await sleep(300);
    p.check('opens nothing after that', tabs.length === 0);
    await at(8, 4, 4, 1.5);
    await p.isOpen('it asks again', MENU);
    await sleep(200);
    await at(12, 7, 3.6, 6.1);
    await until('the tab', () => tabs.length === 1, 4000).catch(() => {});
    const opener = tabs[0] && (await tabs[0].evaluate(() => window.opener === null).catch(() => null));
    p.check('opens it in a tab without a way back', tabs.length === 1 && opener !== false, `${tabs[0]?.url()}`);
    await tabs[0]?.close();
    await at(8, 4, 4, 2.55);
    await p.isOpen('it asks about a long link too', MENU);
    await sleep(200);
    await p.shot('menus-link-long');
    await at(12, 7, 8.4, 6.1);
    await p.isOpen('the long link can be denied', MENU, false);
    await at(8, 4, 4, 3.35);
    await sleep(500);
    const trapped = await p.page.evaluate(() => window.__trapped);
    await p.isOpen('does not even ask about what is not a page', MENU, false);
    p.check('runs nothing from a link', trapped === undefined && tabs.length === 1);
    await p.shot('menus-link-script');
    await p.page.keyboard.press('Escape');
    await p.isOpen('the form closes', FORM, false);

    // The password.
    const change = async (old, fresh, again) => {
      for (const [row, text] of [old, fresh, again].entries()) {
        await at(7, 6.7, 3.5, 1.3 + 1.3 * row);
        await sleep(60);
        await p.chord('KeyA');
        await p.page.keyboard.type(text);
      }
      await sleep(100);
      p.forget();
      await at(7, 6.7, 2, 5.8);
      await sleep(300);
    };
    await p.grab().catch(() => {});
    await menu();
    await at(6, 7.4, 3, 4.85);
    await sleep(300);
    await change('first', 'second', 'secnod');
    await p.isOpen('two different new passwords are not taken', MENU);
    await p.shot('menus-password-differs');
    await change('wrong', 'second', 'second');
    // A server with much to do takes its time.
    await until('the server to refuse it', () => logSince(p.mark).includes(`${p.name} at 127.0.0.1 tried to change`), 10000).catch(() => {});
    await sleep(400);
    await p.isOpen('a wrong old password is not taken', MENU);
    await p.shot('menus-password-wrong');
    await change('first', 'second', 'second');
    await p.isOpen('the right one is taken', MENU, false);
    await p.shot('menus-password-changed');

    p.forget();
    await p.grab().catch(() => {});
    await menu();
    await at(6, 7.4, 3, 6.05);
    await until('the end', async () => (await p.bootState())?.state === 'failed', 5000).catch(() => {});
    let boot = await p.bootState();
    p.check('leaves', /left the game/.test(boot?.text) && boot.button === 'Join again', JSON.stringify(boot));
    await until('the server to notice', () => logSince(p.mark).includes(`${p.name} leaves game`), 3000).then(
      () => p.check('the server knows at once', true),
      (error) => p.check('the server knows at once', false, error.message),
    );
    await p.shot('menus-left');
    await p.page.click('#boot-retry');
    await p.page.waitForSelector('#join-name');
    await p.login('first');
    boot = await until('an answer', () => p.bootState(), 60000);
    p.check('the old password is not valid any more', boot.state === 'failed' && /password/i.test(boot.text), boot.text);
    await p.join('second');
    const stored = await p.page.evaluate(() => JSON.stringify({ ...localStorage, ...sessionStorage }));
    p.check('no password is kept in the browser', !/first|second/.test(stored), stored.slice(0, 200));
    p.check('nor in the form of the page', (await p.page.inputValue('#join-password')) === '');
    await p.context.close();
  },

  async typing(browser) {
    const name = `bottype${randomBytes(2).toString('hex')}`;
    const p = await new Player(name).open(browser);
    const { keyboard } = p.page;
    await p.join('first');
    await p.order('arena 8 12');
    await p.order('go 8 0.5 12');
    await p.grab();
    const focus = () => p.page.evaluate(() => `${document.activeElement.id}${document.activeElement.className} ${document.activeElement.type ?? ''}`.trim());
    // Text that comes without a key, as from the emoji picker.
    const pick = (text) => keyboard.insertText(text);
    // Only Chromium lets a test play the input method.
    const cdp = engine === 'chromium' ? await p.context.newCDPSession(p.page) : null;
    const compose = async (text, more = {}) => {
      await cdp.send('Input.imeSetComposition', { text, selectionStart: text.length, selectionEnd: text.length, ...more });
      await sleep(80);
    };
    const chat = async () => {
      await keyboard.press('KeyT');
      await p.isOpen('the chat opens', CHAT);
      await until('the focus', async () => /typing text/.test(await focus()), 3000).catch(() => {});
    };
    // What the server gets when Enter is pressed.
    const send = async (what, wanted) => {
      p.forget();
      await keyboard.press('Enter');
      await p.sees(what, 'heard', (v) => v.message === wanted);
      await p.isOpen('the chat closes', CHAT, false);
      await until('the focus', async () => (await focus()) === 'ruanti', 3000).catch(() => {});
      p.check('the picture has the keyboard again', (await focus()) === 'ruanti', await focus());
    };

    await chat();
    p.check('a text field of the page has the keyboard', /typing text/.test(await focus()), await focus());
    await keyboard.type('caf');
    await pick('é');
    await keyboard.type(' x');
    await pick('ñ😀ж');
    await keyboard.press('ArrowLeft');
    await keyboard.press('ArrowLeft');
    await keyboard.press('Backspace');
    await pick('ü');
    await keyboard.press('End');
    await keyboard.type('!');
    await sleep(200);
    await p.shot('typing-accents');
    await send('accents and pictures arrive in the right places', 'café_xü😀ж!');

    await chat();
    await keyboard.type('one e');
    // The Mac puts the accent in place of the letter that is held.
    await sleep(100);
    await p.page.evaluate(() => {
      const field = document.activeElement;
      field.setRangeText('è', field.value.length - 1, field.value.length, 'end');
      field.dispatchEvent(new InputEvent('input', { inputType: 'insertReplacementText', data: 'è', bubbles: true }));
    });
    await keyboard.type(' two');
    await send('an accent takes the place of its letter', 'one_è_two');

    if (cdp) {
      await chat();
      await keyboard.type('ab');
      await keyboard.press('ArrowLeft');
      await sleep(100);
      for (const text of ['n', 'に', 'にh', 'にほん']) await compose(text);
      await p.shot('typing-composing');
      const place = await p.page.evaluate(() => {
        const box = document.activeElement.getBoundingClientRect();
        return [box.x, box.y, box.height];
      });
      p.check('the element lies at the cursor', place[0] > 5 && place[0] < 60 && place[1] > 100 && place[2] > 8, place.join(' '));
      // The input method takes this one, to choose.
      await cdp.send('Input.dispatchKeyEvent', { type: 'rawKeyDown', key: 'Process', code: 'Enter', windowsVirtualKeyCode: 229 });
      await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13 });
      await sleep(200);
      p.check('Enter in the input method does not send', ((await p.stats()).open & CHAT) !== 0);
      await cdp.send('Input.insertText', { text: '日本' });
      await sleep(100);
      // Given up again.
      await compose('zh');
      await compose('');
      await keyboard.type('c');
      await p.shot('typing-composed');
      await send('what was composed arrives where the cursor was', 'a日本cb');

      // The dead key of a Mac is a short composition.
      await chat();
      await compose('´');
      await cdp.send('Input.insertText', { text: 'á' });
      await compose('ㅎ');
      await compose('한');
      await cdp.send('Input.insertText', { text: '한' });
      await send('a dead key and Korean', 'á한');
    }

    // Nothing of it was for the world.
    const { wield } = await p.order('state');
    p.check('the hand has not moved', wield === '1', `slot ${wield}`);

    p.forget();
    await giveOrder(`${p.name} form`);
    await p.isOpen('a form opens', FORM);
    await until('the focus', async () => /typing text/.test(await focus()), 3000).catch(() => {});
    await keyboard.type('Zo');
    await pick('ë');
    if (cdp) {
      await compose('とう');
      await p.shot('typing-form');
      await cdp.send('Input.insertText', { text: '東' });
    }
    p.forget();
    await keyboard.press('Enter');
    await until('the fields', () => logSince(p.mark).includes(`RB ${p.name} fields`), 6000).catch(() => {});
    const line = logSince(p.mark).split('\n').find((l) => l.includes(`RB ${p.name} fields`)) ?? '';
    p.check('a field of a form gets it too', line.includes(cdp ? 'Zoë東' : 'Zoë'), line.slice(line.indexOf('RB')));
    await p.isOpen('Enter closes the form', FORM, false);

    // A password with an accent.
    await sleep(300);
    if (!((await p.stats()).open & MENU)) await keyboard.press('Escape');
    await p.isOpen('the menu opens', MENU);
    await sleep(200);
    await p.page.mouse.click(...menuPlace(6, 7.4, 3, 4.85));
    await sleep(300);
    for (const [row, text] of ['first', 'pässé', 'pässé'].entries()) {
      await p.page.mouse.click(...menuPlace(7, 6.7, 3.5, 1.3 + 1.3 * row));
      await sleep(150);
      if (row === 0) p.check('a password field of the page has the keyboard', /typing password/.test(await focus()), await focus());
      for (const letter of text) await (letter < '~' ? keyboard.type(letter) : pick(letter));
      await sleep(100);
      const left = await p.page.evaluate(() => document.activeElement.value);
      const offer = await p.page.evaluate(() => document.activeElement.getAttribute('autocomplete'));
      if (row === 0) p.check('no saved password is offered to the server', offer === 'new-password', offer);
      if (row === 0) p.check('nothing of the password stays in the page', left === '', left);
    }
    await p.shot('typing-password');
    await keyboard.press('Tab');
    await sleep(100);
    p.check('with Tab the keyboard goes on to the button', (await focus()) === 'ruanti', await focus());
    await p.page.mouse.click(...menuPlace(7, 6.7, 2, 5.8));
    await p.isOpen('the new password is taken', MENU, false);
    await sleep(500);
    await p.join('pässé');
    await p.context.close();
  },

  async keys(browser) {
    const p = await new Player('botkeys').open(browser, { locale: 'de-DE' });
    await p.join();
    await p.order('arena -10 -12');
    await p.order('go -10 0.5 -12');
    await sleep(800);
    await p.grab();
    const state = () => p.order('state');
    let now = await state();
    p.check('tells the server the language', now.lang === 'de', now.lang);
    const height = Number(now.y);

    await p.page.keyboard.press('KeyK');
    await p.hold('Space', 900);
    await sleep(700);
    now = await state();
    const up = now.y - height;
    p.check('flies and stays up', up > 2, `${up.toFixed(1)} nodes higher`);
    await p.shot('keys-flying');
    const run = async () => {
      const before = await state();
      await p.page.keyboard.down('KeyE');
      await p.hold('KeyW', 600);
      await p.page.keyboard.up('KeyE');
      await sleep(400);
      const after = await state();
      return Math.hypot(after.x - before.x, after.z - before.z);
    };
    const slow = await run();
    await p.order('go -10 5 -12');
    await p.page.keyboard.press('KeyJ');
    const quick = await run();
    p.check('is faster with the fast mode', quick > slow * 2, `${slow.toFixed(1)}, then ${quick.toFixed(1)} nodes`);
    await p.page.keyboard.press('KeyJ');

    // A wall of two blocks in the way.
    for (const h of [4, 5, 6, 7]) for (const x of [-11, -10, -9]) await p.order(`put ${x} ${h} -9 ruanti_test:block`);
    await p.order('go -10 5 -12');
    await sleep(400);
    await p.hold('KeyW', 1500);
    await sleep(300);
    const stopped = Number((await state()).z);
    await p.page.keyboard.press('KeyH');
    await p.hold('KeyW', 1500);
    await sleep(300);
    const through = Number((await state()).z);
    p.check('walks into a wall, and through it with noclip', stopped < -9 && stopped > -11 && through > -7, `z ${stopped.toFixed(1)}, then ${through.toFixed(1)}`);
    await p.page.keyboard.press('KeyH');
    await p.page.keyboard.press('KeyK');
    await p.order('go -10 0.5 -12');
    await sleep(1200);

    await p.shot('keys-first-person');
    await p.page.keyboard.down('KeyZ');
    await sleep(500);
    p.check('the server hears of the zoom key', (await state()).zoom === 'true');
    await p.shot('keys-zoom');
    await p.page.keyboard.up('KeyZ');
    for (const view of ['behind', 'front', 'first']) {
      await p.page.keyboard.press('KeyC');
      await sleep(500);
      await p.shot(`keys-camera-${view}`);
    }
    await p.page.keyboard.press('KeyV');
    await sleep(700);
    await p.shot('keys-minimap');
    const range = () => p.page.evaluate(() => Number(/viewing_range=(\d+)/.exec(localStorage.getItem('ruanti-settings'))?.[1]));
    await p.page.keyboard.press('Equal');
    await sleep(200);
    const far = await range();
    await p.page.keyboard.press('Minus');
    await p.page.keyboard.press('Minus');
    await sleep(200);
    p.check('sees further and less far', far === 200 && (await range()) === 180, `${far}, ${await range()}`);
    await p.page.keyboard.press('F1');
    await sleep(300);
    await p.shot('keys-no-hud');
    await p.page.keyboard.press('F1');
    await p.order('items');
    await p.page.keyboard.press('KeyI');
    await sleep(600);
    await p.page.mouse.move(520, 480);
    await sleep(500);
    await p.shot('keys-german');
    await p.context.close();
  },

  async sounds(browser) {
    const p = await new Player('botsound').open(browser);
    await p.join();
    await p.order('arena 0 12');
    await p.order('go 0 0.5 12');
    await p.grab();
    await sleep(500);
    const hear = () => p.page.evaluate(() => window.__hear());
    const show = (h) => `left ${h.left.toFixed(3)}, right ${h.right.toFixed(3)}, ${h.pitch.toFixed(0)} Hz`;
    const near = (value, wanted, off = 0.15) => Math.abs(value - wanted) <= off * wanted;
    const power = (h) => Math.hypot(h.left, h.right);
    // The world may have faint sounds of its own.
    const quiet = async () => power(await hear()) < 0.02;
    const { sounds } = await p.stats();
    // Sounds that are over are cleared away every two seconds.
    const none = () => until('no sounds', async () => (await p.stats()).sounds <= sounds, 6000).then(() => true, () => false);
    p.check('is quiet at first', await quiet(), show(await hear()));

    // The tone has level 0.5 and the volume is 0.8 at first. A sound that comes from nowhere goes to
    // both sides, at 1/sqrt 2.
    await p.order('tone loop 1 1');
    // The sound output of a busy computer may need a moment to start.
    await until('the first sound', async () => power(await hear()) > 0.1, 4000).catch(() => {});
    await sleep(500);
    let h = await hear();
    p.check('plays a sound that has no place', near(h.left, 0.283, 0.05) && near(h.right, 0.283, 0.05) && near(h.pitch, 440, 0.03), show(h));
    const levels = [];
    for (let i = 0; i < 25; i++) {
      levels.push(power(await hear()));
      await sleep(100);
    }
    p.check('loops a sound of one second without gaps', Math.min(...levels) > 0.38, `${Math.min(...levels).toFixed(3)} to ${Math.max(...levels).toFixed(3)} in 2.5 s`);
    await p.order('tone stop');
    await sleep(300);
    p.check('stops it', (await quiet()) && (await none()), show(await hear()));

    // Six nodes to the right: 3 * gain / distance.
    await p.order('tone loop 1 1 6 1.5 12');
    await sleep(500);
    h = await hear();
    p.check('a sound on the right comes from the right', h.right > 5 * h.left && near(power(h), 0.2, 0.05), show(h));
    await p.order('go 0 0.5 12 180');
    await sleep(600);
    h = await hear();
    p.check('from the left after turning round', h.left > 5 * h.right, show(h));
    await p.order('go 0 0.5 12 270');
    await sleep(600);
    h = await hear();
    p.check('from both sides when facing it', near(h.left, h.right, 0.1), show(h));
    const close = power(h);
    await p.order('go -6 0.5 12 270');
    await sleep(600);
    h = await hear();
    p.check('half as loud at twice the distance', near(power(h), close / 2, 0.12), `${close.toFixed(3)}, then ${power(h).toFixed(3)}`);
    await p.order('go 0 0.5 12 270');
    await sleep(500);
    await p.order('tone fade 0.5 0');
    const fading = [];
    for (let i = 0; i < 14; i++) {
      fading.push(power(await hear()));
      await sleep(200);
    }
    const steps = fading.filter((level) => level > 0.02 && level < close * 0.95).length;
    p.check('fades slowly and ends', steps >= 4 && fading.at(-1) < 0.02 && (await none()), fading.map((l) => l.toFixed(2)).join(' '));

    await p.order('tone loop 1 1.5');
    await sleep(500);
    h = await hear();
    p.check('plays at another pitch', near(h.pitch, 660, 0.03), show(h));
    await p.order('tone stop');

    await p.order('tone once');
    await sleep(300);
    const during = power(await hear());
    await sleep(1500);
    p.check('a short sound plays once', during > 0.38 && (await quiet()) && (await none()), during.toFixed(3));

    await p.order('go 0 0.5 12');
    await p.order('mob 4 1.5 12', 'mob');
    await p.order('tone mob');
    await sleep(500);
    h = await hear();
    p.check('hears a creature on the right', h.right > 5 * h.left, show(h));
    await p.order('mob_attach');
    await sleep(800);
    h = await hear();
    p.check('the sound moves with the creature', near(h.left, h.right, 0.25) && power(h) > 0.3, show(h));
    await p.order('mob_remove');
    await p.order('tone stop');

    await p.context.close();
  },

  async endings(browser) {
    let p = await new Player('botend').open(browser);
    await p.join('first');
    const twin = await new Player('botend').open(browser);
    await twin.login('first');
    let boot = await until('an answer', () => twin.bootState(), 60000);
    twin.check('says that the name is in use', boot.state === 'failed' && /with this name|already/i.test(boot.text), boot.text);
    await twin.context.close();

    await giveOrder(`${p.name} kick`);
    await until('the end', async () => (await p.bootState())?.state === 'failed', 10000);
    boot = await p.bootState();
    p.check('says why it was kicked', /out you go/.test(boot.text) && boot.button === 'Try again', JSON.stringify(boot));
    await p.shot('endings-kicked');

    await p.join('first');
    // While the server still sends much, it closes the connection before the reason is out.
    await sleep(2000);
    await giveOrder(`${p.name} kick Your IP is banned. Banned name was ${p.name}`);
    boot = await until('the end', async () => (await p.bootState())?.state === 'failed' && p.bootState(), 10000);
    p.check('offers no other try after a ban', /is banned/.test(boot.text) && !boot.button, JSON.stringify(boot));

    // While the server still sends a lot, the goodbye overtakes the reason.
    await sleep(2000);
    await p.login('first');
    const joined = () => logSince(p.joining).includes(`${p.name} [127.0.0.1] joins game`);
    await until('the server to let the player in', joined, 60000);
    // An order for somebody who is not quite there yet does nothing.
    boot = await until('the end', async () => {
      if (!logSince(p.joining).includes(`${p.name} leaves game`)) await giveOrder(`${p.name} kick`);
      const state = await p.bootState();
      return state?.state === 'failed' && state;
    }, 20000);
    p.check('has a clear sentence for a kick at joining', /out you go|kicked or banned/.test(boot.text) && boot.button === 'Try again', JSON.stringify(boot));

    // Without graphics nobody can see what happens to their character.
    await sleep(2000);
    await p.join('first');
    await p.order('tone loop 1 1');
    await sleep(400);
    const level = () => p.page.evaluate(() => window.__hear().left);
    const loud = await level();
    p.forget();
    const lost = await p.page.evaluate(() => {
      const extension = document.getElementById('ruanti').getContext('webgl2').getExtension('WEBGL_lose_context');
      extension?.loseContext();
      return extension !== null;
    });
    await until('the server to notice', () => logSince(p.mark).includes(`${p.name} leaves game`), 3000).catch(() => {});
    boot = await p.bootState();
    p.check('leaves when the browser takes the graphics away', lost && logSince(p.mark).includes(`${p.name} leaves game`));
    p.check('says so and offers to join again', /graphics/.test(boot?.text) && boot.button === 'Join again', JSON.stringify(boot));
    p.check('the sounds have stopped', loud > 0.2 && (await level()) < 0.001, `${loud.toFixed(3)} before`);

    // The server still has the player for a moment although this browser has just left.
    await sleep(2000);
    await p.join('first');
    const early = await new Player('botend').open(browser);
    await early.page.addInitScript(() => localStorage.setItem('ruanti-left-at', String(Date.now() - 1500)));
    await early.login('first');
    await until('the page to wait', async () => /notice that you had left/.test(await early.page.textContent('#boot-text')), 20000).then(
      () => early.check('waits by itself when the server still has the player', true),
      (error) => early.check('waits by itself when the server still has the player', false, error.message),
    );
    p.forget();
    await p.context.close();
    const inside = await until('the game', async () => (await early.bootState())?.state === 'done', 40000).catch(() => false);
    early.check('gets in by itself afterwards', !!inside, JSON.stringify(await early.bootState()));
    early.forget();
    await early.context.close();
    p = await new Player('botend').open(browser);

    await sleep(1500);
    const thief = await new Player('botend').open(browser);
    await thief.login('wrong');
    boot = await until('an answer', () => thief.bootState(), 60000);
    thief.check('says that the password is wrong', boot.state === 'failed' && /password/i.test(boot.text) && boot.button === 'Back', JSON.stringify(boot));
    await thief.context.close();

    await p.join('first');
    await sleep(500);
    p.forget();
    await p.page.close();
    await until('the server to notice', () => /botend leaves game/.test(logSince(p.mark)), 3000).then(
      () => p.check('closing the tab leaves the game at once', true),
      (error) => p.check('closing the tab leaves the game at once', false, error.message),
    );
  },
};

// What `outages` has started and not stopped yet, also when this script ends early. A gateway that
// was stopped with SIGSTOP would stay for ever.
const gateways = new Set();
const servers = new Map();
process.on('exit', () => {
  for (const gateway of gateways) gateway.kill('SIGKILL');
  for (const [at, kind] of servers) {
    try {
      serverScript('stop', kind, at);
    } catch {
      // It is gone already.
    }
  }
});

// A server of our own with 24 MB of media, so that loading takes a while.
async function startServer(at) {
  const home = join(ROOT, `.run/bot-devtest-${at}`);
  const mod = join(home, 'world/worldmods/ruanti_bulk');
  mkdirSync(join(mod, 'textures'), { recursive: true });
  writeFileSync(join(mod, 'init.lua'), '');
  for (let i = 0; i < 240; i++) {
    const file = join(mod, `textures/ruanti_bulk_${i}.png`);
    if (!existsSync(file)) writeFileSync(file, randomBytes(100_000));
  }
  servers.set(at, 'devtest');
  await serverScriptMeanwhile('start', 'devtest', at);
  return Number(readFileSync(join(home, 'pid'), 'utf8'));
}

function serverScript(command, kind, at, ...config) {
  return execFileSync(join(ROOT, 'crates/ruanti-bot/server.sh'), [command, kind, String(at), ...config], { stdio: ['ignore', 'pipe', 'ignore'] });
}

// The same while other players go on. A server that is stopped may take half a minute to end.
function serverScriptMeanwhile(command, kind, at) {
  const script = spawn(join(ROOT, 'crates/ruanti-bot/server.sh'), [command, kind, String(at)], { stdio: 'ignore' });
  return new Promise((resolve, reject) => {
    script.on('error', reject);
    script.on('exit', (code) => (code ? reject(new Error(`server.sh ${command} ${kind} ${at}: ${code}`)) : resolve()));
  });
}

// `media`: the addresses of web servers from which players may get files through it.
async function startGateway(at, media = []) {
  const binary = process.env.RUANTI_GATEWAY ?? join(ROOT, 'target/client/release/ruanti-gateway');
  const config = join(tmpdir(), `ruanti-gateway-${at}.toml`);
  writeFileSync(config, `max_per_player = 40\nmedia = ${JSON.stringify(media)}\n`);
  const gateway = spawn(binary, ['--config', config, '--serve-dir', dist, '--listen', `127.0.0.1:${at}`, '--any-server', '--allow-private'], { stdio: 'ignore' });
  gateways.add(gateway);
  await until('the gateway', () => fetch(`http://127.0.0.1:${at}/ruanti/healthz`).then((r) => r.ok, () => false));
  return gateway;
}

const PHASES = ['connecting', 'loading', 'preparing', 'playing'];
const CAUSES = {
  // What happens, what the page may say then, and how long that may take.
  'server stopped': { on: 'server', signal: 'SIGTERM', says: /server (shutting down|cannot be reached)|timed out/i, within: 45 },
  'server killed': { on: 'server', signal: 'SIGKILL', says: /server cannot be reached|timed out/i, within: 45 },
  'gateway killed': { on: 'gateway', signal: 'SIGKILL', says: /gateway/i, within: 5 },
  // Stopped, but its connections stay: nothing comes any more and nobody says why.
  'network gone': { on: 'gateway', signal: 'SIGSTOP', says: /timed out|not answer|cannot be reached|lost/i, within: 45 },
};

async function outage(browser, cause, phase, number) {
  const { on, signal, says, within } = CAUSES[cause];
  const [serverAt, gatewayAt] = [31600 + number, 8700 + number];
  const pid = await startServer(serverAt);
  const gateway = await startGateway(gatewayAt);
  const p = await new Player(`${cause} while ${phase}`, `http://127.0.0.1:${gatewayAt}/ruanti/?address=127.0.0.1:${serverAt}`).open(browser);
  try {
    // Tells us at once what the page says. Frames can be held, to stay in a short phase.
    const seen = [];
    await p.page.exposeFunction('__say', (text) => seen.push(text));
    await p.page.addInitScript((wanted) => {
      new MutationObserver(() => {
        const text = document.getElementById('boot-text')?.textContent;
        if (text === window.__said) return;
        window.__said = text;
        if (wanted && new RegExp(wanted).test(text)) window.__hidden = true;
        window.__say(text);
      }).observe(document, { subtree: true, childList: true, characterData: true });
    }, phase === 'preparing' ? 'Initializing nodes' : '');
    const strike = () => process.kill(on === 'server' ? pid : gateway.pid, signal);
    const name = p.name;
    p.name = 'botout';
    if (phase === 'connecting') {
      // The last file before the connection. It still arrives; what comes next does not. Other
      // workers ask for it too.
      const body = readFileSync(join(dist, 'js/ruanti_worker_bg.wasm'));
      let struck = false;
      await p.page.route('**/ruanti_worker_bg.wasm', async (route) => {
        if (!struck) strike();
        struck = true;
        await sleep(100);
        await route.fulfill({ body, contentType: 'application/wasm' });
      });
      await p.login();
    } else {
      await p.login();
      if (phase === 'loading') await until('loading', () => seen.some((t) => /Media.* [1-9]\d?%/.test(t)), 60000);
      if (phase === 'preparing') await until('preparing', () => seen.some((t) => /Initializing nodes/.test(t)), 60000);
      if (phase === 'playing') {
        await until('the world', async () => (await p.bootState())?.state === 'done', 60000);
        await sleep(1000);
      }
      strike();
    }
    p.name = name;
    const since = Date.now();
    if (phase === 'preparing') {
      await sleep(2000);
      await p.page.evaluate(() => window.__show());
    }
    let boot;
    let silentAt = 0;
    let offered = false;
    try {
      boot = await until('a message', async () => {
        if (!silentAt && seen.some((t) => /^The server is not answering/.test(t))) {
          silentAt = Date.now();
          offered = await p.page.isVisible('#boot-leave');
          await p.shot(`outage-${cause}-${phase}`.replaceAll(' ', '-'));
        }
        const state = await p.bootState();
        return state?.state === 'failed' && state;
      }, within * 1000);
    } catch {
      const text = await p.page.evaluate(() => document.getElementById('boot-text').textContent);
      p.check('says what happened', false, `nothing in ${within} s, the page says "${text}"`);
      return;
    }
    const detail = `after ${((Date.now() - since) / 1000).toFixed(1)} s: ${JSON.stringify([boot.text, boot.button])}`;
    // A Luanti server that is stopped while it sends media goes on sending what it has in line,
    // again and again, until the connection times out. That is no sign of life.
    if (phase === 'loading' && !cause.includes('killed')) {
      const is = silentAt && `after ${((silentAt - since) / 1000).toFixed(1)} s`;
      p.check('says before that that the server is not answering', silentAt > 0 && silentAt - since < 22000, is);
      p.check('and offers to leave', offered);
    }
    p.check('says what happened and offers another try', says.test(boot.text) && boot.button === 'Try again', detail);
  } finally {
    await p.context.close();
    gateway.kill('SIGKILL');
    gateways.delete(gateway);
    try {
      await serverScriptMeanwhile('stop', 'devtest', serverAt);
      servers.delete(serverAt);
    } catch {
      // It is gone already.
    }
  }
}

// An exception in the middle of a frame ends the program's loop for good. The page must say so
// instead of showing the last thing it was busy with for ever.
async function fault(browser) {
  const p = await new Player('botfault').open(browser);
  p.mayBreak = true;
  await p.page.addInitScript(() => {
    new MutationObserver(() => {
      const text = document.getElementById('boot-text')?.textContent;
      if (!/Initializing nodes/.test(text)) return;
      // Any function of the browser throws if it is called on the wrong object.
      performance.now = Document.prototype.createElement;
    }).observe(document, { subtree: true, childList: true, characterData: true });
  });
  if (process.env.RUANTI_OLD_BOOT) {
    await p.page.route('**/boot.js', async (route) => {
      const response = await route.fetch();
      await route.fulfill({ response, body: (await response.text()).replaceAll("addEventListener('error'", "addEventListener('no-error'") });
    });
  }
  await p.login();
  try {
    const boot = await until('a message', async () => {
      const state = await p.bootState();
      return state?.state === 'failed' && state;
    }, 40000);
    p.check('says that the program has stopped', /Illegal invocation/.test(boot.text) && boot.button === 'Try again', JSON.stringify(boot));
  } catch {
    const text = await p.page.evaluate(() => document.getElementById('boot-text').textContent);
    p.check('says that the program has stopped', false, `the page says "${text}"`);
  }
  await p.context.close();
}

// A server that says nothing for a while is not given up, unless the player wants to.
async function pause(browser) {
  const [serverAt, gatewayAt] = [31617, 8717];
  const pid = await startServer(serverAt);
  const gateway = await startGateway(gatewayAt);
  const p = await new Player('botpause', `http://127.0.0.1:${gatewayAt}/ruanti/?address=127.0.0.1:${serverAt}`).open(browser);
  p.log = join(ROOT, `.run/bot-devtest-${serverAt}/debug.txt`);
  const says = () => p.page.textContent('#boot-text');
  const isSilent = async () => /^The server is not answering/.test(await says()) && p.page.isVisible('#boot-leave');
  try {
    await p.login();
    await until('loading', async () => /Media.* [1-9]\d?%/.test(await says()), 60000);
    process.kill(pid, 'SIGSTOP');
    await until('the notice', isSilent, 20000);
    await sleep(8000);
    process.kill(pid, 'SIGCONT');
    await until('loading to go on', async () => !(await isSilent()), 10000);
    p.check('takes the button away when the server is back', !(await p.page.isVisible('#boot-leave')), await says());
    const boot = await until('the world', () => p.bootState(), 90000);
    p.check('a server that paused is not left', boot.state === 'done', JSON.stringify(boot));

    await p.page.reload();
    await sleep(2000);
    process.kill(pid, 'SIGSTOP');
    await p.login();
    await until('the notice', isSilent, 20000);
    p.check('says while connecting that the server is not answering', true, await says());
    await p.page.click('#boot-leave');
    await p.page.waitForSelector('#join-name', { timeout: 10000 });
    p.check('the button leads back to the start', true);
  } catch (error) {
    p.check('a server that pauses', false, `${error.message}; the page says "${await says()}"`);
  } finally {
    await p.context.close();
    process.kill(pid, 'SIGCONT');
    gateway.kill('SIGKILL');
    gateways.delete(gateway);
    await serverScriptMeanwhile('stop', 'devtest', serverAt).then(() => servers.delete(serverAt), () => {});
  }
}

parts.outages = async (browser) => {
  if ('fault while preparing'.includes(only)) await fault(browser);
  if ('server pauses while loading'.includes(only)) await pause(browser);
  const all = Object.keys(CAUSES).flatMap((cause) => PHASES.map((phase) => [cause, phase]));
  const list = all.map(([cause, phase], number) => ({ cause, phase, number })).filter((o) => `${o.cause} while ${o.phase}`.includes(only));
  // Some at a time: each has a server, a gateway and a page.
  await Promise.all(
    Array.from({ length: 4 }, async () => {
      for (let next = list.shift(); next; next = list.shift()) {
        try {
          await outage(browser, next.cause, next.phase, next.number);
        } catch (error) {
          failures.push(`${next.cause} while ${next.phase}: ${error.message}`);
          console.log(`FAIL ${next.cause} while ${next.phase} stopped: ${error.message}`);
        }
      }
    }),
  );
};

// One visit to a server of our own. Returns how many files the server itself had to send.
async function visit(p, log) {
  p.log = log;
  const mark = statSync(log).size;
  const loaded = [];
  let asked = 0;
  p.page.on('request', (request) => (asked += request.url().includes('/ruanti/media?')));
  p.page.on('response', (response) => response.url().includes('/ruanti/media?') && loaded.push(response.status()));
  await p.join();
  const sent = [...readFileSync(log).subarray(mark).toString().matchAll(/sendRequestedMedia\(\): Sending (\d+) files/g)];
  const count = (status) => loaded.filter((s) => s === status).length;
  return { sent: sent.reduce((sum, m) => sum + Number(m[1]), 0), good: count(200), bad: loaded.length - count(200), asked };
}

parts.media = async (browser) => {
  const kind = 'mineclonia514';
  const folder = join(ROOT, '.run/play-media');
  const files = readdirSync(folder).filter((name) => name !== 'index.mth').sort();
  const missing = new Set(files.slice(0, 40));
  const damaged = new Set(files.slice(40, 70));
  const short = new Set(files.slice(70, 90));
  const web = createServer((request, response) => {
    const [, mood, name] = request.url.split('/');
    if (mood === 'never') return;
    if (mood === 'stops' && name !== 'index.mth') {
      // Says that a file comes, and then no more.
      response.writeHead(200, { 'content-length': 1000 }).write('some');
      return;
    }
    if (mood === 'fails' && name !== 'index.mth') {
      response.writeHead(500).end();
      return;
    }
    if (missing.has(name) || !existsSync(join(folder, name))) {
      response.writeHead(404).end('no such file');
      return;
    }
    let data = readFileSync(join(folder, name));
    if (damaged.has(name)) data = Buffer.from(data.map((byte, at) => (at === 10 ? byte ^ 1 : byte)));
    if (short.has(name)) data = data.subarray(0, data.length >> 1);
    response.end(data);
  });
  await new Promise((done) => web.listen(31640, '127.0.0.1', done));
  const start = (at, ...config) => {
    servers.set(at, kind);
    serverScript('start', kind, at, 'debug_log_level = info', ...config);
    return join(ROOT, `.run/bot-${kind}-${at}/debug.txt`);
  };
  const moods = ['some', 'never', 'stops', 'fails'].map((mood) => `http://127.0.0.1:31640/${mood}/`);
  const mine = [await startGateway(8730, [...moods, 'http://127.0.0.1:31641/']), await startGateway(8731)];
  const player = (name, at, gateway = 8730) =>
    new Player(name, `http://127.0.0.1:${gateway}/ruanti/?address=127.0.0.1:${at}`).open(browser);
  const remote = async (name, at, base, what, test, gateway) => {
    const log = start(at, `remote_media = ${base}`);
    const p = await player(name, at, gateway);
    const result = await visit(p, log);
    p.check(what, test(result), JSON.stringify(result));
    await p.shot(`media-${name}`);
    await p.context.close();
  };
  const stop = (at) => {
    servers.delete(at);
    serverScript('stop', kind, at);
  };
  const spoiled = missing.size + damaged.size + short.size;
  const kept = async () => {
    const at = 31623;
    const log = start(at);
    const p = await player('botkept', at);
    const first = await visit(p, log);
    p.check('gets all files at first', first.sent > 3000, JSON.stringify(first));
    await until('all files to be stored', async () => (await p.stats()).media_unsaved === 0, 20000);
    const again = await visit(p, log);
    p.check('gets none the second time', again.sent === 0, JSON.stringify(again));
    await p.context.close();

    const trouble = {
      'when the disk is full': () => {
        IDBObjectStore.prototype.put = function () {
          throw new DOMException('no room', 'QuotaExceededError');
        };
      },
      'when the disk fills up while writing': () => {
        const { put } = IDBObjectStore.prototype;
        let left = 300;
        IDBObjectStore.prototype.put = function (...args) {
          const request = put.apply(this, args);
          if (--left === 0) this.transaction.abort();
          return request;
        };
      },
      'without a database': () => Object.defineProperty(window, 'indexedDB', { get: () => { throw new DOMException('denied', 'SecurityError'); } }),
      'when the database never opens': () => {
        IDBFactory.prototype.open = () => new EventTarget();
      },
      'without any storage': () => {
        const denied = { get: () => { throw new DOMException('denied', 'SecurityError'); } };
        Object.defineProperty(window, 'indexedDB', denied);
        Object.defineProperty(window, 'localStorage', denied);
      },
    };
    let number = 0;
    for (const [what, spoil] of Object.entries(trouble)) {
      const q = await player(`botkept${++number}`, at);
      await q.page.addInitScript(spoil);
      const result = await visit(q, log);
      q.check(`plays ${what}`, result.sent > 3000 && !((await q.stats()).broken_packets > 0), JSON.stringify(result));
      await q.context.close();
    }
  };
  try {
    // Not all at once: each has a server, and seven of them are too much for one computer.
    await Promise.all([
      remote('botpart', 31620, 'http://127.0.0.1:31640/some/', 'gets what the web server lacks from the server', (r) => r.sent === r.bad && r.bad >= spoiled && r.good > 3000),
      remote('botgone', 31621, 'http://127.0.0.1:31641/', 'gets everything from the server if the web server is gone', (r) => r.sent > 3000 && r.good === 0),
      kept(),
    ]);
    [31620, 31621, 31623].forEach(stop);
    await Promise.all([
      remote('botnever', 31622, 'http://127.0.0.1:31640/never/', 'does not wait for ever for a web server that says nothing', (r) => r.sent > 3000 && r.good === 0),
      remote('botstops', 31624, 'http://127.0.0.1:31640/stops/', 'does not wait for ever for files that stop on the way', (r) => r.sent > 3000 && r.asked < 100),
      remote('botfails', 31625, 'http://127.0.0.1:31640/fails/', 'does not ask thousands of times if every file fails', (r) => r.sent > 3000 && r.asked < 200),
      remote('botrefused', 31626, moods[0], 'asks once if the gateway does not allow the web server', (r) => r.sent > 3000 && r.good === 0 && r.asked === 1, 8731),
    ]);
  } finally {
    for (const gateway of mine) {
      gateway.kill();
      gateways.delete(gateway);
    }
    web.closeAllConnections();
    web.close();
    [...servers.keys()].filter((at) => at >= 31620 && at <= 31626).forEach(stop);
  }
};

// The debugger's view of a page and its workers, for what a page cannot tell about itself.
async function inspector(page) {
  const { targetInfo } = await (await page.context().newCDPSession(page)).send('Target.getTargetInfo');
  const list = await (await fetch(`http://127.0.0.1:${DEBUG_PORT}/json/list`)).json();
  const socket = new WebSocket(list.find((t) => t.id === targetInfo.targetId).webSocketDebuggerUrl);
  await new Promise((done) => (socket.onopen = done));
  const waiting = new Map();
  const threads = [['page', undefined]];
  let last = 0;
  const send = (method, params, sessionId) =>
    new Promise((done) => {
      waiting.set(++last, done);
      socket.send(JSON.stringify({ id: last, method, params, sessionId }));
    });
  socket.onmessage = ({ data }) => {
    const message = JSON.parse(data);
    if (message.id) waiting.get(message.id)(message.result);
    if (message.method === 'Target.attachedToTarget') {
      const { sessionId, targetInfo: worker } = message.params;
      threads.push([worker.url.split('/').pop().replace('.js', ''), sessionId]);
    }
  };
  await send('Target.setAutoAttach', { autoAttach: true, waitForDebuggerOnStart: false, flatten: true });
  await sleep(300);
  const MB = 2 ** 20;
  return {
    // Megabytes of script objects and of WebAssembly.
    memory: async (collect) => {
      const out = {};
      for (const [i, [name, session]] of threads.entries()) {
        if (collect) await send('HeapProfiler.collectGarbage', {}, session);
        const use = await send('Runtime.getHeapUsage', {}, session);
        const kind = await send('Runtime.evaluate', { expression: 'WebAssembly.Memory.prototype' }, session);
        const all = await send('Runtime.queryObjects', { prototypeObjectId: kind.result.objectId }, session);
        const size = await send('Runtime.callFunctionOn', {
          objectId: all.objects.objectId,
          functionDeclaration: 'function () { return this.reduce((sum, memory) => sum + memory.buffer.byteLength, 0); }',
          returnByValue: true,
        }, session);
        out[`${name}${i || ''}`] = [use.usedSize / MB, size.result.value / MB];
      }
      return out;
    },
  };
}

// Passes TCP on to another port, everything `ms` later, as a long line does. Returns the server.
async function longLine(from, to, ms) {
  const pass = (source, target) => {
    const waiting = [];
    let timer;
    const flush = () => {
      timer = undefined;
      while (waiting.length && waiting[0].at <= performance.now()) {
        const { data } = waiting.shift();
        if (data) target.write(data);
        else target.end();
      }
      if (waiting.length) timer = setTimeout(flush, Math.max(0, waiting[0].at - performance.now()));
    };
    const later = (data) => {
      waiting.push({ at: performance.now() + ms, data });
      timer ??= setTimeout(flush, ms);
    };
    source.on('data', later);
    source.on('end', () => later(null));
    source.on('error', () => target.destroy());
  };
  const line = createTcpServer({ allowHalfOpen: true, noDelay: true }, (near) => {
    const far = connect({ port: to, host: '127.0.0.1', allowHalfOpen: true, noDelay: true });
    pass(near, far);
    pass(far, near);
  });
  await new Promise((done) => line.listen(from, '127.0.0.1', done));
  return line;
}

// Files the page has kept, and how many of them are not what their name, the SHA-1, says.
const keptFiles = (page) =>
  page.evaluate(async () => {
    const request = (r) => new Promise((done, fail) => ((r.onsuccess = () => done(r.result)), (r.onerror = () => fail(r.error))));
    const out = { files: 0, wrong: 0 };
    for (const { name } of await indexedDB.databases()) {
      const database = await request(indexedDB.open(name));
      for (const store of database.objectStoreNames) {
        const files = () => database.transaction(store).objectStore(store);
        const [keys, values] = [await request(files().getAllKeys()), await request(files().getAll())];
        for (const [i, key] of keys.entries()) {
          const hex = (bytes) => [...new Uint8Array(bytes)].map((b) => b.toString(16).padStart(2, '0')).join('');
          out.files += 1;
          out.wrong += hex(await crypto.subtle.digest('SHA-1', values[i])) !== (typeof key === 'string' ? key : hex(key.buffer ?? key));
        }
      }
      database.close();
    }
    return out;
  });

parts.far = async (browser) => {
  await startGateway(8720);
  const lines = [];
  const cases = [
    ['25 ms', 25],
    ['75 ms', 75],
    ['a busy worker', 25],
    ['a hidden tab', 25],
  ];
  for (const [i, [what, ms]] of cases.entries()) {
    lines.push(await longLine(8721 + i, 8720, ms));
    const p = await new Player(`botfar${i}`, `http://127.0.0.1:${8721 + i}/ruanti/?address=127.0.0.1:${port}`).open(browser);
    const during = async () => {
      if (what.endsWith('ms')) return;
      const isAt = (percent) => p.page.evaluate((least) => Number(/^Media\D*(\d+)/.exec(document.getElementById('boot-text').textContent)?.[1]) >= least, percent).catch(() => false);
      await until('the media', () => isAt(10), 60000, 20);
      if (what === 'a hidden tab') {
        await p.page.evaluate(() => (window.__hidden = true));
        await sleep(15000);
        await p.page.evaluate(() => window.__show());
        return;
      }
      const worker = p.page.workers().find((w) => w.url().includes('net-worker'));
      for (let n = 0; n < 3; n++) {
        await worker.evaluate(() => {
          const end = performance.now() + 2500;
          while (performance.now() < end);
        });
        await sleep(200);
      }
    };
    const [, result] = await Promise.all([during(), visit(p, logFile)]);
    await until('all files to be stored', async () => (await p.stats()).media_unsaved === 0, 30000);
    const kept = await keptFiles(p.page);
    p.check(`has all files after ${what}`, kept.files > 3000 && kept.wrong === 0, JSON.stringify(kept));
    await sleep(1000);
    const stats = await p.stats();
    p.check('understood every packet', !stats.broken_packets && !stats.unknown_packets);
    p.check('gets the world', stats.meshes > 0, `${stats.blocks} blocks`);
    await p.context.close();
  }
  lines.forEach((line) => line.close());
};

parts.soak = async (browser) => {
  const p = await new Player('botsoak').open(browser);
  await p.join();
  await p.grab();
  const look = await inspector(p.page);
  await p.page.evaluate(() => {
    // Every frame counts, not only the average of a while.
    window.__frames = [];
    // When the page's own thread was busy for long.
    window.__busy = [];
    new PerformanceObserver((list) => {
      for (const task of list.getEntries()) window.__busy.push([performance.timeOrigin + task.startTime, task.duration]);
    }).observe({ type: 'longtask' });
    let last = performance.now();
    const frame = (now) => {
      window.__frames.push([performance.timeOrigin + now, now - last]);
      last = now;
      requestAnimationFrame(frame);
    };
    requestAnimationFrame(frame);
  });
  // An empty page in a browser of its own shows which slow frames are the computer's fault.
  const other = await (await chromium.launch({ channel: 'chromium', headless: true, args: ['--headless=new', '--use-angle=metal', '--enable-gpu', '--mute-audio'] })).newPage();
  await other.evaluate(() => {
    const gl = document.body.appendChild(document.createElement('canvas')).getContext('webgl2');
    window.__slow = [];
    let last = performance.now();
    const frame = (now) => {
      if (now - last > 50) window.__slow.push([performance.timeOrigin + now, now - last]);
      last = now;
      gl.clearColor(Math.random(), 0, 0, 1);
      gl.clear(gl.COLOR_BUFFER_BIT);
      requestAnimationFrame(frame);
    };
    requestAnimationFrame(frame);
  });
  const show = (memory) => Object.entries(memory).map(([name, [heap, plain]]) => `${name} ${heap.toFixed(0)}+${plain.toFixed(0)}`).join(', ');
  const rows = [];
  const start = Date.now();
  const minutes = Number(process.env.RUANTI_SOAK_MINUTES ?? 5);
  await p.page.keyboard.down('KeyW');
  let step = 0;
  let path = 0;
  let place = await p.stats();
  let mouse = 640;
  let isStuck = false;
  while (Date.now() - start < minutes * 60000) {
    // Swims and climbs over what is in the way.
    await p.page.keyboard.down('Space');
    // Looks around a little, and turns away from what it cannot get over. With the pointer caught
    // only the way counts that the mouse goes, so it may leave the window.
    mouse += isStuck ? 550 : [90, -60, 40, -70][step % 4];
    await p.page.mouse.move(mouse, 360 + (step % 3) * 10 - 10, { steps: 25 });
    await sleep(900);
    await p.page.keyboard.up('Space');
    await sleep(600);
    step += 1;
    const now = await p.stats();
    const way = Math.hypot(now.x - place.x, now.z - place.z);
    path += way;
    isStuck = way < 1.5;
    place = now;
    if (now.open & FORM) {
      // It died; the button brings it back.
      console.log(`     botsoak: died after ${((Date.now() - start) / 1000).toFixed(0)} s`);
      await p.page.mouse.click(640, 385);
      await sleep(1500);
      await p.grab();
    }
    if (rows.length < Math.floor((Date.now() - start) / 30000)) {
      const taken = await p.page.evaluate(() => window.__frames.splice(0));
      const elsewhere = await other.evaluate(() => window.__slow.splice(0));
      const busy = await p.page.evaluate(() => window.__busy.splice(0));
      const isShared = ([at]) => elsewhere.some(([then, ms]) => Math.abs(then - at) < ms + 100);
      let ours = 0;
      for (const [at, ms] of taken.filter((f) => f[1] > 50)) {
        const why = isShared([at]) ? 'the empty page had one too' : 'only here';
        const own = busy.filter(([from, took]) => from < at + 5 && from + took > at - ms - 5).reduce((sum, [, took]) => sum + took, 0);
        console.log(`     botsoak: ${ms.toFixed(0)} ms at ${new Date(at).toLocaleTimeString('en-GB')}, ${why}; our thread was busy for ${own.toFixed(0)} ms`);
        if (own > 50) ours = Math.max(ours, ms);
      }
      const frames = taken.filter((f) => f[1] <= 50 || !isShared(f)).map((f) => f[1]).sort((a, b) => a - b);
      const at = (share) => frames[Math.floor(share * (frames.length - 1))];
      const memory = await look.memory(true);
      // Collecting the garbage took a moment, which is not the game's.
      await sleep(100);
      await p.page.evaluate(() => window.__frames.splice(0));
      rows.push({ p99: at(0.99), worst: at(1), ours, slow: frames.filter((f) => f > 50).length, memory });
      console.log(
        `     botsoak: ${rows.length * 30} s, ${path.toFixed(0)} nodes, frames ${at(0.5).toFixed(1)}/${at(0.99).toFixed(1)}/${at(1).toFixed(0)} ms, ` +
          `${rows.at(-1).slow} over 50 ms, ${now.blocks} blocks, ${now.meshes} meshes, MB: ${show(memory)}`,
      );
    }
  }
  await p.page.keyboard.up('KeyW');
  await sleep(1500);
  await p.shot('soak');
  const [server, page] = [await p.order('state'), await p.stats()];
  const log = logSince(p.joining);
  p.check('walks far', path > 300 * (minutes / 5), `${path.toFixed(0)} nodes`);
  p.check('is where the server thinks', Math.hypot(page.x - server.x, page.y - server.y, page.z - server.z) < 1);
  p.check('is never put back by the server', !/moved too fast/.test(log), (log.match(/.*moved too fast.*/g) ?? []).slice(0, 3).join(' '));
  p.check('no packet was unreadable', !page.broken_packets && !page.unknown_packets, `${page.broken_packets}, ${page.unknown_packets}`);
  const late = rows.slice(1);
  p.check('keeps 60 frames a second', late.every((r) => r.p99 < 34), late.map((r) => r.p99.toFixed(0)).join(' '));
  // With the page's own thread idle, a late frame is the work of other programs.
  p.check('no work of the page holds a frame up for 100 ms', late.every((r) => r.ours < 100), late.map((r) => `${r.ours.toFixed(0)}/${r.worst.toFixed(0)}`).join(' '));
  // After the first half the world around is loaded, and what is far away goes again.
  const middle = rows[Math.floor(rows.length / 2)].memory;
  const end = rows.at(-1).memory;
  const growth = Object.keys(end).map((name) => [name, end[name][0] + end[name][1] - middle[name][0] - middle[name][1]]);
  await other.context().browser().close();
  p.check('memory does not grow in the second half', growth.every(([, g]) => g < 40), growth.map(([name, g]) => `${name} ${g.toFixed(0)}`).join(', '));
  await p.context.close();
};

// Middle of a slot of a form of the old kind, `size[w,h]`, on a screen of 1280x720.
function slotPlace(w, h, column, row) {
  const unit = 0.5555 * 96;
  const [stepX, stepY] = [unit * 5 / 4, unit * 15 / 13];
  const [padX, padY] = [unit * 3 / 8, unit * 3 / 8];
  const width = padX * 2 + stepX * (w - 1) + unit;
  const height = padY * 2 + stepY * (h - 1) + unit + (unit * 15 / 13 * 0.35 * 2) / 3;
  return [
    640 - width / 2 + padX + column * stepX + unit / 2,
    360 - height / 2 + padY + row * stepY + unit / 2,
  ];
}

// A place in a form of the new kind, `formspec_version[2]size[w,h]` or later, on a screen of
// 1280x720. Large forms shrink until they leave a margin of a twentieth on each side.
function formPlace(w, h, x, y) {
  const unit = Math.min(0.5555 * 96, (1280 * 0.9) / w, (720 * 0.9) / h);
  return [640 + (x - w / 2) * unit, 360 + (y - h / 2) * unit];
}

// The same for the menus of the client.
function menuPlace(w, h, x, y) {
  const unit = 52.9;
  return [640 + (x - w / 2) * unit, 360 + (y - h / 2) * unit];
}

if (extra) {
  const tools = { Player, FORM, MENU, CHAT, sleep, until, giveOrder, logSince, slotPlace, menuPlace, formPlace };
  Object.assign(parts, (await import(resolve(extra))).default(tools));
}
const names = wanted.length ? wanted : Object.keys(parts).filter((name) => !['soak', 'far'].includes(name));
const unknown = names.filter((name) => !parts[name]);
if (unknown.length) {
  console.error(`unknown part: ${unknown.join(', ')}`);
  process.exit(2);
}
// Never audible: this runs on machines where people work.
const quiet = ['--mute-audio', ...(names.includes('soak') ? [`--remote-debugging-port=${DEBUG_PORT}`] : [])];
await Promise.all(
  names.map(async (name) => {
    const browser = await browsers[engine].launch(
      engine === 'firefox'
        ? { headless: true, firefoxUserPrefs: { 'media.volume_scale': '0.0' } }
        : engine === 'webkit'
        ? { headless: true }
        : software
        ? { headless: true, args: quiet }
        : { channel: 'chromium', headless: true, args: ['--headless=new', '--use-angle=metal', '--enable-gpu', ...quiet] },
    );
    try {
      await parts[name](browser);
    } catch (error) {
      failures.push(`${name}: ${error.message}`);
      console.log(`FAIL ${name} stopped: ${error.stack}`);
    } finally {
      await browser.close();
    }
  }),
);
console.log(failures.length ? `\n${failures.length} of ${checks} checks failed:\n${failures.join('\n')}` : `\nall ${checks} checks passed`);
process.exit(failures.length ? 1 : 0);
