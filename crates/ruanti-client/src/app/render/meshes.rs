//! Meshes that stay on the GPU until the game drops them: objects, items, stars, clouds.
use crate::gpu::{MeshLayout, RenderStats};
use bevy::platform::collections::HashMap;
use bevy::render::render_resource::*;
use bevy::render::renderer::RenderDevice;

pub struct GpuMesh {
    pub vertices: Buffer,
    pub indices: Buffer,
    pub layout: MeshLayout,
    pub index_count: u32,
    bytes: u64,
}

/// Bytes of one vertex.
pub fn stride(layout: MeshLayout) -> usize {
    match layout {
        MeshLayout::Fx => 24,
        MeshLayout::Model => 44,
        MeshLayout::Node => 32,
    }
}

#[derive(Default)]
pub struct Meshes {
    meshes: HashMap<u32, GpuMesh>,
    bytes: u64,
}

impl Meshes {
    /// Makes or replaces a mesh. One that cannot be drawn safely is left out: an index past
    /// the last vertex is an error that would take the whole frame with it.
    pub fn set(
        &mut self,
        id: u32,
        layout: MeshLayout,
        vertices: &[u8],
        indices: &[u32],
        device: &RenderDevice,
        stats: &mut RenderStats,
    ) {
        self.remove(id);
        let stride = stride(layout);
        let count = (vertices.len() / stride) as u32;
        if vertices.is_empty()
            || indices.is_empty()
            || !vertices.len().is_multiple_of(stride)
            || indices.iter().any(|i| *i >= count)
        {
            return;
        }
        let vertex = device.create_buffer_with_data(&BufferInitDescriptor {
            label: Some("mesh vertices"),
            contents: vertices,
            usage: BufferUsages::VERTEX,
        });
        let index = device.create_buffer_with_data(&BufferInitDescriptor {
            label: Some("mesh indices"),
            contents: bytemuck::cast_slice(indices),
            usage: BufferUsages::INDEX,
        });
        let bytes = (vertices.len() + indices.len() * 4) as u64;
        stats.uploaded_bytes += bytes;
        self.bytes += bytes;
        self.meshes.insert(
            id,
            GpuMesh { vertices: vertex, indices: index, layout, index_count: indices.len() as u32, bytes },
        );
    }

    pub fn remove(&mut self, id: u32) {
        if let Some(old) = self.meshes.remove(&id) {
            self.bytes -= old.bytes;
        }
    }

    pub fn get(&self, id: u32) -> Option<&GpuMesh> {
        self.meshes.get(&id)
    }

    pub fn len(&self) -> u32 {
        self.meshes.len() as u32
    }

    /// Bytes of all vertex and index buffers.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}
