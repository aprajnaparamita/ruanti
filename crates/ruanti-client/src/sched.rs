//! Which block is meshed next.
//!
//! This keeps the promises of Luanti's `MeshUpdateQueue`: what the player changed comes first,
//! a block waits only once however often it is requested, and no two workers get the same
//! block. New here is that the other blocks go by distance: the world grows outwards from the
//! player.
//!
//! Results can come back in any order, so every job has a ticket. Only the newest job of a
//! block counts; a mesh that was made from an older state of the map is dropped.
use glam::I16Vec3;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};

/// A block to mesh. Take the snapshot of the map when the job is handed out, not before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Job {
    pub block: I16Vec3,
    pub ticket: u64,
}

/// What came of a job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeshResult {
    pub ticket: u64,
    /// A packed mesh, or what went wrong. Do not try such a block on the page: it may be one
    /// that crashes the mesher.
    pub result: Result<Vec<u8>, String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Wait {
    #[default]
    No,
    /// For a worker.
    Normal,
    /// For the main thread.
    Urgent,
}

#[derive(Debug, Default)]
struct State {
    wait: Wait,
    /// The newest job of the block, until its result is back.
    running: Option<u64>,
}

/// Squared distance to the camera, then the position, to make the order predictable.
type Near = Reverse<(i64, [i16; 3])>;

#[derive(Debug, Default)]
pub struct MeshQueue {
    /// Every block that waits or is being meshed.
    blocks: HashMap<I16Vec3, State>,
    /// How many of them wait.
    waiting: usize,
    /// The urgent ones, oldest first.
    urgent: VecDeque<I16Vec3>,
    /// The others. May also hold blocks that no longer wait or are being meshed: those are left
    /// out when they come up.
    near: BinaryHeap<Near>,
    /// `near` is up to date. When it is not it is empty, and filled again when it is needed.
    sorted: bool,
    camera: I16Vec3,
    /// Jobs handed out, among them those whose result nobody wants any more.
    jobs: HashMap<u64, I16Vec3>,
}

