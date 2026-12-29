use crate::wire_enum;
use glam::{I16Vec3, Vec3};
use std::collections::HashMap;

wire_enum! { pub enum PointabilityType { Not = 0, Pointable = 1, Blocking = 2 } }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pointabilities {
    pub nodes: HashMap<String, PointabilityType>,
    pub node_groups: HashMap<String, PointabilityType>,
    pub objects: HashMap<String, PointabilityType>,
    pub object_groups: HashMap<String, PointabilityType>,
}

/// What the crosshair is on, with the exact hit for prediction and drawing.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum PointedThing {
    #[default]
    Nothing,
    Node { under: I16Vec3, above: I16Vec3, real_under: I16Vec3, box_id: u16, hit: Hit },
    Object { id: u16, box_id: u16, raw_normal: Vec3, hit: Hit },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    /// BS space.
    pub point: Vec3,
    pub normal: Vec3,
    pub distance_sq: f32,
    pub pointability: PointabilityType,
}
