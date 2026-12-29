//! Everything visual that is neither the map, objects nor the GUI: sky, clouds, particles,
//! minimap, camera, the hand, and marks and colours over the picture.
//!
//! Nothing here draws. The results are vertices ([`FxVertex`]), colours, matrices and images to
//! upload, in buffers that are used again from frame to frame. There are no clocks inside:
//! time comes in as `dtime`.
//!
//! # Coordinates
//!
//! As in Luanti: left-handed, Y up, Z north, 10 units (`BS`) per node, angles in degrees unless
//! said otherwise. Three spaces occur:
//!
//! * **World**: what the server speaks of, times `BS`.
//! * **Relative to the camera offset**: world minus [`CameraFrame::offset`] times `BS`.
//!   Particles, lines and the matrices of [`CameraFrame`] use it, and clouds after adding
//!   [`Clouds::translation`].
//! * **Relative to the camera**: the sky, which has no place, and the wielded item, which also
//!   turns with the camera.
//!
//! # A frame
//!
//! 1. [`Camera::update`], then `step` of `ViewBobbing`, `SwingAnimation` and [`WieldAnimation`].
//! 2. [`Atmosphere::update`] with the camera's position: sky, clouds and fog.
//! 3. [`Particles::step`].
//! 4. [`Minimap::set_player`] and [`Minimap::update`].
//!
//! Then draw the sky, the solid world with clipped particles, transparent nodes, clouds, other
//! particles, the outline of the pointed thing, [`post_effect_color`], the wielded item, the
//! GUI, and last [`damage_flash_color`].
//!
//! # Colours
//!
//! All colours are sRGB encoded, and the reference blends and multiplies them as they are. Do
//! that in a target that is not converted, or sky and particles look different.

mod atmosphere;
mod brightness;
mod camera;
mod clouds;
mod color;
mod highlight;
mod lighting;
mod math;
mod minimap;
mod nametag;
mod noise;
mod particles;
mod rng;
mod screen;
mod sky;
mod tween;
mod vertex;
mod wield;

pub use atmosphere::{Atmosphere, AtmosphereFrame, AtmosphereInput, FOG_RANGE_ALL, Fog};
pub use brightness::{BrightnessProbe, ProbeInput};
pub use camera::{
    Camera, CameraFrame, CameraInput, CameraMode, CameraSettings, Culler, EyeOffsets,
};
pub use clouds::{CloudSettings, Clouds};
pub use color::ColorF;
pub use highlight::{Lines, halo_mesh};
pub use lighting::{LightingUniforms, animation_timer, shadow_light, volumetric_body};
pub use minimap::{MINIMAP_SIZE, Minimap, MinimapKind, MinimapMode};
pub use nametag::{NametagPlacement, NametagView, place_nametag};
pub use particles::{ParticleBatch, ParticleContext, ParticleObjects, Particles};
pub use rng::Rng;
pub use screen::{PostEffectInput, damage_flash_color, post_effect_color};
pub use sky::{
    Sky, SkyInput, SkyLayer, SkyMaterial, SkyMedia, SkySettings, wicked_time_of_day,
};
pub use vertex::{FxVertex, QUAD, grow_quad_indices, quad_index_range};
pub use wield::{WieldAnimation, WieldInput, tool_reload_ratio, wield_projection};