impl MeshQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// The block, or a neighbour that its mesh depends on, has changed. `urgent`: the player
    /// did it and must see it at once.
    pub fn request(&mut self, block: I16Vec3, urgent: bool) {
        let state = self.blocks.entry(block).or_default();
        let wait = if urgent { Wait::Urgent } else { Wait::Normal };
        if state.wait >= wait {
            return;
        }
        if state.wait == Wait::No {
            self.waiting += 1;
        }
        state.wait = wait;
        if urgent {
            self.urgent.push_back(block);
        } else {
            self.push_near(block);
        }
    }

    /// The block is gone. A result that is still on its way will be refused, even if the block
    /// comes back in the meantime.
    pub fn cancel(&mut self, block: I16Vec3) {
        let Some(state) = self.blocks.remove(&block) else {
            return;
        };
        if state.wait != Wait::No {
            self.waiting -= 1;
        }
        if state.wait == Wait::Urgent {
            self.urgent.retain(|&b| b != block);
        }
    }

    /// The block the camera is in. Cheap when it is the same as before.
    pub fn set_camera(&mut self, block: I16Vec3) {
        if block != self.camera {
            self.camera = block;
            self.forget_order();
        }
    }

    /// Urgent blocks, to be meshed on the main thread right now, in the order they were
    /// requested. A worker may still be busy with an older state of the block; its result will
    /// be refused.
    pub fn next_urgent(&mut self) -> Option<Job> {
        let block = self.urgent.pop_front()?;
        Some(self.start(block))
    }

    /// The next block for a worker: urgent ones that the main thread left over, then the one
    /// nearest to the camera. Blocks that are being meshed wait until that is finished.
    // Not an `Iterator`: what comes next depends on calls in between.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Option<Job> {
        let blocks = &self.blocks;
        let idle = |b: &I16Vec3| blocks.get(b).is_some_and(|s| s.running.is_none());
        if let Some(block) = self
            .urgent
            .iter()
            .position(idle)
            .and_then(|i| self.urgent.remove(i))
        {
            return Some(self.start(block));
        }
        if !self.sorted {
            let near = self
                .blocks
                .iter()
                .filter(|(_, s)| s.wait == Wait::Normal)
                .map(|(&b, _)| near(b, self.camera));
            // Takes linear time, unlike sorting.
            self.near = near.collect();
            self.sorted = true;
        }
        while let Some(Reverse((_, block))) = self.near.pop() {
            let block = I16Vec3::from_array(block);
            let state = self.blocks.get(&block);
            if state.is_some_and(|s| s.wait == Wait::Normal && s.running.is_none()) {
                return Some(self.start(block));
            }
        }
        None
    }

    /// A job is done, or has failed. Call it for every job. Returns the block if the result is
    /// wanted: not if the block was cancelled, or handed out again since. If the block has
    /// changed in the meantime the result is out of date but still wanted, as it is better than
    /// a hole; the block then waits for its next turn already.
    pub fn finish(&mut self, ticket: u64) -> Option<I16Vec3> {
        let block = self.jobs.remove(&ticket)?;
        let state = self.blocks.get_mut(&block)?;
        if state.running != Some(ticket) {
            return None;
        }
        state.running = None;
        match state.wait {
            Wait::No => drop(self.blocks.remove(&block)),
            Wait::Normal => self.push_near(block),
            Wait::Urgent => {}
        }
        Some(block)
    }

    /// Blocks that wait to be handed out.
    pub fn pending(&self) -> usize {
        self.waiting
    }

    /// Jobs that have been handed out and not finished.
    pub fn in_flight(&self) -> usize {
        self.jobs.len()
    }

    fn start(&mut self, block: I16Vec3) -> Job {
        // One count for all queues, so that a result for a queue that is gone cannot be taken
        // for one of its successor's.
        static TICKETS: AtomicU64 = AtomicU64::new(0);
        let ticket = TICKETS.fetch_add(1, Ordering::Relaxed);
        self.blocks.insert(
            block,
            State {
                wait: Wait::No,
                running: Some(ticket),
            },
        );
        self.waiting -= 1;
        self.jobs.insert(ticket, block);
        Job { block, ticket }
    }

    fn push_near(&mut self, block: I16Vec3) {
        // Cancelled blocks stay in the heap until they come up. If they are the bulk of it,
        // start over.
        if self.near.len() > 2 * self.blocks.len() + 100 {
            self.forget_order();
        }
        if self.sorted {
            self.near.push(near(block, self.camera));
        }
    }

    fn forget_order(&mut self) {
        self.sorted = false;
        self.near.clear();
    }
}

