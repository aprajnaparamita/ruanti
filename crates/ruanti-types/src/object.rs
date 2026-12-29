use crate::{Aabb, Color, MapNode, PointabilityType, wire_enum};
use glam::{I16Vec2, Vec3};

wire_enum! {
    pub enum ObjectVisual {
        Unknown = 0, Sprite = 1, UprightSprite = 2, Cube = 3, Mesh = 4, Item = 5, WieldItem = 6, Node = 7,
    }
}
wire_enum! { pub enum StepUpMode { Legacy = 0, Floaty = 1, Rigid = 2 } }

#[derive(Clone, Debug, PartialEq)]
pub struct ObjectProperties {
    pub textures: Vec<String>,
    pub colors: Vec<Color>,
    /// In nodes, not BS.
    pub collisionbox: Aabb,
    /// In nodes, not BS.
    pub selectionbox: Aabb,
    pub visual: ObjectVisual,
    pub mesh: String,
    pub damage_texture_modifier: String,
    pub nametag: String,
    pub infotext: String,
    pub wield_item: String,
    pub visual_size: Vec3,
    pub nametag_color: Color,
    pub nametag_bgcolor: Option<Color>,
    pub nametag_fontsize: Option<u32>,
    pub nametag_scale_z: bool,
    pub spritediv: I16Vec2,
    pub initial_sprite_basepos: I16Vec2,
    pub stepheight: f32,
    pub automatic_rotate: f32,
    pub automatic_face_movement_dir: bool,
    pub automatic_face_movement_dir_offset: f32,
    pub automatic_face_movement_max_rotation_per_sec: f32,
    pub eye_height: f32,
    pub zoom_fov: f32,
    pub node: MapNode,
    pub hp_max: u16,
    pub breath_max: u16,
    pub glow: i8,
    pub pointable: PointabilityType,
    pub physical: bool,
    pub collide_with_objects: bool,
    pub rotate_selectionbox: bool,
    pub is_visible: bool,
    pub makes_footstep_sound: bool,
    pub backface_culling: bool,
    pub static_save: bool,
    pub use_texture_alpha: bool,
    pub shaded: bool,
    pub show_on_minimap: bool,
    pub step_up_mode: StepUpMode,
}

impl Default for ObjectProperties {
    fn default() -> Self {
        let half = Aabb::new(Vec3::splat(-0.5), Vec3::splat(0.5));
        ObjectProperties {
            textures: Vec::new(),
            colors: Vec::new(),
            collisionbox: half,
            selectionbox: half,
            visual: ObjectVisual::Sprite,
            mesh: String::new(),
            damage_texture_modifier: "^[brighten".into(),
            nametag: String::new(),
            infotext: String::new(),
            wield_item: String::new(),
            visual_size: Vec3::ONE,
            nametag_color: Color::WHITE,
            nametag_bgcolor: None,
            nametag_fontsize: None,
            nametag_scale_z: false,
            spritediv: I16Vec2::ONE,
            initial_sprite_basepos: I16Vec2::ZERO,
            stepheight: 0.0,
            automatic_rotate: 0.0,
            automatic_face_movement_dir: false,
            automatic_face_movement_dir_offset: 0.0,
            automatic_face_movement_max_rotation_per_sec: -1.0,
            eye_height: 1.625,
            zoom_fov: 0.0,
            node: MapNode::IGNORE,
            hp_max: 1,
            breath_max: 0,
            glow: 0,
            pointable: PointabilityType::Pointable,
            physical: false,
            collide_with_objects: true,
            rotate_selectionbox: false,
            is_visible: true,
            makes_footstep_sound: false,
            backface_culling: true,
            static_save: true,
            use_texture_alpha: false,
            shaded: true,
            show_on_minimap: false,
            step_up_mode: StepUpMode::Legacy,
        }
    }
}
