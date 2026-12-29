//! A made-up world for the page's demo: hills, lakes, trees and a row of exhibits that
//! between them use every kind of material the node renderer knows. It needs no server and
//! no files: the textures are painted here too.
use glam::{I16Vec3, IVec3, Vec2, Vec3};
use ruanti_types::{
    Aabb, AlphaMode, BS, Color, DrawCmd, DrawList, DrawType, FontStyle, LiquidType, MapBlock,
    MapNode, NodeBox, NodeDef, NodeDefs, ParamType, ParamType2, Rect, TileAnimation, TileDef,
    block_index,
};
use std::collections::HashMap;
use std::f32::consts::TAU;

/// Content ids of the demo's nodes.
pub mod id {
    pub const STONE: u16 = 0;
    pub const DIRT: u16 = 1;
    pub const GRASS: u16 = 2;
    pub const SAND: u16 = 3;
    pub const TRUNK: u16 = 4;
    pub const LEAVES: u16 = 5;
    pub const WATER: u16 = 6;
    pub const WATER_FLOWING: u16 = 7;
    pub const LAVA: u16 = 8;
    pub const LAVA_FLOWING: u16 = 9;
    pub const GLASS: u16 = 10;
    pub const STAINED: u16 = 11;
    pub const FROST: u16 = 12;
    pub const TORCH: u16 = 13;
    pub const TALL_GRASS: u16 = 14;
    pub const FLOWER: u16 = 15;
    pub const FENCE: u16 = 16;
    pub const PLANKS: u16 = 17;
    pub const SLAB: u16 = 18;
    pub const STAIR: u16 = 19;
    pub const RAIL: u16 = 20;
    pub const SIGN: u16 = 21;
    pub const FIRE: u16 = 22;
    pub const KELP: u16 = 23;
    pub const LAMP: u16 = 24;
    pub const BRICK: u16 = 25;
    pub const SLIME: u16 = 26;
    pub const TAR: u16 = 27;
    pub const OIL: u16 = 28;
}

/// Lowest and highest node of the world.
const MIN_Y: i32 = -32;
const MAX_Y: i32 = 47;
/// Height of the flat ground around the start, where the exhibits stand.
const PLATEAU: i32 = 4;
/// Blocks per column of the world.
const LAYERS: i32 = (MAX_Y + 1 - MIN_Y) / 16;

fn hash(x: i32, y: i32, seed: u32) -> u32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1)
        ^ (y as u32).wrapping_mul(0x85EB_CA77)
        ^ seed.wrapping_mul(0xC2B2_AE3D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^ (h >> 15)
}

/// Smooth noise between -1 and 1 that changes once per unit.
fn noise(x: f32, z: f32, seed: u32) -> f32 {
    let (x0, z0) = (x.floor(), z.floor());
    let ease = |t: f32| t * t * (3.0 - 2.0 * t);
    let (u, v) = (ease(x - x0), ease(z - z0));
    let corner = |dx: i32, dz: i32| {
        (hash(x0 as i32 + dx, z0 as i32 + dz, seed) >> 8) as f32 / 8_388_608.0 - 1.0
    };
    let near = corner(0, 0) + (corner(1, 0) - corner(0, 0)) * u;
    let far = corner(0, 1) + (corner(1, 1) - corner(0, 1)) * u;
    near + (far - near) * v
}

/// The topmost node of the ground at a place, before anything was built or dug there.
pub fn height(x: i32, z: i32) -> i32 {
    let (fx, fz) = (x as f32, z as f32);
    let hills = 5.0 + 9.0 * noise(fx / 56.0, fz / 56.0, 1) + 3.5 * noise(fx / 17.0, fz / 17.0, 2);
    let ridge = noise(fx / 120.0, fz / 120.0, 3).max(0.0);
    let wild = hills + 24.0 * ridge * ridge;
    let t = ((x.abs().max(z.abs()) as f32 - 17.0) / 12.0).clamp(0.0, 1.0);
    let t = t * t * (3.0 - 2.0 * t);
    (PLATEAU as f32 * (1.0 - t) + wild * t).round().clamp(-20.0, 38.0) as i32
}

fn tile(name: &str) -> TileDef {
    TileDef { name: name.into(), ..Default::default() }
}

/// A tile whose texture holds frames of 16 by 16 below each other.
fn moving(name: &str, seconds: f32) -> TileDef {
    let animation = TileAnimation::VerticalFrames { aspect_w: 16, aspect_h: 16, length: seconds };
    TileDef { animation, ..tile(name) }
}

fn all(t: TileDef) -> [TileDef; 6] {
    std::array::from_fn(|_| t.clone())
}

fn node(name: &str, drawtype: DrawType, tiles: [TileDef; 6]) -> NodeDef {
    // What a server sends for a node that does not say how its alpha is to be used.
    let alpha = match drawtype {
        DrawType::Normal | DrawType::Liquid | DrawType::FlowingLiquid => AlphaMode::Opaque,
        DrawType::NodeBox | DrawType::Mesh => AlphaMode::LegacyCompat,
        _ => AlphaMode::Clip,
    };
    NodeDef { name: format!("synth:{name}"), drawtype, tiles, alpha, ..Default::default() }
}

/// Light and sunlight pass through.
fn open(def: NodeDef) -> NodeDef {
    NodeDef {
        param_type: ParamType::Light,
        light_propagates: true,
        sunlight_propagates: true,
        walkable: false,
        ..def
    }
}

fn liquid(name: &str, kind: LiquidType, source: u16, flowing: u16, t: TileDef) -> NodeDef {
    let open_top = TileDef { backface_culling: false, ..t.clone() };
    let drawtype = if kind == LiquidType::Source { DrawType::Liquid } else { DrawType::FlowingLiquid };
    let mut tiles = all(t.clone());
    tiles[0] = open_top.clone();
    let mut special_tiles: [TileDef; 6] = Default::default();
    special_tiles[0] = open_top.clone();
    special_tiles[1] = open_top;
    NodeDef {
        special_tiles,
        param_type: ParamType::Light,
        param_type_2: if kind == LiquidType::Flowing { ParamType2::FlowingLiquid } else { ParamType2::None },
        light_propagates: true,
        walkable: false,
        liquid_type: kind,
        liquid_alternative_source_id: source,
        liquid_alternative_flowing_id: flowing,
        ..node(name, drawtype, tiles)
    }
}

