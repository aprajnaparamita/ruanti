#!/usr/bin/env node
// Passes TCP on to another port as a long and slow line does:
//
//   node tools/slow-line.mjs FROM TO KB_PER_SECOND DELAY_MS [STALL_EVERY_S STALL_MS]
//
// Only the connection of a game is slowed down, and only towards the page, so that the page itself
// loads at once. With the last two, nothing at all arrives for STALL_MS now and then, as after a
// loss on a real line.
import { connect, createServer } from 'node:net';

const [from, to, rate, delay, every = 0, stall = 0] = process.argv.slice(2).map(Number);
if (!delay) throw new Error('usage: slow-line.mjs FROM TO KB_PER_SECOND DELAY_MS [STALL_EVERY_S STALL_MS]');
// What a line and the systems at its ends hold before the sender has to wait.
const HELD = 256 * 1024;

function pass(source, target, isSlow) {
  const waiting = [];
  let held = 0;
  let free = 0;
  let timer;
  const started = performance.now();
  const flush = () => {
    timer = undefined;
    while (waiting.length && waiting[0].at <= performance.now()) {
      const { data } = waiting.shift();
      if (!data) { target.end(); continue; }
      held -= data.length;
      target.write(data);
    }
    if (held < HELD) source.resume();
    if (waiting.length) timer = setTimeout(flush, Math.max(0, waiting[0].at - performance.now()));
  };
  const later = (data) => {
    const now = performance.now();
    let at = now;
    if (isSlow() && data) {
      free = Math.max(free, now) + data.length / (rate * 1.024);
      at = free;
      if (every) {
        const into = (at - started) % (every * 1000);
        if (into < stall && at - started > stall) free = at += stall - into;
      }
    }
    waiting.push({ at: Math.max(at + (isSlow() || !data ? delay : 0), waiting.at(-1)?.at ?? 0), data });
    held += data?.length ?? 0;
    if (held >= HELD) source.pause();
    timer ??= setTimeout(flush, Math.max(0, waiting[0].at - now));
  };
  source.on('data', (data) => {
    // In small pieces, or a whole read would come at once.
    for (let i = 0; i < data.length; i += 1400) later(data.subarray(i, i + 1400));
  });
  source.on('end', () => later(null));
  source.on('error', () => target.destroy());
}

createServer({ allowHalfOpen: true, noDelay: true }, (near) => {
  const far = connect({ port: to, host: '127.0.0.1', allowHalfOpen: true, noDelay: true });
  let isGame = false;
  near.once('data', (first) => (isGame = first.includes('/ruanti/connect')));
  pass(near, far, () => isGame);
  pass(far, near, () => isGame);
}).listen(from, '127.0.0.1');
