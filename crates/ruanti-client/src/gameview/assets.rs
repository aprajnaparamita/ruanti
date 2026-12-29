//! What the parts of the game's view make their meshes and images from, and where those go.
use crate::gpu::{GpuCmd, MeshLayout, VIEW_IMAGES};
use crate::textures::NodeTextures;
use glam::UVec2;
use ruanti_mesh::NodeVisuals;
use ruanti_tex::TextureSource;
use std::collections::HashMap;

/// Frames an image may go unused before it leaves the GPU.
const IMAGE_IDLE_FRAMES: u32 = 600;

/// An image on the GPU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewImage {
    pub id: u32,
    pub size: UVec2,
}

struct ImageEntry {
    image: Option<ViewImage>,
    used: u32,
}

/// Texture strings as 2D images on the GPU, for the sky, objects and particles. An image is
/// sent when it is first asked for and dropped when nobody has asked for a while.
#[derive(Default)]
pub struct Images {
    by_name: HashMap<String, ImageEntry>,
    free: Vec<u32>,
    next: u32,
    frame: u32,
}

impl Images {
    /// The image of a texture string. `None` for an empty string and for one that makes no
    /// image at all; a missing file gives the source's dummy, as in Luanti.
    pub fn get(
        &mut self,
        name: &str,
        source: &mut TextureSource,
        cmds: &mut Vec<GpuCmd>,
    ) -> Option<ViewImage> {
        if name.is_empty() {
            return None;
        }
        if let Some(entry) = self.by_name.get_mut(name) {
            entry.used = self.frame;
            return entry.image;
        }
        let image = source.get(name).filter(|i| i.width > 0 && i.height > 0).map(|pixels| {
            let id = self.free.pop().unwrap_or_else(|| {
                self.next += 1;
                VIEW_IMAGES + self.next - 1
            });
            let size = UVec2::new(pixels.width, pixels.height);
            cmds.push(GpuCmd::Image { id, size, rgba: pixels.rgba.clone() });
            ViewImage { id, size }
        });
        self.by_name.insert(name.to_string(), ImageEntry { image, used: self.frame });
        image
    }

    /// Size of an image that [`Images::get`] has made.
    pub fn size(&self, name: &str) -> Option<UVec2> {
        self.by_name.get(name)?.image.map(|i| i.size)
    }

    /// A media file has arrived or changed: images whose texture string names it are made
    /// again when they are next asked for.
    pub fn invalidate(&mut self, file: &str, cmds: &mut Vec<GpuCmd>) {
        let free = &mut self.free;
        self.by_name.retain(|name, entry| {
            if !name.contains(file) {
                return true;
            }
            if let Some(image) = entry.image {
                cmds.push(GpuCmd::DropImage { id: image.id });
                free.push(image.id);
            }
            false
        });
    }

    /// The GPU has forgotten everything (a new graphics context).
    pub fn forget_gpu(&mut self) {
        self.by_name.clear();
        self.free.clear();
        self.next = 0;
    }

    /// Call once per frame: images that went unused for a while leave the GPU.
    pub fn end_frame(&mut self, cmds: &mut Vec<GpuCmd>) {
        self.frame = self.frame.wrapping_add(1);
        // Looking at every image in every frame would cost more than it saves.
        if !self.frame.is_multiple_of(64) {
            return;
        }
        let (frame, free) = (self.frame, &mut self.free);
        self.by_name.retain(|_, entry| {
            if frame.wrapping_sub(entry.used) < IMAGE_IDLE_FRAMES {
                return true;
            }
            if let Some(image) = entry.image {
                cmds.push(GpuCmd::DropImage { id: image.id });
                free.push(image.id);
            }
            false
        });
    }

    pub fn len(&self) -> usize {
        self.by_name.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_name.is_empty()
    }
}

/// Numbers for meshes that stay on the GPU ([`GpuCmd::Mesh`]).
#[derive(Default)]
pub struct MeshIds {
    free: Vec<u32>,
    next: u32,
    live: u32,
}

impl MeshIds {
    /// Sends a mesh and gives its number.
    pub fn add(
        &mut self,
        layout: MeshLayout,
        vertices: Vec<u8>,
        indices: Vec<u32>,
        cmds: &mut Vec<GpuCmd>,
    ) -> u32 {
        let id = self.free.pop().unwrap_or_else(|| {
            self.next += 1;
            self.next - 1
        });
        self.live += 1;
        cmds.push(GpuCmd::Mesh { id, layout, vertices, indices });
        id
    }