/// The node types of the demo world.
pub fn node_defs() -> NodeDefs {
    use DrawType::{
        AllFacesOptional, Fencelike, Firelike, Glasslike, Normal, Plantlike, PlantlikeRooted,
        Raillike, Signlike, Torchlike,
    };
    let mut defs = NodeDefs::default();
    let px = BS / 16.0;
    let cube = |x0: f32, y0: f32, z0: f32, x1: f32, y1: f32, z1: f32| {
        Aabb::new(Vec3::new(x0, y0, z0) * px, Vec3::new(x1, y1, z1) * px)
    };

    defs.insert(id::STONE, node("stone", Normal, all(tile("synth_stone.tga"))));
    defs.insert(id::DIRT, node("dirt", Normal, all(tile("synth_dirt.tga"))));
    let mut grass = node("grass", Normal, all(tile("synth_dirt.tga")));
    grass.tiles[0] = tile("synth_grass.tga");
    for side in &mut grass.overlay_tiles[2..] {
        *side = tile("synth_grass_side.tga");
    }
    defs.insert(id::GRASS, grass);
    defs.insert(id::SAND, node("sand", Normal, all(tile("synth_sand.tga"))));
    let mut trunk = node("trunk", Normal, all(tile("synth_bark.tga")));
    trunk.tiles[0] = tile("synth_trunk_top.tga");
    trunk.tiles[1] = tile("synth_trunk_top.tga");
    defs.insert(id::TRUNK, trunk);
    defs.insert(
        id::LEAVES,
        NodeDef {
            alpha: AlphaMode::Clip,
            waving: 1,
            param_type: ParamType::Light,
            light_propagates: true,
            ..node("leaves", AllFacesOptional, all(tile("synth_leaves.tga")))
        },
    );

    let water = |name: &str, kind| NodeDef {
        alpha: AlphaMode::Blend,
        waving: 3,
        ..liquid(name, kind, id::WATER, id::WATER_FLOWING, moving("synth_water.tga", 2.4))
    };
    defs.insert(id::WATER, water("water", LiquidType::Source));
    let mut flowing = water("water_flowing", LiquidType::Flowing);
    flowing.special_tiles[0] = moving("synth_water_flow.tga", 0.9);
    flowing.special_tiles[1] = moving("synth_water_flow.tga", 0.9);
    for t in &mut flowing.special_tiles[..2] {
        t.backface_culling = false;
    }
    defs.insert(id::WATER_FLOWING, flowing);
    let lava = |name: &str, kind| NodeDef {
        waving: 3,
        light_source: 14,
        ..liquid(name, kind, id::LAVA, id::LAVA_FLOWING, moving("synth_lava.tga", 3.0))
    };
    defs.insert(id::LAVA, lava("lava", LiquidType::Source));
    defs.insert(id::LAVA_FLOWING, lava("lava_flowing", LiquidType::Flowing));
    defs.insert(
        id::SLIME,
        NodeDef {
            alpha: AlphaMode::Clip,
            waving: 3,
            ..liquid("slime", LiquidType::Source, id::SLIME, id::SLIME, tile("synth_slime.tga"))
        },
    );
    defs.insert(
        id::TAR,
        liquid("tar", LiquidType::Source, id::TAR, id::TAR, tile("synth_tar.tga")),
    );
    defs.insert(
        id::OIL,
        NodeDef {
            alpha: AlphaMode::Blend,
            ..liquid("oil", LiquidType::Source, id::OIL, id::OIL, tile("synth_oil.tga"))
        },
    );

    defs.insert(
        id::GLASS,
        NodeDef {
            alpha: AlphaMode::Clip,
            walkable: true,
            ..open(node("glass", Glasslike, all(tile("synth_glass.tga"))))
        },
    );
    defs.insert(
        id::STAINED,
        NodeDef {
            alpha: AlphaMode::Blend,
            walkable: true,
            ..open(node("stained_glass", Glasslike, all(tile("synth_stained.tga"))))
        },
    );
    defs.insert(
        id::FROST,
        NodeDef {
            alpha: AlphaMode::Blend,
            param_type: ParamType::Light,
            light_propagates: true,
            ..node("frost", Normal, all(tile("synth_frost.tga")))
        },
    );
    let mut torch = open(node("torch", Torchlike, all(tile("synth_torch.tga"))));
    torch.tiles[1] = tile("synth_torch.tga^[transformFY");
    torch.param_type_2 = ParamType2::WallMounted;
    torch.light_source = 13;
    defs.insert(id::TORCH, torch);
    defs.insert(
        id::TALL_GRASS,
        NodeDef {
            waving: 1,
            buildable_to: true,
            ..open(node("tall_grass", Plantlike, all(tile("synth_tallgrass.tga"))))
        },
    );
    defs.insert(id::FLOWER, open(node("flower", Plantlike, all(tile("synth_flower.tga")))));
    defs.insert(
        id::FENCE,
        NodeDef { walkable: true, ..open(node("fence", Fencelike, all(tile("synth_wood.tga")))) },
    );
    defs.insert(id::PLANKS, node("planks", Normal, all(tile("synth_wood.tga"))));
    defs.insert(
        id::SLAB,
        NodeDef {
            node_box: NodeBox::Fixed(vec![cube(-8.0, -8.0, -8.0, 8.0, 0.0, 8.0)]),
            walkable: true,
            ..open(node("slab", DrawType::NodeBox, all(tile("synth_wood.tga"))))
        },
    );
    defs.insert(
        id::STAIR,
        NodeDef {
            node_box: NodeBox::Fixed(vec![
                cube(-8.0, -8.0, -8.0, 8.0, 0.0, 8.0),
                cube(-8.0, 0.0, 0.0, 8.0, 8.0, 8.0),
            ]),
            param_type_2: ParamType2::FaceDir,
            walkable: true,
            ..open(node("stair", DrawType::NodeBox, all(tile("synth_wood.tga"))))
        },
    );
    let mut rail = open(node("rail", Raillike, all(tile("synth_rail.tga"))));
    rail.tiles[1] = tile("synth_rail_curved.tga");
    rail.tiles[2] = tile("synth_rail_t.tga");
    rail.tiles[3] = tile("synth_rail_cross.tga");
    defs.insert(id::RAIL, rail);
    let mut sign = open(node("sign", Signlike, all(tile("synth_sign.tga"))));
    sign.param_type_2 = ParamType2::WallMounted;
    defs.insert(id::SIGN, sign);
    defs.insert(
        id::FIRE,
        NodeDef {
            light_source: 13,
            ..open(node("fire", Firelike, all(moving("synth_fire.tga", 0.8))))
        },
    );
    let mut kelp = node("kelp", PlantlikeRooted, all(tile("synth_sand.tga")));
    kelp.special_tiles[0] = TileDef { backface_culling: false, ..tile("synth_kelp.tga") };
    kelp.param_type_2 = ParamType2::Leveled;
    defs.insert(id::KELP, kelp);
    defs.insert(
        id::LAMP,
        NodeDef { light_source: 14, ..node("lamp", Normal, all(moving("synth_lamp.tga", 1.6))) },
    );
    defs.insert(id::BRICK, node("brick", Normal, all(tile("synth_brick.tga"))));
    defs
}

/// The world, cut into map blocks.
pub struct Synth {
    pub defs: NodeDefs,
    /// First block and number of blocks along each axis.
    first: IVec3,
    size: IVec3,
    blocks: Vec<MapBlock>,
}

/// What the light spreading needs to know about a node type.
#[derive(Clone, Copy, Default)]
struct Lit {
    /// Light passes, and the node stores how much it has.
    passes: bool,
    sun: bool,
    source: u8,
}

impl Synth {
    /// Where the camera starts, in nodes, with yaw and pitch in degrees.
    pub const START: (Vec3, f32, f32) = (Vec3::new(0.5, 7.2, -15.0), 0.0, -6.0);

    /// A world of `radius` blocks around the start in each horizontal direction.
    pub fn new(radius: i16) -> Self {
        let radius = i32::from(radius.clamp(2, 24));
        let size = IVec3::new(radius * 2, LAYERS, radius * 2);
        let air = MapBlock {
            nodes: Box::new([MapNode::AIR; 4096]),
            is_underground: false,
            generated: true,
            lighting_complete: 0xFFFF,
            meta: HashMap::new(),
        };
        let mut world = Synth {
            defs: node_defs(),
            first: IVec3::new(-radius, MIN_Y / 16, -radius),
            size,
            blocks: vec![air; (size.x * size.y * size.z) as usize],
        };
        world.terrain();
        world.plants();
        world.exhibits();
        world.light();
        world
    }

