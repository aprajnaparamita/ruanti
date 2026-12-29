//! Media files and Luanti texture strings, turned into RGBA pixels the way the reference client
//! (`imagesource.cpp`) does it.

mod anim;
mod color;
mod cube;
mod decode;
mod filters;
mod generate;
mod image;
mod media;
mod ops;
mod overrides;
mod source;
mod text;

pub use anim::{AnimationFrames, TileAnimationExt};
pub use color::parse_color_string;
pub use decode::{DecodeError, decode};
pub use filters::{average_color, clean_transparent, scale_nnaa};
pub use generate::MeshFilter;
pub use image::{Image, Limits};
pub use media::{MediaError, MediaStore, sha1};
pub use overrides::{TextureOverride, override_target, parse_texture_overrides};
pub use source::{DEFAULT_CACHE_BUDGET, Palette, TextureSource};
pub use text::{base64_decode, escape_modifier};