fn near(block: I16Vec3, camera: I16Vec3) -> Near {
    let distance = block.as_i64vec3().distance_squared(camera.as_i64vec3());
    Reverse((distance, block.to_array()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: i16, y: i16, z: i16) -> I16Vec3 {
        I16Vec3::new(x, y, z)
    }

    fn blocks(q: &mut MeshQueue) -> Vec<I16Vec3> {
        std::iter::from_fn(|| q.next()).map(|j| j.block).collect()
    }

    #[test]
    fn nearest_first_wherever_the_camera_goes() {
        let mut q = MeshQueue::new();
        for x in [3, -1, 9, 0, -7] {
            q.request(at(x, 0, 0), false);
        }
        assert_eq!(q.next().unwrap().block, at(0, 0, 0));
        assert_eq!(q.next().unwrap().block, at(-1, 0, 0));
        q.set_camera(at(8, 0, 0));
        assert_eq!(q.next().unwrap().block, at(9, 0, 0));
        // One that arrives late takes its place in the order.
        q.request(at(5, 1, 1), false);
        assert_eq!(blocks(&mut q), [at(5, 1, 1), at(3, 0, 0), at(-7, 0, 0)]);
        assert_eq!((q.pending(), q.in_flight()), (0, 6));

        // The far ends of the map are not near each other.
        q.set_camera(I16Vec3::MIN);
        q.request(I16Vec3::MAX, false);
        q.request(at(0, 1, 0), false);
        assert_eq!(blocks(&mut q), [at(0, 1, 0), I16Vec3::MAX]);
    }

    #[test]
    fn a_block_waits_once() {
        let mut q = MeshQueue::new();
        for _ in 0..3 {
            q.request(at(1, 2, 3), false);
        }
        assert_eq!(q.pending(), 1);
        assert_eq!(blocks(&mut q), [at(1, 2, 3)]);
    }

    #[test]
    fn a_block_in_work_is_not_handed_out_again() {
        let mut q = MeshQueue::new();
        let b = at(1, 0, 0);
        q.request(b, false);
        let first = q.next().unwrap();
        q.request(b, false);
        q.request(b, false);
        // Also not when the order is worked out anew.
        q.set_camera(b);
        assert_eq!((q.next(), q.pending(), q.in_flight()), (None, 1, 1));

        // The first mesh is out of date but better than none.
        assert_eq!(q.finish(first.ticket), Some(b));
        let second = q.next().unwrap();
        assert_eq!(second.block, b);
        assert_ne!(second.ticket, first.ticket);
        assert_eq!(q.finish(second.ticket), Some(b));
        assert_eq!((q.next(), q.pending(), q.in_flight()), (None, 0, 0));
        // Nothing is left behind.
        assert!(q.blocks.is_empty());
        assert_eq!(q.finish(second.ticket), None);
    }

    #[test]
    fn results_of_cancelled_blocks_are_refused() {
        let mut q = MeshQueue::new();
        let (a, b) = (at(0, 0, 0), at(1, 0, 0));
        q.request(a, false);
        q.request(b, false);
        q.cancel(b);
        q.cancel(at(5, 5, 5));
        let old = q.next().unwrap();
        assert_eq!((old.block, q.next(), q.pending()), (a, None, 0));

        // The block goes and comes back while its old state is being meshed.
        q.cancel(a);
        assert_eq!(q.in_flight(), 1);
        q.request(a, false);
        let new = q.next().unwrap();
        assert_eq!(new.block, a);
        assert_eq!(q.finish(old.ticket), None);
        assert_eq!(q.finish(new.ticket), Some(a));
        assert_eq!(q.in_flight(), 0);
    }

    #[test]
    fn urgent_blocks_go_first() {
        let mut q = MeshQueue::new();
        let far = [at(9, 0, 0), at(8, 0, 0), at(7, 0, 0)];
        q.request(at(0, 0, 0), false);
        q.request(far[0], false);
        q.request(far[0], true);
        q.request(far[1], true);
        q.request(far[2], true);
        // Asking again in a hurry or without one changes nothing.
        q.request(far[0], true);
        q.request(far[0], false);
        assert_eq!(q.pending(), 4);
        q.cancel(far[1]);
        assert_eq!(q.next_urgent().unwrap().block, far[0]);
        // What the main thread leaves is the first thing the workers do.
        assert_eq!(blocks(&mut q), [far[2], at(0, 0, 0)]);
        assert_eq!((q.next_urgent(), q.pending()), (None, 0));
    }

    #[test]
    fn an_urgent_mesh_is_not_replaced_by_an_older_one() {
        let mut q = MeshQueue::new();
        let b = at(0, 0, 0);
        q.request(b, false);
        let worker = q.next().unwrap();
        q.request(b, true);
        assert_eq!(q.next(), None, "a second worker must not get it");
        let page = q.next_urgent().unwrap();
        assert_eq!(page.block, b);
        assert_eq!(q.finish(page.ticket), Some(b));
        assert_eq!(q.in_flight(), 1);
        assert_eq!(q.finish(worker.ticket), None);

        // The other way round the worker's mesh is shown until the new one is there.
        q.request(b, false);
        let worker = q.next().unwrap();
        q.request(b, true);
        assert_eq!(q.finish(worker.ticket), Some(b));
        assert_eq!(q.next_urgent().unwrap().block, b);
    }

    #[test]
    fn tickets_differ_between_queues() {
        let ticket = || {
            let mut q = MeshQueue::new();
            q.request(at(0, 0, 0), false);
            q.next().unwrap().ticket
        };
        assert_ne!(ticket(), ticket());
    }

    #[test]
    fn cancelled_blocks_do_not_pile_up() {
        let mut q = MeshQueue::new();
        q.request(at(0, 0, 0), false);
        q.request(at(1, 0, 0), false);
        q.next();
        for i in 0..10_000 {
            q.request(at(i, 1, 0), false);
            q.cancel(at(i, 1, 0));
        }
        assert!(q.near.len() < 200, "{}", q.near.len());
        assert_eq!(blocks(&mut q), [at(1, 0, 0)]);
    }

    /// The same rules without any cleverness.
    #[derive(Default)]
    struct Model {
        normal: Vec<I16Vec3>,
        urgent: Vec<I16Vec3>,
        newest: HashMap<I16Vec3, u64>,
        jobs: HashMap<u64, I16Vec3>,
        camera: I16Vec3,
    }

    impl Model {
        fn request(&mut self, b: I16Vec3, urgent: bool) {
            if urgent {
                self.normal.retain(|n| *n != b);
            }
            if !self.urgent.contains(&b) && !self.normal.contains(&b) {
                let list = if urgent {
                    &mut self.urgent
                } else {
                    &mut self.normal
                };
                list.push(b);
            }
        }
        fn cancel(&mut self, b: I16Vec3) {
            self.normal.retain(|n| *n != b);
            self.urgent.retain(|n| *n != b);
            self.newest.remove(&b);
        }
        fn next(&self) -> Option<I16Vec3> {
            let idle = |b: &&I16Vec3| !self.newest.contains_key(b);
            let nearest = |b: &&I16Vec3| {
                let d = (**b - self.camera).as_ivec3();
                (d.length_squared(), b.to_array())
            };
            let normal = || self.normal.iter().filter(idle).min_by_key(nearest);
            self.urgent.iter().find(idle).or_else(normal).copied()
        }
        fn start(&mut self, job: Job) {
            self.normal.retain(|n| *n != job.block);
            self.urgent.retain(|n| *n != job.block);
            self.newest.insert(job.block, job.ticket);
            self.jobs.insert(job.ticket, job.block);
        }
        fn finish(&mut self, ticket: u64) -> Option<I16Vec3> {
            let b = self.jobs.remove(&ticket)?;
            let wanted = self.newest.get(&b) == Some(&ticket);
            wanted.then(|| {
                self.newest.remove(&b);
                b
            })
        }
    }

    #[test]
    fn follows_the_rules_in_any_order_of_calls() {
        let mut seed = 0x9E37_79B9u32;
        let mut random = move |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed % n
        };
        let (mut q, mut m) = (MeshQueue::new(), Model::default());
        let mut handed_out = 0;
        for _ in 0..200_000 {
            // A small world, so that the same blocks come up again and again.
            let b = at(random(6) as i16, random(3) as i16, random(6) as i16) - 2;
            match random(16) {
                0..=4 => {
                    q.request(b, false);
                    m.request(b, false);
                }
                5 => {
                    q.request(b, true);
                    m.request(b, true);
                }
                6 => {
                    q.cancel(b);
                    m.cancel(b);
                }
                7 => {
                    q.set_camera(b);
                    m.camera = b;
                }
                8 => {
                    let job = q.next_urgent();
                    assert_eq!(job.map(|j| j.block), m.urgent.first().copied());
                    job.into_iter().for_each(|j| m.start(j));
                }
                9..=11 => {
                    let job = q.next();
                    assert_eq!(job.map(|j| j.block), m.next());
                    handed_out += job.is_some() as u32;
                    job.into_iter().for_each(|j| m.start(j));
                }
                _ => {
                    let tickets: Vec<u64> = m.jobs.keys().copied().collect();
                    if !tickets.is_empty() {
                        let t = tickets[random(tickets.len() as u32) as usize];
                        assert_eq!(q.finish(t), m.finish(t));
                    }
                }
            }
            assert_eq!(q.pending(), m.normal.len() + m.urgent.len());
            assert_eq!(q.in_flight(), m.jobs.len());
        }
        assert!(handed_out > 20_000);
    }
}