    /// Positions of all blocks.
    pub fn positions(&self) -> impl Iterator<Item = I16Vec3> + '_ {
        let (first, size) = (self.first, self.size);
        (0..size.z).flat_map(move |z| {
            (0..size.y).flat_map(move |y| {
                (0..size.x).map(move |x| (first + IVec3::new(x, y, z)).as_i16vec3())
            })
        })
    }

    pub fn block(&self, pos: I16Vec3) -> Option<&MapBlock> {
        let at = pos.as_ivec3() - self.first;
        let inside = at.cmpge(IVec3::ZERO).all() && at.cmplt(self.size).all();
        inside.then(|| &self.blocks[((at.z * self.size.y + at.y) * self.size.x + at.x) as usize])
    }

    /// The blocks with their positions, in the order of `positions`.
    pub fn into_blocks(self) -> (NodeDefs, Vec<(I16Vec3, MapBlock)>) {
        let positions: Vec<I16Vec3> = self.positions().collect();
        (self.defs, positions.into_iter().zip(self.blocks).collect())
    }

    fn slot(&self, p: IVec3) -> Option<(usize, usize)> {
        let at: IVec3 = (p >> 4) - self.first;
        if at.cmplt(IVec3::ZERO).any() || at.cmpge(self.size).any() {
            return None;
        }
        let inner = p & 15;
        Some((
            ((at.z * self.size.y + at.y) * self.size.x + at.x) as usize,
            block_index(inner.x as usize, inner.y as usize, inner.z as usize),
        ))
    }

    pub fn node(&self, p: IVec3) -> Option<MapNode> {
        let (block, index) = self.slot(p)?;
        Some(self.blocks[block].nodes[index])
    }

    fn node_mut(&mut self, p: IVec3) -> Option<&mut MapNode> {
        let (block, index) = self.slot(p)?;
        Some(&mut self.blocks[block].nodes[index])
    }

    fn set(&mut self, x: i32, y: i32, z: i32, content: u16) {
        self.set2(x, y, z, content, 0);
    }

    fn set2(&mut self, x: i32, y: i32, z: i32, content: u16, param2: u8) {
        if let Some(node) = self.node_mut(IVec3::new(x, y, z)) {
            *node = MapNode { content, param1: 0, param2 };
        }
    }

    fn is(&self, x: i32, y: i32, z: i32, content: u16) -> bool {
        self.node(IVec3::new(x, y, z)).is_some_and(|n| n.content == content)
    }

    /// Nodes along x and z.
    fn span(&self) -> (std::ops::Range<i32>, std::ops::Range<i32>) {
        let (x, z) = (self.first.x * 16, self.first.z * 16);
        (x..x + self.size.x * 16, z..z + self.size.z * 16)
    }

    fn terrain(&mut self) {
        let (xs, zs) = self.span();
        for z in zs {
            for x in xs.clone() {
                let top = height(x, z);
                let beach = top <= 1;
                for y in MIN_Y..=MAX_Y.min(top.max(0)) {
                    let content = if y > top {
                        id::WATER
                    } else if y == top && top > 30 {
                        id::STONE
                    } else if y == top {
                        if beach { id::SAND } else { id::GRASS }
                    } else if y >= top - 3 {
                        if beach { id::SAND } else { id::DIRT }
                    } else {
                        id::STONE
                    };
                    self.set(x, y, z, content);
                }
            }
        }
    }

    fn plants(&mut self) {
        let (xs, zs) = self.span();
        for z in zs.clone() {
            for x in xs.clone() {
                let top = height(x, z);
                let wild = x.abs().max(z.abs()) > 19;
                let edge = x - xs.start < 3 || xs.end - x <= 3 || z - zs.start < 3 || zs.end - z <= 3;
                if self.is(x, top, z, id::GRASS) {
                    if wild && !edge && top < 27 && hash(x, z, 7).is_multiple_of(67) {
                        self.tree(x, top + 1, z);
                    } else if hash(x, z, 11).is_multiple_of(9) {
                        self.set(x, top + 1, z, id::TALL_GRASS);
                    } else if hash(x, z, 12).is_multiple_of(61) {
                        self.set(x, top + 1, z, id::FLOWER);
                    }
                } else if top <= -3 && hash(x, z, 13).is_multiple_of(19) {
                    let tall = (2 + hash(x, z, 14) % 3).min((-top - 1) as u32);
                    self.set2(x, top, z, id::KELP, (tall * 16) as u8);
                }
            }
        }
    }

    fn tree(&mut self, x: i32, y: i32, z: i32) {
        let tall = 4 + (hash(x, z, 8) % 3) as i32;
        for dy in tall - 2..=tall + 1 {
            let r: i32 = if dy > tall { 1 } else { 2 };
            for dz in -r..=r {
                for dx in -r..=r {
                    let corner = dx.abs() == r && dz.abs() == r;
                    if corner && (dy >= tall || hash(x + dx, z + dz, dy as u32).is_multiple_of(2)) {
                        continue;
                    }
                    if self.is(x + dx, y + dy, z + dz, ruanti_types::CONTENT_AIR) {
                        self.set(x + dx, y + dy, z + dz, id::LEAVES);
                    }
                }
            }
        }
        for dy in 0..tall {
            self.set(x, y + dy, z, id::TRUNK);
        }
    }

    /// One of each kind of node, in rows in front of the start.
    fn exhibits(&mut self) {
        let g = PLATEAU;
        let f = g + 1;
        // Nothing grows where the exhibits stand.
        for z in -8..=15 {
            for x in -15..=15 {
                self.set(x, f, z, ruanti_types::CONTENT_AIR);
            }
        }
        // Pools in the ground: lava, tar, slime, oil and water.
        for (x0, content) in [(-13, id::LAVA), (-10, id::TAR), (-7, id::SLIME), (-4, id::OIL)] {
            for z in 2..=3 {
                for x in x0..=x0 + 1 {
                    self.set(x, g, z, content);
                }
            }
        }
        for z in 1..=4 {
            for x in 3..=6 {
                self.set(x, g, z, id::WATER);
                self.set(x, g - 1, z, id::WATER);
                self.set(x, g - 2, z, id::SAND);
            }
        }
        self.set2(4, g - 2, 2, id::KELP, 24);

        // Rails with a crossing, a branch and a bend.
        for x in -10..=10 {
            self.set(x, f, -3, id::RAIL);
        }
        for z in -7..=0 {
            self.set(0, f, z, id::RAIL);
        }
        for z in -2..=-1 {
            self.set(-5, f, z, id::RAIL);
            self.set(10, f, z, id::RAIL);
        }

        // A fence with a corner.
        for x in -14..=-10 {
            self.set(x, f, 8, id::FENCE);
        }
        for z in 9..=10 {
            self.set(-14, f, z, id::FENCE);
        }
        // Planks with stairs and slabs.
        for z in 8..=10 {
            for x in -8..=-6 {
                self.set(x, f, z, id::PLANKS);
            }
        }
        for (i, x) in (-8..=-6).enumerate() {
            self.set2(x, f + 1, 8, id::STAIR, i as u8);
        }
        self.set2(-8, f + 1, 9, id::STAIR, 3);
        self.set(-7, f + 1, 9, id::SLAB);
        self.set(-6, f + 1, 10, id::PLANKS);
        // A glass house with a torch inside.
        for z in 8..=10 {
            for x in -3..=-1 {
                self.set(x, f, z, id::BRICK);
                for y in f + 1..=f + 3 {
                    let inside = x == -2 && z == 9 && y < f + 3;
                    self.set(x, y, z, if inside { ruanti_types::CONTENT_AIR } else { id::GLASS });
                }
            }
        }
        self.set2(-2, f + 1, 9, id::TORCH, 1);
        // Frost, and two walls of stained glass behind each other with lamps behind them.
        self.set(1, f, 8, id::FROST);
        self.set(1, f + 1, 8, id::FROST);
        self.set(2, f, 8, id::FROST);
        for x in 4..=6 {
            for y in f..=f + 2 {
                self.set(x, y, 9, id::STAINED);
            }
            for y in f..=f + 1 {
                self.set(x, y, 11, id::STAINED);
            }
        }
        for y in f..=f + 2 {
            self.set(5, y, 13, id::LAMP);
        }
        // A wall with a sign and two torches.
        for x in 9..=11 {
            for y in f..=f + 2 {
                self.set(x, y, 9, id::BRICK);
            }
        }
        self.set2(10, f + 1, 8, id::SIGN, 4);
        self.set2(9, f + 1, 8, id::TORCH, 4);
        self.set2(11, f + 1, 8, id::TORCH, 4);
        // Fire.
        self.set(13, f, 6, id::BRICK);
        self.set(13, f + 1, 6, id::FIRE);
        // Water falling from a pillar.
        for y in f..=f + 5 {
            self.set(13, y, 12, id::BRICK);
            self.set2(12, y, 12, id::WATER_FLOWING, 0x08 | 7);
        }
        self.set(13, f + 6, 12, id::WATER);
        self.set2(12, f + 6, 12, id::WATER_FLOWING, 7);
        for (dx, dz, level) in [(-1, 0, 6), (0, -1, 6), (0, 1, 6), (-2, 0, 4), (-1, -1, 4), (-1, 1, 4)] {
            self.set2(12 + dx, f, 12 + dz, id::WATER_FLOWING, level);
        }
    }

    /// Fills in `param1`: sunlight from above and the light of lamps, spread the way Luanti
    /// spreads it, one step darker per node.
    fn light(&mut self) {
        let mut lit = vec![Lit::default(); self.defs.len()];
        for (content, def) in self.defs.iter() {
            lit[content as usize] = Lit {
                passes: def.light_propagates && def.param_type == ParamType::Light,
                sun: def.sunlight_propagates,
                source: def.light_source,
            };
        }
        let (xs, zs) = self.span();
        let width = xs.len();
        // The lowest node of each column that the sun reaches.
        let mut sunlit = vec![MAX_Y + 1; width * zs.len()];
        let mut lamps = Vec::new();
        for z in zs.clone() {
            for x in xs.clone() {
                let mut sun = true;
                for y in (MIN_Y..=MAX_Y).rev() {
                    let Some(node) = self.node_mut(IVec3::new(x, y, z)) else { continue };
                    let kind = lit[node.content as usize];
                    sun &= kind.passes && kind.sun;
                    if sun {
                        node.param1 = 15;
                        sunlit[(z - zs.start) as usize * width + (x - xs.start) as usize] = y;
                    }
                    if kind.source > 0 {
                        lamps.push((IVec3::new(x, y, z), kind.source));
                    }
                }
            }
        }

        const AROUND: [IVec3; 6] =
            [IVec3::X, IVec3::NEG_X, IVec3::Y, IVec3::NEG_Y, IVec3::Z, IVec3::NEG_Z];
        // Lamps first: their light counts by day and by night.
        let mut queue = Vec::new();
        for (at, level) in lamps {
            if let Some(node) = self.node_mut(at)
                && lit[node.content as usize].passes
            {
                node.param1 = (node.param1 & 15).max(level) | level << 4;
            }
            queue.push((at, level));
        }
        while let Some((at, level)) = queue.pop() {
            for step in AROUND {
                let Some(node) = self.node_mut(at + step) else { continue };
                if lit[node.content as usize].passes && node.param1 >> 4 < level - 1 {
                    node.param1 = (node.param1 & 15).max(level - 1) | (level - 1) << 4;
                    if level > 2 {
                        queue.push((at + step, level - 1));
                    }
                }
            }
        }
        // Then daylight, from the places where a sunlit node has a darker one beside or
        // below it.
        let lowest = |x: i32, z: i32| {
            let inside = xs.contains(&x) && zs.contains(&z);
            inside.then(|| sunlit[(z - zs.start) as usize * width + (x - xs.start) as usize])
        };
        let mut queue = Vec::new();
        for z in zs.clone() {
            for x in xs.clone() {
                let Some(from) = lowest(x, z) else { continue };
                if from > MAX_Y {
                    continue;
                }
                queue.push(IVec3::new(x, from, z));
                for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    let to = lowest(x + dx, z + dz).unwrap_or(from).min(MAX_Y + 1);
                    queue.extend((from + 1..to).map(|y| IVec3::new(x, y, z)));
                }
            }
        }
        while let Some(at) = queue.pop() {
            let level = self.node(at).map_or(0, |n| n.param1 & 15);
            if level < 2 {
                continue;
            }
            for step in AROUND {
                let Some(node) = self.node_mut(at + step) else { continue };
                if lit[node.content as usize].passes && node.param1 & 15 < level - 1 {
                    node.param1 = node.param1 & 0xF0 | (level - 1);
                    queue.push(at + step);
                }
            }
        }
    }
}

