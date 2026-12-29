//! Active objects: their initial state and the messages that change them.
use crate::item::groups;
use crate::read::{Get, lossy};
use crate::{Error, Reader, Result};
use ruanti_types::*;

/// The only object type ever sent to clients.
pub const OBJECT_TYPE_GENERIC: u8 = 101;

#[derive(Clone, Debug, PartialEq)]
pub struct ObjectInit {
    /// The player's name, or the entity's.
    pub name: String,
    pub is_player: bool,
    pub id: u16,
    /// BS space.
    pub position: Vec3,
    /// Degrees, not wrapped.
    pub rotation: Vec3,
    pub hp: u16,
    /// To be applied in order, like messages that arrive later.
    pub messages: Vec<ObjectMessage>,
}

/// An animation track, by number or by name (5.17).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TrackId {
    Number(u16),
    Name(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ObjectMessage {
    SetProperties {
        properties: Box<ObjectProperties>,
        /// Servers before 5.4 do not send `show_on_minimap`. It is then true for players.
        minimap_sent: bool,
    },
    UpdatePosition {
        position: Vec3,
        velocity: Vec3,
        acceleration: Vec3,
        rotation: Vec3,
        interpolate: bool,
        is_end_position: bool,
        update_interval: f32,
    },
    SetTextureMod(String),
    SetSprite {
        base: I16Vec2,
        num_frames: u16,
        frame_length: f32,
        select_horiz_by_yaw_pitch: bool,
    },
    Punched {
        hp: u16,
    },
    ArmorGroups(Groups),
    SetAnimation {
        /// First and last frame.
        range: Vec2,
        fps: f32,
        blend: f32,
        looped: bool,
        track: TrackId,
        priority: i32,
        /// Where to start; `None` means the first frame, or the last if `fps < 0`.
        cur_frame: Option<f32>,
    },
    SetAnimationSpeed {
        fps: f32,
        track: TrackId,
    },
    StopAnimation {
        track: TrackId,
    },
    SetBone {
        bone: String,
        position: Vec3,
        /// Euler angles in degrees.
        rotation: Vec3,
        scale: Vec3,
        position_interp: f32,
        rotation_interp: f32,
        scale_interp: f32,
        position_absolute: bool,
        rotation_absolute: bool,
        scale_absolute: bool,
    },
    AttachTo {
        /// Zero detaches.
        parent: u16,
        bone: String,
        position: Vec3,
        rotation: Vec3,
        force_visible: bool,
    },
    PhysicsOverride(PhysicsOverride),
    SpawnInfant {
        child: u16,
    },
    /// Nametag attributes from before 5.3. Has no effect.
    Obsolete,
    Unknown(u8),
}

impl ObjectInit {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let r = &mut Reader::new(data);
        let version = r.get::<u8>()?;
        if version < 1 {
            return Err(Error::Unsupported { what: "object", version });
        }
        let mut init = ObjectInit {
            name: r.get()?,
            is_player: r.get()?,
            id: r.get()?,
            position: r.get()?,
            rotation: r.get()?,
            hp: r.get()?,
            messages: Vec::new(),
        };
        for _ in 0..r.get::<u8>()? {
            // The reference keeps what it got before a broken message.
            match r.bytes32().and_then(ObjectMessage::parse) {
                Ok(m) => init.messages.push(m),
                Err(e) => {
                    log::warn!("object {} ({:?}): broken initial message: {e}", init.id, init.name);
                    return Ok(init);
                }
            }
        }
        r.finish("object");
        Ok(init)
    }
}

impl Get for TrackId {
    fn get(r: &mut Reader) -> Result<Self> {
        Ok(match r.get::<u16>()? {
            0 => TrackId::Name(r.get()?),
            n => TrackId::Number(n - 1),
        })
    }
}

fn optional_track(r: &mut Reader) -> Result<TrackId> {
    if r.has_more() { r.get() } else { Ok(TrackId::Number(0)) }
}

