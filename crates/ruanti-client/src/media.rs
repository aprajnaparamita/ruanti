//! The files that texture strings and objects can name, and the node textures made from them.
use crate::gpu::{Gpu, GpuCmd};
use crate::texarray::TextureFilter;
use crate::textures::NodeTextures;
use ruanti_tex::TextureSource;
use std::collections::HashMap;

#[cfg_attr(feature = "app", derive(bevy::prelude::Resource))]
pub struct Media {
    pub source: TextureSource,
    /// `None` until the renderer has said how many layers an array texture can have.
    pub nodes: Option<NodeTextures>,
    /// Luanti's own images (`textures/base/pack`) are in `source`.
    pub base_loaded: bool,
    /// The server's model files by name, as they arrived.
    pub models: HashMap<String, Vec<u8>>,
    /// What items are drawn from in inventory slots, once the game has it all.
    #[cfg(feature = "draw2d")]
    pub items: Option<crate::itemart::ItemWorld>,
    /// What the game draws itself for the 2D layer, like the minimap.
    #[cfg(feature = "game")]
    pub pictures: crate::pictures::Pictures,
    /// Seconds on the clock that animated tiles run by.
    pub time: f32,
}

impl Default for Media {
    fn default() -> Self {
        let filter = TextureFilter::default();
        let mut source = TextureSource::default();
        source.set_mesh_filter(NodeTextures::mesh_filter(filter));
        Media {
            source,
            nodes: None,
            base_loaded: false,
            models: HashMap::new(),
            #[cfg(feature = "draw2d")]
            items: None,
            #[cfg(feature = "game")]
            pictures: crate::pictures::Pictures::default(),
            time: 0.0,
        }
    }
}

impl Media {
    /// The node textures, made when the renderer is ready for them.
    pub fn node_textures(&mut self, gpu: &Gpu) -> Option<&mut NodeTextures> {
        if self.nodes.is_none() {
            let limits = gpu.limits()?;
            self.nodes = Some(NodeTextures::new(limits.array_layers, TextureFilter::default()));
        }
        self.nodes.as_mut()
    }

    /// Starts over with node textures, for new media, another filter or a new graphics
    /// context. Build the node visuals again afterwards.
    pub fn reset_node_textures(&mut self, filter: TextureFilter, cmds: &mut Vec<GpuCmd>) {
        self.source.set_mesh_filter(NodeTextures::mesh_filter(filter));
        if let Some(nodes) = &mut self.nodes {
            nodes.reset(filter, cmds);
        }
    }
}