#[cfg(all(feature = "visibility", feature = "workers"))]
impl crate::world::BlockStore for Synth {
    fn block(&self, pos: I16Vec3) -> Option<&MapBlock> {
        Synth::block(self, pos)
    }
}

/// A TGA file with the pixels that `color` gives, as red, green, blue and alpha.
fn tga(width: u16, height: u16, color: impl Fn(i32, i32) -> [u8; 4]) -> Vec<u8> {
    let mut out = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    out.extend(width.to_le_bytes());
    out.extend(height.to_le_bytes());
    // 32 bits per pixel, of which 8 are alpha; the first row is the top one.
    out.extend([32, 0x28]);
    for y in 0..i32::from(height) {
        for x in 0..i32::from(width) {
            let [r, g, b, a] = color(x, y);
            out.extend([b, g, r, a]);
        }
    }
    out.extend([0; 8]);
    out.extend(b"TRUEVISION-XFILE.\0");
    out
}

const CLEAR: [u8; 4] = [0; 4];

/// A colour made lighter or darker.
fn shade(base: [u8; 3], by: i32) -> [u8; 4] {
    let part = |c: u8| (i32::from(c) + by).clamp(0, 255) as u8;
    [part(base[0]), part(base[1]), part(base[2]), 255]
}

/// A number between `-spread` and `spread` that depends on the place.
fn vary(x: i32, y: i32, seed: u32, spread: i32) -> i32 {
    (hash(x, y, seed) % (2 * spread as u32 + 1)) as i32 - spread
}

fn wave(turns: f32) -> f32 {
    (turns * TAU).sin()
}

const GRASS_GREEN: [u8; 3] = [84, 146, 56];
const BARK: [u8; 3] = [104, 78, 50];
const STEEL: [u8; 4] = [150, 150, 158, 255];
const SLEEPER: [u8; 4] = [112, 82, 52, 255];

