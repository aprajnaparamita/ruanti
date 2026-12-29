//! Shared vertex buffers for block meshes: which block sits where, and what to draw.
//!
//! A draw call is expensive on WebGL, a triangle is cheap. So the meshes of all blocks of a
//! region that share render state live in one *page*: a vertex buffer of at most 65536 vertices
//! and an index buffer, both on the GPU. Blocks come and go, so a page is managed like a heap,
//! with a free list for each of its two buffers. Neighbouring blocks tend to sit next to each
//! other in a page, and whatever is visible and adjacent goes out as one draw call.
//!
//! Nothing here touches the GPU. [`Pages`] decides and says what has to happen as [`PageOp`]s;
//! [`build_plan`] turns a list of visible blocks into draw calls.
use glam::{I16Vec3, Vec3};
use ruanti_worker::pack::{Pass, PartKey, VERTEX_SIZE};
use std::collections::HashMap;

/// A 16 bit index reaches this many vertices.
pub const MAX_PAGE_VERTICES: u32 = 1 << 16;
/// Smallest vertex buffer. Many regions hold only a few faces.
const MIN_PAGE_VERTICES: u32 = 2048;

/// Free ranges of a buffer, sorted by position, never touching each other.
#[derive(Clone, Debug, Default)]
struct FreeList {
    ranges: Vec<(u32, u32)>,
    capacity: u32,
}

impl FreeList {
    fn new(capacity: u32) -> Self {
        FreeList { ranges: vec![(0, capacity)], capacity }
    }

    /// First fit: blocks that arrive together end up next to each other.
    fn alloc(&mut self, len: u32) -> Option<u32> {
        let i = self.ranges.iter().position(|&(_, free)| free >= len)?;
        let (start, free) = self.ranges[i];
        if free == len {
            self.ranges.remove(i);
        } else {
            self.ranges[i] = (start + len, free - len);
        }
        Some(start)
    }

    fn free(&mut self, start: u32, len: u32) {
        if len == 0 {
            return;
        }
        let i = self.ranges.partition_point(|&(s, _)| s < start);
        let joins_prev = i > 0 && self.ranges[i - 1].0 + self.ranges[i - 1].1 == start;
        let joins_next = i < self.ranges.len() && start + len == self.ranges[i].0;
        match (joins_prev, joins_next) {
            (true, true) => {
                self.ranges[i - 1].1 += len + self.ranges[i].1;
                self.ranges.remove(i);
            }
            (true, false) => self.ranges[i - 1].1 += len,
            (false, true) => self.ranges[i] = (start, len + self.ranges[i].1),
            (false, false) => self.ranges.insert(i, (start, len)),
        }
    }

    fn grow(&mut self, capacity: u32) {
        if capacity > self.capacity {
            let (start, len) = (self.capacity, capacity - self.capacity);
            self.capacity = capacity;
            self.free(start, len);
        }
    }

    /// Largest block that fits after growing to `capacity`.
    fn fits_after_grow(&self, len: u32, capacity: u32) -> bool {
        let tail = match self.ranges.last() {
            Some(&(start, free)) if start + free == self.capacity => free,
            _ => 0,
        };
        self.ranges.iter().any(|&(_, free)| free >= len)
            || tail + capacity.saturating_sub(self.capacity) >= len
    }

    fn is_empty(&self) -> bool {
        self.ranges.len() == 1 && self.ranges[0] == (0, self.capacity)
    }

    /// What is in use, as `(start, length)`.
    fn used(&self) -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        let mut at = 0;
        for &(start, len) in &self.ranges {
            if start > at {
                out.push((at, start - at));
            }
            at = start + len;
        }
        if at < self.capacity {
            out.push((at, self.capacity - at));
        }
        out
    }
}

/// Where one part of a block's mesh lies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub page: u32,
    /// In vertices. Indices of the part must have this added.
    pub vertex_start: u32,
    pub vertex_count: u32,
    /// In indices.
    pub index_start: u32,
    pub index_count: u32,
}

