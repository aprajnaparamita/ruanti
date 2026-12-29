use crate::{TileAnimation, wire_enum};
use glam::{Vec2, Vec3};

wire_enum! { pub enum TweenStyle { Fwd = 0, Rev = 1, Pulse = 2, Flicker = 3 } }
wire_enum! { pub enum ParticleBlend { Alpha = 0, Add = 1, Sub = 2, Screen = 3, Clip = 4 } }
wire_enum! { pub enum AttractorKind { None = 0, Point = 1, Line = 2, Plane = 3 } }

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Range<T> {
    pub min: T,
    pub max: T,
    pub bias: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tween<T> {
    pub style: TweenStyle,
    pub reps: u16,
    pub beginning: f32,
    pub start: T,
    pub end: T,
}

impl<T: Copy> Tween<T> {
    pub fn constant(v: T) -> Self {
        Tween { style: TweenStyle::Fwd, reps: 1, beginning: 0.0, start: v, end: v }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParticleTexture {
    pub name: String,
    pub blend: ParticleBlend,
    pub alpha: Tween<f32>,
    pub scale: Tween<Vec2>,
    pub animation: TileAnimation,
}

impl Default for ParticleTexture {
    fn default() -> Self {
        ParticleTexture {
            name: String::new(),
            blend: ParticleBlend::Alpha,
            alpha: Tween::constant(1.0),
            scale: Tween::constant(Vec2::ONE),
            animation: TileAnimation::None,
        }
    }
}

/// Fields shared by single particles and spawners.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParticleCommon {
    pub collision_detection: bool,
    pub collision_removal: bool,
    pub object_collision: bool,
    pub vertical: bool,
    pub glow: u8,
    pub texture: ParticleTexture,
    /// Content id, param2 and tile when the particle shows a node; `None` otherwise.
    pub node: Option<(u16, u8, u8)>,
}

/// Positions are in nodes, as on the wire.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Particle {
    pub common: ParticleCommon,
    pub pos: Vec3,
    pub vel: Vec3,
    pub acc: Vec3,
    pub drag: Vec3,
    pub expiration_time: f32,
    pub size: f32,
    pub jitter: Range<Vec3>,
    pub bounce: Range<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParticleSpawner {
    pub common: ParticleCommon,
    pub id: u32,
    pub amount: u16,
    pub time: f32,
    pub attached_id: u16,
    pub pos: Tween<Range<Vec3>>,
    pub vel: Tween<Range<Vec3>>,
    pub acc: Tween<Range<Vec3>>,
    pub drag: Tween<Range<Vec3>>,
    pub radius: Tween<Range<Vec3>>,
    pub jitter: Tween<Range<Vec3>>,
    pub exptime: Tween<Range<f32>>,
    pub size: Tween<Range<f32>>,
    pub bounce: Tween<Range<f32>>,
    pub attractor: AttractorKind,
    pub attract: Tween<Range<f32>>,
    pub attractor_origin: Tween<Vec3>,
    pub attractor_origin_object: u16,
    pub attractor_kill: bool,
    pub attractor_direction: Tween<Vec3>,
    pub attractor_direction_object: u16,
    /// Alternative textures; when non-empty one is picked for each particle.
    pub texpool: Vec<ParticleTexture>,
}