fn straight_rail(x: i32, y: i32) -> Option<[u8; 4]> {
    if matches!(x, 3 | 4 | 11 | 12) {
        Some(STEEL)
    } else if y % 4 == 1 && (2..=13).contains(&x) {
        Some(SLEEPER)
    } else {
        None
    }
}

/// A quarter circle from the bottom edge to the right edge.
fn curved_rail(x: i32, y: i32) -> Option<[u8; 4]> {
    let (dx, dy) = (15.5 - x as f32, 15.5 - y as f32);
    let far = (dx * dx + dy * dy).sqrt();
    if (3.0..5.0).contains(&far) || (11.0..13.0).contains(&far) {
        Some(STEEL)
    } else if (2.0..14.0).contains(&far) && (dy.atan2(dx) / TAU * 20.0).fract() < 0.3 {
        Some(SLEEPER)
    } else {
        None
    }
}

/// The texture files of the demo world and of its sample screen, by name.
pub fn media() -> Vec<(&'static str, Vec<u8>)> {
    let square = |color: fn(i32, i32) -> [u8; 4]| tga(16, 16, color);
    // Frames of 16 by 16 below each other; the function gets the frame as a third number.
    let film = |frames: u16, color: fn(i32, i32, i32) -> [u8; 4]| {
        tga(16, 16 * frames, |x, y| color(x, y % 16, y / 16))
    };
    vec![
        ("synth_stone.tga", square(|x, y| {
            let crack = hash(x / 2, y / 3, 40).is_multiple_of(11);
            shade([124, 124, 128], vary(x, y, 1, 10) - if crack { 24 } else { 0 })
        })),
        ("synth_dirt.tga", square(|x, y| shade([134, 96, 67], vary(x, y, 2, 11)))),
        ("synth_grass.tga", square(|x, y| shade(GRASS_GREEN, vary(x, y, 3, 14)))),
        ("synth_grass_side.tga", square(|x, y| {
            if y < 3 + (hash(x, 0, 4) % 3) as i32 { shade(GRASS_GREEN, vary(x, y, 3, 14)) } else { CLEAR }
        })),
        ("synth_sand.tga", square(|x, y| shade([219, 206, 150], vary(x, y, 5, 7)))),
        ("synth_bark.tga", square(|x, y| {
            let groove = (x + (hash(0, y / 5, 6) % 2) as i32) % 4 == 0;
            shade(BARK, vary(x, y, 6, 6) - if groove { 26 } else { 0 })
        })),
        ("synth_trunk_top.tga", square(|x, y| {
            let ring = (2 * x - 15).abs().max((2 * y - 15).abs()) / 2;
            if ring == 7 {
                shade(BARK, vary(x, y, 6, 6))
            } else {
                shade([188, 152, 98], if ring % 2 == 0 { 0 } else { -28 })
            }
        })),
        ("synth_leaves.tga", square(|x, y| {
            if hash(x, y, 8).is_multiple_of(4) { CLEAR } else { shade([52, 122, 40], vary(x, y, 9, 18)) }
        })),
        ("synth_water.tga", film(16, |x, y, frame| {
            let turn = frame as f32 / 16.0;
            let v = wave(x as f32 / 8.0 + turn) + wave(y as f32 / 8.0 - turn + 0.25);
            if v > 1.3 {
                [150, 196, 246, 176]
            } else if v > 0.6 {
                [72, 128, 226, 156]
            } else {
                [45, 96, 206, 150]
            }
        })),
        ("synth_water_flow.tga", film(16, |x, y, frame| {
            let v = 0.6 * wave(x as f32 * 3.0 / 16.0) + wave((y - frame) as f32 / 8.0);
            if v > 0.9 { [160, 204, 248, 180] } else { [56, 110, 214, 152] }
        })),
        ("synth_lava.tga", film(8, |x, y, frame| {
            let turn = frame as f32 / 8.0;
            let heat = (wave(x as f32 / 16.0 + turn) * wave(y as f32 / 16.0 - turn + 0.25) + 1.0) / 2.0;
            let mix = |cold: f32, hot: f32| (cold + (hot - cold) * heat) as u8;
            [mix(196.0, 255.0), mix(52.0, 212.0), mix(10.0, 64.0), 255]
        })),
        ("synth_glass.tga", square(|x, y| {
            let frame = x == 0 || y == 0 || x == 15 || y == 15;
            let streak = (x + y == 9 || x + y == 10) && (3..7).contains(&x);
            if frame || streak { [226, 238, 244, 255] } else { CLEAR }
        })),
        ("synth_stained.tga", square(|x, y| {
            let frame = x == 0 || y == 0 || x == 15 || y == 15;
            if frame { [40, 70, 170, 210] } else { [70, 122, 232, 112] }
        })),
        ("synth_frost.tga", square(|x, y| {
            let [r, g, b, _] = shade([190, 226, 240], vary(x, y, 15, 9));
            [r, g, b, 168]
        })),
        ("synth_torch.tga", square(|x, y| {
            let off = (2 * x - 15).abs();
            let flame = match y {
                2 | 6 => off <= 1,
                3..=5 => off <= 3,
                _ => false,
            };
            if flame {
                if y <= 3 { [255, 232, 96, 255] } else { [255, 152, 32, 255] }
            } else if (7..=8).contains(&x) && y >= 7 {
                shade([112, 82, 48], if x == 8 { -16 } else { 0 })
            } else {
                CLEAR
            }
        })),
        ("synth_tallgrass.tga", square(|x, y| {
            let tall = 5 + (hash(x, 0, 14) % 9) as i32;
            if !hash(x, 1, 14).is_multiple_of(3) && y >= 16 - tall { shade([72, 142, 50], vary(x, y, 15, 16)) } else { CLEAR }
        })),
        ("synth_flower.tga", square(|x, y| {
            let petal = (2 * x - 15).pow(2) + (2 * y - 9).pow(2);
            if petal <= 6 {
                [250, 214, 60, 255]
            } else if petal <= 34 {
                [222, 52, 64, 255]
            } else if (7..=8).contains(&x) && y >= 7 {
                [60, 132, 52, 255]
            } else {
                CLEAR
            }
        })),
        ("synth_wood.tga", square(|x, y| {
            if y % 4 == 3 { shade([118, 88, 50], 0) } else { shade([166, 130, 80], vary(x / 8, y / 4, 17, 9) + vary(x, y, 17, 3)) }
        })),
        ("synth_brick.tga", square(|x, y| {
            let row = y / 4;
            if y % 4 == 3 || (x + row % 2 * 4) % 8 == 7 {
                shade([192, 188, 180], vary(x, y, 18, 6))
            } else {
                shade([152, 72, 56], vary((x + row % 2 * 4) / 8, row, 19, 14) + vary(x, y, 19, 4))
            }
        })),
        ("synth_rail.tga", square(|x, y| straight_rail(x, y).unwrap_or(CLEAR))),
        ("synth_rail_curved.tga", square(|x, y| curved_rail(x, y).unwrap_or(CLEAR))),
        ("synth_rail_t.tga", square(|x, y| {
            straight_rail(x, y).or_else(|| curved_rail(x, y)).unwrap_or(CLEAR)
        })),
        ("synth_rail_cross.tga", square(|x, y| {
            straight_rail(x, y).or_else(|| straight_rail(y, x)).unwrap_or(CLEAR)
        })),
        ("synth_sign.tga", square(|x, y| {
            if !(1..=14).contains(&x) || !(3..=12).contains(&y) {
                CLEAR
            } else if x == 1 || x == 14 || y == 3 || y == 12 {
                [120, 92, 58, 255]
            } else if matches!(y, 5 | 7 | 9) && (3..=12).contains(&x) && !hash(x, y, 21).is_multiple_of(4) {
                [62, 46, 30, 255]
            } else {
                [180, 144, 94, 255]
            }
        })),
        ("synth_fire.tga", film(8, |x, y, frame| {
            let top = 2 + (hash(x, frame, 22) % 7) as i32 + (2 * x - 15).abs() / 3;
            if y < top {
                return CLEAR;
            }
            let down = (y - top) as f32 / (16 - top) as f32;
            [255, (88.0 + 150.0 * down) as u8, (16.0 + 70.0 * down) as u8, 255]
        })),
        ("synth_kelp.tga", square(|x, y| {
            let off = (x - 7 - (wave(y as f32 / 8.0) * 2.0).round() as i32).abs();
            if off <= 1 || (off == 2 && y % 4 == 1) { shade([40, 120, 62], vary(x, y, 23, 12)) } else { CLEAR }
        })),
        ("synth_lamp.tga", film(4, |x, y, frame| {
            if x == 0 || y == 0 || x == 15 || y == 15 {
                shade([122, 100, 52], 0)
            } else {
                shade([226, 194, 96], [0, 13, 26, 13][frame as usize] + vary(x, y, 24, 4))
            }
        })),
        ("synth_slime.tga", square(|x, y| {
            if hash(x / 2, y / 2, 26).is_multiple_of(6) { CLEAR } else { shade([96, 200, 72], vary(x, y, 26, 12)) }
        })),
        ("synth_tar.tga", square(|x, y| shade([26, 24, 30], vary(x, y, 27, 5)))),
        ("synth_oil.tga", square(|x, y| {
            let swirl = (hash((x + y) / 4, (x - y).div_euclid(5), 28) % 3) as u8;
            [70 + 22 * swirl, 36, 98 + 24 * swirl, 152]
        })),
        ("synth_slot.tga", square(|x, y| {
            let edge = x.min(y).min(15 - x).min(15 - y);
            match edge {
                0 => [16, 16, 16, 230],
                1 => [204, 204, 204, 230],
                _ => [24, 24, 28, 150],
            }
        })),
        ("synth_panel.tga", tga(12, 12, |x, y| {
            let edge = x.min(y).min(11 - x).min(11 - y);
            let corner = (x.min(11 - x), y.min(11 - y)) == (0, 0);
            if corner {
                CLEAR
            } else if edge == 0 {
                [220, 224, 232, 235]
            } else {
                [18, 22, 30, 190]
            }
        })),
        ("synth_heart.tga", tga(9, 9, |x, y| {
            const ROWS: [u16; 9] = [
                0b011000110, 0b111101111, 0b111111111, 0b111111111, 0b011111110, 0b001111100,
                0b000111000, 0b000010000, 0,
            ];
            if ROWS[y as usize] >> (8 - x) & 1 == 0 {
                CLEAR
            } else if (x, y) == (2, 1) {
                [255, 190, 190, 255]
            } else {
                [224, 36, 48, 255]
            }
        })),
        ("synth_compass.tga", square(|x, y| {
            let far = (2 * x - 15).pow(2) + (2 * y - 15).pow(2);
            if (7..=8).contains(&x) && (2..8).contains(&y) {
                [226, 44, 52, 255]
            } else if (7..=8).contains(&x) && (8..14).contains(&y) {
                [240, 240, 244, 255]
            } else if (170..=226).contains(&far) {
                [96, 100, 112, 255]
            } else if far < 170 {
                [30, 34, 44, 200]
            } else {
                CLEAR
            }
        })),
    ]
}

