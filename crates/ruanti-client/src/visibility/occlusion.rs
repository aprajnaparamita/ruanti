//! The raytraced test for blocks that are hidden behind solid nodes.
use super::{SIDE, cell_size, node_at};
use glam::{I16Vec3, IVec3};
use ruanti_types::BS;

/// Rays that look at the middle and the corners of a block stop this far short of them, in BS
/// units: the diagonal of a block, so that no ray gets into the block itself.
const SHORT_OF_BLOCK: f32 = -BS * SIDE as f32 * 1.732;
/// How far a ray to a node on the near side of the block stops short of it.
const SHORT_OF_NODE: f32 = -1.0;
/// From the middle of a block to the ends of the rays to its corners, in nodes. This is one node
/// beyond the corners, which makes blocks flicker less.
const CORNER: i32 = SIDE / 2 + 1;
/// Samples in opaque nodes that stop a ray. A single one could be a stray node that hides little.
const NEEDED: u32 = 2;

/// Luanti's `Map::isBlockOccluded`, and `ClientMap::isMeshOccluded` for cells of several blocks:
/// whether solid nodes hide a mesh from the camera.
///
/// `node(p)` tells whether light passes through the node at `p` (`light_propagates`, which is
/// false for ignore nodes), or `None` when its block is not loaded. Luanti treats those nodes as
/// see-through on the client, because the server does not send every block.
///
/// `block` is the first block of the cell. A cell of several blocks is hidden when all loaded
/// blocks on its sides towards the camera are. If the camera is inside such a cell there are no
/// such sides, and the answer is true, as in Luanti: do not ask for the camera's own cell.
/// ([`super::Culler`] does not, except with [`super::CullMethod::Loops`], again like Luanti.)
pub fn is_block_occluded(
    block: I16Vec3,
    camera_node: IVec3,
    mesh_cell_size: u16,
    node: &dyn Fn(IVec3) -> Option<bool>,
) -> bool {
    let size = cell_size(mesh_cell_size);
    let block = block.as_ivec3();
    if size == 1 {
        return is_single_block_occluded(block * SIDE, camera_node, node);
    }
    let first = block * SIDE;
    let last = first + size * SIDE - 1;
    // For each axis, the layer of blocks that faces the camera, if any does.
    let facing: [Option<i32>; 3] = std::array::from_fn(|axis| {
        if camera_node[axis] < first[axis] {
            Some(0)
        } else if camera_node[axis] > last[axis] {
            Some(size - 1)
        } else {
            None
        }
    });
    let is_hidden = |offset: IVec3| {
        let nodes = (block + offset) * SIDE;
        let loaded = offset == IVec3::ZERO || node(nodes).is_some();
        !loaded || is_single_block_occluded(nodes, camera_node, node)
    };
    (0..3).all(|axis| {
        facing[axis].is_none_or(|layer| {
            (0..size * size).all(|i| {
                let mut offset = IVec3::ZERO;
                offset[axis] = layer;
                offset[(axis + 1) % 3] = i % size;
                offset[(axis + 2) % 3] = i / size;
                // Layers share the blocks where they meet.
                let done = (0..axis).any(|before| facing[before] == Some(offset[before]));
                done || is_hidden(offset)
            })
        })
    })
}

/// `Map::isBlockOccluded` for the block that starts at node `first`.
fn is_single_block_occluded(
    first: IVec3,
    camera: IVec3,
    node: &dyn Fn(IVec3) -> Option<bool>,
) -> bool {
    // The node of the block nearest to the camera sees more in straight and diagonal corridors.
    // If it is a corner of the block, the rays below do, and there is none if the camera is
    // inside the block (`Map::determineAdditionalOcclusionCheck`).
    let nearest = camera.clamp(first, first + SIDE - 1);
    let level = nearest.cmpeq(camera);
    if level.any() && !level.all() && !is_ray_blocked(camera, nearest, SHORT_OF_NODE, node) {
        return false;
    }

    const DIRECTIONS: [IVec3; 9] = [
        IVec3::ZERO,
        IVec3::new(1, 1, 1),
        IVec3::new(1, 1, -1),
        IVec3::new(1, -1, 1),
        IVec3::new(1, -1, -1),
        IVec3::new(-1, 1, 1),
        IVec3::new(-1, 1, -1),
        IVec3::new(-1, -1, 1),
        IVec3::new(-1, -1, -1),
    ];
    let middle = first + SIDE / 2;
    DIRECTIONS
        .iter()
        .all(|&direction| is_ray_blocked(camera, middle + direction * CORNER, SHORT_OF_BLOCK, node))
}

