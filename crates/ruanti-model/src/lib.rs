//! Loads every 3D model format Luanti accepts (`.b3d`, `.x`, `.obj`, `.gltf`, `.glb`) and
//! animates it the way Luanti 5.17 does.
//!
//! ```no_run
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let bytes = Vec::new();
//! use ruanti_model::{Animator, Model, TrackAnim, TrackId};
//! let mut model = Model::load("character.b3d", &bytes)?;
//! model.fix_normals();
//! let mut animator = Animator::new(std::sync::Arc::new(model));
//! animator.play(&TrackId::Index(0), TrackAnim::new(0.0, 79.0, 30.0))?;
//! animator.advance(0.05);
//! let matrices = animator.skin_matrices();
//! # Ok(()) }
//! ```
//!
//! # Coordinates and winding
//!
//! Everything is in Luanti's left-handed space: loaders mirror right-handed formats (X for
//! `.obj`, Z for glTF). In every buffer of every format a triangle that is **clockwise** on
//! screen faces the viewer, so `(b - a).cross(c - a)` points out of the front. This is meant for
//! the model as drawn, with its joints applied: some `.x` files store mirrored vertices together
//! with a joint that mirrors them back. A `visual_size` with negative scale turns faces round,
//! and Luanti does not compensate for it.
//!
//! Entities draw model units as they are: 10 units are one node. Nodes scale some formats, see
//! [`Model::node_mesh`].

mod animate;
mod b3d;
mod builder;
mod gltf;
mod math;
mod model;
mod num;
mod obj;
mod x;

pub use animate::{
    Animator, BoneOverride, BoneOverrideUpdate, BoneProperty, TrackAnim, TrackError, TrackId,
};
pub use math::{Transform, quat_from_euler, quat_to_euler};
pub use model::{
    Animation, Buffer, Channel, Format, Joint, JointKeys, Key, Model, Pose, Skin, Wrap,
};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("unsupported model format: {0:?}")]
    UnknownFormat(String),
    #[error("invalid {format} model: {reason}")]
    Invalid {
        format: &'static str,
        reason: String,
    },
}