impl Slot {
    /// Index slots taken: counts are kept even, so that byte ranges are multiples of four,
    /// which buffer writes need.
    fn index_slots(&self) -> u32 {
        self.index_count.next_multiple_of(2)
    }
}

/// What the GPU side has to do, in this order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageOp {
    /// Make the two buffers of a new page. Sizes in vertices and indices.
    Create { page: u32, region: I16Vec3, key: PartKey, vertices: u32, indices: u32 },
    /// Replace the buffers by larger ones and copy the listed ranges `(start, length)` to the
    /// same place. Only ranges in use are listed: a write that is still queued for a hole
    /// must not be overwritten by a copy of old bytes.
    Grow {
        page: u32,
        vertices: u32,
        indices: u32,
        vertex_ranges: Vec<(u32, u32)>,
        index_ranges: Vec<(u32, u32)>,
    },
    /// Overwrite a range of the index buffer with zeros. A draw call may run over a part
    /// that was given up, and must find triangles without area there, not old ones.
    Clear { page: u32, index_start: u32, index_count: u32 },
    Destroy { page: u32 },
}

#[derive(Clone, Debug)]
pub struct PageInfo {
    pub region: I16Vec3,
    pub key: PartKey,
    vertices: FreeList,
    indices: FreeList,
}

impl PageInfo {
    pub fn vertex_capacity(&self) -> u32 {
        self.vertices.capacity
    }

    pub fn index_capacity(&self) -> u32 {
        self.indices.capacity
    }
}

/// All pages.
#[derive(Debug, Default)]
pub struct Pages {
    pages: Vec<Option<PageInfo>>,
    free_ids: Vec<u32>,
    by_key: HashMap<(I16Vec3, PartKey), Vec<u32>>,
    /// Pages that may have become empty.
    maybe_empty: Vec<u32>,
    /// What the buffers of all pages take on the GPU.
    bytes: u64,
}

fn buffer_bytes(vertices: u32, indices: u32) -> u64 {
    u64::from(vertices) * VERTEX_SIZE as u64 + u64::from(indices) * 2
}

