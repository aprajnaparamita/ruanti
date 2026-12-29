//! Compares the culler with Luanti's own code.
//!
//! The expected numbers were printed by a C++ program that compiled these parts of Luanti 5.17.0
//! unchanged: `ClientMap::updateDrawList`, `touchMapBlocks`, `isMeshOccluded` and
//! `MapBlockComparer`, `Map::isBlockOccluded`, `Camera::getFrustumCuller`, and Irrlicht's camera
//! matrices and `SViewFrustum`. Both programs make the same worlds from a hash.
use super::*;
use std::collections::HashMap;

/// Wrapping arithmetic that is easy to repeat in C++.
fn mix(seed: u32, x: i32, y: i32, z: i32) -> u32 {
    let mut h = seed.wrapping_mul(0x9E37_79B1).wrapping_add(0x7F4A_7C15);
    for (v, factor, shift) in [(x, 0x85EB_CA77, 15), (y, 0xC2B2_AE3D, 13), (z, 0x27D4_EB2F, 16)] {
        h = (h ^ v as u32).wrapping_mul(factor);
        h ^= h >> shift;
    }
    h
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Unrelated blocks: any solid sides, any bounding sphere, and nodes of stone in clumps.
    Noise,
    /// Hills with caves; the blocks are what a mesher would make of the nodes, more or less.
    Hills,
}

struct World {
    kind: Kind,
    seed: u32,
    cell_size: u16,
    /// Luanti's setting `enable_raytraced_culling`.
    rays: bool,
    blocks: HashMap<I16Vec3, BlockInfo>,
}

impl World {
    /// All blocks up to `reach` blocks from the one in the middle, but for a few gaps.
    fn new(kind: Kind, seed: u32, middle: IVec3, reach: i32) -> Self {
        let mut world = World { kind, seed, cell_size: 1, rays: true, blocks: HashMap::new() };
        let axis = |c: i32| (c - reach).max(-2048)..=(c + reach).min(2047);
        for x in axis(middle.x) {
            for y in axis(middle.y) {
                for z in axis(middle.z) {
                    if let Some(info) = world.make_block(x, y, z) {
                        world.blocks.insert(IVec3::new(x, y, z).as_i16vec3(), info);
                    }
                }
            }
        }
        world
    }

    fn make_block(&self, x: i32, y: i32, z: i32) -> Option<BlockInfo> {
        let h = mix(self.seed, x, y, z);
        if self.kind == Kind::Noise {
            let s = mix(self.seed ^ 0x5bd1_e995, x, y, z);
            let center = [16, 20, 24].map(|shift| 45.0 + ((h >> shift) % 61) as f32);
            let mesh = (Vec3::from(center), 10.0 + ((h >> 8) % 160) as f32);
            return (!h.is_multiple_of(16)).then_some(BlockInfo {
                solid_sides: (s & s >> 6 & 63) as u8,
                mesh: (!(h >> 4).is_multiple_of(4)).then_some(mesh),
            });
        }
        if h.is_multiple_of(24) {
            return None;
        }
        // Every fifth node is enough to go by.
        let first = IVec3::new(x, y, z) * 16;
        let steps = || (0..16).map(|i| (i % 4 * 5, i / 4 * 5));
        let stone = (0..4)
            .flat_map(|k| steps().map(move |(i, j)| IVec3::new(i, j, k * 5)))
            .filter(|&p| self.is_stone(first + p))
            .count();
        let sides: [fn(i32, i32) -> IVec3; 6] = [
            |i, j| IVec3::new(0, i, j),
            |i, j| IVec3::new(15, i, j),
            |i, j| IVec3::new(i, 0, j),
            |i, j| IVec3::new(i, 15, j),
            |i, j| IVec3::new(i, j, 0),
            |i, j| IVec3::new(i, j, 15),
        ];
        let solid =
            |side: &fn(i32, i32) -> IVec3| steps().all(|(i, j)| self.is_stone(first + side(i, j)));
        let mesh = (Vec3::splat(75.0), 100.0 + ((h >> 8) % 40) as f32);
        Some(BlockInfo {
            solid_sides: (0..6).fold(0, |m, k| m | u8::from(solid(&sides[k])) << k),
            mesh: (stone != 0 && stone != 64).then_some(mesh),
        })
    }

