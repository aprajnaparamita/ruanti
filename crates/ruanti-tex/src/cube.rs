//! `createInventoryCubeImage`: the software-drawn isometric cube of `[inventorycube`.

use crate::image::Image;

/// The side each face is scaled to before drawing.
pub(crate) fn face_size(faces: [&Image; 3]) -> u32 {
    let largest = faces.iter().map(|f| f.width.max(f.height)).max().unwrap_or(0);
    largest.clamp(4, 64).next_power_of_two()
}

/// Draws the cube from three square faces of side `size` (a power of two from 4 to 64).
pub(crate) fn draw(top: &Image, left: &Image, right: &Image, size: u32) -> Image {
    let cube = 9 * size;
    let offset = size as i32 / 2;
    let s = size as i32;
    let mut out = Image::new(cube, cube);
    // `shade` is the face brightness out of 256. The matrix maps source (u, v) to the anchor of
    // the block of destination pixels listed in `offsets`.
    let mut face =
        |img: &Image, shade: u32, [xu, xv, x1, yu, yv, y1]: [i32; 6], offsets: &[(i32, i32)]| {
            for v in 0..s {
                for u in 0..s {
                    let [a, r, g, b] = img.get(u as u32, v as u32).to_be_bytes();
                    let dim = |c: u8| (u32::from(c) * shade / 256) as u8;
                    let color = u32::from_be_bytes([a, dim(r), dim(g), dim(b)]);
                    let x = xu * u + xv * v + x1;
                    let y = yu * u + yv * v + y1;
                    for &(dx, dy) in offsets {
                        out.set((x + dx + offset) as u32, (y + dy) as u32, color);
                    }
                }
            }
        };
    #[rustfmt::skip]
    face(top, 256, [4, -4, 4 * (s - 1), 2, 2, 0], &[
        (2, 0), (3, 0), (4, 0), (5, 0),
        (0, 1), (1, 1), (2, 1), (3, 1), (4, 1), (5, 1), (6, 1), (7, 1),
        (2, 2), (3, 2), (4, 2), (5, 2),
    ]);
    // 256 * 0.836660
    #[rustfmt::skip]
    face(left, 214, [4, 0, 0, 2, 5, 2 * s], &[
        (0, 0), (1, 0),
        (0, 1), (1, 1), (2, 1), (3, 1),
        (0, 2), (1, 2), (2, 2), (3, 2),
        (0, 3), (1, 3), (2, 3), (3, 3),
        (0, 4), (1, 4), (2, 4), (3, 4),
        (2, 5), (3, 5),
    ]);
    // 256 * 0.670820
    #[rustfmt::skip]
    face(right, 171, [4, 0, 4 * s, -2, 5, 4 * s - 2], &[
        (2, 0), (3, 0),
        (0, 1), (1, 1), (2, 1), (3, 1),
        (0, 2), (1, 2), (2, 2), (3, 2),
        (0, 3), (1, 3), (2, 3), (3, 3),
        (0, 4), (1, 4), (2, 4), (3, 4),
        (0, 5), (1, 5),
    ]);
    out
}
