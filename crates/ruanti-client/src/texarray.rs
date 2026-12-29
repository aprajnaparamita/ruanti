//! Array textures for node tiles: which image sits in which layer.
//!
//! All images of one size share an array texture, so that blocks need one texture binding and
//! one draw call no matter how many different nodes they hold. The frames of an animated tile
//! take consecutive layers. WebGL limits the layers of one array (at least 256, often 2048),
//! so a size can have several arrays; a mesh buffer names its array, and the layer is in each
//! vertex.
//!
//! Nothing here touches the GPU: [`TextureArrays`] hands out places and queues the pixels, the
//! renderer creates the textures and uploads.
use glam::UVec2;
use ruanti_types::TextureRef;
use std::collections::HashMap;

/// How node textures are sampled. The defaults are Luanti's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextureFilter {
    /// Luanti's `mip_map`.
    pub mip_map: bool,
    /// Luanti's `bilinear_filter`: smooth between texels when a texture is drawn smaller.
    /// Magnified textures stay sharp in any case.
    pub bilinear: bool,
    /// Luanti's `trilinear_filter`: also smooth between mipmap levels.
    pub trilinear: bool,
}

impl TextureFilter {
    /// Luanti cleans the colour of transparent texels when any filter can blend them into
    /// their neighbours.
    pub fn needs_clean_transparent(&self) -> bool {
        self.mip_map || self.bilinear || self.trilinear
    }
}

/// One array texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArrayInfo {
    pub size: UVec2,
    /// Layers handed out so far.
    pub layers: u32,
}

/// Pixels waiting for upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerData {
    pub at: TextureRef,
    pub size: UVec2,
    /// RGBA, row by row from the top.
    pub rgba: Vec<u8>,
}

#[derive(Debug)]
pub struct TextureArrays {
    max_layers: u32,
    arrays: Vec<ArrayInfo>,
    /// Arrays of a size, the one with room last.
    by_size: HashMap<UVec2, Vec<u16>>,
    /// The same list of frames always gets the same place.
    known: HashMap<Vec<String>, TextureRef>,
    /// The texture string of every layer, by array: item pictures are drawn without the
    /// GPU and ask the texture source for the pixels again.
    names: Vec<Vec<String>>,
    pending: Vec<LayerData>,
}

impl TextureArrays {
    /// `max_layers` is the GPU's limit for the layers of one array texture.
    pub fn new(max_layers: u32) -> Self {
        TextureArrays {
            max_layers: max_layers.clamp(1, 1 << 16),
            arrays: Vec::new(),
            by_size: HashMap::new(),
            known: HashMap::new(),
            names: Vec::new(),
            pending: Vec::new(),
        }
    }

    /// The texture string that was put on a layer.
    pub fn name_of(&self, at: TextureRef) -> Option<&str> {
        Some(self.names.get(at.array as usize)?.get(at.layer as usize)?.as_str())
    }

    pub fn arrays(&self) -> &[ArrayInfo] {
        &self.arrays
    }

    /// The place of a list of frames that was added before.
    pub fn find(&self, names: &[String]) -> Option<TextureRef> {
        self.known.get(names).copied()
    }

    /// Puts the frames of one tile on consecutive layers of one array and returns the first.
    /// `names` identifies the tile: asked again, it gets the same place and `frames` is not
    /// looked at. All frames must have `size`, with 4 bytes per pixel; otherwise, and when
    /// there is no room left at all, the answer is `None`.
    pub fn add(&mut self, names: &[String], size: UVec2, frames: &[&[u8]]) -> Option<TextureRef> {
        if let Some(&at) = self.known.get(names) {
            return Some(at);
        }
        let count = frames.len() as u32;
        let bytes = size.x as usize * size.y as usize * 4;
        if count == 0 || count > self.max_layers || bytes == 0 {
            return None;
        }
        if frames.iter().any(|f| f.len() != bytes) {
            return None;
        }
        let ids = self.by_size.entry(size).or_default();
        let array = match ids.last().copied() {
            Some(id) if self.arrays[id as usize].layers + count <= self.max_layers => id,
            _ => {
                let id = u16::try_from(self.arrays.len()).ok()?;
                self.arrays.push(ArrayInfo { size, layers: 0 });
                self.names.push(Vec::new());
                ids.push(id);
                id
            }
        };
        // One name per layer, whatever the caller's list is like.
        let layer_names = (0..frames.len()).map(|i| names.get(i).cloned().unwrap_or_default());
        self.names[array as usize].extend(layer_names);
        let info = &mut self.arrays[array as usize];
        let first = info.layers;
        info.layers += count;
        let at = TextureRef { array, layer: first as u16 };
        for (i, frame) in frames.iter().enumerate() {
            self.pending.push(LayerData {
                at: TextureRef { array, layer: (first + i as u32) as u16 },
                size,
                rgba: frame.to_vec(),
            });
        }
        self.known.insert(names.to_vec(), at);
        Some(at)
    }

    /// Whether pixels wait for upload.
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Hands over the pixels that were added since the last call.
    pub fn take_pending(&mut self) -> Vec<LayerData> {
        std::mem::take(&mut self.pending)
    }
}