    fn is_stone(&self, p: IVec3) -> bool {
        if self.kind == Kind::Noise {
            return mix(self.seed + 1, p.x >> 1, p.y >> 1, p.z >> 1) % 8 < self.seed % 4;
        }
        let wave = |v: i32, length: i32| (v.rem_euclid(length) - length / 2).abs();
        let height = wave(p.x + 31, 96) / 2 + wave(p.z, 64) / 2 + wave(p.x + p.z, 40) / 3 - 20;
        let cave = mix(self.seed + 2, p.x >> 3, p.y >> 3, p.z >> 3).is_multiple_of(5);
        p.y < height && !cave
    }

    /// Whether light passes through a node, if it is loaded.
    fn node(&self, p: IVec3) -> Option<bool> {
        let loaded = self.blocks.contains_key(&block_at(p).as_i16vec3());
        loaded.then(|| !self.is_stone(p))
    }
}

impl BlockSource for World {
    fn block(&self, pos: I16Vec3) -> Option<BlockInfo> {
        self.blocks.get(&pos).copied()
    }
    fn is_mesh_occluded(&self, pos: I16Vec3, camera_node: IVec3) -> bool {
        self.rays && is_block_occluded(pos, camera_node, self.cell_size, &|p| self.node(p))
    }
    fn loaded_blocks(&self) -> Option<Box<dyn Iterator<Item = I16Vec3> + '_>> {
        Some(Box::new(self.blocks.keys().copied()))
    }
}

/// FNV-1a of the coordinates, in order.
fn hash_of(blocks: impl IntoIterator<Item = I16Vec3>) -> u64 {
    let bytes = blocks.into_iter().flat_map(|p| p.to_array()).flat_map(i16::to_le_bytes);
    bytes.fold(0xcbf2_9ce4_8422_2325, |h, byte| (h ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3))
}

/// The columns of a line, before and after the bar.
fn columns(line: &str) -> (Vec<&str>, Vec<&str>) {
    let (input, output) = line.split_once(" | ").unwrap();
    (input.split(' ').collect(), output.split(' ').collect())
}

fn number<T: std::str::FromStr>(text: &str) -> T {
    text.parse().ok().unwrap_or_else(|| panic!("{text} is not a number"))
}

fn vector(columns: &[&str]) -> Vec3 {
    Vec3::new(number(columns[0]), number(columns[1]), number(columns[2]))
}

fn kind(column: &str) -> Kind {
    if column == "0" { Kind::Noise } else { Kind::Hills }
}

fn camera(position: Vec3, direction: Vec3, up: Vec3, fov: &str, aspect: &str) -> CullCamera {
    let fov_y = number::<f32>(fov).to_radians();
    let fov_x = 2.0 * (number::<f32>(aspect) * (fov_y * 0.5).tan()).atan();
    CullCamera { position, direction: direction.normalize(), up, fov_x, fov_y }
}