    /// New contents for a mesh that exists.
    pub fn replace(
        &mut self,
        id: u32,
        layout: MeshLayout,
        vertices: Vec<u8>,
        indices: Vec<u32>,
        cmds: &mut Vec<GpuCmd>,
    ) {
        cmds.push(GpuCmd::Mesh { id, layout, vertices, indices });
    }

    pub fn drop(&mut self, id: u32, cmds: &mut Vec<GpuCmd>) {
        cmds.push(GpuCmd::DropMesh { id });
        self.free.push(id);
        self.live = self.live.saturating_sub(1);
    }

    /// Meshes that are on the GPU.
    pub fn live(&self) -> u32 {
        self.live
    }

    /// The GPU has forgotten everything (a new graphics context).
    pub fn forget_gpu(&mut self) {
        *self = MeshIds::default();
    }
}

/// What meshes and images are made from, and where they go. The parts of the view get one
/// of these per frame.
pub struct Assets<'a> {
    pub visuals: &'a NodeVisuals,
    /// All texture strings.
    pub source: &'a mut TextureSource,
    /// The node texture arrays; item meshes put their tiles there.
    pub node_textures: &'a mut NodeTextures,
    /// The server's model files by name.
    pub models: &'a HashMap<String, Vec<u8>>,
    pub images: &'a mut Images,
    pub meshes: &'a mut MeshIds,
    /// Commands for the renderer; they are carried out before the frame is drawn.
    pub cmds: &'a mut Vec<GpuCmd>,
}

impl Assets<'_> {
    /// Shorthand for [`Images::get`].
    pub fn image(&mut self, name: &str) -> Option<ViewImage> {
        self.images.get(name, self.source, self.cmds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_are_sent_once_and_dropped_when_idle() {
        let mut source = TextureSource::default();
        let mut images = Images::default();
        let mut cmds = Vec::new();
        let first = images.get("[fill:2x3:#ff0000", &mut source, &mut cmds).unwrap();
        assert_eq!(first.size, UVec2::new(2, 3));
        assert!(first.id >= VIEW_IMAGES);
        assert_eq!(cmds.len(), 1);
        assert_eq!(images.get("[fill:2x3:#ff0000", &mut source, &mut cmds), Some(first));
        assert_eq!(cmds.len(), 1, "the second time nothing is sent");
        assert_eq!(images.get("", &mut source, &mut cmds), None);

        for _ in 0..IMAGE_IDLE_FRAMES + 64 {
            images.end_frame(&mut cmds);
        }
        assert!(matches!(cmds.last(), Some(GpuCmd::DropImage { id }) if *id == first.id));
        assert!(images.is_empty());
        // The number is used again.
        let again = images.get("[fill:1x1:#00ff00", &mut source, &mut cmds).unwrap();
        assert_eq!(again.id, first.id);
    }

    #[test]
    fn a_changed_file_drops_the_images_made_from_it() {
        let mut source = TextureSource::default();
        let mut images = Images::default();
        let mut cmds = Vec::new();
        let a = images.get("[fill:1x1:#ffffff^[opacity:120", &mut source, &mut cmds).unwrap();
        let b = images.get("[fill:1x1:#000000", &mut source, &mut cmds).unwrap();
        assert_ne!(a.id, b.id);
        images.invalidate("opacity", &mut cmds);
        assert_eq!(images.len(), 1);
        assert!(matches!(cmds.last(), Some(GpuCmd::DropImage { id }) if *id == a.id));
    }

    #[test]
    fn mesh_numbers_are_used_again() {
        let mut meshes = MeshIds::default();
        let mut cmds = Vec::new();
        let a = meshes.add(MeshLayout::Fx, vec![0; 24], vec![0], &mut cmds);
        let b = meshes.add(MeshLayout::Fx, vec![0; 24], vec![0], &mut cmds);
        assert_ne!(a, b);
        meshes.drop(a, &mut cmds);
        assert_eq!(meshes.live(), 1);
        assert_eq!(meshes.add(MeshLayout::Model, Vec::new(), Vec::new(), &mut cmds), a);
    }
}