/// Number of mipmap levels down to one texel.
pub fn mip_levels(size: UVec2) -> u32 {
    32 - size.x.max(size.y).max(1).leading_zeros()
}

/// The next smaller level: each texel is the mean of the up to four texels it covers, which is
/// what `glGenerateMipmap` does and so what Luanti shows. Returns the new size and pixels.
pub fn next_mip(size: UVec2, rgba: &[u8]) -> (UVec2, Vec<u8>) {
    let (w, h) = (size.x as usize, size.y as usize);
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let mut out = vec![0u8; nw * nh * 4];
    if rgba.len() < w * h * 4 {
        return (UVec2::new(nw as u32, nh as u32), out);
    }
    for y in 0..nh {
        // An odd size leaves the last row or column out, as GL does.
        let y0 = (y * 2).min(h - 1);
        let y1 = (y * 2 + 1).min(h - 1);
        for x in 0..nw {
            let x0 = (x * 2).min(w - 1);
            let x1 = (x * 2 + 1).min(w - 1);
            for c in 0..4 {
                let sum = rgba[(y0 * w + x0) * 4 + c] as u32
                    + rgba[(y0 * w + x1) * 4 + c] as u32
                    + rgba[(y1 * w + x0) * 4 + c] as u32
                    + rgba[(y1 * w + x1) * 4 + c] as u32;
                out[(y * nw + x) * 4 + c] = ((sum + 2) / 4) as u8;
            }
        }
    }
    (UVec2::new(nw as u32, nh as u32), out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn layers_by_size() {
        let mut t = TextureArrays::new(4);
        let px16 = vec![7u8; 16 * 16 * 4];
        let px32 = vec![9u8; 32 * 32 * 4];
        let s16 = UVec2::splat(16);
        let a = t.add(&names(&["a.png"]), s16, &[&px16]).unwrap();
        let b = t.add(&names(&["b.png^[verticalframe:2:0", "b.png^[verticalframe:2:1"]), s16, &[&px16, &px16]).unwrap();
        let c = t.add(&names(&["c.png"]), UVec2::splat(32), &[&px32]).unwrap();
        assert_eq!(a, TextureRef { array: 0, layer: 0 });
        assert_eq!(b, TextureRef { array: 0, layer: 1 });
        assert_eq!(c, TextureRef { array: 1, layer: 0 });
        // The same tile again: same place, nothing new to upload.
        assert_eq!(t.add(&names(&["a.png"]), s16, &[&px16]), Some(a));
        assert_eq!(t.find(&names(&["c.png"])), Some(c));
        // Two frames do not fit in the one layer that is left: a second array of that size.
        let d = t.add(&names(&["d1", "d2"]), s16, &[&px16, &px16]).unwrap();
        assert_eq!(d, TextureRef { array: 2, layer: 0 });
        assert_eq!(t.arrays()[0], ArrayInfo { size: s16, layers: 3 });
        assert_eq!(t.arrays()[2], ArrayInfo { size: s16, layers: 2 });
        let pending = t.take_pending();
        assert_eq!(pending.len(), 6);
        assert_eq!(pending[2].at, TextureRef { array: 0, layer: 2 });
        assert_eq!(pending[5].at, TextureRef { array: 2, layer: 1 });
        assert!(!t.has_pending());
    }

    #[test]
    fn rejects_bad_frames() {
        let mut t = TextureArrays::new(4);
        let px = vec![0u8; 16 * 16 * 4];
        assert_eq!(t.add(&names(&["x"]), UVec2::splat(16), &[]), None);
        assert_eq!(t.add(&names(&["x"]), UVec2::splat(8), &[&px]), None);
        assert_eq!(t.add(&names(&["x"]), UVec2::ZERO, &[&[]]), None);
        let five: Vec<&[u8]> = vec![&px; 5];
        assert_eq!(t.add(&names(&["x"]), UVec2::splat(16), &five), None);
        assert!(t.arrays().is_empty());
    }

    #[test]
    fn mips() {
        assert_eq!(mip_levels(UVec2::new(16, 16)), 5);
        assert_eq!(mip_levels(UVec2::new(16, 64)), 7);
        assert_eq!(mip_levels(UVec2::new(1, 1)), 1);
        assert_eq!(mip_levels(UVec2::new(3, 5)), 3);
        // 2x2 to one texel: the mean, rounded.
        let px = [0, 0, 0, 255, 255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 2, 255];
        let (size, out) = next_mip(UVec2::splat(2), &px);
        assert_eq!(size, UVec2::ONE);
        assert_eq!(out, [64, 64, 1, 255]);
        // A strip keeps its long side.
        let strip = vec![100u8; 4 * 4];
        let (size, out) = next_mip(UVec2::new(4, 1), &strip);
        assert_eq!(size, UVec2::new(2, 1));
        assert_eq!(out, vec![100u8; 2 * 4]);
        // Too little data gives black instead of a panic.
        let (size, out) = next_mip(UVec2::splat(4), &[1, 2, 3]);
        assert_eq!((size, out.len()), (UVec2::splat(2), 16));
    }
}
