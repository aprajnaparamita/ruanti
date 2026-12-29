//! Node textures: from Luanti texture strings to layers of array textures.
//!
//! `ruanti-tex` makes the pixels, [`TextureArrays`] gives each tile a layer, and
//! [`NodeTextures::flush`] hands the new layers to the renderer, with mipmaps if they are on.
use crate::gpu::{GpuCmd, TileLayer};
use crate::texarray::{TextureArrays, TextureFilter, mip_levels, next_mip};
use glam::UVec2;
use ruanti_mesh::{Image, TextureProvider};
use ruanti_tex::{MeshFilter, TextureSource};
use ruanti_types::{Color, TextureRef};

/// Luanti's `texture_min_size`: with bilinear or trilinear filtering, smaller textures are
/// scaled up to this so that they stay sharp.
const TEXTURE_MIN_SIZE: u32 = 192;

pub struct NodeTextures {
    arrays: TextureArrays,
    filter: TextureFilter,
    max_layers: u32,
    /// Texture strings that gave no image.
    failed: Vec<String>,
}

impl NodeTextures {
    /// `max_layers` is `GpuLimits::array_layers`.
    pub fn new(max_layers: u32, filter: TextureFilter) -> Self {
        NodeTextures {
            arrays: TextureArrays::new(max_layers),
            filter,
            max_layers,
            failed: Vec::new(),
        }
    }

    pub fn filter(&self) -> TextureFilter {
        self.filter
    }

    pub fn arrays(&self) -> &TextureArrays {
        &self.arrays
    }

    /// The texture string of a layer, as it has to be given to the texture source to get
    /// the pixels that were uploaded.
    pub fn layer_name(&self, array: u16, layer: u16) -> Option<&str> {
        self.arrays.name_of(TextureRef { array, layer })
    }

    pub fn failed(&self) -> &[String] {
        &self.failed
    }

    /// What `source` has to do to textures that go onto meshes, for a filter setting.
    pub fn mesh_filter(filter: TextureFilter) -> MeshFilter {
        MeshFilter {
            clean_transparent: filter.needs_clean_transparent(),
            min_size: (filter.bilinear || filter.trilinear).then_some(TEXTURE_MIN_SIZE),
        }
    }

    /// Forgets all textures, for new media or another filter setting. Every tile must be
    /// loaded again (build the node visuals anew), because places change.
    pub fn reset(&mut self, filter: TextureFilter, out: &mut Vec<GpuCmd>) {
        self.arrays = TextureArrays::new(self.max_layers);
        self.filter = filter;
        self.failed.clear();
        out.push(GpuCmd::ResetTiles);
    }

    /// The provider that `NodeVisuals::build` and the item meshes ask. `source` should have
    /// [`NodeTextures::mesh_filter`] set.
    pub fn provider<'a>(&'a mut self, source: &'a mut TextureSource) -> Provider<'a> {
        Provider { textures: self, source }
    }

    /// Sends the layers that were added since the last call.
    pub fn flush(&mut self, out: &mut Vec<GpuCmd>) {
        if !self.arrays.has_pending() {
            return;
        }
        let pending = self.arrays.take_pending();
        let mut totals: Vec<(u16, u32)> = Vec::new();
        let mut layers = Vec::with_capacity(pending.len());
        for layer in pending {
            if !totals.iter().any(|t| t.0 == layer.at.array) {
                let info = self.arrays.arrays()[layer.at.array as usize];
                totals.push((layer.at.array, info.layers));
            }
            let mut mips = vec![layer.rgba];
            if self.filter.mip_map {
                let mut size = layer.size;
                for _ in 1..mip_levels(layer.size) {
                    let (next, pixels) = next_mip(size, mips.last().map_or(&[][..], Vec::as_slice));
                    size = next;
                    mips.push(pixels);
                }
            }
            layers.push(TileLayer { at: layer.at, size: layer.size, mips });
        }
        out.push(GpuCmd::Tiles { layers, totals });
    }
}

/// Why a pack of files cannot be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PackFileError {
    #[error("this is not a pack of files")]
    NotAPack,
    #[error("the pack of files is cut off")]
    Truncated,
    #[error("a file name in the pack is not text")]
    Name,
}

const PACK_MAGIC: &[u8; 8] = b"ruantipk";

