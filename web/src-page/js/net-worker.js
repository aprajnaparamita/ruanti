// The connection to the game server, in a worker of its own. A hidden tab gets no animation
// frames and its timers are slowed down, but servers drop players who are silent for half a
// minute. In here messages from the WebSocket go on arriving, and each gets its answer.
//
// From the page: first { url, login, wait }, then buffers with requests, at the end 'disconnect'.
// The socket is opened after `wait` milliseconds.
// To the page: buffers with events, the first of them empty, or a string if this worker itself
// breaks. What is in the buffers is defined in crates/ruanti-worker/src/net.rs.

import init, { NetWorker, net_on_panic } from './ruanti_worker.js';

// With so many bytes waiting to be sent, the line is jammed. New datagrams are dropped then, as
// they are on any jammed line. The transport sends again what is still of use later.
const JAMMED = 256 * 1024;
// Milliseconds that the last datagrams may take to leave.
const LINGER = 4000;

let net;
let socket;
let timer;
let panic = '';
let over = false;

const wire = {
  send(datagram) {
    if (socket.bufferedAmount < JAMMED) socket.send(datagram);
  },
};

/** Makes a handler of `work` that ends the connection, and says so, if `work` fails. */
const guarded = (work) => (argument) => {
  if (over) return;
  try {
    work(argument);
  } catch (error) {
    fail(error);
  }
};

function fail(error) {
  const what = panic || String(error?.message ?? error);
  console.error(`net-worker: ${what}`);
  postMessage(what);
  hangUp();
}

// If there was no goodbye, the gateway says it to the server when the socket closes.
function hangUp() {
  over = true;
  clearTimeout(timer);
  if (!socket || socket.readyState === WebSocket.CLOSED) {
    close();
    return;
  }
  socket.onclose = () => close();
  setTimeout(() => close(), LINGER);
  socket.close(1000);
}

const poll = guarded(() => {
  const events = net.poll(performance.now(), wire);
  if (events) postMessage(events, [events]);
  clearTimeout(timer);
  const wakeAt = net.wake_at();
  if (wakeAt === undefined) hangUp();
  // Rounded up: a timer that comes too early would only have to be set again.
  else timer = setTimeout(poll, Math.ceil(wakeAt - performance.now()));
});

// Lets everything that has arrived by now go first, so that one poll does for all of it. A timer
// would not do: browsers make those wait for some milliseconds, and hidden tabs for longer.
const next = new MessageChannel();
let pollQueued = false;
next.port1.onmessage = () => {
  pollQueued = false;
  poll();
};
function pollSoon() {
  if (pollQueued) return;
  pollQueued = true;
  next.port2.postMessage(null);
}

function connect({ url, login, wait }) {
  const secret = new Uint8Array(login);
  const seed = crypto.getRandomValues(new Uint8Array(32));
  net = new NetWorker(performance.now(), secret, seed);
  secret.fill(0);
  seed.fill(0);
  setTimeout(guarded(() => open(url)), wait);
}

function open(url) {
  socket = new WebSocket(url);
  socket.binaryType = 'arraybuffer';
  socket.onopen = guarded(() => {
    net.opened(performance.now());
    poll();
  });
  socket.onmessage = guarded(({ data }) => {
    net.receive(performance.now(), new Uint8Array(data));
    pollSoon();
  });
  socket.onclose = guarded(({ code, reason }) => {
    // The server's last words may have come just before, and nobody has looked at them yet. They
    // say more than the gateway can.
    poll();
    net.closed(code, reason);
    poll();
  });
}

const fromPage = guarded((message) => {
  if (message === 'disconnect') net.disconnect(performance.now());
  else if (message instanceof ArrayBuffer) net.request(performance.now(), new Uint8Array(message));
  else connect(message);
  poll();
});

// The page does not wait until the module is there.
const early = [];
onmessage = ({ data }) => early.push(data);

async function start() {
  await init({ module_or_path: new URL('./ruanti_worker_bg.wasm', import.meta.url) });
  net_on_panic((text) => {
    panic = text;
  });
  // The page gives up on a worker that never says anything.
  postMessage(new ArrayBuffer(0));
  onmessage = ({ data }) => fromPage(data);
  early.forEach((message) => fromPage(message));
}
start().catch(fail);
