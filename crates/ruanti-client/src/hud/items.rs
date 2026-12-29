//! Pictures of items for inventory slots. An item that is a shape is drawn once, in the size
//! of the slot, and kept on a page of a texture; after that a slot is two triangles.
use super::ImageSource;
use crate::draw2d::{ItemLayer, ItemPicture, TextureInfo};
use crate::gpu::{GpuCmd, ITEM_IMAGES};
use glam::UVec2;
use ruanti_types::{Color, ItemStack, Rect};
use std::collections::{BTreeMap, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

/// Pictures that were not shown for this many frames make room for others.
const KEEP_FRAMES: u32 = 600;
/// Pages are squares of this many texels, where the graphics card allows it.
const PAGE_SIDE: u32 = 1024;
/// More pages than this are not made: 64 MB of texture.
const MAX_PAGES: usize = 16;
/// Pictures are drawn no larger than this. A slot that is larger shows its picture stretched,
/// so that a form cannot ask for a picture of any size.
const MAX_CELL: u32 = 512;

/// The size a picture for a slot is drawn in.
fn cell_for(slot: UVec2, max_texture_size: u32) -> UVec2 {
    let most = MAX_CELL.min(max_texture_size).max(1);
    let longest = slot.max_element();
    if longest <= most {
        return slot;
    }
    let shrink = |side: u32| ((u64::from(side) * u64::from(most)) / u64::from(longest)).max(1) as u32;
    UVec2::new(shrink(slot.x), shrink(slot.y))
}

/// One layer of an item's picture, as the game makes it.
#[derive(Clone, Debug, PartialEq)]
pub enum ArtLayer {
    /// A texture string, drawn over the whole slot.
    Image { texture: String, tint: Color },
    /// RGBA pixels of the slot's size, row by row from the top.
    Drawn(Vec<u8>),
}

/// How an item shows in a slot: its picture, and what lies over it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ItemArt {
    pub layers: [Option<ArtLayer>; 2],
    /// The picture moves: it is out of date when `time * 1000 / frame_ms` has changed.
    /// 0 when it stays as it is.
    pub frame_ms: u16,
}

/// A place on a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cell {
    page: usize,
    index: u32,
}

struct Page {
    cell: UVec2,
    columns: u32,
    rows: u32,
    /// Cells that were handed out before and are free again.
    free: Vec<u32>,
    /// Cells that were never handed out start here.
    fresh: u32,
    live: u32,
}

impl Page {
    fn size(&self) -> UVec2 {
        UVec2::new(self.columns, self.rows) * self.cell
    }

    fn origin(&self, index: u32) -> UVec2 {
        UVec2::new(index % self.columns, index / self.columns) * self.cell
    }

    fn take(&mut self) -> Option<u32> {
        let index = self.free.pop().or_else(|| {
            (self.fresh < self.columns * self.rows).then(|| {
                self.fresh += 1;
                self.fresh - 1
            })
        })?;
        self.live += 1;
        Some(index)
    }
}

struct Entry {
    // Two stacks could have the same hash; these tell them apart.
    name: String,
    meta: BTreeMap<String, Vec<u8>>,
    size: UVec2,
    picture: ItemPicture,
    cell: Option<Cell>,
    frame_ms: u16,
    /// Which step of its animation the picture shows.
    tick: u32,
    last_used: u32,
}

/// What a picture is made with in one frame.
pub(super) struct Easel<'a> {
    pub source: &'a mut dyn ImageSource,
    pub cmds: &'a mut Vec<GpuCmd>,
    pub frame_number: u32,
    pub max_texture_size: u32,
}

#[derive(Default)]
pub(super) struct ItemPictures {
    entries: HashMap<u64, Entry>,
    pages: Vec<Option<Page>>,
}

fn key_of(stack: &ItemStack, size: UVec2) -> u64 {
    let mut hasher = DefaultHasher::new();
    stack.name.hash(&mut hasher);
    stack.meta.hash(&mut hasher);
    size.hash(&mut hasher);
    hasher.finish()
}

fn tick_of(time: f32, frame_ms: u16) -> u32 {
    if frame_ms == 0 { 0 } else { (time.max(0.0) * 1000.0) as u32 / u32::from(frame_ms) }
}