fn check_walk(line: &str) {
    let (input, output) = columns(line);
    let position = vector(&input[2..]);
    let camera = camera(position, vector(&input[5..]), Vec3::Y, input[8], input[9]);
    let wanted_range: f32 = number(input[10]);
    let node = node_at(position);
    let reach = (wanted_range / 16.0) as i32 + 6;
    let mut world = World::new(kind(input[0]), number(input[1]), block_at(node), reach);
    world.cell_size = number(input[11]);
    world.rays = input[14] == "1";
    let (walks, noclip) = (input[12] == "bfs", input[13] == "1");
    let settings = CullSettings {
        wanted_range,
        range_all: input[12] == "all",
        occlusion_culling: true,
        mesh_cell_size: world.cell_size,
        camera_in_solid: noclip && world.node(node) != Some(true),
    };

    let mut culler = Culler::new();
    culler.set_method(if walks { CullMethod::BreadthFirst } else { CullMethod::Loops });
    culler.begin(&camera, &settings);
    while !culler.step(&world, 1000) {}
    let stats = culler.stats();
    if walks {
        assert_eq!(stats.visited, number::<u32>(output[0]), "visited: {line}");
    }
    assert_eq!(stats.frustum_culled, number::<u32>(output[1]), "outside of the picture: {line}");
    assert_eq!(stats.occlusion_culled, number::<u32>(output[2]), "hidden: {line}");
    assert_eq!(stats.drawn, number::<u32>(output[3]), "drawn: {line}");
    let list = culler.draw_list().iter().copied();
    assert_eq!(format!("{:016x}", hash_of(list)), output[4], "list: {line}");

    let range = ViewRange::new(position, &settings);
    let used = world.blocks.iter().filter(|&(&pos, info)| range.contains(pos, info.mesh));
    let used: Vec<_> = used.map(|(pos, _)| pos.as_ivec3()).collect();
    assert_eq!(used.len(), number::<usize>(output[5]), "in range: {line}");
    let sum = used.iter().fold(0u32, |sum, p| sum.wrapping_add(mix(99, p.x, p.y, p.z)));
    assert_eq!(format!("{sum:08x}"), output[6], "blocks in range: {line}");
}

fn check_rays(line: &str) {
    let (input, output) = columns(line);
    let world = World::new(kind(input[0]), number(input[1]), IVec3::ZERO, 9);
    let camera_node = vector(&input[2..]).as_ivec3();
    let mut hidden = Vec::new();
    for z in -6..=6 {
        for y in -6..=6 {
            for x in -6..=6 {
                let pos = I16Vec3::new(x, y, z);
                let node = |p| world.node(p);
                if world.blocks.contains_key(&pos)
                    && is_block_occluded(pos, camera_node, number(input[5]), &node)
                {
                    hidden.push(pos);
                }
            }
        }
    }
    assert_eq!(hidden.len(), number::<usize>(output[0]), "{line}");
    assert_eq!(format!("{:016x}", hash_of(hidden)), output[1], "{line}");
}

fn check_planes(line: &str) {
    let (input, output) = columns(line);
    let (position, direction, up) = (vector(&input[..]), vector(&input[3..]), vector(&input[6..]));
    let frustum = Frustum::new(&camera(position, direction, up, input[9], input[10]));
    for (normal, expected) in frustum.normals().into_iter().zip(output.chunks(3)) {
        assert!(normal.distance(vector(expected)) < 2e-6, "{normal} in {line}");
    }
}

