//! Models for nodes of the drawtype `mesh`.
use super::Files;
use ruanti_mesh::{MeshPart, MeshProvider, NodeMesh};
use ruanti_model::{Buffer, Error, Model};
use std::cell::RefCell;
use std::collections::HashMap;

/// Reads a model file the way a node shows it: at rest, with its joints applied. The ending of
/// `name` decides which format is expected.
pub fn read_node_mesh(name: &str, data: &[u8]) -> Result<NodeMesh, Error> {
    let part = |b: Buffer| MeshPart {
        texture_slot: b.texture_slot,
        positions: b.positions,
        normals: b.normals,
        uvs: b.uvs,
        indices: b.indices.into_iter().map(u32::from).collect(),
    };
    // Which models count in nodes and which in tenths of a node depends on more than the file
    // format. `node_mesh` knows, and returns BS units for all of them.
    let buffers = Model::load(name, data)?.node_mesh(1.0);
    Ok(NodeMesh { parts: buffers.into_iter().map(part).collect(), scale_by_bs: false })
}

/// The models among some files. Each is read when a node first asks for it.
pub struct MediaMeshes<'a> {
    files: &'a Files<'a>,
    /// Kept because many nodes share a model. `None` for those that cannot be had.
    known: RefCell<HashMap<String, Option<NodeMesh>>>,
}

impl<'a> MediaMeshes<'a> {
    pub fn new(files: &'a Files<'a>) -> Self {
        MediaMeshes { files, known: RefCell::default() }
    }

    fn read(&self, name: &str) -> Option<NodeMesh> {
        let Some(data) = self.files.get(name) else {
            log::warn!("model {name:?} is not among the media");
            return None;
        };
        read_node_mesh(name, data).inspect_err(|e| log::warn!("model {name:?}: {e}")).ok()
    }
}

impl MeshProvider for MediaMeshes<'_> {
    fn mesh(&self, name: &str) -> Option<NodeMesh> {
        if let Some(mesh) = self.known.borrow().get(name) {
            return mesh.clone();
        }
        let mesh = self.read(name);
        self.known.borrow_mut().insert(name.to_owned(), mesh.clone());
        mesh
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Vec2, Vec3};
    use ruanti_types::BS;

    /// One triangle in each of two groups.
    const OBJ: &[u8] = b"
v 0 0 0
v 0 1 0
v 1 0 0
vt 0.25 0.75
g first
f 1/1 2/1 3/1
g second
usemtl other
f 3/1 2/1 1/1
";

    #[test]
    fn obj() {
        let files: Files = [("a.obj", OBJ), ("bad.b3d", b"BB3D"), ("a.txt", OBJ)].into();
        let meshes = MediaMeshes::new(&files);
        let mesh = meshes.mesh("a.obj").unwrap();
        assert_eq!(meshes.mesh("a.obj"), Some(mesh.clone()));
        assert!(!mesh.scale_by_bs);
        assert_eq!(mesh.parts.iter().map(|p| p.texture_slot).collect::<Vec<_>>(), [0, 1]);
        for part in &mesh.parts {
            assert_eq!(part.indices.len(), 3);
            // One unit of an obj file is one node, and its V runs upwards.
            assert!(part.positions.contains(&Vec3::new(0.0, BS, 0.0)));
            assert!(part.uvs.iter().all(|uv| *uv == Vec2::new(0.25, 0.25)));
            // The file has no normals.
            assert!(part.normals.iter().all(|n| n.abs() == Vec3::Z));
        }
        for name in ["missing.obj", "bad.b3d", "a.txt"] {
            assert_eq!(meshes.mesh(name), None);
            assert_eq!(meshes.mesh(name), None);
        }
    }
}
