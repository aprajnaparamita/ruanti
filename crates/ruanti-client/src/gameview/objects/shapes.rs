//! The meshes of the visuals that come without a model file. All of them are one node in size
//! and are scaled when they are drawn, so that each has to be sent only once.
use super::models::Part;
use crate::gameview::assets::Assets;
use crate::gpu::{MeshLayout, ModelVertex};
use glam::Vec2;
use ruanti_mesh::MeshPart;
use ruanti_mesh::object;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shape {
    Cube,
    /// Lies in the plane of X and Y and is seen from -Z.
    Sprite,
    /// Front and back.
    Upright,
    /// The same, but it stands on its origin, as players do.
    Standing,
}

impl Shape {
    /// One material each.
    fn faces(self) -> Vec<MeshPart> {
        match self {
            Shape::Cube => object::cube().into(),
            Shape::Sprite => vec![object::sprite(Vec2::ONE)],
            Shape::Upright => object::upright_sprite(Vec2::ONE, false).into(),
            Shape::Standing => object::upright_sprite(Vec2::ONE, true).into(),
        }
    }

    /// The parts of the mesh, which are in the order of the object's textures.
    pub fn parts(self) -> Vec<Part> {
        let mut end = 0;
        let part = |(material, face): (usize, MeshPart)| {
            let start = end;
            end += face.indices.len() as u32;
            Part { indices: start..end, material, repeat: true, palette: None, joint: None }
        };
        self.faces().into_iter().enumerate().map(part).collect()
    }
}

/// Those that were needed so far, as meshes on the GPU.
#[derive(Default)]
pub struct Shapes(HashMap<Shape, u32>);

impl Shapes {
    pub fn get(&mut self, shape: Shape, assets: &mut Assets) -> u32 {
        *self.0.entry(shape).or_insert_with(|| {
            let mut vertices: Vec<ModelVertex> = Vec::new();
            let mut indices: Vec<u32> = Vec::new();
            for face in shape.faces() {
                let first = vertices.len() as u32;
                indices.extend(face.indices.iter().map(|i| first + i));
                let corners = face.positions.iter().zip(&face.normals).zip(&face.uvs);
                vertices.extend(corners.map(|((position, normal), uv)| ModelVertex {
                    position: position.to_array(),
                    normal: normal.to_array(),
                    uv: uv.to_array(),
                    color: [255; 4],
                    ..Default::default()
                }));
            }
            let vertices = bytemuck::cast_slice(&vertices).to_vec();
            assets.meshes.add(MeshLayout::Model, vertices, indices, assets.cmds)
        })
    }

    /// The GPU has forgotten everything (a new graphics context).
    pub fn forget_gpu(&mut self) {
        self.0.clear();
    }
}
