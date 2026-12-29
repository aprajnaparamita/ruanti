//! Which map blocks to draw: a port of the decisions in Luanti's `ClientMap`.
//!
//! [`Culler`] starts in the block the camera is in and walks outwards through the sides of blocks
//! that are not solid; the meshes it meets are the draw list. A list is used for several frames,
//! so it covers a little more than the picture shows: [`UpdateTrigger`] says when to make a new
//! one, and [`Frustum`] is the exact test for each frame.
//!
//! Everything is in Luanti's space and units, as described in [`crate::coords`].
//!
//! ```
//! use glam::{I16Vec3, Vec3};
//! use ruanti_client::visibility::*;
//!
//! struct World;
//! impl BlockSource for World {
//!     fn block(&self, _pos: I16Vec3) -> Option<BlockInfo> {
//!         Some(BlockInfo { solid_sides: 0, mesh: Some((Vec3::splat(75.0), 130.0)) })
//!     }
//! }
//!
//! let (mut culler, mut trigger) = (Culler::new(), UpdateTrigger::new());
//! let settings = CullSettings {
//!     wanted_range: 50.0,
//!     range_all: false,
//!     occlusion_culling: true,
//!     mesh_cell_size: 1,
//!     camera_in_solid: false,
//! };
//! // Each frame:
//! let camera = CullCamera {
//!     position: Vec3::ZERO,
//!     direction: Vec3::Z,
//!     up: Vec3::Y,
//!     fov_x: 1.6,
//!     fov_y: 1.2,
//! };
//! if trigger.needs_update(0.016, &camera, I16Vec3::ZERO, false) {
//!     culler.begin(&camera, &settings);
//! }
//! while !culler.step(&World, 500) {} // or one step per frame
//! let frustum = Frustum::new(&camera);
//! let mut nearest_first = culler.draw_list().iter().rev().filter(|&&pos| {
//!     let mesh = World.block(pos).and_then(|block| block.mesh);
//!     mesh.is_some_and(|mesh| !frustum.culls_mesh(pos, mesh))
//! });
//! assert_eq!(nearest_first.next(), Some(&I16Vec3::ZERO));
//! ```

mod culler;
mod frustum;
mod occlusion;
mod trigger;

#[cfg(test)]
mod reference_tests;

pub use culler::{CullMethod, CullStats, Culler, ViewRange};
pub use frustum::Frustum;
pub use occlusion::is_block_occluded;
pub use trigger::UpdateTrigger;

use glam::{I16Vec3, IVec3, Vec3};
use ruanti_types::{BS, MAP_BLOCKSIZE};

/// Nodes along one side of a map block.
const SIDE: i32 = MAP_BLOCKSIZE as i32;

/// What the culler needs to know about one map block.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BlockInfo {
    /// Luanti's `solid_sides`: bit set = nothing can be seen through that face of the block.
    /// Bits: -X = 1, +X = 2, -Y = 4, +Y = 8, -Z = 16, +Z = 32. A block that is loaded but not
    /// meshed yet has 0 here.
    pub solid_sides: u8,
    /// Bounding sphere of the block's mesh: centre in BS units relative to the position of the
    /// block's first node, and radius. `None`: nothing to draw (all air, or not meshed yet).
    pub mesh: Option<(Vec3, f32)>,
}

/// The loaded part of the map.
///
/// With meshes of several blocks (`mesh_cell_size` above 1), the block with the lowest
/// coordinates in the cell holds the mesh and the solid sides of the whole cell.
pub trait BlockSource {
    /// `None`: the block is not loaded.
    fn block(&self, pos: I16Vec3) -> Option<BlockInfo>;

    /// The raytraced test of `ClientMap::isMeshOccluded` for this block's mesh, see
    /// [`is_block_occluded`]. Sources that cannot look at nodes keep the default.
    fn is_mesh_occluded(&self, _pos: I16Vec3, _camera_node: IVec3) -> bool {
        false
    }

    /// The positions of all loaded blocks, in any order. [`CullSettings::range_all`] and
    /// [`CullMethod::Loops`] go through them instead of walking. For a source that keeps the
    /// default, which cannot list its blocks, they walk after all; then even `range_all` stops at
    /// the wanted range.
    fn loaded_blocks(&self) -> Option<Box<dyn Iterator<Item = I16Vec3> + '_>> {
        None
    }
}