/// Reads several files that travel as one, such as Luanti's own images: the magic
/// `ruantipk`, the number of files, then for each its name and its contents, both with
/// their length in front. Numbers are 32 bits, big endian. `tools/build-web.sh` writes it.
pub fn read_pack(data: &[u8]) -> Result<Vec<(&str, &[u8])>, PackFileError> {
    let mut rest = data.strip_prefix(PACK_MAGIC).ok_or(PackFileError::NotAPack)?;
    let mut number = || {
        let (head, tail) = rest.split_first_chunk::<4>().ok_or(PackFileError::Truncated)?;
        rest = tail;
        Ok(u32::from_be_bytes(*head) as usize)
    };
    let count = number()?;
    // Each file takes eight bytes at least, so a damaged count cannot ask for much memory.
    let mut files = Vec::with_capacity(count.min(data.len() / 8));
    for _ in 0..count {
        let mut bytes = || {
            let length = {
                let (head, tail) = rest.split_first_chunk::<4>().ok_or(PackFileError::Truncated)?;
                rest = tail;
                u32::from_be_bytes(*head) as usize
            };
            let (head, tail) = rest.split_at_checked(length).ok_or(PackFileError::Truncated)?;
            rest = tail;
            Ok(head)
        };
        let name = std::str::from_utf8(bytes()?).map_err(|_| PackFileError::Name)?;
        files.push((name, bytes()?));
    }
    Ok(files)
}

pub struct Provider<'a> {
    textures: &'a mut NodeTextures,
    source: &'a mut TextureSource,
}

/// Nearest-neighbour copy of an image at another size, for the odd frame of an animation
/// that does not have the size of the others.
fn resized(rgba: &[u8], from: UVec2, to: UVec2) -> Vec<u8> {
    let mut out = Vec::with_capacity((to.x * to.y * 4) as usize);
    for y in 0..to.y {
        let sy = (y * from.y / to.y).min(from.y - 1);
        for x in 0..to.x {
            let sx = (x * from.x / to.x).min(from.x - 1);
            let at = ((sy * from.x + sx) * 4) as usize;
            out.extend_from_slice(&rgba[at..at + 4]);
        }
    }
    out
}

