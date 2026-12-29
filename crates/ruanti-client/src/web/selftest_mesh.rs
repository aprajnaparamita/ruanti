//! A test of the mesh queue and the mesh pool in a real browser, without the game.
//!
//! Needs a build with `--no-default-features --features workers,selftest`, the files of the
//! worker (`mesh-worker.js` and the wasm module it loads) and the data that the ignored test
//! `selftest_data` of `ruanti-worker` writes. A page then does this:
//!
//! ```js
//! const test = new MeshSelftest(base, 2, config, inputs);
//! test.request_all();
//! const frame = () => { if (test.frame()) requestAnimationFrame(frame); else console.log(test.report()); };
//! frame();
//! ```
use super::{MeshPool, MeshResult};
use crate::sched::MeshQueue;
use glam::I16Vec3;
use ruanti_mesh::MeshInput;
use ruanti_worker::mesher::Mesher;
use ruanti_worker::pack::PackedView;
use std::collections::HashMap;
use wasm_bindgen::prelude::*;

fn now() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map_or(0.0, |p| p.now())
}

/// How often something ran, and for how many milliseconds.
#[derive(Default)]
struct Time {
    count: u32,
    sum: f64,
    max: f64,
}

impl Time {
    fn measure<T>(&mut self, f: impl FnOnce() -> T) -> T {
        let start = now();
        let out = f();
        let time = now() - start;
        self.count += 1;
        self.sum += time;
        self.max = self.max.max(time);
        out
    }

    fn json(&self) -> String {
        let mean = 1000.0 * self.sum / self.count.max(1) as f64;
        let max = 1000.0 * self.max;
        format!(
            r#"{{"count":{},"mean_us":{mean:.1},"max_us":{max:.0}}}"#,
            self.count
        )
    }
}

struct Block {
    input: Vec<u8>,
    /// What the page itself makes of it.
    expected: Vec<u8>,
}

#[wasm_bindgen]
pub struct MeshSelftest {
    pool: MeshPool,
    queue: MeshQueue,
    blocks: HashMap<I16Vec3, Block>,
    results: Vec<MeshResult>,
    on_page: Time,
    submit: Time,
    drain: Time,
    good: u32,
    refused: u32,
    bytes: usize,
    vertices: u64,
    errors: Vec<String>,
}

#[wasm_bindgen]
impl MeshSelftest {
    /// `inputs` holds snapshots of blocks back to back, all of one size.
    #[wasm_bindgen(constructor)]
    pub fn new(
        base: &str,
        workers: usize,
        config: &[u8],
        inputs: &[u8],
    ) -> Result<MeshSelftest, JsValue> {
        let mut pool = MeshPool::new(base, workers)?;
        pool.configure(config);
        let error = |e: &dyn std::fmt::Display| JsValue::from(e.to_string());
        let mesher = Mesher::from_bytes(config).map_err(|e| error(&e))?;
        let size = MeshInput::from_fn(I16Vec3::ZERO, 16, |_| Default::default())
            .to_bytes()
            .len();
        let mut on_page = Time::default();
        let mut blocks = HashMap::new();
        for bytes in inputs.chunks_exact(size) {
            let input = MeshInput::from_bytes(bytes).map_err(|e| error(&e))?;
            let expected = on_page.measure(|| mesher.mesh_input(&input));
            blocks.insert(
                input.block,
                Block {
                    input: bytes.to_vec(),
                    expected,
                },
            );
        }
        Ok(MeshSelftest {
            pool,
            queue: MeshQueue::new(),
            blocks,
            results: Vec::new(),
            on_page,
            submit: Time::default(),
            drain: Time::default(),
            good: 0,
            refused: 0,
            bytes: 0,
            vertices: 0,
            errors: Vec::new(),
        })
    }

    pub fn request_all(&mut self) {
        for &block in self.blocks.keys() {
            self.queue.request(block, false);
        }
    }

    pub fn cancel_all(&mut self) {
        for &block in self.blocks.keys() {
            self.queue.cancel(block);
        }
    }

    /// Does what the game does in a frame. False when all blocks are done.
    pub fn frame(&mut self) -> bool {
        let mut results = std::mem::take(&mut self.results);
        self.drain.measure(|| self.pool.drain(&mut results));
        for MeshResult { ticket, result } in results.drain(..) {
            let Some(block) = self.queue.finish(ticket) else {
                self.refused += 1;
                continue;
            };
            match result {
                Ok(mesh) => self.check(block, &mesh),
                Err(e) => self.errors.push(format!("{block}: {e}")),
            }
        }
        self.results = results;
        while self.pool.idle() > 0 {
            let Some(job) = self.queue.next() else { break };
            let input = &self.blocks[&job.block].input;
            let pool = &mut self.pool;
            if !self.submit.measure(|| pool.submit(job.ticket, input)) {
                self.errors.push("an idle worker refused a job".into());
            }
        }
        let stuck = self.pool.broken().is_some();
        self.queue.in_flight() > 0 || self.queue.pending() > 0 && !stuck
    }

    fn check(&mut self, block: I16Vec3, mesh: &[u8]) {
        match PackedView::new(mesh) {
            Ok(view) if view.block == block && mesh == self.blocks[&block].expected => {
                self.good += 1;
                self.bytes += mesh.len();
                let vertices = view.parts.iter().map(|p| p.vertex_count as u64);
                self.vertices += vertices.sum::<u64>();
            }
            Ok(_) => self
                .errors
                .push(format!("{block}: not the mesh the page makes")),
            Err(e) => self.errors.push(format!("{block}: {e}")),
        }
    }

    /// Everything measured so far, as JSON. Starts anew afterwards.
    pub fn report(&mut self) -> String {
        let errors = std::mem::take(&mut self.errors);
        let shown: Vec<String> = errors.iter().take(3).map(|e| format!("{e:?}")).collect();
        let out = format!(
            r#"{{"good":{},"refused":{},"errors":{},"first_errors":[{}],"broken":{},"bytes":{},"vertices":{},"submit":{},"drain":{},"on_page":{}}}"#,
            self.good,
            self.refused,
            errors.len(),
            shown.join(","),
            self.pool.broken().is_some(),
            self.bytes,
            self.vertices,
            self.submit.json(),
            self.drain.json(),
            self.on_page.json(),
        );
        (self.good, self.refused, self.bytes, self.vertices) = (0, 0, 0, 0);
        (self.submit, self.drain) = Default::default();
        out
    }
}