/// Camera for culling, world space, BS units (not relative to the camera offset).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CullCamera {
    pub position: Vec3,
    /// Unit vector.
    pub direction: Vec3,
    /// Need not be exactly at a right angle to the direction.
    pub up: Vec3,
    /// Radians.
    pub fov_x: f32,
    pub fov_y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CullSettings {
    /// Viewing range in nodes. Luanti's `wanted_range` is the setting `viewing_range`, made
    /// longer when zoomed in and then cut to 6000 and to the fog distance of the sky.
    pub wanted_range: f32,
    /// Draw everything that is loaded, whatever its distance.
    pub range_all: bool,
    pub occlusion_culling: bool,
    /// Blocks per side of a mesh, 1 to 16. From 4 on there is no occlusion culling.
    pub mesh_cell_size: u16,
    /// The camera is in a solid node (`solidness == 2`), in an ignore node or in a block that is
    /// not loaded, while noclip is allowed. Occlusion culling is then off, or nothing would be
    /// visible from inside the ground.
    pub camera_in_solid: bool,
}

/// From a mesher's visibility matrix to [`BlockInfo::solid_sides`].
///
/// The matrix is the one of `crates/ruanti-mesh/src/visibility.rs`: sides are numbered +Y, -Y,
/// +X, -X, +Z, -Z, and bit `side * 6 + side` is set when the side is not all solid. A matrix of 0
/// says that all six sides are solid, so do not use it for a block that is not meshed yet.
pub fn solid_sides_from_visibility(visibility: u64) -> u8 {
    /// The mesher's number for each bit of `solid_sides`.
    const SIDES: [u32; 6] = [3, 2, 1, 0, 5, 4];
    SIDES.iter().enumerate().fold(0, |solid, (bit, side)| {
        let open = visibility >> (side * 7) & 1 != 0;
        solid | u8::from(!open) << bit
    })
}

/// The node that contains a point. This is the arithmetic of Luanti's `floatToInt`, so that a
/// point between two nodes goes to the same one. Points beyond the map go to its edge.
fn node_at(p: Vec3) -> IVec3 {
    let along = |v: f32| {
        let half = if v > 0.0 { BS / 2.0 } else { -BS / 2.0 };
        i32::from(((v + half) / BS) as i16)
    };
    IVec3::new(along(p.x), along(p.y), along(p.z))
}

/// The map block that contains a node.
fn block_at(node: IVec3) -> IVec3 {
    node.div_euclid(IVec3::splat(SIDE))
}

/// Blocks per side of a mesh, within what Luanti's setting `client_mesh_chunk` allows.
fn cell_size(mesh_cell_size: u16) -> i32 {
    i32::from(mesh_cell_size.clamp(1, 16))
}

/// Moves a bounding sphere from its block into the world.
fn world_sphere(block: IVec3, (center, radius): (Vec3, f32)) -> (Vec3, f32) {
    ((block * SIDE).as_vec3() * BS + center, radius)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solid_sides_have_luantis_bits() {
        // Nothing solid, everything solid.
        assert_eq!(solid_sides_from_visibility((1 << 36) - 1), 0);
        assert_eq!(solid_sides_from_visibility(0), 0x3F);
        // One solid side at a time, in the mesher's order +Y, -Y, +X, -X, +Z, -Z. The bits follow
        // from `get_solid_sides`: it looks at x = 0, x = side - 1, y = 0 and so on.
        for (side, bit) in [8, 4, 2, 1, 32, 16].into_iter().enumerate() {
            let matrix = (0..6).filter(|&s| s != side).fold(0u64, |m, s| m | 1 << (s * 6 + s));
            assert_eq!(solid_sides_from_visibility(matrix), bit, "side {side}");
        }
        // The connections between different sides do not matter: ground up to half the block,
        // where the four walls see each other and the top.
        let mut matrix = 0;
        for a in [0, 2, 3, 4, 5] {
            for b in [0, 2, 3, 4, 5] {
                matrix |= 1 << (a * 6 + b);
            }
        }
        assert_eq!(solid_sides_from_visibility(matrix), 4);
    }

    #[test]
    fn nodes_round_like_float_to_int() {
        let x = |v: f32| node_at(Vec3::new(v, 0.0, 0.0)).x;
        assert_eq!([x(4.9), x(5.0), x(-4.9), x(-5.0), x(14.9), x(15.0)], [0, 1, 0, -1, 1, 2]);
        // 4.9999998 + 5 is 10 in f32, although 4.9999998 / 10 would round down.
        assert_eq!(x(4.999_999_8), 1);
        assert_eq!([x(1e30), x(-1e30), x(f32::NAN)], [32767, -32768, 0]);
        let block = |v| block_at(IVec3::splat(v)).x;
        assert_eq!([block(0), block(15), block(16), block(-1), block(-16)], [0, 0, 1, -1, -1]);
        assert_eq!([block(-17), block(-32768), block(32767)], [-2, -2048, 2047]);
    }
}
