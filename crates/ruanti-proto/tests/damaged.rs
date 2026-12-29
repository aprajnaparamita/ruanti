//! Cut off and corrupted packets must neither panic nor make us allocate much more memory than
//! the packet has bytes.
mod common;
use common::{Recording, parse_deep};
use ruanti_proto::{parse_item_defs, parse_node_defs, parse_node_metas};
use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

struct Counting;
// SAFETY: everything is passed on to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let now = NOW.fetch_add(l.size(), Relaxed) + l.size();
        PEAK.fetch_max(now, Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        NOW.fetch_sub(l.size(), Relaxed);
        unsafe { System.dealloc(p, l) }
    }
}
#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Most memory `f` had allocated at once.
fn peak(f: impl FnOnce()) -> usize {
    let before = NOW.load(Relaxed);
    PEAK.store(before, Relaxed);
    f();
    PEAK.load(Relaxed) - before
}

/// Small and repeatable is all that is asked of the randomness here.
struct Random(u64);
impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % n
    }
    /// Changes a few bytes, mostly to values that matter to lengths and flags.
    fn damage(&mut self, data: &mut [u8]) {
        for _ in 0..1 + self.below(3) {
            let i = self.below(data.len());
            data[i] = [0, 1, 0x7F, 0x80, 0xFF, self.below(256) as u8][self.below(6)];
        }
    }
}

/// Fixed part: the window of the zstd decoder, its largest output for one packet of this kind,
/// and inventory lists of empty slots. The rest may grow with the packet.
fn check(what: &str, len: usize, f: impl FnOnce()) {
    let used = peak(f);
    assert!(used < (48 << 20) + 100 * len, "{what}: {used} bytes of memory for {len}");
}

// One test, because the memory count includes all threads.
#[test]
fn no_panic_and_bounded_memory() {
    let mut random = Random(0x1234_5678_9ABC_DEF1);
    for protocol in [37, 39, 41, 46, 50, 53] {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
        let r = Recording::load(&folder.join(format!("protocol{protocol}.bin")));
        let mut seen = HashSet::new();
        for (command, payload) in &r.packets {
            if !seen.insert((*command, payload.len())) {
                continue;
            }
            let what = format!("protocol {protocol} command {command:#04x}");
            let run = |data: &[u8]| {
                check(&what, data.len(), || {
                    let _ = parse_deep(*command, data, r.protocol, r.ser_version);
                });
            };
            let step = 1 + payload.len() / 200;
            for cut in (0..payload.len()).step_by(step) {
                run(&payload[..cut]);
            }
            for _ in 0..200 {
                if !payload.is_empty() {
                    let mut data = payload.clone();
                    random.damage(&mut data);
                    run(&data);
                }
            }
            // Damage to compressed data rarely gets past the decompressor, so do it inside too.
            if protocol < 48 && matches!(command, 0x3A | 0x3D | 0x59) {
                let whole = miniz_oxide::inflate::decompress_to_vec_zlib(&payload[4..]).unwrap();
                for i in 0..3000 {
                    let mut data = whole.clone();
                    random.damage(&mut data);
                    if i % 4 == 0 {
                        data.truncate(random.below(whole.len()));
                    }
                    check(&what, data.len(), || match command {
                        0x3A => drop(parse_node_defs(&data)),
                        0x3D => drop(parse_item_defs(&data, protocol)),
                        _ => drop(parse_node_metas(&data, true)),
                    });
                }
            }
        }
    }
}
