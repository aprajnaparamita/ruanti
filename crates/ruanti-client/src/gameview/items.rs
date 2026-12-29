//! Meshes of items as they are held, dropped or shown as an object: made once per look and
//! kept on the GPU.
use super::assets::Assets;
use crate::gpu::{Blend, MeshLayout, ModelTexture};
use glam::{I16Vec3, Vec3};
use ruanti_mesh::item::{ItemContext, ItemLook, ItemMesh, wield_mesh};
use ruanti_types::{BlockMesh, ItemDefs, ItemStack, MapNode, MeshBuffer, NodeDefs};
use ruanti_worker::pack::{PackedView, Pass, pack};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

/// One draw call of an item's mesh.
#[derive(Clone, Debug, PartialEq)]
pub struct ItemPart {
    /// A mesh in the layout [`MeshLayout::Node`].
    pub mesh: u32,
    pub indices: Range<u32>,
    /// Always [`ModelTexture::Tiles`].
    pub texture: ModelTexture,
    pub blend: Blend,
    pub cull_back: bool,
    /// A layer over another face of the same mesh; see `ModelDraw::depth_bias`.
    pub depth_bias: bool,
}

/// An item's mesh on the GPU. The vertex colours hold the item's colour; light comes from
/// whoever draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct ItemModel {
    pub parts: Vec<ItemPart>,
    /// To apply when drawing: BS units come out.
    pub scale: Vec3,
    /// No vertex is farther from the origin than this, in BS units, with `scale` applied.
    pub radius: f32,
}

/// The item meshes that were asked for so far.
#[derive(Default)]
pub struct ItemModels {
    wielded: HashMap<String, Option<Arc<ItemModel>>>,
    nodes: HashMap<MapNode, Arc<ItemModel>>,
}

/// Sends buffers in the map's vertex format as meshes of their own.
fn upload(buffers: Vec<MeshBuffer>, scale: Vec3, assets: &mut Assets) -> ItemModel {
    let reach = |buffer: &MeshBuffer| {
        buffer.vertices.iter().map(|v| (v.pos * scale).length()).fold(0.0, f32::max)
    };
    let radius = buffers.iter().map(reach).fold(0.0, f32::max);
    // The packer does what the map's shader expects of vertices; a block at the origin
    // leaves positions as they are.
    let packed = pack(&BlockMesh {
        block: I16Vec3::ZERO,
        buffers,
        center: Vec3::ZERO,
        radius: 0.0,
        visibility: 0,
    });
    let mut parts = Vec::new();
    if let Ok(view) = PackedView::new(&packed) {
        for part in view.parts {
            let indices: Vec<u32> = part
                .indices
                .as_chunks::<2>()
                .0
                .iter()
                .take(part.index_count as usize)
                .map(|i| u32::from(u16::from_le_bytes(*i)))
                .collect();
            let count = indices.len() as u32;
            let mesh = assets.meshes.add(MeshLayout::Node, part.vertices.to_vec(), indices, assets.cmds);
            parts.push(ItemPart {
                mesh,
                indices: 0..count,
                texture: ModelTexture::Tiles {
                    array: part.key.array,
                    clamp_u: part.key.clamp_u,
                    clamp_v: part.key.clamp_v,
                },
                blend: match part.key.pass {
                    Pass::Opaque => Blend::Opaque,
                    Pass::Clip => Blend::Clip,
                    Pass::Blend => Blend::Alpha,
                },
                cull_back: part.key.backface_culling,
                depth_bias: part.key.polygon_offset,
            });
        }
    }
    // The tiles the mesh names must be on the GPU before it is drawn.
    assets.node_textures.flush(assets.cmds);
    ItemModel { parts, scale, radius }
}

impl ItemModels {
    /// The mesh of a stack in the hand, or lying around as an object with the visual
    /// `wielditem` (`use_wield_image`) or `item`. `None` for an item that is not defined.
    pub fn wielded(
        &mut self,
        stack: &ItemStack,
        use_wield_image: bool,
        items: &ItemDefs,
        nodes: &NodeDefs,
        assets: &mut Assets,
    ) -> Option<Arc<ItemModel>> {
        let look = {
            let mut textures = assets.node_textures.provider(assets.source);
            ItemLook::new(stack, items, &mut textures)?
        };
        // Stacks that look the same share a mesh.
        let key = format!(
            "{}\n{}\n{}\n{}\n{}\n{:?}\n{:08x}\n{}",
            look.def.name,
            look.inventory_image.name,
            look.inventory_overlay.name,
            look.wield_image.name,
            look.wield_overlay.name,
            look.wield_scale,
            look.color.0,
            use_wield_image,
        );
        if let Some(known) = self.wielded.get(&key) {
            return known.clone();
        }
        let mut mesh: ItemMesh = {
            let mut textures = assets.node_textures.provider(assets.source);
            let mut ctx = ItemContext { nodes, visuals: assets.visuals, textures: &mut textures };
            wield_mesh(&look, use_wield_image, &mut ctx)
        };
        mesh.recolor(look.color);
        let scale = mesh.scale;
        let buffers = mesh.buffers.into_iter().map(|b| b.mesh).collect();
        let model = Arc::new(upload(buffers, scale, assets));
        self.wielded.insert(key, Some(model.clone()));
        Some(model)
    }

    /// The mesh of the object visual `node`: the node as it stands in the world, to be scaled
    /// by the object's visual size.
    pub fn node(&mut self, node: MapNode, nodes: &NodeDefs, assets: &mut Assets) -> Arc<ItemModel> {
        if let Some(known) = self.nodes.get(&node) {
            return known.clone();
        }
        let buffers = ruanti_mesh::object::node(node, nodes, assets.visuals);
        let model = Arc::new(upload(buffers, Vec3::ONE, assets));
        self.nodes.insert(node, model.clone());
        model
    }

    /// Forgets all meshes, for example when textures or definitions changed. They are made
    /// again when they are asked for.
    pub fn clear(&mut self, assets: &mut Assets) {
        let wielded = self.wielded.drain().filter_map(|(_, model)| model);
        for model in wielded.chain(self.nodes.drain().map(|(_, model)| model)) {
            for part in &model.parts {
                assets.meshes.drop(part.mesh, assets.cmds);
            }
        }
    }

    /// The GPU has forgotten everything (a new graphics context).
    pub fn forget_gpu(&mut self) {
        self.wielded.clear();
        self.nodes.clear();
    }

    pub fn len(&self) -> usize {
        self.wielded.len() + self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