impl ObjectMessage {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let r = &mut Reader::new(data);
        let message = Self::read(r)?;
        r.finish("object message");
        Ok(message)
    }

    fn read(r: &mut Reader) -> Result<Self> {
        Ok(match r.get::<u8>()? {
            0 => {
                let (properties, minimap_sent) = read_properties(r)?;
                ObjectMessage::SetProperties { properties: Box::new(properties), minimap_sent }
            }
            1 => ObjectMessage::UpdatePosition {
                position: r.get()?,
                velocity: r.get()?,
                acceleration: r.get()?,
                rotation: r.get()?,
                interpolate: r.get()?,
                is_end_position: r.get()?,
                update_interval: r.get()?,
            },
            2 => ObjectMessage::SetTextureMod(r.get()?),
            3 => ObjectMessage::SetSprite {
                base: r.get()?,
                num_frames: r.get()?,
                frame_length: r.get()?,
                select_horiz_by_yaw_pitch: r.get()?,
            },
            4 => ObjectMessage::Punched { hp: r.get()? },
            5 => ObjectMessage::ArmorGroups(groups(r)?),
            6 => {
                let range = r.get()?;
                let fps = r.get()?;
                let blend = r.get()?;
                let looped = !r.get::<bool>()?;
                let has_track = r.has_more(); // 5.17
                ObjectMessage::SetAnimation {
                    range,
                    fps,
                    blend,
                    looped,
                    track: optional_track(r)?,
                    priority: if has_track { r.get()? } else { 0 },
                    cur_frame: if has_track { Some(r.get::<f32>()?.max(0.0)) } else { None },
                }
            }
            7 => {
                let bone = r.get()?;
                let position = r.get()?;
                let rotation = r.get()?;
                // Before protocol 44, overrides were absolute and never blended.
                let mut scale = Vec3::ONE;
                let mut interp = [0.0; 3];
                let mut absolute = 0b011;
                if r.has_more() {
                    scale = r.get()?;
                    interp = [r.get()?, r.get()?, r.get()?];
                    absolute = r.get::<u8>()?;
                }
                ObjectMessage::SetBone {
                    bone,
                    position,
                    rotation,
                    scale,
                    position_interp: interp[0],
                    rotation_interp: interp[1],
                    scale_interp: interp[2],
                    position_absolute: absolute & 1 != 0,
                    rotation_absolute: absolute & 2 != 0,
                    scale_absolute: absolute & 4 != 0,
                }
            }
            8 => ObjectMessage::AttachTo {
                parent: r.get()?,
                bone: r.get()?,
                position: r.get()?,
                rotation: r.get()?,
                force_visible: r.has_more() && r.get()?, // 5.4
            },
            9 => ObjectMessage::PhysicsOverride(read_physics(r)?),
            10 => {
                r.rest();
                ObjectMessage::Obsolete
            }
            11 => {
                let child = r.get()?;
                // The child's type, and before protocol 38 a copy of its initial state that
                // also arrives in the regular way.
                r.rest();
                ObjectMessage::SpawnInfant { child }
            }
            12 => ObjectMessage::SetAnimationSpeed { fps: r.get()?, track: optional_track(r)? },
            13 => ObjectMessage::StopAnimation { track: r.get()? },
            n => {
                r.rest();
                ObjectMessage::Unknown(n)
            }
        })
    }
}

fn read_physics(r: &mut Reader) -> Result<PhysicsOverride> {
    let mut p = PhysicsOverride {
        speed: r.get()?,
        jump: r.get()?,
        gravity: r.get()?,
        // Sent inverted.
        sneak: !r.get::<bool>()?,
        sneak_glitch: !r.get::<bool>()?,
        new_move: !r.get::<bool>()?,
        ..Default::default()
    };
    if r.has_more() {
        p.speed_climb = r.get()?; // 5.8
        p.speed_crouch = r.get()?;
        p.liquid_fluidity = r.get()?;
        p.liquid_fluidity_smooth = r.get()?;
        p.liquid_sink = r.get()?;
        p.acceleration_default = r.get()?;
        p.acceleration_air = r.get()?;
    }
    if r.has_more() {
        p.speed_fast = r.get()?; // 5.9
        p.acceleration_fast = r.get()?;
        p.speed_walk = r.get()?;
    }
    Ok(p)
}