/// `Map::isOccluded` for a map with gaps, the only kind a client has. `end_offset` is added to
/// the length of the ray.
fn is_ray_blocked(
    camera: IVec3,
    target: IVec3,
    end_offset: f32,
    node: &dyn Fn(IVec3) -> Option<bool>,
) -> bool {
    let origin = camera.as_vec3() * BS;
    let ray = (target.as_vec3() - camera.as_vec3()) * BS;
    let length = ray.length();
    let direction = if length > 0.0 { ray / length } else { ray };
    let end = length + end_offset;

    let mut blocked = 0;
    let mut offset = BS;
    // Steps get longer with the distance, which saves samples and misses thin walls far away.
    let mut step = BS * 1.2;
    while offset < end {
        if node(node_at(origin + direction * offset)) == Some(false) {
            blocked += 1;
            if blocked >= NEEDED {
                return true;
            }
        }
        step *= 1.05;
        offset += step;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Loaded everywhere, with stone where `stone` says so.
    fn occluded(block: [i16; 3], camera: IVec3, size: u16, stone: impl Fn(IVec3) -> bool) -> bool {
        is_block_occluded(block.into(), camera, size, &|p| Some(!stone(p)))
    }

    #[test]
    fn samples_get_farther_apart() {
        let seen = RefCell::new(Vec::new());
        let look = |p: IVec3| {
            seen.borrow_mut().push(p.x);
            Some(true)
        };
        // 40 nodes, up to 1 BS unit before the end. By hand: 10, + 12.6 = 22.6, + 13.23 = 35.83,
        // + 13.89 = 49.72, 64.31, 79.62, 95.70, 112.59, 130.32, 148.93, 168.48, 189.01, 210.56,
        // 233.18, 256.94, 281.89, 308.08, 335.59, 364.47, 394.79 (BS units).
        assert!(!is_ray_blocked(IVec3::ZERO, IVec3::new(40, 0, 0), -1.0, &look));
        let nodes = [1, 2, 4, 5, 6, 8, 10, 11, 13, 15, 17, 19, 21, 23, 26, 28, 31, 34, 36, 39];
        assert_eq!(seen.take(), nodes);
        // The rays to the corners stop 277.12 units short of them.
        assert!(!is_ray_blocked(IVec3::ZERO, IVec3::new(40, 0, 0), SHORT_OF_BLOCK, &look));
        assert_eq!(seen.take(), nodes[..8]);
        assert!(!is_ray_blocked(IVec3::ZERO, IVec3::ZERO, -1.0, &look));
        assert_eq!(seen.take(), [0i32; 0]);
    }

    #[test]
    fn a_wall_needs_two_samples() {
        // From node (8, 8, 8) to block (3, 0, 0). The samples of the ray to the middle and of
        // the one to the nearest node, (48, 8, 8), are at x = 9, 10, 12, 13, 14, 16, 18, ...
        // Those to the corners are shorter, at x = 9, 10, 11, 13, 14, 16 (near corners).
        let camera = IVec3::splat(8);
        let wall = |from: i32, to: i32| {
            occluded([3, 0, 0], camera, 1, move |p| (from..=to).contains(&p.x))
        };
        assert!(wall(13, 14));
        // Two nodes thick as well, but the samples at 14 and 16 step over 15.
        assert!(!wall(14, 15));
        assert!(wall(14, 16));
        assert!(!wall(13, 13));
        // Not even a thick wall right in front of the block: the rays to the near corners end
        // after 410 - 277 = 133 BS units, before x = 21.
        assert!(!wall(21, 47));
    }

    #[test]
    fn corridors_are_seen_along() {
        // The only gap in the wall is on the line to the nearest node of the block, (48, 3, 3).
        // At x = 16 the ray to the middle, (56, 8, 8), is at y = z = 3.8, already in the wall.
        let camera = IVec3::new(8, 3, 3);
        let wall = |p: IVec3| (15..=19).contains(&p.x);
        let corridor = |p: IVec3| wall(p) && (p.y, p.z) != (3, 3);
        let blocked = |target| is_ray_blocked(camera, target, -1.0, &|p| Some(!corridor(p)));
        assert!(blocked(IVec3::new(56, 8, 8)) && !blocked(IVec3::new(48, 3, 3)));
        assert!(occluded([3, 0, 0], camera, 1, wall));
        assert!(!occluded([3, 0, 0], camera, 1, corridor));
    }

    #[test]
    fn unloaded_nodes_are_seen_through() {
        let camera = IVec3::splat(8);
        assert!(is_block_occluded(I16Vec3::new(3, 0, 0), camera, 1, &|_| Some(false)));
        assert!(!is_block_occluded(I16Vec3::new(3, 0, 0), camera, 1, &|_| None));
        // One opaque sample is there, the next one is in a block that is missing.
        let half = |p: IVec3| (p.x < 14).then_some(p.x < 13);
        assert!(!is_block_occluded(I16Vec3::new(3, 0, 0), camera, 1, &half));
    }

    #[test]
    fn blocks_around_the_camera_are_visible() {
        // The rays end before they begin: 15 nodes to the corner minus the diagonal of a block.
        assert!(!occluded([0, 0, 0], IVec3::splat(8), 1, |_| true));
        // The neighbour is only hidden by the ray to its nearest node, (16, 8, 8), and the others
        // are too short to be stopped.
        assert!(!occluded([1, 0, 0], IVec3::splat(8), 1, |_| true));
    }

    #[test]
    fn cells_are_hidden_when_their_near_sides_are() {
        // Cell of 2 blocks per side at (4, 0, 0), camera level with it in y and z.
        let camera = IVec3::splat(16);
        let wall = |p: IVec3| (21..=30).contains(&p.x);
        assert!(occluded([4, 0, 0], camera, 2, wall));
        // A hole in front of the upper blocks: they show, so the mesh does.
        let hole = |p: IVec3| wall(p) && p.y < 17;
        assert!(!occluded([4, 0, 0], camera, 2, hole));
        // The upper blocks are not loaded: what remains is hidden.
        let upper_missing = |p: IVec3| (p.x < 64 || p.y < 16).then(|| !hole(p));
        assert!(is_block_occluded(I16Vec3::new(4, 0, 0), camera, 2, &upper_missing));
        // No side of the cell faces a camera inside.
        assert!(occluded([0, 0, 0], camera, 2, |_| false));
    }

    #[test]
    fn far_away_positions_do_not_overflow() {
        for camera in [IVec3::MIN, IVec3::MAX, IVec3::ZERO, IVec3::splat(-32768)] {
            for block in [I16Vec3::MIN, I16Vec3::MAX, I16Vec3::splat(2047)] {
                for size in [0, 1, 3, u16::MAX] {
                    is_block_occluded(block, camera, size, &|_| Some(true));
                    is_block_occluded(block, camera, size, &|_| None);
                }
            }
        }
    }
}
