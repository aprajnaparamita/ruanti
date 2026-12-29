// Meshes map blocks for the page, with the wasm module next to this file. The page's end is
// `MeshPool` in crates/ruanti-client/src/web/mesh_pool.rs.
//
// From the page:
//   { config: ArrayBuffer }                  node types and settings for the blocks that follow
//   { ticket: bigint, input: ArrayBuffer }   a block to mesh
// To the page:
//   { ready: true }                          the configuration was taken
//   { ticket: bigint, mesh: ArrayBuffer }    the answer to a block, or
//   { ticket: bigint, error: string }        why that block cannot be meshed
//   { fatal: string }                        this worker is broken and has to be replaced

import init, { mesh_block, mesh_configure, mesh_on_panic } from './ruanti_worker.js';

let panic = '';
let dead = false;
// Blocks that came before the first configuration.
let early = [];

const loaded = init({ module_or_path: new URL('./ruanti_worker_bg.wasm', import.meta.url) })
  .then(() => mesh_on_panic((text) => { panic = text; }));
loaded.catch(die);

// Set before anything is waited for: a message that finds no handler is lost.
self.onmessage = async ({ data }) => {
  try {
    await loaded;
    if (!dead) receive(data);
  } catch (error) {
    die(error);
  }
};

function receive(message) {
  if (message.config) {
    mesh_configure(new Uint8Array(message.config));
    self.postMessage({ ready: true });
    const blocks = early ?? [];
    early = null;
    blocks.forEach(mesh);
  } else if (early) {
    early.push(message);
  } else {
    mesh(message);
  }
}

function mesh({ ticket, input }) {
  let buffer;
  try {
    buffer = mesh_block(new Uint8Array(input)).buffer;
  } catch (error) {
    // The module throws strings. Anything else is a trap, and then nothing in it can be
    // relied on any more.
    if (typeof error !== 'string') throw error;
    self.postMessage({ ticket, error });
    return;
  }
  self.postMessage({ ticket, mesh: buffer }, [buffer]);
}

function die(error) {
  if (dead) return;
  dead = true;
  self.postMessage({ fatal: panic || String(error) });
}