fn fill(list: &mut DrawList, min: Vec2, size: Vec2, colors: [Color; 4]) {
    list.push(DrawCmd::Fill { rect: Rect::from_size(min, size), colors });
}

fn image(list: &mut DrawList, texture: &str, min: Vec2, size: Vec2) {
    list.push(DrawCmd::Image {
        texture: texture.into(),
        rect: Rect::from_size(min, size),
        src: None,
        tint: Color::WHITE,
        rotation: 0.0,
    });
}

fn text(list: &mut DrawList, text: &str, pos: Vec2, size: f32, font: FontStyle, color: Color) {
    list.push(DrawCmd::Text { text: text.into(), pos, size, font, color });
}

/// A screen that uses every kind of 2D drawing: fills with corner colours, images with
/// texture modifiers, a nine-slice, clipped and turned images, and text in several styles.
/// `screen` is in pixels and `scale` the size of one unit in pixels; `lines` go into the
/// panel in the corner.
pub fn sample_draw_list(screen: Vec2, scale: f32, time: f32, lines: &[String]) -> DrawList {
    let mut list = DrawList::new();
    let u = scale.max(0.5);
    let white = Color::WHITE;
    let mono = FontStyle { mono: true, ..Default::default() };
    let bold = FontStyle { bold: true, ..Default::default() };

    // The panel with the numbers.
    let line = (15.0 * u).round();
    let panel = Rect::from_size(
        Vec2::splat(8.0 * u).round(),
        Vec2::new(300.0 * u, 44.0 * u + line * lines.len() as f32).round(),
    );
    list.push(DrawCmd::NineSlice {
        texture: "synth_panel.tga".into(),
        rect: panel,
        src: None,
        middle: Rect::new(Vec2::splat(2.0), Vec2::splat(10.0)),
        tint: white,
    });
    let bar = Vec2::new(panel.size().x - 12.0 * u, 3.0 * u).round();
    let (left, right) = (Color::argb(255, 96, 208, 255), Color::argb(255, 255, 120, 208));
    fill(&mut list, panel.min + Vec2::new(6.0, 26.0) * u, bar, [left, right, left, right]);
    text(&mut list, "ruanti", panel.min + Vec2::new(8.0, 5.0) * u, 16.0 * u, bold, white);
    let italic = FontStyle { italic: true, ..Default::default() };
    let grey = Color::argb(255, 180, 188, 200);
    text(&mut list, "demo world", panel.min + Vec2::new(70.0, 7.0) * u, 13.0 * u, italic, grey);
    for (i, line_text) in lines.iter().enumerate() {
        let pos = panel.min + Vec2::new(8.0 * u, 34.0 * u + line * i as f32);
        text(&mut list, line_text, pos.round(), 12.0 * u, mono, Color::argb(255, 226, 232, 240));
    }

    // A crosshair.
    let center = (screen / 2.0).round();
    let arm = (9.0 * u).round();
    let thick = (2.0 * u).round().max(1.0);
    let cross = Color::argb(200, 255, 255, 255);
    fill(&mut list, center - Vec2::new(arm, thick / 2.0), Vec2::new(arm * 2.0, thick), [cross; 4]);
    fill(&mut list, center - Vec2::new(thick / 2.0, arm), Vec2::new(thick, arm * 2.0), [cross; 4]);

    // The hotbar: slots with images that go through texture modifiers.
    let frame = (time / 0.15) as u32 % 16;
    let water = format!("synth_water.tga^[verticalframe:16:{frame}");
    let items = [
        "synth_stone.tga",
        "synth_dirt.tga^synth_grass_side.tga",
        "synth_wood.tga^[brighten",
        "synth_brick.tga^[colorize:#2040ff:90",
        "synth_leaves.tga^[noalpha",
        water.as_str(),
        "synth_lamp.tga^[verticalframe:4:0",
        "synth_torch.tga^[transformR90",
    ];
    let slot = (40.0 * u).round();
    let gap = (4.0 * u).round();
    let width = items.len() as f32 * (slot + gap) - gap;
    let origin = Vec2::new(((screen.x - width) / 2.0).round(), screen.y - slot - (10.0 * u).round());
    let selected = (time / 1.5) as usize % items.len();
    for (i, item) in items.iter().enumerate() {
        let min = origin + Vec2::new(i as f32 * (slot + gap), 0.0);
        let tint = if i == selected { Color::argb(255, 255, 224, 120) } else { white };
        list.push(DrawCmd::NineSlice {
            texture: "synth_slot.tga".into(),
            rect: Rect::from_size(min, Vec2::splat(slot)),
            src: None,
            middle: Rect::new(Vec2::splat(2.0), Vec2::splat(14.0)),
            tint,
        });
        let inset = (5.0 * u).round();
        image(&mut list, item, min + inset, Vec2::splat(slot - inset * 2.0));
        let number = format!("{}", i + 1);
        text(&mut list, &number, min + Vec2::splat(3.0 * u), 10.0 * u, mono, grey);
    }

    // Hearts, the last one cut in half through its source rectangle.
    let heart = (18.0 * u).round();
    for i in 0..10 {
        let min = origin + Vec2::new(i as f32 * heart, -heart - gap);
        if i < 9 {
            image(&mut list, "synth_heart.tga", min, Vec2::splat(heart));
        } else {
            list.push(DrawCmd::Image {
                texture: "synth_heart.tga".into(),
                rect: Rect::from_size(min, Vec2::new((heart / 2.0).round(), heart)),
                src: Some(Rect::new(Vec2::ZERO, Vec2::new(4.5, 9.0))),
                tint: white,
                rotation: 0.0,
            });
        }
    }

    // A compass that turns.
    let size = (48.0 * u).round();
    list.push(DrawCmd::Image {
        texture: "synth_compass.tga".into(),
        rect: Rect::from_size(Vec2::new(screen.x - size - 10.0 * u, 10.0 * u).round(), Vec2::splat(size)),
        src: None,
        tint: white,
        rotation: (time * 40.0) % 360.0,
    });

    // A line of text that runs through a clipped box.
    let ticker = Rect::from_size(
        Vec2::new(screen.x - 250.0 * u, screen.y - 30.0 * u).round(),
        Vec2::new(240.0 * u, 20.0 * u).round(),
    );
    fill(&mut list, ticker.min, ticker.size(), [Color::argb(150, 0, 0, 0); 4]);
    list.push(DrawCmd::Clip(Some(ticker)));
    let message = "Every kind of node material, drawn in your browser. \u{2022} ";
    let shift = (time * 40.0 * u) % (330.0 * u);
    for copy in 0..3 {
        let x = ticker.min.x - shift + copy as f32 * 330.0 * u;
        let pos = Vec2::new(x, ticker.min.y + 3.0 * u).round();
        text(&mut list, message, pos, 13.0 * u, FontStyle::default(), white);
    }
    list.push(DrawCmd::Clip(None));
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_world_is_the_same_every_time() {
        let (a, b) = (Synth::new(2), Synth::new(2));
        assert_eq!(a.positions().count(), 4 * 4 * 5);
        for at in a.positions() {
            assert_eq!(a.block(at).unwrap().nodes, b.block(at).unwrap().nodes, "{at}");
        }
        assert!(a.block(I16Vec3::new(2, 0, 0)).is_none());
        // The ground at the start is where the exhibits expect it.
        assert_eq!(height(0, 0), PLATEAU);
        assert_eq!(a.node(IVec3::new(0, PLATEAU, -10)).unwrap().content, id::GRASS);
        assert_eq!(a.node(IVec3::new(-13, PLATEAU, 2)).unwrap().content, id::LAVA);
    }

    #[test]
    fn light_reaches_what_it_should() {
        let world = Synth::new(2);
        let light = |x, y, z| world.node(IVec3::new(x, y, z)).unwrap().param1;
        // Open air above the start: full daylight, no lamp.
        assert_eq!(light(0, 20, -10), 15);
        // The air in the glass house has the torch beside it.
        assert_eq!(light(-2, PLATEAU + 3, 9), ((13 - 1) << 4) | 15);
        // Lava lights itself and the air above it.
        assert_eq!(light(-13, PLATEAU, 2) >> 4, 14);
        assert_eq!(light(-13, PLATEAU + 1, 2), 13 << 4 | 15);
        // Two nodes under the pond's surface it is darker than above.
        assert_eq!(light(4, PLATEAU, 2) & 15, 14);
        assert_eq!(light(4, PLATEAU - 1, 2) & 15, 13);
        // Stone stores no light.
        assert_eq!(light(0, -20, 0), 0);
    }

    #[test]
    fn textures_are_valid_files() {
        let media = media();
        let mut names: Vec<&str> = media.iter().map(|m| m.0).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), media.len());
        for (name, data) in &media {
            assert!(data.ends_with(b"TRUEVISION-XFILE.\0"), "{name}");
            let (w, h) = (u16::from_le_bytes([data[12], data[13]]), u16::from_le_bytes([data[14], data[15]]));
            assert_eq!(data.len(), 18 + usize::from(w) * usize::from(h) * 4 + 26, "{name}");
        }
        // Every tile of every node names one of them.
        let defs = node_defs();
        for (_, def) in defs.iter().filter(|(_, d)| d.name.starts_with("synth:")) {
            for t in def.tiles.iter().chain(&def.overlay_tiles).chain(&def.special_tiles) {
                let file = t.name.split('^').next().unwrap();
                assert!(file.is_empty() || names.contains(&file), "{}: {}", def.name, t.name);
            }
        }
    }
}