fn visual(name: &[u8]) -> ObjectVisual {
    match name {
        b"sprite" => ObjectVisual::Sprite,
        b"upright_sprite" => ObjectVisual::UprightSprite,
        b"cube" => ObjectVisual::Cube,
        b"mesh" => ObjectVisual::Mesh,
        b"item" => ObjectVisual::Item,
        b"wielditem" => ObjectVisual::WieldItem,
        b"node" => ObjectVisual::Node,
        _ => {
            log::info!("object visual {:?} is not supported", lossy(name));
            ObjectVisual::Unknown
        }
    }
}

/// Stands for "no background colour set", which differs from a transparent one.
const NO_BGCOLOR: Color = Color::argb(0, 1, 1, 1);

fn read_properties(r: &mut Reader) -> Result<(ObjectProperties, bool)> {
    let version = r.get::<u8>()?;
    if version != 4 {
        return Err(Error::Unsupported { what: "object properties", version });
    }
    let hp_max = r.get()?;
    let physical = r.get()?;
    r.take(4)?; // weight, removed long ago
    let mut p = ObjectProperties {
        hp_max,
        physical,
        collisionbox: r.get()?,
        selectionbox: r.get()?,
        pointable: r.get()?,
        visual: visual(r.bytes16()?),
        visual_size: r.get()?,
        ..Default::default()
    };
    for _ in 0..r.get::<u16>()? {
        p.textures.push(r.get()?);
    }
    p.spritediv = r.get()?;
    p.initial_sprite_basepos = r.get()?;
    p.is_visible = r.get()?;
    p.makes_footstep_sound = r.get()?;
    p.automatic_rotate = r.get()?;
    p.mesh = r.get()?;
    for _ in 0..r.get::<u16>()? {
        p.colors.push(r.get()?);
    }
    p.collide_with_objects = r.get()?;
    p.stepheight = r.get()?;
    p.automatic_face_movement_dir = r.get()?;
    p.automatic_face_movement_dir_offset = r.get()?;
    p.backface_culling = r.get()?;
    p.nametag = r.get()?;
    p.nametag_color = r.get()?;
    p.automatic_face_movement_max_rotation_per_sec = r.get()?;
    p.infotext = r.get()?;
    p.wield_item = r.get()?;
    p.glow = r.get()?;
    p.breath_max = r.get()?;
    p.eye_height = r.get()?;
    p.zoom_fov = r.get()?;
    p.use_texture_alpha = r.get()?;
    let minimap_sent = read_properties_tail(r, &mut p)?;
    Ok((p, minimap_sent))
}

/// Fields added over time; each group is present only if there is data left. Returns
/// whether `show_on_minimap` was among them.
fn read_properties_tail(r: &mut Reader, p: &mut ObjectProperties) -> Result<bool> {
    if !r.has_more() {
        return Ok(false);
    }
    p.damage_texture_modifier = r.get()?; // 5.3
    p.shaded = r.get()?;
    if !r.has_more() {
        return Ok(false);
    }
    p.show_on_minimap = r.get()?; // 5.4
    p.nametag_bgcolor = Some(r.get()?).filter(|&c| c != NO_BGCOLOR);
    if !r.has_more() {
        return Ok(true);
    }
    p.rotate_selectionbox = r.get()?; // 5.7
    if !r.has_more() {
        return Ok(true);
    }
    p.node = MapNode { content: r.get()?, param1: r.get()?, param2: r.get()? }; // 5.12
    if !r.has_more() {
        return Ok(true);
    }
    p.nametag_fontsize = Some(r.get()?).filter(|&s| s != u32::MAX); // 5.14
    p.nametag_scale_z = r.get()?;
    if !r.has_more() {
        return Ok(true);
    }
    p.step_up_mode = StepUpMode::from_u8(r.get()?).unwrap_or(StepUpMode::Legacy); // 5.16
    Ok(true)
}
