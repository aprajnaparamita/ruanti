//! Which sides of a chunk can be seen from which others, for occlusion culling.
//!
//! Sides are numbered +Y, -Y, +X, -X, +Z, -Z. Bit `a * 6 + b` is set when a line of sight could
//! enter at side `a` and leave at side `b`. The bit of a side with itself tells whether anything
//! but solid nodes is there; Luanti's `solid_sides` is the inverse of those six bits.
use crate::dirs::FACE_DIRS;
use crate::input::MeshInput;
use crate::visuals::cell;
use glam::IVec3;

/// All sides see each other.
pub const OPEN: u64 = (1 << 36) - 1;

/// Whether sight can pass between two sides.
pub fn connects(visibility: u64, a: usize, b: usize) -> bool {
    visibility >> (a * 6 + b) & 1 != 0
}

/// Whether a side consists of solid nodes only.
pub fn is_solid_side(visibility: u64, side: usize) -> bool {
    !connects(visibility, side, side)
}

/// Fills the open space of the chunk and notes which sides each connected part touches.
pub(crate) fn through(input: &MeshInput, cells: &[u32]) -> u64 {
    let side = input.side() as usize;
    let last = side - 1;
    // Closed cells, both solid and already visited. The border is closed from the start.
    let mut closed = vec![true; cells.len()];
    let mut open_count = 0;
    for z in 0..side {
        for y in 0..side {
            let start = input.index(IVec3::new(0, y as i32, z as i32));
            for (closed, c) in closed[start..start + side].iter_mut().zip(&cells[start..]) {
                *closed = c & cell::OPAQUE != 0;
                open_count += !*closed as usize;
            }
        }
    }
    if open_count == side * side * side {
        return OPEN;
    }

    let [dx, dy, dz] = input.strides();
    let steps = FACE_DIRS.map(|d| d.x as isize * dx + d.y as isize * dy + d.z as isize * dz);
    let mut out = 0;
    let mut todo: Vec<(u32, [u8; 3])> = Vec::new();
    for z in 0..side {
        for y in 0..side {
            for x in 0..side {
                // Only parts that reach the surface matter.
                if ![x, y, z].iter().any(|&v| v == 0 || v == last) {
                    continue;
                }
                let start = input.index(IVec3::new(x as i32, y as i32, z as i32));
                if closed[start] {
                    continue;
                }
                closed[start] = true;
                todo.push((start as u32, [x as u8, y as u8, z as u8]));
                let mut touched = 0u64;
                while let Some((i, p)) = todo.pop() {
                    let at = [p[1], p[0], p[2]];
                    for (k, &step) in steps.iter().enumerate() {
                        let (axis, up) = (at[k / 2] as usize, k % 2 == 0);
                        if axis == if up { last } else { 0 } {
                            touched |= 1 << k;
                            continue;
                        }
                        let next = (i as usize).wrapping_add_signed(step);
                        if !closed[next] {
                            closed[next] = true;
                            let mut q = p;
                            let c = &mut q[[1, 0, 2][k / 2]];
                            *c = if up { *c + 1 } else { *c - 1 };
                            todo.push((next as u32, q));
                        }
                    }
                }
                for a in 0..6 {
                    if touched >> a & 1 != 0 {
                        out |= touched << (a * 6);
                    }
                }
            }
        }
    }
    out
}