#[cfg(all(test, feature = "workers", feature = "textures", feature = "draw2d"))]
mod drawing_tests {
    use super::*;
    use crate::texarray::TextureFilter;
    use crate::textures::NodeTextures;
    use ruanti_mesh::{MeshInput, MeshSettings, NodeVisuals, TextureSettings};
    use ruanti_tex::TextureSource;
    use ruanti_types::MaterialKind;
    use ruanti_worker::mesher::Mesher;
    use ruanti_worker::pack::{PackedView, Pass};
    use std::collections::HashSet;

    #[test]
    fn every_material_is_in_the_meshes() {
        let world = Synth::new(2);
        let mut source = TextureSource::default();
        for (name, data) in media() {
            source.insert_media(name, data);
        }
        let mut textures = NodeTextures::new(256, TextureFilter::default());
        let visuals = NodeVisuals::build(
            &world.defs,
            &TextureSettings::default(),
            &mut textures.provider(&mut source),
            &(),
        );
        assert_eq!(textures.failed(), [] as [&str; 0]);
        // Sixteen-pixel tiles share one array, the frames of water, lava and fire included.
        // The other one holds the stand-in for Luanti's own "unknown node" image, which is
        // not among the demo's files.
        let arrays = textures.arrays().arrays();
        assert_eq!(arrays.len(), 2, "{arrays:?}");
        assert_eq!(arrays[0].size, glam::UVec2::splat(16));
        assert!(arrays[0].layers > 70, "{arrays:?}");
        assert_eq!((arrays[1].size, arrays[1].layers), (glam::UVec2::ONE, 1));

        let mut kinds = HashSet::new();
        for id in 0..world.defs.len() as u16 {
            let visual = visuals.get(id);
            for tile in visual.tiles.iter().chain(&visual.special_tiles) {
                kinds.extend(tile.layers.iter().flatten().map(|l| l.material));
            }
        }
        use MaterialKind::*;
        for kind in [
            Basic, Alpha, LiquidTransparent, LiquidOpaque, WavingLeaves, WavingPlants, Opaque,
            WavingLiquidBasic, WavingLiquidTransparent, WavingLiquidOpaque,
        ] {
            assert!(kinds.contains(&kind), "{kind:?} is missing");
        }

        let settings = MeshSettings { smooth_lighting: true, ..Default::default() };
        let mesher = Mesher::new(world.defs.clone(), visuals, settings);
        let (mut vertices, mut passes, mut drawn) = (0, HashSet::new(), 0);
        for at in world.positions() {
            let input = MeshInput::from_blocks(at, 1, |p| world.block(p));
            let mesh = mesher.mesh_input(&input);
            let view = PackedView::new(&mesh).unwrap();
            drawn += usize::from(!view.parts.is_empty());
            for part in &view.parts {
                vertices += part.vertex_count;
                passes.insert(part.key.pass);
            }
        }
        assert!((16..60).contains(&drawn), "{drawn} blocks have a mesh");
        assert!(vertices > 20_000, "{vertices} vertices");
        for pass in [Pass::Opaque, Pass::Clip, Pass::Blend] {
            assert!(passes.contains(&pass), "{pass:?} is missing");
        }
    }

