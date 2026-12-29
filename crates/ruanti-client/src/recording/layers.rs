//! A texture provider without a GPU.
use glam::UVec2;
use ruanti_mesh::{Image, TextureProvider};
use ruanti_tex::TextureSource;
use ruanti_types::{Color, TextureRef};
use std::collections::HashMap;

/// Layers that fit into one array, because [`TextureRef::layer`] has 16 bits.
const MAX_LAYERS: usize = 1 << 16;

/// An array texture: all its layers have one size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayerArray {
    pub size: UVec2,
    /// How many layers are in use.
    pub layers: usize,
}

/// Builds every texture a game asks for and gives it a place, but keeps none: this counts how
/// many layers of which size a renderer needs, and stands in for one in tests.
///
/// There is one array per image size. The frames of an animation lie on consecutive layers.
/// An image that cannot be made counts as a single pixel, because tiles without a texture would
/// not be drawn at all.
pub struct LayerCounter<'a> {
    textures: &'a mut TextureSource,
    arrays: Vec<LayerArray>,
    places: HashMap<Vec<String>, TextureRef>,
    failed: Vec<String>,
}

impl<'a> LayerCounter<'a> {
    pub fn new(textures: &'a mut TextureSource) -> Self {
        LayerCounter { textures, arrays: Vec::new(), places: HashMap::new(), failed: Vec::new() }
    }

    /// By [`TextureRef::array`].
    pub fn arrays(&self) -> &[LayerArray] {
        &self.arrays
    }

    /// How many different textures there are. An animation counts as one.
    pub fn textures(&self) -> usize {
        self.places.len()
    }

    /// Texture strings that gave no image. Files that are missing are not among them: the
    /// texture source has a dummy for those, and mentions them in the log.
    pub fn failed(&self) -> &[String] {
        &self.failed
    }

    fn place(&mut self, size: UVec2, count: usize) -> TextureRef {
        let fits = |a: &LayerArray| a.size == size && a.layers + count <= MAX_LAYERS;
        let array = self.arrays.iter().position(fits).unwrap_or_else(|| {
            self.arrays.push(LayerArray { size, layers: 0 });
            self.arrays.len() - 1
        });
        let layer = self.arrays[array].layers;
        self.arrays[array].layers += count;
        match (array.try_into(), layer.try_into()) {
            (Ok(array), Ok(layer)) => TextureRef { array, layer },
            // Tens of thousands of different sizes. Any picture will do.
            _ => TextureRef::default(),
        }
    }
}

impl TextureProvider for LayerCounter<'_> {
    fn size(&mut self, name: &str) -> Option<UVec2> {
        self.textures.dimensions(name).map(UVec2::from)
    }

    fn load(&mut self, frames: &[String]) -> Option<TextureRef> {
        if let Some(place) = self.places.get(frames) {
            return Some(*place);
        }
        let mut size = None;
        for name in frames {
            match self.size(name) {
                Some(s) => size = size.or(Some(s)),
                None => self.failed.push(name.clone()),
            }
        }
        let place = self.place(size.unwrap_or(UVec2::ONE), frames.len());
        self.places.insert(frames.to_vec(), place);
        Some(place)
    }

    fn image(&mut self, name: &str) -> Option<Image> {
        let image = self.textures.get(name)?;
        let pixels = image.rgba.as_chunks().0.iter().map(|&[r, g, b, a]| Color::argb(a, r, g, b));
        Some(Image { size: UVec2::new(image.width, image.height), pixels: pixels.collect() })
    }

    fn average_color(&mut self, name: &str) -> Option<Color> {
        Some(self.textures.average_color(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn places() {
        let mut source = TextureSource::default();
        let mut c = LayerCounter::new(&mut source);
        let mut load = |names: &[&str]| {
            let place = c.load(&frames(names)).unwrap();
            (place.array, place.layer)
        };
        let still = "[fill:16x16:red";
        let strip = "[fill:16x48:blue^[verticalframe:3:";
        let moving = [0, 1, 2].map(|i| format!("{strip}{i}"));
        let moving: Vec<&str> = moving.iter().map(String::as_str).collect();
        assert_eq!(load(&[still]), (0, 0));
        assert_eq!(load(&moving), (0, 1));
        assert_eq!(load(&["[fill:8x8:red"]), (1, 0));
        assert_eq!(load(&["[fill:16x16:lime"]), (0, 4));
        // The same list again, and one of its frames alone, which is another list.
        assert_eq!(load(&moving), (0, 1));
        assert_eq!(load(&moving[..1]), (0, 5));
        // Neither a string without an image nor a missing file leaves a tile without texture.
        assert_eq!(load(&["[noalpha"]), (2, 0));
        assert_eq!(load(&["missing.png"]), (2, 1));

        assert_eq!((c.textures(), c.failed()), (7, &frames(&["[noalpha"])[..]));
        let arrays: Vec<_> = c.arrays().iter().map(|a| (a.size.to_array(), a.layers)).collect();
        assert_eq!(arrays, [([16, 16], 6), ([8, 8], 1), ([1, 1], 2)]);
    }

    #[test]
    fn full_arrays() {
        let mut source = TextureSource::default();
        let mut c = LayerCounter::new(&mut source);
        let mut place = |count| {
            let place = c.place(UVec2::ONE, count);
            (place.array, place.layer)
        };
        assert_eq!(place(MAX_LAYERS - 1), (0, 0));
        assert_eq!(place(2), (1, 0));
        assert_eq!(place(1), (0, u16::MAX));
        assert_eq!(place(1), (1, 2));
    }

    #[test]
    fn images() {
        let mut source = TextureSource::default();
        let mut c = LayerCounter::new(&mut source);
        let image = c.image("[fill:3x2:#11223344").unwrap();
        assert_eq!(image.size, UVec2::new(3, 2));
        assert_eq!(image.pixels, [Color(0x4411_2233); 6]);
        assert_eq!(c.image("[noalpha"), None);
        assert_eq!(c.average_color("[fill:3x2:#112233"), Some(Color(0xFF11_2233)));
    }
}