impl Pages {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, page: u32) -> Option<&PageInfo> {
        self.pages.get(page as usize)?.as_ref()
    }

    /// Number of pages alive.
    pub fn len(&self) -> usize {
        self.pages.iter().flatten().count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Bytes of GPU memory that the buffers of all pages take, used or not.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Highest page id ever used plus one.
    pub fn id_limit(&self) -> u32 {
        self.pages.len() as u32
    }

    pub fn iter(&self) -> impl Iterator<Item = (u32, &PageInfo)> {
        self.pages.iter().enumerate().filter_map(|(i, p)| Some((i as u32, p.as_ref()?)))
    }

    /// Finds room for a part with `vertices` vertices (at most [`MAX_PAGE_VERTICES`], more
    /// gives `None`) and `indices` indices.
    pub fn alloc(
        &mut self,
        region: I16Vec3,
        key: PartKey,
        vertices: u32,
        indices: u32,
        ops: &mut Vec<PageOp>,
    ) -> Option<Slot> {
        if vertices == 0 || vertices > MAX_PAGE_VERTICES || indices == 0 {
            return None;
        }
        let index_slots = indices.next_multiple_of(2);
        let ids = self.by_key.entry((region, key)).or_default();

        // A page that has room as it is.
        for &id in ids.iter() {
            let Some(page) = self.pages[id as usize].as_mut() else {
                continue;
            };
            if page.vertices.ranges.iter().any(|r| r.1 >= vertices)
                && page.indices.ranges.iter().any(|r| r.1 >= index_slots)
            {
                return Self::take(page, id, vertices, indices);
            }
        }

        // A page that has room once it has grown.
        for &id in ids.iter() {
            let Some(page) = self.pages[id as usize].as_mut() else {
                continue;
            };
            let mut vcap = page.vertices.capacity;
            while vcap < MAX_PAGE_VERTICES && !page.vertices.fits_after_grow(vertices, vcap) {
                vcap = (vcap * 2).min(MAX_PAGE_VERTICES);
            }
            if !page.vertices.fits_after_grow(vertices, vcap) {
                continue;
            }
            let mut icap = page.indices.capacity;
            while !page.indices.fits_after_grow(index_slots, icap) {
                icap = icap.saturating_mul(2);
            }
            let op = PageOp::Grow {
                page: id,
                vertices: vcap,
                indices: icap,
                vertex_ranges: page.vertices.used(),
                index_ranges: page.indices.used(),
            };
            self.bytes += buffer_bytes(vcap, icap);
            self.bytes -= buffer_bytes(page.vertices.capacity, page.indices.capacity);
            page.vertices.grow(vcap);
            page.indices.grow(icap);
            ops.push(op);
            return Self::take(page, id, vertices, indices);
        }

        // A new page.
        let vcap = vertices.next_power_of_two().clamp(MIN_PAGE_VERTICES, MAX_PAGE_VERTICES);
        // Node meshes are quads: six indices for four vertices.
        let icap = (vcap / 2 * 3).max(index_slots.next_power_of_two());
        let id = match self.free_ids.pop() {
            Some(id) => id,
            None => {
                self.pages.push(None);
                self.pages.len() as u32 - 1
            }
        };
        let page = self.pages[id as usize].insert(PageInfo {
            region,
            key,
            vertices: FreeList::new(vcap),
            indices: FreeList::new(icap),
        });
        ids.push(id);
        self.bytes += buffer_bytes(vcap, icap);
        ops.push(PageOp::Create { page: id, region, key, vertices: vcap, indices: icap });
        Self::take(page, id, vertices, indices)
    }

    fn take(page: &mut PageInfo, id: u32, vertices: u32, indices: u32) -> Option<Slot> {
        let vertex_start = page.vertices.alloc(vertices)?;
        let Some(index_start) = page.indices.alloc(indices.next_multiple_of(2)) else {
            page.vertices.free(vertex_start, vertices);
            return None;
        };
        Some(Slot {
            page: id,
            vertex_start,
            vertex_count: vertices,
            index_start,
            index_count: indices,
        })
    }

    /// Gives a slot back. The page stays until [`Pages::collect_empty`], because a block that
    /// is meshed again frees its slot and takes a new one right away.
    pub fn free(&mut self, slot: Slot, ops: &mut Vec<PageOp>) {
        let Some(Some(page)) = self.pages.get_mut(slot.page as usize) else {
            return;
        };
        page.vertices.free(slot.vertex_start, slot.vertex_count);
        page.indices.free(slot.index_start, slot.index_slots());
        ops.push(PageOp::Clear {
            page: slot.page,
            index_start: slot.index_start,
            index_count: slot.index_slots(),
        });
        if page.vertices.is_empty() {
            self.maybe_empty.push(slot.page);
        }
    }

    /// Drops the pages that have nothing left in them. Call once after a batch of changes.
    pub fn collect_empty(&mut self, ops: &mut Vec<PageOp>) {
        let mut ids = std::mem::take(&mut self.maybe_empty);
        ids.sort_unstable();
        ids.dedup();
        for id in ids {
            let Some(slot) = self.pages.get_mut(id as usize) else {
                continue;
            };
            let Some(page) = slot.as_ref() else {
                continue;
            };
            if !page.vertices.is_empty() {
                continue;
            }
            let at = (page.region, page.key);
            self.bytes -= buffer_bytes(page.vertices.capacity, page.indices.capacity);
            *slot = None;
            if let Some(list) = self.by_key.get_mut(&at) {
                list.retain(|&p| p != id);
                if list.is_empty() {
                    self.by_key.remove(&at);
                }
            }
            self.free_ids.push(id);
            ops.push(PageOp::Destroy { page: id });
        }
    }
}