impl ItemPictures {
    /// The picture of a stack for a slot of `size` pixels. `None` when the game cannot tell
    /// yet what the item looks like.
    pub fn picture(
        &mut self,
        stack: &ItemStack,
        size: UVec2,
        easel: &mut Easel,
    ) -> Option<ItemPicture> {
        if stack.is_empty() || stack.name.is_empty() || size.min_element() == 0 {
            return Some(ItemPicture::default());
        }
        let size = cell_for(size, easel.max_texture_size);
        let key = key_of(stack, size);
        let time = easel.source.time();
        let mut old_cell = None;
        if let Some(entry) = self.entries.get_mut(&key) {
            let same = entry.size == size && entry.name == stack.name && entry.meta == stack.meta;
            if same && entry.tick == tick_of(time, entry.frame_ms) {
                entry.last_used = easel.frame_number;
                return Some(entry.picture.clone());
            }
            // Out of date, or another stack in its place: the cell can be drawn over.
            old_cell = entry.cell;
        }
        let Some(art) = easel.source.item(stack, size) else {
            // Not known any more. What was there must not stay under this key.
            if self.entries.remove(&key).is_some() {
                self.release(old_cell);
            }
            return None;
        };
        let mut cell = None;
        let layers = art.layers.map(|layer| match layer? {
            ArtLayer::Image { texture, tint } => {
                Some(ItemLayer::Image { texture: Arc::from(texture), tint })
            }
            ArtLayer::Drawn(rgba) => {
                if rgba.len() != size.x as usize * size.y as usize * 4 || cell.is_some() {
                    return None;
                }
                let fits = |at: &Cell| {
                    let page = self.pages.get(at.page).and_then(Option::as_ref);
                    page.is_some_and(|page| page.cell == size)
                };
                let at = match old_cell.take() {
                    Some(at) if fits(&at) => at,
                    other => {
                        self.release(other);
                        self.place(size, easel)?
                    }
                };
                let page = self.pages.get(at.page)?.as_ref()?;
                let origin = page.origin(at.index);
                let id = ITEM_IMAGES + at.page as u32;
                easel.cmds.push(GpuCmd::ImagePart { id, origin, size, rgba });
                cell = Some(at);
                Some(ItemLayer::Part {
                    texture: TextureInfo { id, size: page.size() },
                    src: Rect::new(origin.as_vec2(), (origin + size).as_vec2()),
                })
            }
        });
        // The old picture had a cell and the new one has no use for it.
        self.release(old_cell);
        let picture = ItemPicture { layers };
        self.entries.insert(
            key,
            Entry {
                name: stack.name.clone(),
                meta: stack.meta.clone(),
                size,
                picture: picture.clone(),
                cell,
                frame_ms: art.frame_ms,
                tick: tick_of(time, art.frame_ms),
                last_used: easel.frame_number,
            },
        );
        Some(picture)
    }

    fn release(&mut self, cell: Option<Cell>) {
        let Some(cell) = cell else { return };
        if let Some(Some(page)) = self.pages.get_mut(cell.page) {
            page.free.push(cell.index);
            page.live = page.live.saturating_sub(1);
        }
    }

    /// A free cell for a picture of `size`, on a new page if need be.
    fn place(&mut self, size: UVec2, easel: &mut Easel) -> Option<Cell> {
        let find = |pages: &mut Vec<Option<Page>>| {
            pages.iter_mut().enumerate().find_map(|(index, page)| {
                let page = page.as_mut().filter(|p| p.cell == size)?;
                Some(Cell { page: index, index: page.take()? })
            })
        };
        if let Some(cell) = find(&mut self.pages) {
            return Some(cell);
        }
        let mut slot = self.pages.iter().position(Option::is_none);
        if slot.is_none() && self.pages.len() >= MAX_PAGES {
            // No room for another page: give up what is not on the screen right now.
            self.sweep(easel.frame_number, 1, easel.cmds);
            if let Some(cell) = find(&mut self.pages) {
                return Some(cell);
            }
            slot = self.pages.iter().position(Option::is_none);
            slot?;
        }
        let side = PAGE_SIDE.min(easel.max_texture_size);
        let fit = |cell: u32| (side / cell).max(1);
        let mut page = Page {
            cell: size,
            columns: fit(size.x),
            rows: fit(size.y),
            free: Vec::new(),
            fresh: 0,
            live: 0,
        };
        let index = page.take()?;
        let slot = slot.unwrap_or(self.pages.len());
        // Without pixels: the cells are filled one by one.
        let id = ITEM_IMAGES + slot as u32;
        easel.cmds.push(GpuCmd::Image { id, size: page.size(), rgba: Vec::new() });
        if slot == self.pages.len() {
            self.pages.push(Some(page));
        } else {
            self.pages[slot] = Some(page);
        }
        Some(Cell { page: slot, index })
    }

    /// Forgets the pictures that were not shown in the last `keep` frames, and the pages
    /// that are empty after that.
    pub fn sweep(&mut self, frame_number: u32, keep: u32, cmds: &mut Vec<GpuCmd>) {
        let mut freed = Vec::new();
        self.entries.retain(|_, entry| {
            let stays = frame_number.wrapping_sub(entry.last_used) <= keep;
            if !stays {
                freed.extend(entry.cell);
            }
            stays
        });
        for cell in freed {
            self.release(Some(cell));
        }
        for (index, slot) in self.pages.iter_mut().enumerate() {
            if slot.as_ref().is_some_and(|page| page.live == 0) {
                *slot = None;
                cmds.push(GpuCmd::DropImage { id: ITEM_IMAGES + index as u32 });
            }
        }
        while self.pages.last().is_some_and(Option::is_none) {
            self.pages.pop();
        }
    }

    /// Forgets the unused ones, as [`sweep`](Self::sweep) with the usual patience.
    pub fn tidy(&mut self, frame_number: u32, cmds: &mut Vec<GpuCmd>) {
        self.sweep(frame_number, KEEP_FRAMES, cmds);
    }

    /// Forgets everything: the items look different now, or the GPU lost its textures.
    pub fn clear(&mut self, cmds: &mut Vec<GpuCmd>) {
        self.entries.clear();
        for (index, page) in self.pages.drain(..).enumerate() {
            if page.is_some() {
                cmds.push(GpuCmd::DropImage { id: ITEM_IMAGES + index as u32 });
            }
        }
    }

    #[cfg(test)]
    pub fn counts(&self) -> (usize, usize) {
        (self.entries.len(), self.pages.iter().flatten().count())
    }
}