    /// The culler must not hide what the camera plainly sees. What it sees is found here in
    /// a slow and simple way: a block is in sight if a straight line from the camera reaches
    /// one of its faces through nodes that let light through.
    #[test]
    fn blocks_in_plain_sight_are_drawn() {
        use crate::camera::{CameraInput, CameraState};
        use crate::gpu::GpuInbox;
        use crate::mapmesh::{MapMeshes, ViewSettings};
        use crate::world::Occluders;
        use ruanti_types::BS;

        let world = Synth::new(6);
        let mut source = TextureSource::default();
        for (name, data) in media() {
            source.insert_media(name, data);
        }
        let mut textures = NodeTextures::new(256, TextureFilter::default());
        let visuals = NodeVisuals::build(
            &world.defs,
            &TextureSettings::default(),
            &mut textures.provider(&mut source),
            &(),
        );
        let mesher = Mesher::new(world.defs.clone(), visuals, MeshSettings::default());
        let occluders = Occluders::new(&world.defs);
        let mut meshes = MapMeshes::new();
        let mut cmds = Vec::new();
        for at in world.positions() {
            let input = MeshInput::from_blocks(at, 1, |p| world.block(p));
            meshes.set_mesh(at, mesher.mesh_input(&input), &mut cmds).unwrap();
        }

        let (eye, yaw, pitch) = Synth::START;
        let input = CameraInput {
            player_position: eye * BS,
            eye_offset: Vec3::ZERO,
            yaw,
            pitch,
            aspect: 16.0 / 9.0,
            wanted_range: 200.0,
            ..Default::default()
        };
        let camera = CameraState::compute(&input, |_| false);
        let lookup = |node: IVec3| occluders.lookup(&world, node);
        let mut list = |occlusion_culling: bool| {
            let settings = ViewSettings { wanted_range: 200.0, occlusion_culling, ..Default::default() };
            let mut inbox = GpuInbox::default();
            // The walk is spread over frames.
            for _ in 0..200 {
                meshes.update(0.02, &camera, &settings, &lookup, &mut inbox);
            }
            let drawn: HashSet<I16Vec3> =
                meshes.draw_list().iter().copied().filter(|b| meshes.has_mesh(*b)).collect();
            drawn
        };
        let in_view = list(false);
        let drawn = list(true);
        assert!(drawn.is_subset(&in_view));

        let clear = |node: IVec3| lookup(node).unwrap_or(true);
        let sees = |target: Vec3| {
            let steps = (target.distance(eye) * 4.0) as u32;
            (1..steps).all(|i| clear(eye.lerp(target, i as f32 / steps as f32).round().as_ivec3()))
        };
        let in_sight = |block: I16Vec3| {
            let first = block.as_ivec3() * 16;
            // Every fifth node of the surface: air next to something that is drawn.
            (0..16).step_by(5).any(|x| {
                (0..16).step_by(5).any(|z| {
                    (0..16).any(|y| {
                        let at = first + IVec3::new(x, y, z);
                        clear(at) && !clear(at - IVec3::Y) && sees(at.as_vec3())
                    })
                })
            })
        };
        let seen: Vec<I16Vec3> = in_view.iter().copied().filter(|b| in_sight(*b)).collect();
        let missing: Vec<&I16Vec3> = seen.iter().filter(|b| !drawn.contains(*b)).collect();
        assert!(seen.len() > 60, "only {} blocks are in sight", seen.len());
        // The reference's test looks at the corners of a block, so it can miss one that
        // shows through a small gap. More than a few would be a mistake in this crate.
        assert!(
            missing.len() * 20 <= seen.len(),
            "{} of {} blocks in sight are not drawn: {missing:?}",
            missing.len(),
            seen.len()
        );
        // And culling does something: ground that lies behind hills is left out.
        assert!(drawn.len() < in_view.len(), "{} of {}", drawn.len(), in_view.len());
    }

    #[test]
    fn the_sample_screen_can_be_drawn() {
        use crate::draw2d::{GlyphImage, GlyphSource};
        use crate::gpu::{GpuCmd, GpuInbox};
        use crate::hud::Hud;
        use glam::{IVec2, UVec2};

        struct Boxes;
        impl GlyphSource for Boxes {
            type Key = char;
            fn layout(&mut self, text: &str, _: f32, _: FontStyle, out: &mut Vec<(char, IVec2)>) {
                out.extend(text.chars().enumerate().map(|(i, c)| (c, IVec2::new(i as i32 * 7, 0))));
            }
            fn rasterize(&mut self, _: char) -> Option<GlyphImage> {
                Some(GlyphImage { size: UVec2::new(6, 9), offset: IVec2::ZERO, alpha: vec![255; 54] })
            }
        }

        let mut source = TextureSource::default();
        for (name, data) in media() {
            source.insert_media(name, data);
        }
        let lines = ["60 fps".to_string(), "12 draw calls".to_string()];
        let list = sample_draw_list(Vec2::new(1280.0, 720.0), 1.0, 3.2, &lines);
        let mut hud = Hud::<char>::new();
        let mut inbox = GpuInbox::default();
        hud.draw(&list, UVec2::new(1280, 720), 4096, &mut source, &mut Boxes, &mut inbox);
        let frame = inbox.ui.unwrap();
        assert!(frame.batches.len() > 10 && !frame.indices.is_empty());
        // All twelve images could be made, modifiers and all.
        let images = inbox.cmds.iter().filter(|c| matches!(c, GpuCmd::Image { id, .. } if *id < 100));
        assert_eq!(images.count(), 12);
        assert_eq!(hud.skipped(), Default::default());
    }
}
