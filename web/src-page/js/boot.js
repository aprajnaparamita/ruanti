// Starts the page: asks who plays, loads the client and says how that goes.
// Everything it fetches sits next to this file, so the folder can be renamed for caching.

import { chooseLanguage } from './language.js';
import { touchControls } from './touch.js';

const element = (id) => document.getElementById(id);
const boot = element('boot');
const form = element('join');
const bar = element('boot-bar');
const fill = element('boot-fill');
const text = element('boot-text');
const retry = element('boot-retry');
const leave = element('boot-leave');
const canvas = element('ruanti');

const query = new URLSearchParams(location.search);
const NAME_KEY = 'ruanti-name';
// What the button under a failure says, by the client's word for what helps.
const AGAIN = { login: 'Back', hand: 'Try again', soon: 'Try again' };
let failed = false;
// The player has pressed Play, so the loading of the client is what they wait for.
let waiting = false;
let loaded = 0;
// The controls for fingers, once the client is there.
let touch;

// `stuck`: nothing goes on, though it may yet. The player decides how long to wait.
function status(message, fraction, stuck = false) {
  if (failed) return;
  leave.hidden = !stuck;
  text.textContent = message;
  bar.hidden = false;
  const known = typeof fraction === 'number';
  bar.classList.toggle('busy', !known);
  fill.style.width = known ? `${Math.max(0, Math.min(1, fraction)) * 100}%` : '';
}

// The first failure is the one that says what went wrong; what follows is fallout. `again` is
// what the button says that loads the page again; without it there is no button.
function fail(message, again) {
  if (failed) return;
  failed = true;
  touch?.stop();
  boot.classList.remove('done');
  boot.classList.add('failed');
  form.hidden = true;
  bar.hidden = true;
  leave.hidden = true;
  text.textContent = message || 'You have left the game.';
  retry.hidden = !again;
  if (again) retry.textContent = again;
  if (document.pointerLockElement) document.exitPointerLock();
}

// The client cannot start twice in one page, so trying again means loading the page again.
retry.addEventListener('click', () => location.reload());
// The client says goodbye to the server when its page goes.
leave.addEventListener('click', () => location.reload());

// Counts the bytes of the client as they arrive. The server's content-length is the size
// after compression, so the size comes from the build instead.
function counted(response, total) {
  if (!response.ok) throw new Error(`HTTP ${response.status} for ${new URL(response.url).pathname}`);
  if (!response.body || !total) return response;
  const stream = response.body.pipeThrough(
    new TransformStream({
      transform(chunk, controller) {
        loaded += chunk.byteLength;
        if (waiting) status('Loading the game', loaded / total);
        controller.enqueue(chunk);
      },
    }),
  );
  return new Response(stream, { headers: { 'content-type': 'application/wasm' } });
}

async function loadClient() {
  const sizes = await import('./sizes.js').then((module) => module.sizes, () => ({}));
  const game = await import('./ruanti.js');
  const response = await fetch(new URL('./ruanti_bg.wasm', import.meta.url));
  await game.default({ module_or_path: counted(response, sizes.page) });
  return game;
}

async function play(client, who) {
  waiting = true;
  form.hidden = true;
  status('Loading the game');
  const game = await client;
  status('Starting');
  touch = touchControls(game, element('stage'), canvas);
  const options = {
    ...who,
    base: new URL('./', import.meta.url).href,
    query: location.search,
    onStatus: status,
    onReady() {
      if (failed) return;
      boot.classList.add('done');
      canvas.focus();
      touch.start();
    },
    onOpen: touch.onOpen,
    onHotbar: touch.onHotbar,
    onAim: touch.onAim,
    onError: (message) => fail(message, 'Try again'),
    // Whoever leaves by themselves may want to come back.
    onEnded: (message, help) => fail(message, message ? AGAIN[help] : 'Join again'),
  };
  game.start(options);
  // The client has a copy, which it overwrites once the player is in.
  who.password = options.password = '';
}

function remembered() {
  try {
    return localStorage.getItem(NAME_KEY) ?? '';
  } catch {
    return '';
  }
}

// Shows the form and resolves with what the player typed. Only the name is kept.
function ask(freeAddress) {
  const name = element('join-name');
  const host = element('join-host');
  const port = element('join-port');
  name.value = remembered();
  element('join-address').hidden = !freeAddress;
  host.required = freeAddress;
  if (freeAddress) {
    const [, wantedHost, wantedPort] = /^(.*?)(?::(\d+))?$/.exec(query.get('address') ?? '');
    host.value = wantedHost;
    if (wantedPort) port.value = wantedPort;
  }
  form.hidden = false;
  (freeAddress && !host.value ? host : name.value ? element('join-password') : name).focus();
  return new Promise((resolve) => {
    form.addEventListener(
      'submit',
      (event) => {
        event.preventDefault();
        try {
          localStorage.setItem(NAME_KEY, name.value);
        } catch {
          // Private windows may refuse; then the name is typed again next time.
        }
        const who = {
          name: name.value,
          password: element('join-password').value,
          language: chooseLanguage(navigator.languages ?? []),
        };
        // Nobody who comes to the computer later shall find it in the field.
        element('join-password').value = '';
        resolve(freeAddress ? { ...who, host: host.value.trim(), port: Number(port.value) || 30000 } : who);
      },
      { once: true },
    );
  });
}

async function main() {
  // The gateway puts the game server's title there.
  element('boot-title').textContent = document.title;
  if (!document.createElement('canvas').getContext('webgl2')) {
    fail('This browser cannot show the game: it has no WebGL 2.', false);
    return;
  }
  window.addEventListener('error', (event) => {
    // The client is built to stop at once when it meets an error in itself. An error in the
    // code between it and the browser stops it too, so nobody may be left with a dead picture.
    // What browser extensions do wrong in the page is not our business.
    const ours = event.filename?.startsWith(new URL('./', import.meta.url).href);
    if (event.error instanceof WebAssembly.RuntimeError || ours) {
      fail(`The game stopped because of an error in the program: ${event.message}`, 'Try again');
    }
  });

  // Browsers take the graphics away from a page now and then, for example a phone that is
  // short of memory. The client cannot draw again after that and leaves the game.
  canvas.addEventListener('webglcontextlost', () => {
    fail('The browser stopped the graphics of this page, so you have left the game.', 'Join again');
  });

  // The client loads while the player types.
  const client = loadClient();
  client.catch(() => {});
  if (query.has('demo')) {
    await play(client, {});
    return;
  }

  // The page of a game server is at /<slug>.
  const slug = location.pathname.split('/').filter(Boolean).pop() ?? '';
  const response = await fetch(new URL('servers.json', document.baseURI));
  if (!response.ok) throw new Error(`the list of game servers is missing (HTTP ${response.status})`);
  const { servers = [], any_server: anyServer = false } = await response.json();
  const preset = servers.some((server) => server.slug === slug);
  const freeAddress = anyServer && (!preset || query.has('address'));
  if (!preset && !freeAddress) {
    fail('There is no game server at this address.', false);
    return;
  }
  const who = await ask(freeAddress);
  await play(client, freeAddress ? who : { ...who, server: slug });
}

main().catch((error) => fail(`The game could not start: ${error?.message ?? error}`, 'Try again'));
