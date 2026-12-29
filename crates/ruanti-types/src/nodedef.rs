use crate::{Aabb, Color, Groups, PointabilityType, SoundSpec, wire_enum};
use std::collections::HashMap;

wire_enum! { pub enum ParamType { None = 0, Light = 1 } }
wire_enum! {
    pub enum ParamType2 {
        None = 0, Full = 1, FlowingLiquid = 2, FaceDir = 3, WallMounted = 4, Leveled = 5,
        DegRotate = 6, MeshOptions = 7, Color = 8, ColoredFaceDir = 9, ColoredWallMounted = 10,
        GlasslikeLiquidLevel = 11, ColoredDegRotate = 12, FourDir = 13, ColoredFourDir = 14,
    }
}
wire_enum! { pub enum LiquidType { None = 0, Flowing = 1, Source = 2 } }
wire_enum! {
    pub enum DrawType {
        Normal = 0, Airlike = 1, Liquid = 2, FlowingLiquid = 3, Glasslike = 4, AllFaces = 5,
        AllFacesOptional = 6, Torchlike = 7, Signlike = 8, Plantlike = 9, Fencelike = 10,
        Raillike = 11, NodeBox = 12, GlasslikeFramed = 13, Firelike = 14,
        GlasslikeFramedOptional = 15, Mesh = 16, PlantlikeRooted = 17,
    }
}
wire_enum! { pub enum AlignStyle { Node = 0, World = 1, UserDefined = 2 } }
wire_enum! { pub enum AlphaMode { Blend = 0, Clip = 1, Opaque = 2, LegacyCompat = 3 } }

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum TileAnimation {
    #[default]
    None,
    VerticalFrames { aspect_w: u16, aspect_h: u16, length: f32 },
    Sheet2d { frames_w: u8, frames_h: u8, frame_length: f32 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct TileDef {
    pub name: String,
    pub animation: TileAnimation,
    pub backface_culling: bool,
    pub tileable_horizontal: bool,
    pub tileable_vertical: bool,
    /// The tile has its own colour and ignores the node's palette.
    pub color: Option<Color>,
    pub align_style: AlignStyle,
    pub scale: u8,
}

impl Default for TileDef {
    fn default() -> Self {
        TileDef {
            name: String::new(),
            animation: TileAnimation::None,
            backface_culling: true,
            tileable_horizontal: true,
            tileable_vertical: true,
            color: None,
            align_style: AlignStyle::Node,
            scale: 0,
        }
    }
}

/// Side order used by connected boxes: top, bottom, front, left, back, right.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConnectedBoxes {
    pub connect: [Vec<Aabb>; 6],
    pub disconnected: [Vec<Aabb>; 6],
    pub disconnected_all: Vec<Aabb>,
    pub disconnected_sides: Vec<Aabb>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum NodeBox {
    #[default]
    Regular,
    Fixed(Vec<Aabb>),
    WallMounted { top: Aabb, bottom: Aabb, side: Aabb },
    Leveled(Vec<Aabb>),
    Connected { fixed: Vec<Aabb>, boxes: Box<ConnectedBoxes> },
}

/// Everything the server tells us about a node type (Luanti's `ContentFeatures`).
#[derive(Clone, Debug, PartialEq)]
pub struct NodeDef {
    pub name: String,
    pub groups: Groups,
    pub param_type: ParamType,
    pub param_type_2: ParamType2,

    pub drawtype: DrawType,
    pub mesh: String,
    pub visual_scale: f32,
    /// Order: top, bottom, right (+X), left (-X), back (+Z), front (-Z).
    pub tiles: [TileDef; 6],
    pub overlay_tiles: [TileDef; 6],
    pub special_tiles: [TileDef; 6],
    pub alpha: AlphaMode,
    pub color: Color,
    pub palette_name: String,
    pub waving: u8,
    pub connect_sides: u8,
    pub connects_to: Vec<u16>,
    pub post_effect_color: Color,
    pub post_effect_color_shaded: bool,
    pub leveled: u8,
    pub leveled_max: u8,

    pub light_propagates: bool,
    pub sunlight_propagates: bool,
    pub light_source: u8,

    pub is_ground_content: bool,

    pub walkable: bool,
    pub pointable: PointabilityType,
    pub diggable: bool,
    pub climbable: bool,
    pub buildable_to: bool,
    pub rightclickable: bool,
    pub damage_per_second: u32,
    pub node_dig_prediction: String,
    pub move_resistance: u8,

    pub liquid_type: LiquidType,
    pub liquid_move_physics: bool,
    pub liquid_alternative_flowing: String,
    pub liquid_alternative_source: String,
    /// Resolved from the names once all nodes are known.
    pub liquid_alternative_flowing_id: u16,
    pub liquid_alternative_source_id: u16,
    pub liquid_viscosity: u8,
    pub liquid_renewable: bool,
    pub liquid_range: u8,
    pub drowning: u8,
    pub floodable: bool,

    pub node_box: NodeBox,
    pub selection_box: NodeBox,
    pub collision_box: NodeBox,

    pub sound_footstep: SoundSpec,
    pub sound_dig: SoundSpec,
    pub sound_dug: SoundSpec,

    pub legacy_facedir_simple: bool,
    pub legacy_wallmounted: bool,
}

impl Default for NodeDef {
    /// Same values as `ContentFeatures::reset()`.
    fn default() -> Self {
        NodeDef {
            name: String::new(),
            groups: [("dig_immediate".to_string(), 2)].into(),
            param_type: ParamType::None,
            param_type_2: ParamType2::None,
            drawtype: DrawType::Normal,
            mesh: String::new(),
            visual_scale: 1.0,
            tiles: Default::default(),
            overlay_tiles: Default::default(),
            special_tiles: Default::default(),
            alpha: AlphaMode::Opaque,
            color: Color::WHITE,
            palette_name: String::new(),
            waving: 0,
            connect_sides: 0,
            connects_to: Vec::new(),
            post_effect_color: Color::TRANSPARENT,
            post_effect_color_shaded: false,
            leveled: 0,
            leveled_max: 0x7F,
            light_propagates: false,
            sunlight_propagates: false,
            light_source: 0,
            is_ground_content: false,
            walkable: true,
            pointable: PointabilityType::Pointable,
            diggable: true,
            climbable: false,
            buildable_to: false,
            rightclickable: true,
            damage_per_second: 0,
            node_dig_prediction: "air".into(),
            move_resistance: 0,
            liquid_type: LiquidType::None,
            liquid_move_physics: false,
            liquid_alternative_flowing: String::new(),
            liquid_alternative_source: String::new(),
            liquid_alternative_flowing_id: crate::CONTENT_IGNORE,
            liquid_alternative_source_id: crate::CONTENT_IGNORE,
            liquid_viscosity: 0,
            liquid_renewable: true,
            liquid_range: 8,
            drowning: 0,
            floodable: false,
            node_box: NodeBox::Regular,
            selection_box: NodeBox::Regular,
            collision_box: NodeBox::Regular,
            sound_footstep: SoundSpec::default(),
            sound_dig: SoundSpec { name: "__group".into(), ..Default::default() },
            sound_dug: SoundSpec::default(),
            legacy_facedir_simple: false,
            legacy_wallmounted: false,
        }
    }
}

impl NodeDef {
    pub fn group(&self, name: &str) -> i32 {
        self.groups.get(name).copied().unwrap_or(0)
    }
    pub fn is_liquid(&self) -> bool {
        self.liquid_type != LiquidType::None
    }
    pub fn is_liquid_render(&self) -> bool {
        matches!(self.drawtype, DrawType::Liquid | DrawType::FlowingLiquid)
    }
    pub fn same_liquid_render(&self, o: &NodeDef) -> bool {
        self.is_liquid_render()
            && o.is_liquid_render()
            && self.liquid_alternative_flowing_id == o.liquid_alternative_flowing_id
            && self.liquid_alternative_source_id == o.liquid_alternative_source_id
    }
}

/// All node types by content id. Unknown ids resolve to the "unknown node".
#[derive(Clone, Debug, PartialEq)]
pub struct NodeDefs {
    defs: Vec<Option<Box<NodeDef>>>,
    by_name: HashMap<String, u16>,
}

impl Default for NodeDefs {
    /// Holds only the three built-in types, like a fresh `NodeDefManager`.
    fn default() -> Self {
        let mut n = NodeDefs { defs: Vec::new(), by_name: HashMap::new() };
        let mut unknown = NodeDef { name: "unknown".into(), ..Default::default() };
        for t in &mut unknown.tiles {
            t.name = "unknown_node.png".into();
        }
        n.insert(crate::CONTENT_UNKNOWN, unknown);
        n.insert(
            crate::CONTENT_AIR,
            NodeDef {
                name: "air".into(),
                drawtype: DrawType::Airlike,
                param_type: ParamType::Light,
                light_propagates: true,
                sunlight_propagates: true,
                walkable: false,
                pointable: PointabilityType::Not,
                diggable: false,
                buildable_to: true,
                floodable: true,
                is_ground_content: true,
                ..Default::default()
            },
        );
        n.insert(
            crate::CONTENT_IGNORE,
            NodeDef {
                name: "ignore".into(),
                drawtype: DrawType::Airlike,
                walkable: false,
                pointable: PointabilityType::Not,
                diggable: false,
                // A way to remove accidental CONTENT_IGNOREs.
                buildable_to: true,
                is_ground_content: true,
                ..Default::default()
            },
        );
        n
    }
}

impl NodeDefs {
    pub fn insert(&mut self, id: u16, def: NodeDef) {
        let i = id as usize;
        if self.defs.len() <= i {
            self.defs.resize_with(i + 1, || None);
        }
        if let Some(old) = &self.defs[i] {
            self.by_name.remove(&old.name);
        }
        self.by_name.insert(def.name.clone(), id);
        self.defs[i] = Some(Box::new(def));
    }
    pub fn get(&self, id: u16) -> &NodeDef {
        self.try_get(id)
            .or_else(|| self.try_get(crate::CONTENT_UNKNOWN))
            .expect("the unknown node is always registered")
    }
    pub fn try_get(&self, id: u16) -> Option<&NodeDef> {
        self.defs.get(id as usize)?.as_deref()
    }
    pub fn get_mut(&mut self, id: u16) -> Option<&mut NodeDef> {
        self.defs.get_mut(id as usize)?.as_deref_mut()
    }
    pub fn id(&self, name: &str) -> Option<u16> {
        self.by_name.get(name).copied()
    }
    /// Lets [`id`](Self::id) find a node by an old name too. Real names win.
    pub fn add_alias(&mut self, name: &str, id: u16) {
        self.by_name.entry(name.to_owned()).or_insert(id);
    }
    pub fn iter(&self) -> impl Iterator<Item = (u16, &NodeDef)> {
        self.defs.iter().enumerate().filter_map(|(i, d)| Some((i as u16, d.as_deref()?)))
    }
    /// One past the highest registered id.
    pub fn len(&self) -> usize {
        self.defs.len()
    }
    pub fn is_empty(&self) -> bool {
        self.defs.is_empty()
    }
}