impl TextureProvider for Provider<'_> {
    fn size(&mut self, name: &str) -> Option<UVec2> {
        self.source.dimensions(name).map(UVec2::from)
    }

    fn load(&mut self, frames: &[String]) -> Option<TextureRef> {
        if let Some(at) = self.textures.arrays.find(frames) {
            return Some(at);
        }
        let images: Vec<_> = frames
            .iter()
            .map(|name| {
                let image = self.source.get(&self.source.mesh_texture_name(name));
                if image.is_none() {
                    self.textures.failed.push(name.clone());
                }
                image.filter(|i| i.width > 0 && i.height > 0)
            })
            .collect();
        // A tile without any image still needs a layer: one transparent texel. Tiles without
        // a texture would not be drawn at all, which shows as holes in the world.
        let first = images.iter().flatten().next();
        let size = first.map_or(UVec2::ONE, |i| UVec2::new(i.width, i.height));
        let blank = vec![0u8; (size.x * size.y * 4) as usize];
        let scaled: Vec<Option<Vec<u8>>> = images
            .iter()
            .map(|image| {
                let image = image.as_ref()?;
                let own = UVec2::new(image.width, image.height);
                (own != size).then(|| resized(&image.rgba, own, size))
            })
            .collect();
        let pixels: Vec<&[u8]> = images
            .iter()
            .zip(&scaled)
            .map(|(image, scaled)| match (scaled, image) {
                (Some(scaled), _) => scaled.as_slice(),
                (None, Some(image)) => image.rgba.as_slice(),
                (None, None) => blank.as_slice(),
            })
            .collect();
        self.textures.arrays.add(frames, size, &pixels)
    }

    fn image(&mut self, name: &str) -> Option<Image> {
        let image = self.source.get(name)?;
        let pixels = image.rgba.as_chunks().0.iter().map(|&[r, g, b, a]| Color::argb(a, r, g, b));
        Some(Image { size: UVec2::new(image.width, image.height), pixels: pixels.collect() })
    }

    fn average_color(&mut self, name: &str) -> Option<Color> {
        Some(self.source.average_color(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn tiles_get_layers_and_are_sent_once() {
        let mut source = TextureSource::default();
        let mut textures = NodeTextures::new(256, TextureFilter::default());
        let mut provider = textures.provider(&mut source);
        let red = provider.load(&names(&["[fill:16x16:#ff0000"])).unwrap();
        let strip = "[fill:16x32:#00ff00^[verticalframe:2:";
        let moving = provider.load(&names(&[&format!("{strip}0"), &format!("{strip}1")])).unwrap();
        let small = provider.load(&names(&["[fill:8x8:#0000ff"])).unwrap();
        assert_eq!((red.array, red.layer), (0, 0));
        assert_eq!((moving.array, moving.layer), (0, 1));
        assert_eq!((small.array, small.layer), (1, 0));
        assert_eq!(provider.load(&names(&["[fill:16x16:#ff0000"])), Some(red));
        // A string that gives no image still gets a place.
        let none = provider.load(&names(&["[noalpha"])).unwrap();
        assert_eq!(none.array, 2);
        assert_eq!(provider.size("[fill:3x5:#fff"), Some(UVec2::new(3, 5)));
        assert_eq!(textures.failed(), ["[noalpha"]);

        let mut out = Vec::new();
        textures.flush(&mut out);
        let [GpuCmd::Tiles { layers, totals }] = &out[..] else { panic!("one command") };
        assert_eq!(totals, &[(0, 3), (1, 1), (2, 1)]);
        assert_eq!(layers.len(), 5);
        assert_eq!(layers[0].mips.len(), 1);
        assert_eq!(layers[0].mips[0][..4], [255, 0, 0, 255]);
        assert_eq!(layers[4].mips[0], [0, 0, 0, 0]);
        out.clear();
        textures.flush(&mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn mipmaps_go_down_to_one_texel() {
        let mut source = TextureSource::default();
        let filter = TextureFilter { mip_map: true, ..Default::default() };
        let mut textures = NodeTextures::new(256, filter);
        textures.provider(&mut source).load(&names(&["[fill:16x4:#804020"])).unwrap();
        let mut out = Vec::new();
        textures.flush(&mut out);
        let [GpuCmd::Tiles { layers, .. }] = &out[..] else { panic!("one command") };
        let sizes: Vec<usize> = layers[0].mips.iter().map(Vec::len).collect();
        assert_eq!(sizes, [16 * 4 * 4, 8 * 2 * 4, 4 * 4, 2 * 4, 4]);
        assert_eq!(layers[0].mips[4], [128, 64, 32, 255]);
    }

    #[test]
    fn packs_of_files() {
        let pack = b"ruantipk\0\0\0\x02\0\0\0\x01a\0\0\0\x02xy\0\0\0\x05b.png\0\0\0\0";
        assert_eq!(read_pack(pack), Ok(vec![("a", &b"xy"[..]), ("b.png", &b""[..])]));
        for end in 0..pack.len() {
            let expected = if end < 8 { PackFileError::NotAPack } else { PackFileError::Truncated };
            assert_eq!(read_pack(&pack[..end]), Err(expected), "cut off at {end}");
        }
        assert_eq!(read_pack(b"ruantipk\xff\xff\xff\xff"), Err(PackFileError::Truncated));
        assert_eq!(
            read_pack(b"ruantipk\0\0\0\x01\0\0\0\x01\xff\0\0\0\0"),
            Err(PackFileError::Name)
        );
    }

    #[test]
    fn frames_of_another_size_are_scaled() {
        assert_eq!(resized(&[1, 2, 3, 4], UVec2::ONE, UVec2::new(2, 1)), [1, 2, 3, 4, 1, 2, 3, 4]);
        let two = [1, 1, 1, 1, 2, 2, 2, 2];
        assert_eq!(resized(&two, UVec2::new(2, 1), UVec2::ONE), [1, 1, 1, 1]);
        let mut source = TextureSource::default();
        let mut textures = NodeTextures::new(256, TextureFilter::default());
        let at = textures
            .provider(&mut source)
            .load(&names(&["[fill:4x4:#ff0000", "[fill:2x2:#00ff00"]))
            .unwrap();
        assert_eq!((at.array, at.layer), (0, 0));
        assert_eq!(textures.arrays().arrays()[0].layers, 2);
    }
}
