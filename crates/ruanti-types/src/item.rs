use crate::{Color, Groups, Pointabilities, SoundSpec, TileAnimation, wire_enum};
use glam::Vec3;
use std::collections::{BTreeMap, HashMap};

wire_enum! { pub enum ItemType { None = 0, Node = 1, Craft = 2, Tool = 3 } }
wire_enum! { pub enum TouchMode { LongDigShortPlace = 0, ShortDigLongPlace = 1, User = 2 } }
wire_enum! { pub enum WearBlend { Constant = 0, Linear = 1 } }

#[derive(Clone, Debug, PartialEq)]
pub struct ToolGroupCap {
    /// `(rating, seconds)` pairs.
    pub times: Vec<(i32, f32)>,
    pub maxlevel: i32,
    pub uses: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolCapabilities {
    pub full_punch_interval: f32,
    pub max_drop_level: i32,
    pub punch_attack_uses: i32,
    /// Sorted, because Luanti walks these in name order.
    pub group_caps: BTreeMap<String, ToolGroupCap>,
    pub damage_groups: BTreeMap<String, i16>,
}

impl Default for ToolCapabilities {
    fn default() -> Self {
        ToolCapabilities {
            full_punch_interval: 1.4,
            max_drop_level: 1,
            punch_attack_uses: 0,
            group_caps: BTreeMap::new(),
            damage_groups: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WearBarParams {
    /// `(durability 0..=1, colour)` in ascending order.
    pub stops: Vec<(f32, Color)>,
    pub blend: WearBlend,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ItemImage {
    pub name: String,
    pub animation: TileAnimation,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TouchInteraction {
    pub nothing: TouchMode,
    pub node: TouchMode,
    pub object: TouchMode,
}

impl Default for TouchInteraction {
    fn default() -> Self {
        TouchInteraction { nothing: TouchMode::User, node: TouchMode::User, object: TouchMode::User }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ItemDef {
    pub kind: ItemType,
    /// Empty for the hand.
    pub name: String,
    pub description: String,
    pub short_description: String,
    pub inventory_image: ItemImage,
    pub inventory_overlay: ItemImage,
    pub wield_image: ItemImage,
    pub wield_overlay: ItemImage,
    pub palette_image: String,
    pub color: Color,
    pub wield_scale: Vec3,
    pub stack_max: u16,
    pub usable: bool,
    pub liquids_pointable: bool,
    pub pointabilities: Option<Pointabilities>,
    pub tool_capabilities: Option<ToolCapabilities>,
    pub wear_bar: Option<WearBarParams>,
    pub groups: Groups,
    pub sound_place: SoundSpec,
    pub sound_place_failed: SoundSpec,
    pub sound_use: SoundSpec,
    pub sound_use_air: SoundSpec,
    /// Negative means "not set".
    pub range: f32,
    pub node_placement_prediction: String,
    pub place_param2: Option<u8>,
    pub wallmounted_rotate_vertical: bool,
    pub touch: TouchInteraction,
}

impl Default for ItemDef {
    fn default() -> Self {
        ItemDef {
            kind: ItemType::None,
            name: String::new(),
            description: String::new(),
            short_description: String::new(),
            inventory_image: ItemImage::default(),
            inventory_overlay: ItemImage::default(),
            wield_image: ItemImage::default(),
            wield_overlay: ItemImage::default(),
            palette_image: String::new(),
            color: Color::WHITE,
            wield_scale: Vec3::ONE,
            stack_max: 99,
            usable: false,
            liquids_pointable: false,
            pointabilities: None,
            tool_capabilities: None,
            wear_bar: None,
            groups: Groups::new(),
            sound_place: SoundSpec::default(),
            sound_place_failed: SoundSpec::default(),
            sound_use: SoundSpec::default(),
            sound_use_air: SoundSpec::default(),
            range: -1.0,
            node_placement_prediction: String::new(),
            place_param2: None,
            wallmounted_rotate_vertical: false,
            touch: TouchInteraction::default(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ItemDefs {
    pub items: HashMap<String, ItemDef>,
    pub aliases: HashMap<String, String>,
}

impl ItemDefs {
    pub fn resolve<'a>(&'a self, name: &'a str) -> &'a str {
        self.aliases.get(name).map_or(name, String::as_str)
    }
    /// The definition, or the "unknown" item, or `None` before items arrive.
    pub fn get(&self, name: &str) -> Option<&ItemDef> {
        self.items.get(self.resolve(name)).or_else(|| self.items.get("unknown"))
    }
    pub fn is_known(&self, name: &str) -> bool {
        self.items.contains_key(self.resolve(name))
    }
}

/// An item stack. Empty when `count == 0`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ItemStack {
    pub name: String,
    pub count: u16,
    pub wear: u16,
    pub meta: BTreeMap<String, Vec<u8>>,
}

impl ItemStack {
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
    pub fn meta_str(&self, key: &str) -> Option<&str> {
        std::str::from_utf8(self.meta.get(key)?).ok()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct InventoryList {
    pub name: String,
    pub width: u32,
    pub items: Vec<ItemStack>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inventory {
    pub lists: Vec<InventoryList>,
}

impl Inventory {
    pub fn list(&self, name: &str) -> Option<&InventoryList> {
        self.lists.iter().find(|l| l.name == name)
    }
    pub fn list_mut(&mut self, name: &str) -> Option<&mut InventoryList> {
        self.lists.iter_mut().find(|l| l.name == name)
    }
}

/// Where an inventory lives. Its text form is `current_player`, `player:x`,
/// `nodemeta:x,y,z` or `detached:x`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum InventoryLocation {
    #[default]
    Undefined,
    CurrentPlayer,
    Player(String),
    NodeMeta(glam::I16Vec3),
    Detached(String),
}