#[test]
fn draw_lists() {
    // Kind of world, seed; camera position, direction, vertical field of view in degrees, aspect
    // ratio; viewing range, cell size, culler (or range_all), noclip, rays | blocks visited,
    // culled by frustum, culled by rays, drawn, hash of the list; blocks in use, their sum.
    "\
1 295 294.100006 -56.5999985 439 -9 -8 8 50 2 64.75 4 bfs 0 1 | 29 4 0 4 15ae7d3371b5464c 365 c2687d5a
1 872 405.200012 -57.5 -957.599976 7 7 1 43 2 80 1 bfs 1 1 | 394 62 29 66 75742a2214f6d833 664 1da3d9be
1 344 -33047.3984 66.6999969 77577.8984 -2 3 2 78 2.30000019 23.75 1 all 0 1 | 0 2132 0 272 f8ccc586489a0aa0 3260 cd4a5955
0 926 323372.188 374.600006 -323216.312 -6 3 -9 96 2.0999999 78.5 1 bfs 0 1 | 182 20 54 70 50309ea1cb88b644 606 329fd5af
1 834 -34158.8984 133.800003 77958.7969 -4 -4 -1 65 1.20000005 42 1 loops 0 1 | 0 13 0 73 a125c8a8c0b416cd 110 9de3d8ff
1 935 -33093.3984 28.2000008 77490.1016 -3 -2 -2 41 1.4000001 48.25 1 loops 0 0 | 0 45 0 97 84e3a4efe90686b9 161 54fb73e1
0 103 190.300003 258 -862.599976 -4 -2 10 70 1 50.5 1 bfs 0 1 | 107 19 15 40 752d8c1fa5c49c13 187 d7270fc5
0 695 323414.406 -183.199997 -323848.812 2 -10 -9 61 2.30000019 84.75 1 bfs 0 1 | 166 22 43 73 68c842e354dd1813 748 fe326d2b
1 211 828.099976 -37.7999992 -609.599976 9 0 -9 39 0.5 65 2 bfs 1 0 | 110 25 0 23 05627885607c498c 371 3a074d72
0 139 16.3999996 323863.812 -851.5 7 0 6 122 0.5 78.5 4 bfs 0 0 | 45 5 0 5 1601cb7c1627abc1 613 503b041a
0 154 324321.5 -16.3999996 -323317.594 0 -8 -9 53 0.600000024 58.5 2 loops 0 1 | 0 115 12 28 c38f20cf1397f8d5 268 f748b487
0 383 -188.100006 62.0999985 -11.6999998 7 3 -8 53 1.70000005 56.25 1 bfs 0 1 | 116 18 23 39 571c032ab67689ec 241 ee5af499
1 774 -33125.6016 579.700012 78494.5 9 -4 -8 128 0.5 75 3 loops 0 1 | 0 194 18 10 b8cc6b86fb016c4f 472 cc34680f
1 895 309590.188 -126 -309819.594 -8 4 -1 38 0.800000012 72 1 bfs 0 1 | 89 15 30 34 bd9e06c3c7d9a590 496 75ece783
0 521 -596.5 350.799988 556.5 0 7 0 111 0.600000024 66.25 1 bfs 0 0 | 185 17 0 86 512111096b53eae1 385 9507405a
0 624 323728.188 294.799988 -324328 -2 -2 7 108 2.30000019 80.75 5 bfs 0 1 | 31 3 0 3 bcd4e1d8581232f7 660 95964f6c
1 732 3.5 -130.899994 103.300003 6 4 1 76 0.800000012 27.25 1 bfs 0 0 | 92 0 0 35 9fd7948ee35f0e1d 49 6980faa7
1 864 -723.5 225.5 468.299988 -9 9 8 68 0.899999976 45.25 1 bfs 0 0 | 304 37 0 41 ea48810816d788eb 132 1167c860
1 682 323576.688 194.899994 -323171.188 1 -5 -3 92 0.800000012 72.5 1 bfs 1 1 | 482 98 15 175 4ac4c9dd18c29592 486 6fc23db5
0 591 849.700012 323961.312 500 -5 0 5 121 1.4000001 61.25 1 bfs 0 1 | 98 11 29 38 15fe25d8f09d6a2f 324 505d0b60
1 611 67.5999985 274.700012 -25.2999992 6 -6 1 44 0.600000024 33 1 all 0 1 | 0 4051 0 509 6cb7f0117c43434f 4693 ea46bcef
0 675 -709.5 323798.594 966.900024 6 10 3 92 0.600000024 80.75 1 bfs 0 0 | 214 21 0 106 abacd19b255d7711 654 9249a1c2
0 898 -9872.90039 262 5614.1001 -10 -10 7 53 2.30000019 68.25 1 bfs 0 0 | 252 22 0 114 d7916bb469af861a 409 d51a40fa
0 164 309208.812 -115.099998 -309788.812 3 6 -5 109 0.600000024 80.5 2 bfs 0 0 | 96 15 0 31 930943f27b1ceefb 651 41485cdf
0 42 -33890.1992 414.299988 78414.6016 9 3 -3 51 1.29999995 74 3 bfs 1 1 | 69 9 0 8 e45fee89654c5f59 511 73b5d642
1 880 507.700012 103.199997 -254 0 -1 0 46 0.899999976 81.25 3 bfs 1 1 | 54 20 2 10 2757fe0e5a488860 658 06dac6d8"
        .lines()
        .for_each(check_walk);
}