/// One draw call: a range of a page's index buffer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawRun {
    pub page: u32,
    pub index_start: u32,
    pub index_count: u32,
    /// Sphere around everything in the run, BS units relative to the page's region. The
    /// renderer skips runs that are outside the view.
    pub center: Vec3,
    pub radius: f32,
}

/// The draw calls for one list of visible blocks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DrawPlan {
    /// Everything that writes depth, grouped by render state and then by page.
    pub solid: Vec<DrawRun>,
    /// Blended parts, far to near.
    pub blend: Vec<DrawRun>,
}

/// The parts of one visible block.
#[derive(Clone, Copy, Debug)]
pub struct VisibleBlock<'a> {
    pub slots: &'a [Slot],
    /// Bounding sphere, BS units relative to the block's region.
    pub center: Vec3,
    pub radius: f32,
}

/// Two visible parts with fewer indices than this between them are drawn in one go; the
/// hidden triangles in between cost less than another draw call.
const MAX_GAP: u32 = 1536;

fn merge_spheres(a: (Vec3, f32), b: (Vec3, f32)) -> (Vec3, f32) {
    let d = b.0 - a.0;
    let dist = d.length();
    if dist + b.1 <= a.1 {
        return a;
    }
    if dist + a.1 <= b.1 {
        return b;
    }
    let radius = (dist + a.1 + b.1) * 0.5;
    (a.0 + d * ((radius - a.1) / dist), radius)
}

/// Scratch space of [`build_plan`], kept between calls.
#[derive(Default)]
pub struct PlanScratch {
    solid: Vec<DrawRun>,
}

