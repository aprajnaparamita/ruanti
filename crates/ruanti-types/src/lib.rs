//! Plain data shared by every ruanti crate. No I/O, no parsing, no Bevy.
//!
//! Coordinates are Luanti's own: left-handed, X right, Y up, Z forward. World
//! positions are `Vec3` in "BS space" (one node = [`BS`] units) with node centres on
//! integer multiples of `BS`. Only `ruanti-client` converts to Bevy space.
//!
//! Byte strings: Luanti strings are bytes, not guaranteed UTF-8. Names and texture
//! strings are held as `String` (decoded lossily); anything binary is `Vec<u8>`.

pub mod color_string;
pub mod draw;
pub mod env;
pub mod item;
pub mod mesh;
pub mod mapnode;
pub mod nodedef;
pub mod object;
pub mod particle;
pub mod pointed;

pub use color_string::*;
pub use draw::*;
pub use env::*;
pub use item::*;
pub use mapnode::*;
pub use mesh::*;
pub use nodedef::*;
pub use object::*;
pub use particle::*;
pub use pointed::*;

pub use glam::{I16Vec2, I16Vec3, IVec2, IVec3, Quat, UVec2, Vec2, Vec3};

/// Size of one node in world units.
pub const BS: f32 = 10.0;
/// Nodes along one side of a map block.
pub const MAP_BLOCKSIZE: i16 = 16;
/// Nodes in a map block.
pub const NODES_PER_BLOCK: usize = 4096;

/// 8-bit ARGB colour, the same layout as Irrlicht's `SColor`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color(pub u32);

impl Color {
    pub const WHITE: Color = Color(0xFFFF_FFFF);
    pub const BLACK: Color = Color(0xFF00_0000);
    pub const TRANSPARENT: Color = Color(0);

    pub const fn argb(a: u8, r: u8, g: u8, b: u8) -> Self {
        Color((a as u32) << 24 | (r as u32) << 16 | (g as u32) << 8 | b as u32)
    }
    pub const fn a(self) -> u8 {
        (self.0 >> 24) as u8
    }
    pub const fn r(self) -> u8 {
        (self.0 >> 16) as u8
    }
    pub const fn g(self) -> u8 {
        (self.0 >> 8) as u8
    }
    pub const fn b(self) -> u8 {
        self.0 as u8
    }
    pub const fn rgba(self) -> [u8; 4] {
        [self.r(), self.g(), self.b(), self.a()]
    }
    pub const fn with_alpha(self, a: u8) -> Self {
        Color(self.0 & 0x00FF_FFFF | (a as u32) << 24)
    }
}

impl Default for Color {
    fn default() -> Self {
        Color::WHITE
    }
}

/// Axis-aligned box in BS space (or node-relative BS space for node boxes).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub const fn new(min: Vec3, max: Vec3) -> Self {
        Aabb { min, max }
    }
    /// Sort each axis so `min <= max`, like Irrlicht's `repair()`.
    pub fn repaired(self) -> Self {
        Aabb { min: self.min.min(self.max), max: self.min.max(self.max) }
    }
    pub fn translated(self, by: Vec3) -> Self {
        Aabb { min: self.min + by, max: self.max + by }
    }
    pub fn center(self) -> Vec3 {
        (self.min + self.max) * 0.5
    }
    pub fn extent(self) -> Vec3 {
        self.max - self.min
    }
}

/// Item, node or armor groups.
pub type Groups = std::collections::HashMap<String, i32>;

#[derive(Clone, Debug, PartialEq)]
pub struct SoundSpec {
    pub name: String,
    pub gain: f32,
    pub pitch: f32,
    pub fade: f32,
    pub start_time: f32,
    pub looped: bool,
}

impl Default for SoundSpec {
    fn default() -> Self {
        SoundSpec {
            name: String::new(),
            gain: 1.0,
            pitch: 1.0,
            fade: 0.0,
            start_time: 0.0,
            looped: false,
        }
    }
}

/// Declares a `u8` enum with a fallible conversion from its wire value.
#[macro_export]
macro_rules! wire_enum {
    ($(#[$m:meta])* $vis:vis enum $name:ident { $($(#[$vm:meta])* $var:ident = $val:expr),* $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[repr(u8)]
        $vis enum $name { $($(#[$vm])* $var = $val),* }
        impl $name {
            /// `None` when the server sent a value this protocol does not define.
            pub fn from_u8(v: u8) -> Option<Self> {
                match v { $(x if x == $val => Some(Self::$var),)* _ => None }
            }
        }
    };
}