#[test]
fn hidden_blocks() {
    // Kind of world, seed, node of the camera, cell size | hidden blocks, their hash.
    "\
1 807 -71 35 -59 1 | 664 636e209eb0296c0f
1 351 26 28 60 1 | 677 9816f3cf882fe501
1 782 21 -7 -75 1 | 1501 c018382b296c21fd
0 28 43 -14 75 1 | 0 cbf29ce484222325
1 581 33 -60 37 2 | 1987 259775cd497813a5
1 866 28 -11 -57 3 | 1943 9758925ddd418650
1 755 62 -6 -54 1 | 2029 a97097860ce67fc3
0 527 5 -18 66 1 | 1899 61df9e0fc7d4391a
1 633 50 -41 51 3 | 1850 6ed5f2a49b2cb4b8
1 146 -25 8 -27 1 | 934 b4f977fdc24ed898
1 936 -50 -50 17 2 | 1936 1cc1c4ba281662c0
1 143 -59 -20 -62 1 | 2013 75f7a69d473f5524"
        .lines()
        .for_each(check_rays);
}

#[test]
fn frustum_planes() {
    // Camera position, direction, up, vertical field of view in degrees, aspect ratio | normals of
    // the left, right, bottom and top plane.
    "\
33043.5 600 280957.75 0 -1 0 0.200000003 0.899999976 -0.100000001 20 0.5 | 0.4454856 0.08782283 0.8909712 -0.4454856 0.08782283 -0.8909712 -0.8808388 0.1736482 0.4404194 0.8808388 0.1736482 -0.4404194
-33816.5 2590 -216772.25 5 3 4 0 1 0 109 2.4000001 | -0.8557735 -0.4066825 -0.3197829 -0.4998353 -0.4066825 -0.7647052 -0.3832829 -0.8712487 -0.3066267 -0.76805 0.1804492 -0.6144406
227833.5 600 192197.75 -5 -8 9 0 1 0 13 0.600000024 | -0.8459675 0.04184694 -0.5315902 0.8982761 0.04184694 0.4374344 0.3394729 -0.7151048 -0.611051 -0.25265 0.8540213 0.4547698
72193.5 930 248067.75 7 9 -5 0.200000003 0.899999976 -0.100000001 138 3.10000014 | -0.4813279 -0.7238069 0.4943957 -0.6346561 -0.7110295 0.3027356 -0.3303703 -0.9217972 0.2028431 -0.7194476 -0.4279684 0.5470267
229783.5 -1480 34627.75 -7 -7 2 0 1 0 98 1.20000005 | 0.4001361 0.5613022 -0.7244523 0.722468 0.5613022 0.4037076 0.9603125 0.05017933 -0.2743755 0.08587056 0.9960041 -0.02453448
135823.5 220 -103962.25 0 1 0 0 1 0 141 1.10000002 | -0 -0.9518905 -0.3064383 -0 -0.9518905 0.3064383 -0.3338069 -0.9426415 -0 0.3338069 -0.9426415 -0
-206166.5 -2090 -83552.25 -8 6 -3 0.200000003 0.899999976 -0.100000001 17 2.4000001 | 0.4840735 -0.3442746 -0.8044549 0.03333843 -0.0437846 0.9984846 -0.4764446 -0.8787789 0.02735198 0.7029657 0.708888 0.05759349
-237896.5 2540 -219752.25 -3 2 -5 0 1 0 124 2 | 0.6906425 -0.3135512 0.6516889 0.2500113 -0.3135512 0.9160677 0.3513328 -0.7305416 0.5855546 0.5080652 0.1576098 0.8467755
26733.5 160 81417.75 7 -4 6 0 1 0 89 0.400000006 | -0.8604904 0.1456062 0.4882161 0.3508688 0.1456062 -0.9250351 -0.7037423 -0.3753487 -0.6032082 -0.2726605 0.9332932 -0.2337092
-139006.5 -90 -113432.25 -5 -2 5 0.200000003 0.899999976 -0.100000001 124 1.30000007 | 0.3567557 0.2836556 -0.8900927 0.9027911 0.2201631 -0.3694541 0.6618453 -0.2097226 -0.7197064 0.5396941 0.6903384 -0.481833"
        .lines()
        .for_each(check_planes);
}