/// Makes the draw calls for `visible`, which is ordered far to near. `pages` tells the
/// render state of each page.
pub fn build_plan<'a>(
    visible: impl Iterator<Item = VisibleBlock<'a>>,
    pages: &Pages,
    scratch: &mut PlanScratch,
    plan: &mut DrawPlan,
) {
    plan.solid.clear();
    plan.blend.clear();
    let solid = &mut scratch.solid;
    solid.clear();

    for block in visible {
        for slot in block.slots {
            let Some(page) = pages.get(slot.page) else {
                continue;
            };
            let run = DrawRun {
                page: slot.page,
                index_start: slot.index_start,
                index_count: slot.index_count,
                center: block.center,
                radius: block.radius,
            };
            if page.key.pass == Pass::Blend {
                // Order matters here, so only neighbours in the list that are also
                // neighbours in the buffer can share a call.
                match plan.blend.last_mut() {
                    Some(last)
                        if last.page == run.page
                            && last.index_start + last.index_count.next_multiple_of(2)
                                == run.index_start =>
                    {
                        last.index_count = run.index_start + run.index_count - last.index_start;
                        (last.center, last.radius) =
                            merge_spheres((last.center, last.radius), (run.center, run.radius));
                    }
                    _ => plan.blend.push(run),
                }
            } else {
                solid.push(run);
            }
        }
    }

    // Solid parts do not care about order: sort them by state, page and position in the
    // buffer, then join what is adjacent.
    solid.sort_unstable_by_key(|r| {
        let key = pages.get(r.page).map(|p| p.key);
        (key, r.page, r.index_start)
    });
    for run in solid.drain(..) {
        match plan.solid.last_mut() {
            Some(last)
                if last.page == run.page
                    && run.index_start - (last.index_start + last.index_count) <= MAX_GAP =>
            {
                last.index_count = run.index_start + run.index_count - last.index_start;
                (last.center, last.radius) =
                    merge_spheres((last.center, last.radius), (run.center, run.radius));
            }
            _ => plan.solid.push(run),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(pass: Pass) -> PartKey {
        PartKey {
            pass,
            array: 0,
            backface_culling: true,
            polygon_offset: false,
            clamp_u: false,
            clamp_v: false,
            crack: 0,
        }
    }

    #[test]
    fn free_list_joins_neighbours() {
        let mut f = FreeList::new(100);
        let a = f.alloc(10).unwrap();
        let b = f.alloc(20).unwrap();
        let c = f.alloc(30).unwrap();
        assert_eq!((a, b, c), (0, 10, 30));
        assert_eq!(f.used(), [(0, 60)]);
        f.free(b, 20);
        assert_eq!(f.used(), [(0, 10), (30, 30)]);
        assert_eq!(f.alloc(25), Some(60));
        assert_eq!(f.alloc(20), Some(10));
        f.free(a, 10);
        f.free(10, 20);
        f.free(c, 30);
        f.free(60, 25);
        assert!(f.is_empty());
        assert_eq!(f.alloc(101), None);
        f.grow(200);
        assert_eq!(f.alloc(150), Some(0));
    }

    #[test]
    fn pages_fill_grow_and_split() {
        let mut pages = Pages::new();
        let mut ops = Vec::new();
        let region = I16Vec3::new(1, 2, 3);
        let a = pages.alloc(region, key(Pass::Opaque), 1000, 1500, &mut ops).unwrap();
        assert_eq!(
            ops,
            [PageOp::Create {
                page: 0,
                region,
                key: key(Pass::Opaque),
                vertices: 2048,
                indices: 3072
            }]
        );
        assert_eq!((a.page, a.vertex_start, a.index_start), (0, 0, 0));
        ops.clear();

        // Fits next to it.
        let b = pages.alloc(region, key(Pass::Opaque), 1000, 1501, &mut ops).unwrap();
        assert!(ops.is_empty());
        assert_eq!((b.page, b.vertex_start, b.index_start), (0, 1000, 1500));

        // Does not fit: the page grows, and what is in use is copied.
        let c = pages.alloc(region, key(Pass::Opaque), 3000, 4500, &mut ops).unwrap();
        assert_eq!(
            ops,
            [PageOp::Grow {
                page: 0,
                vertices: 8192,
                indices: 12288,
                vertex_ranges: vec![(0, 2000)],
                index_ranges: vec![(0, 3002)],
            }]
        );
        assert_eq!((c.page, c.vertex_start, c.index_start), (0, 2000, 3002));
        ops.clear();

        // Another state or region gets its own page.
        let d = pages.alloc(region, key(Pass::Clip), 10, 15, &mut ops).unwrap();
        let e = pages.alloc(I16Vec3::ZERO, key(Pass::Opaque), 10, 15, &mut ops).unwrap();
        assert_eq!((d.page, e.page), (1, 2));
        ops.clear();

        // A full page is followed by a second one.
        let big = pages.alloc(region, key(Pass::Opaque), 65000, 6, &mut ops).unwrap();
        assert_eq!(big.page, 3);
        assert_eq!(pages.len(), 4);
        assert_eq!(pages.alloc(region, key(Pass::Opaque), 65537, 6, &mut ops), None);
        // The count of bytes follows pages that are made and pages that grow.
        let sum: u64 = pages
            .iter()
            .map(|(_, p)| buffer_bytes(p.vertex_capacity(), p.index_capacity()))
            .sum();
        assert_eq!(pages.bytes(), sum);
        assert!(sum > 0);
    }

    #[test]
    fn empty_pages_go_away_late() {
        let mut pages = Pages::new();
        let mut ops = Vec::new();
        let a = pages.alloc(I16Vec3::ZERO, key(Pass::Opaque), 100, 150, &mut ops).unwrap();
        ops.clear();
        // A block that is meshed again: free, then take.
        pages.free(a, &mut ops);
        let b = pages.alloc(I16Vec3::ZERO, key(Pass::Opaque), 120, 180, &mut ops).unwrap();
        pages.collect_empty(&mut ops);
        let clear = |index_count| PageOp::Clear { page: 0, index_start: 0, index_count };
        assert_eq!(ops, [clear(150)], "the page was reused, not rebuilt");
        assert_eq!(b.page, 0);
        ops.clear();
        pages.free(b, &mut ops);
        pages.collect_empty(&mut ops);
        assert_eq!(ops, [clear(180), PageOp::Destroy { page: 0 }]);
        assert!(pages.is_empty());
        assert_eq!(pages.bytes(), 0);
        ops.clear();
        // The id is used again.
        let c = pages.alloc(I16Vec3::ONE, key(Pass::Clip), 1, 3, &mut ops).unwrap();
        assert_eq!(c.page, 0);
    }

    #[test]
    fn plan_joins_neighbours() {
        let mut pages = Pages::new();
        let mut ops = Vec::new();
        let r = I16Vec3::ZERO;
        let slots: Vec<Slot> = (0..4)
            .map(|_| pages.alloc(r, key(Pass::Opaque), 400, 600, &mut ops).unwrap())
            .collect();
        let water: Vec<Slot> = (0..3)
            .map(|_| pages.alloc(r, key(Pass::Blend), 40, 60, &mut ops).unwrap())
            .collect();
        // A large part, so that leaving it out is worth a second call.
        let _large = pages.alloc(r, key(Pass::Opaque), 4000, 6000, &mut ops).unwrap();
        let last = pages.alloc(r, key(Pass::Opaque), 400, 600, &mut ops).unwrap();

        let block = |slots: &'static [Slot], x: f32| VisibleBlock {
            slots,
            center: Vec3::new(x, 0.0, 0.0),
            radius: 100.0,
        };
        let leak = |v: Vec<Slot>| -> &'static [Slot] { Box::leak(v.into_boxed_slice()) };
        // Far to near; block 1 is hidden, the large block too.
        let visible = vec![
            block(leak(vec![slots[3], water[2]]), 480.0),
            block(leak(vec![slots[2], water[0]]), 320.0),
            block(leak(vec![slots[0], water[1]]), 0.0),
            block(leak(vec![last]), 640.0),
        ];
        let mut plan = DrawPlan::default();
        build_plan(visible.into_iter(), &pages, &mut PlanScratch::default(), &mut plan);

        // Blocks 0, 2 and 3 go out together: the hole left by block 1 is small. The last one
        // lies behind the large hidden part and gets its own call.
        assert_eq!(plan.solid.len(), 2);
        assert_eq!((plan.solid[0].index_start, plan.solid[0].index_count), (0, 2400));
        assert_eq!((plan.solid[1].index_start, plan.solid[1].index_count), (8400, 600));
        // The joined sphere holds all three.
        let s = plan.solid[0];
        for x in [0.0, 320.0, 480.0] {
            assert!((Vec3::new(x, 0.0, 0.0) - s.center).length() + 100.0 <= s.radius + 1e-3);
        }
        // Blended parts keep their order: 2, then 0 and 1 which are adjacent in the buffer.
        assert_eq!(plan.blend.len(), 2);
        assert_eq!((plan.blend[0].index_start, plan.blend[0].index_count), (120, 60));
        assert_eq!((plan.blend[1].index_start, plan.blend[1].index_count), (0, 120));
    }

    #[test]
    fn odd_index_counts_stay_aligned() {
        let mut pages = Pages::new();
        let mut ops = Vec::new();
        let a = pages.alloc(I16Vec3::ZERO, key(Pass::Opaque), 3, 3, &mut ops).unwrap();
        let b = pages.alloc(I16Vec3::ZERO, key(Pass::Opaque), 3, 3, &mut ops).unwrap();
        assert_eq!((a.index_start, b.index_start), (0, 4));
        pages.free(a, &mut ops);
        pages.free(b, &mut ops);
        pages.collect_empty(&mut ops);
        assert!(pages.is_empty());
    }
}
