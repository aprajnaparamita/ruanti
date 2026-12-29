//! Writes Blitz3D files, for models with a known shape.
use glam::Vec3;

fn numbers(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn whole(values: &[i32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn chunk(name: &str, content: &[Vec<u8>]) -> Vec<u8> {
    let content = content.concat();
    let mut out = name.as_bytes().to_vec();
    out.extend((content.len() as i32).to_le_bytes());
    out.extend(content);
    out
}

pub fn file(root: Vec<u8>) -> Vec<u8> {
    chunk("BB3D", &[whole(&[1]), root])
}

/// A joint, at some distance from its parent.
pub fn joint(name: &str, place: Vec3, inside: &[Vec<u8>]) -> Vec<u8> {
    let mut head = name.as_bytes().to_vec();
    head.push(0);
    // Place, scale, and a rotation with the real part first.
    let [x, y, z] = place.to_array();
    head.extend(numbers(&[x, y, z, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0]));
    chunk("NODE", &[&[head][..], inside].concat())
}

/// Squares with a side of 10 that face -Z, each by its lower left corner. Every inner list is
/// a material. Square number `n` has the vertices `4 * n` (lower left, upper left, upper
/// right, lower right).
pub fn squares(materials: &[&[Vec3]]) -> Vec<u8> {
    let corners = [(0.0, 0.0), (0.0, 1.0), (1.0, 1.0), (1.0, 0.0)];
    // Normals, one set of two texture coordinates.
    let mut vertices = whole(&[1, 1, 2]);
    let mut triangles = Vec::new();
    let mut first = 0;
    for squares in materials {
        let mut list = whole(&[-1]);
        for square in *squares {
            for (x, y) in corners {
                let place = *square + Vec3::new(x, y, 0.0) * 10.0;
                vertices.extend(numbers(&place.to_array()));
                vertices.extend(numbers(&[0.0, 0.0, -1.0, x, 1.0 - y]));
            }
            list.extend(whole(&[0, 1, 2, 0, 2, 3].map(|i| first + i)));
            first += 4;
        }
        triangles.push(chunk("TRIS", &[list]));
    }
    let content = [vec![whole(&[-1]), chunk("VRTS", &[vertices])], triangles].concat();
    chunk("MESH", &content)
}

/// Makes the joint move vertices, with their weights.
pub fn bone(weights: &[(i32, f32)]) -> Vec<u8> {
    let pairs = weights.iter().flat_map(|(v, w)| [v.to_le_bytes(), w.to_le_bytes()].concat());
    chunk("BONE", &[pairs.collect()])
}

/// Animates the place of the joint: frames, counted from 0, and where it is then.
pub fn moves(keys: &[(i32, Vec3)]) -> Vec<u8> {
    let mut content = whole(&[1]);
    for (frame, place) in keys {
        // The file counts from 1.
        content.extend(whole(&[frame + 1]));
        content.extend(numbers(&place.to_array()));
    }
    chunk("KEYS", &[content])
}
