//! Item stacks: what an item is after its metadata overrides, and moving items around
//! ahead of the server.

use ruanti_types::{
    Color, Inventory, InventoryList, InventoryLocation, ItemDef, ItemDefs, ItemImage, ItemStack,
    ItemType, TileAnimation, ToolCapabilities, ToolGroupCap, WearBarParams, WearBlend,
    parse_color,
};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

/// Seconds between returning to the inventory the server last sent.
pub const REVERT_INTERVAL: f32 = 10.0;

static NO_ITEM: LazyLock<ItemDef> = LazyLock::new(ItemDef::default);
static NO_TOOL: LazyLock<ToolCapabilities> = LazyLock::new(ToolCapabilities::default);

// ---- what an item is ----

/// Metadata of an item or a node.
pub trait Fields {
    fn field(&self, key: &str) -> Option<&[u8]>;
}
impl Fields for BTreeMap<String, Vec<u8>> {
    fn field(&self, key: &str) -> Option<&[u8]> {
        self.get(key).map(Vec::as_slice)
    }
}
impl Fields for HashMap<String, Vec<u8>> {
    fn field(&self, key: &str) -> Option<&[u8]> {
        self.get(key).map(Vec::as_slice)
    }
}

/// A metadata value as text, empty if missing. `${other}` stands for another key.
pub fn meta_text<'a>(meta: &'a impl Fields, key: &str) -> Cow<'a, str> {
    let mut value = meta.field(key);
    for _ in 0..2 {
        let Some(name) = value.and_then(|v| v.strip_prefix(b"${")?.strip_suffix(b"}")) else {
            break;
        };
        value = std::str::from_utf8(name).ok().and_then(|n| meta.field(n));
    }
    value.map_or(Cow::Borrowed(""), |v| String::from_utf8_lossy(v))
}

/// Like C's `atoi`: a leading number, or 0.
pub(crate) fn leading_int(s: &str) -> i32 {
    let s = s.trim_start();
    let digits = s.strip_prefix(['-', '+']).unwrap_or(s);
    let end = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
    let len = s.len() - digits.len() + end;
    s[..len].parse::<i64>().unwrap_or(0).clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

/// Like C's `atof` for plain numbers.
fn leading_float(s: &str) -> f32 {
    let s = s.trim();
    let end = s
        .char_indices()
        .find(|(_, c)| !(c.is_ascii_digit() || "+-.eE".contains(*c)))
        .map_or(s.len(), |(i, _)| i);
    (1..=end).rev().find_map(|n| s[..n].parse().ok()).unwrap_or(0.0)
}

pub fn definition<'a>(stack: &ItemStack, defs: &'a ItemDefs) -> &'a ItemDef {
    defs.get(&stack.name).unwrap_or(&NO_ITEM)
}

pub fn stack_max(stack: &ItemStack, defs: &ItemDefs) -> u16 {
    definition(stack, defs).stack_max
}

pub fn free_space(stack: &ItemStack, defs: &ItemDefs) -> u16 {
    stack_max(stack, defs).saturating_sub(stack.count)
}

/// The tooltip.
pub fn description<'a>(stack: &'a ItemStack, defs: &'a ItemDefs) -> Cow<'a, str> {
    let own = meta_text(&stack.meta, "description");
    if !own.is_empty() {
        return own;
    }
    let def = &definition(stack, defs).description;
    Cow::Borrowed(if def.is_empty() { &stack.name } else { def })
}

pub fn short_description<'a>(stack: &'a ItemStack, defs: &'a ItemDefs) -> Cow<'a, str> {
    let own = meta_text(&stack.meta, "short_description");
    if !own.is_empty() {
        return own;
    }
    let def = &definition(stack, defs).short_description;
    if !def.is_empty() {
        return Cow::Borrowed(def);
    }
    let first_line = |s: &str| s.split('\n').next().unwrap_or("").len();
    match description(stack, defs) {
        Cow::Borrowed(s) => Cow::Borrowed(&s[..first_line(s)]),
        Cow::Owned(s) => Cow::Owned(s[..first_line(&s)].to_string()),
    }
}

fn image<'a>(stack: &ItemStack, key: &str, def: &'a ItemImage) -> Cow<'a, ItemImage> {
    let own = meta_text(&stack.meta, key);
    if own.is_empty() {
        Cow::Borrowed(def)
    } else {
        // An image from metadata has no animation.
        Cow::Owned(ItemImage { name: own.into_owned(), animation: TileAnimation::default() })
    }
}

pub fn inventory_image<'a>(stack: &ItemStack, defs: &'a ItemDefs) -> Cow<'a, ItemImage> {
    image(stack, "inventory_image", &definition(stack, defs).inventory_image)
}
pub fn inventory_overlay<'a>(stack: &ItemStack, defs: &'a ItemDefs) -> Cow<'a, ItemImage> {
    image(stack, "inventory_overlay", &definition(stack, defs).inventory_overlay)
}
pub fn wield_image<'a>(stack: &ItemStack, defs: &'a ItemDefs) -> Cow<'a, ItemImage> {
    image(stack, "wield_image", &definition(stack, defs).wield_image)
}
pub fn wield_overlay<'a>(stack: &ItemStack, defs: &'a ItemDefs) -> Cow<'a, ItemImage> {
    image(stack, "wield_overlay", &definition(stack, defs).wield_overlay)
}

pub fn wield_scale(stack: &ItemStack, defs: &ItemDefs) -> glam::Vec3 {
    parse_vector(&meta_text(&stack.meta, "wield_scale"))
        .unwrap_or(definition(stack, defs).wield_scale)
}

/// `(1, 2, 3)`, `1,2,3` or `1 2 3`.
fn parse_vector(s: &str) -> Option<glam::Vec3> {
    let s = s.trim();
    let s = s.strip_prefix('(').and_then(|s| s.strip_suffix(')')).unwrap_or(s).trim();
    let mut parts = s
        .split(',')
        .flat_map(str::split_whitespace)
        .map(|p| p.parse::<f32>().ok().filter(|v| v.is_finite()));
    let v = glam::Vec3::new(parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(v)
}

/// Item colour. `palette` holds the colours of the item's `palette_image`, if it has one.
pub fn color(stack: &ItemStack, defs: &ItemDefs, palette: Option<&[Color]>) -> Color {
    if let Some(c) = parse_color(&meta_text(&stack.meta, "color"), 255) {
        return c;
    }
    let index = meta_text(&stack.meta, "palette_index");
    if let (Some(palette), false) = (palette, index.is_empty())
        && let Some(c) = palette.get(leading_int(&index).clamp(0, 255) as usize)
    {
        return *c;
    }
    definition(stack, defs).color
}

/// How far the wielded item reaches, in nodes.
pub fn tool_range(wielded: &ItemStack, hand: &ItemStack, defs: &ItemDefs) -> f32 {
    let range = |s: &ItemStack| {
        let own = meta_text(&s.meta, "range");
        if own.is_empty() { definition(s, defs).range } else { leading_float(&own) }
    };
    [range(wielded), range(hand)]
        .into_iter()
        .find(|r| *r >= 0.0)
        .unwrap_or(crate::raycast::DEFAULT_RANGE)
}

/// How the item digs and hits, falling back to the hand and then to the bare hand.
pub fn tool_capabilities<'a>(
    stack: &ItemStack,
    hand: Option<&ItemStack>,
    defs: &'a ItemDefs,
) -> Cow<'a, ToolCapabilities> {
    for s in [Some(stack), hand].into_iter().flatten() {
        if let Some(own) = capabilities_from_meta(s) {
            return Cow::Owned(own);
        }
        if let Some(caps) = &definition(s, defs).tool_capabilities {
            return Cow::Borrowed(caps);
        }
    }
    let bare = defs.get("").and_then(|d| d.tool_capabilities.as_ref());
    Cow::Borrowed(bare.unwrap_or(&NO_TOOL))
}

fn json_int(v: &Value) -> Option<i32> {
    let v = v.as_f64()?;
    (v.fract() == 0.0 && v >= i32::MIN as f64 && v <= i32::MAX as f64).then_some(v as i32)
}

fn capabilities_from_meta(stack: &ItemStack) -> Option<ToolCapabilities> {
    let text = meta_text(&stack.meta, "tool_capabilities");
    if text.is_empty() {
        return None;
    }
    let json: Value = serde_json::from_str(&text).ok()?;
    let mut caps = ToolCapabilities::default();
    if let Some(v) = json["full_punch_interval"].as_f64() {
        caps.full_punch_interval = v as f32;
    }
    if let Some(v) = json_int(&json["max_drop_level"]) {
        caps.max_drop_level = v;
    }
    if let Some(v) = json_int(&json["punch_attack_uses"]) {
        caps.punch_attack_uses = v;
    }
    for (name, cap) in json["groupcaps"].as_object().into_iter().flatten() {
        // Position in the list is the rating; ratings without a time are null.
        let times = cap["times"].as_array().into_iter().flatten().enumerate();
        let cap = ToolGroupCap {
            times: times.filter_map(|(i, t)| Some((i as i32, t.as_f64()? as f32))).collect(),
            maxlevel: json_int(&cap["maxlevel"]).unwrap_or(1),
            uses: json_int(&cap["uses"]).unwrap_or(20),
        };
        caps.group_caps.insert(name.clone(), cap);
    }
    for (name, v) in json["damage_groups"].as_object().into_iter().flatten() {
        if let Some(v) = json_int(v) {
            caps.damage_groups.insert(name.clone(), v as i16);
        }
    }
    Some(caps)
}

fn wear_bar_from_meta(stack: &ItemStack) -> Option<WearBarParams> {
    let json: Value = serde_json::from_str(&meta_text(&stack.meta, "wear_color")).ok()?;
    let blend = match json["blend"].as_str()? {
        "constant" => WearBlend::Constant,
        "linear" => WearBlend::Linear,
        _ => return None,
    };
    let mut stops = Vec::new();
    for (at, color) in json["color_stops"].as_object()? {
        let at = leading_float(at);
        if !(0.0..=1.0).contains(&at) {
            return None;
        }
        if let Some(c) = color.as_str() {
            stops.push((at, parse_color(c, 255).unwrap_or(Color::BLACK)));
        }
    }
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    stops.dedup_by_key(|s| s.0);
    (!stops.is_empty()).then_some(WearBarParams { stops, blend })
}

/// Remaining part and colour of the wear bar, or `None` if the item shows none.
pub fn wear_bar(stack: &ItemStack, defs: &ItemDefs) -> Option<(f32, Color)> {
    let def = definition(stack, defs);
    if def.kind != ItemType::Tool || stack.wear == 0 {
        return None;
    }
    let wear = stack.wear as f32 / 65535.0;
    let own = wear_bar_from_meta(stack);
    if let Some(params) = own.as_ref().or(def.wear_bar.as_ref())
        && let Some(c) = wear_bar_color(params, 1.0 - wear)
    {
        return Some((1.0 - wear, c));
    }
    // From green over yellow to red.
    let i = ((wear * 600.0).floor() as i32 + 10).min(511);
    let c = if i <= 255 {
        Color::argb(255, i as u8, 255, 0)
    } else {
        Color::argb(255, 255, (511 - i) as u8, 0)
    };
    Some((1.0 - wear, c))
}

fn wear_bar_color(params: &WearBarParams, durability: f32) -> Option<Color> {
    let upper = params.stops.partition_point(|s| s.0 <= durability);
    if upper == 0 {
        return params.stops.first().map(|s| s.1);
    }
    let low = params.stops[upper - 1];
    let Some(high) = params.stops.get(upper) else { return Some(low.1) };
    if params.blend == WearBlend::Constant {
        return Some(low.1);
    }
    let f = ((durability - low.0) / (high.0 - low.0)).clamp(0.0, 1.0);
    let mix = |a: u8, b: u8| (a as f32 * (1.0 - f) + b as f32 * f).round() as u8;
    let (a, b) = (low.1, high.1);
    Some(Color::argb(mix(a.a(), b.a()), mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b())))
}

// ---- moving items ----

/// Add items to a slot. Returns what did not fit. Wear does not have to match, as in
/// the reference.
pub fn add_to_stack(slot: &mut ItemStack, mut new: ItemStack, defs: &ItemDefs) -> ItemStack {
    if new.is_empty() {
        return new;
    }
    if slot.is_empty() {
        *slot = new;
        return ItemStack::default();
    }
    if slot.name != new.name || slot.meta != new.meta {
        return new;
    }
    let moved = new.count.min(free_space(slot, defs));
    slot.count += moved;
    remove(&mut new, moved);
    new
}

fn remove(slot: &mut ItemStack, n: u16) {
    slot.count = slot.count.saturating_sub(n);
    if slot.count == 0 {
        *slot = ItemStack::default();
    }
}

/// Take up to `n` items out of a slot.
pub fn take_from_stack(slot: &mut ItemStack, n: u32) -> ItemStack {
    let n = n.min(slot.count as u32) as u16;
    if n == 0 {
        return ItemStack::default();
    }
    let taken = ItemStack { count: n, ..slot.clone() };
    remove(slot, n);
    taken
}

/// Add to stacks of the same item first, then to empty slots. Returns the rest.
pub fn add_to_list(list: &mut InventoryList, mut new: ItemStack, defs: &ItemDefs) -> ItemStack {
    for only_empty in [false, true] {
        for slot in &mut list.items {
            if new.is_empty() {
                return new;
            }
            if slot.is_empty() == only_empty {
                new = add_to_stack(slot, new, defs);
            }
        }
    }
    new
}

/// Put leftovers back where they came from, even above the stack limit.
fn put_back(slot: &mut ItemStack, mut rest: ItemStack) {
    rest.count = rest.count.saturating_add(slot.count);
    *slot = rest;
}

/// Something the player does with items. Send it to the server, then [`predict`] it.
#[derive(Clone, Debug, PartialEq)]
pub enum InventoryAction {
    Move {
        /// 0 moves the whole stack.
        count: u16,
        from: InventoryLocation,
        from_list: String,
        from_slot: usize,
        to: InventoryLocation,
        to_list: String,
        /// `None` moves to any slot with room.
        to_slot: Option<usize>,
    },
    Drop { count: u16, from: InventoryLocation, from_list: String, from_slot: usize },
    /// Crafting is not predicted: only the server knows the recipes.
    Craft { count: u16, at: InventoryLocation },
}

/// Do an action on the player's own inventory without waiting for the server. Actions
/// that touch other inventories change nothing. Returns whether something was done.
pub fn predict(
    action: &InventoryAction,
    player_name: &str,
    inventory: &mut Inventory,
    defs: &ItemDefs,
) -> bool {
    let is_own = |l: &InventoryLocation| match l {
        InventoryLocation::CurrentPlayer => true,
        InventoryLocation::Player(name) => name == player_name,
        _ => false,
    };
    match action {
        InventoryAction::Move { count, from, from_list, from_slot, to, to_list, to_slot } => {
            is_own(from)
                && is_own(to)
                && move_items(
                    inventory,
                    (from_list, *from_slot),
                    (to_list, *to_slot),
                    *count,
                    defs,
                )
                .is_some()
        }
        InventoryAction::Drop { count, from, from_list, from_slot } => {
            let slot = inventory
                .list_mut(from_list)
                .filter(|_| is_own(from))
                .and_then(|l| l.items.get_mut(*from_slot));
            let Some(slot) = slot else { return false };
            let all = if *count == 0 { u32::MAX } else { *count as u32 };
            take_from_stack(slot, all);
            true
        }
        InventoryAction::Craft { .. } => false,
    }
}

fn move_items(
    inventory: &mut Inventory,
    (from_list, from_slot): (&str, usize),
    (to_list, to_slot): (&str, Option<usize>),
    count: u16,
    defs: &ItemDefs,
) -> Option<()> {
    inventory.list(to_list)?;
    if from_list == to_list && to_slot == Some(from_slot) {
        return None;
    }
    let source = inventory.list_mut(from_list)?.items.get_mut(from_slot)?;
    let moving = take_from_stack(source, if count == 0 { u32::MAX } else { count as u32 });
    let moving_count = moving.count;
    let target = inventory.list_mut(to_list)?;
    let rest = match to_slot {
        None => add_to_list(target, moving, defs),
        Some(i) => match target.items.get_mut(i) {
            Some(slot) => add_to_stack(slot, moving, defs),
            None => moving,
        },
    };
    if rest.is_empty() {
        return Some(());
    }
    let nothing_moved = rest.count == moving_count;
    put_back(inventory.list_mut(from_list)?.items.get_mut(from_slot)?, rest);

    // Items that cannot be combined trade places, whole stacks at a time.
    if let Some(i) = to_slot
        && nothing_moved
        && inventory.list(to_list)?.items.get(i).is_some()
    {
        let source = inventory.list_mut(from_list)?.items.get_mut(from_slot)?;
        let source = std::mem::take(source);
        let target = inventory.list_mut(to_list)?.items.get_mut(i)?;
        let target = std::mem::replace(target, source);
        *inventory.list_mut(from_list)?.items.get_mut(from_slot)? = target;
    }
    Some(())
}

// ---- the player's inventory ----

/// The player's inventory with local predictions, and the server's last word on it.
#[derive(Clone, Debug)]
pub struct PlayerInventory {
    pub current: Inventory,
    from_server: Option<Inventory>,
    age: f32,
    /// Set by the server through the HUD.
    pub hotbar_size: u16,
    wield_index: u16,
}

impl Default for PlayerInventory {
    fn default() -> Self {
        PlayerInventory {
            current: crate::defaults::player_inventory(),
            from_server: None,
            age: 0.0,
            hotbar_size: crate::defaults::HOTBAR_ITEM_COUNT as u16,
            wield_index: 0,
        }
    }
}

impl PlayerInventory {
    /// Take over what the server sent.
    pub fn set_from_server(&mut self, inventory: Inventory) {
        self.from_server = Some(inventory.clone());
        self.current = inventory;
        self.age = 0.0;
    }

    /// Undo predictions the server never confirmed, every ten seconds after its last
    /// inventory. Hold this back while the player is dragging items. Returns whether the
    /// inventory was replaced.
    pub fn step(&mut self, dtime: f32, hold: bool) -> bool {
        let Some(from_server) = self.from_server.as_ref().filter(|_| !hold) else { return false };
        let before = (self.age / REVERT_INTERVAL).floor();
        self.age += dtime;
        let due = (self.age / REVERT_INTERVAL).floor() != before;
        if due {
            self.current = from_server.clone();
        }
        due
    }

    /// Slots of the hotbar that exist.
    pub fn hotbar_count(&self) -> u16 {
        let len = self.current.list("main").map_or(0, |l| l.items.len());
        self.hotbar_size.min(len.min(u16::MAX as usize) as u16)
    }

    pub fn set_wield_index(&mut self, index: u16) {
        let len = self.current.list("main").map_or(0, |l| l.items.len());
        self.wield_index = index.min(len.min(u16::MAX as usize) as u16);
    }

    pub fn wield_index(&self) -> u16 {
        self.wield_index.min(self.hotbar_count())
    }

    /// The selected item and the hand.
    pub fn wielded(&self) -> (ItemStack, ItemStack) {
        let item = |list: &str, i: usize| {
            self.current.list(list).and_then(|l| l.items.get(i)).cloned().unwrap_or_default()
        };
        (item("main", self.wield_index as usize), item("hand", 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack(name: &str, count: u16) -> ItemStack {
        ItemStack { name: name.into(), count, ..Default::default() }
    }

    /// The item definitions of the reference's test game.
    fn defs() -> ItemDefs {
        let mut defs = ItemDefs::default();
        for (name, stack_max, kind) in [
            ("default:stone", 99, ItemType::Node),
            ("default:brick", 99, ItemType::Node),
            ("default:water", 200, ItemType::Node),
            ("default:pick", 1, ItemType::Tool),
        ] {
            let def = ItemDef { name: name.into(), stack_max, kind, ..Default::default() };
            defs.items.insert(name.into(), def);
        }
        defs
    }

    fn inventory(lists: &[(&str, &[ItemStack])]) -> Inventory {
        Inventory {
            lists: lists
                .iter()
                .map(|(n, i)| InventoryList { name: n.to_string(), width: 0, items: i.to_vec() })
                .collect(),
        }
    }

    fn mv(inv: &mut Inventory, count: u16, to_slot: Option<usize>) -> bool {
        let own = InventoryLocation::CurrentPlayer;
        let action = InventoryAction::Move {
            count,
            from: own.clone(),
            from_list: "a".into(),
            from_slot: 0,
            to: own,
            to_list: "b".into(),
            to_slot,
        };
        predict(&action, "me", inv, &defs())
    }

    #[test]
    fn move_part() {
        let mut inv =
            inventory(&[("a", &[stack("default:stone", 50)]), ("b", &[ItemStack::default()])]);
        assert!(mv(&mut inv, 20, Some(0)));
        assert_eq!(inv.lists[0].items, [stack("default:stone", 30)]);
        assert_eq!(inv.lists[1].items, [stack("default:stone", 20)]);
    }

    #[test]
    fn move_fills_then_swaps_oversized() {
        let mut inv = inventory(&[
            ("a", &[stack("default:stone", 209)]),
            ("b", &[stack("default:stone", 90)]),
        ]);
        mv(&mut inv, 209, Some(0));
        assert_eq!(inv.lists[0].items, [stack("default:stone", 200)]);
        assert_eq!(inv.lists[1].items, [stack("default:stone", 99)]);
        // Nothing fits any more, so the stacks trade places.
        mv(&mut inv, 200, Some(0));
        assert_eq!(inv.lists[0].items, [stack("default:stone", 99)]);
        assert_eq!(inv.lists[1].items, [stack("default:stone", 200)]);
    }

    #[test]
    fn move_somewhere() {
        let mut inv = inventory(&[
            ("a", &[stack("default:brick", 50)]),
            ("b", &[stack("default:brick", 60), stack("default:stone", 10), Default::default()]),
        ]);
        mv(&mut inv, 0, None);
        assert_eq!(inv.lists[0].items, [ItemStack::default()]);
        assert_eq!(
            inv.lists[1].items,
            [stack("default:brick", 99), stack("default:stone", 10), stack("default:brick", 11)]
        );
        let mut inv = inventory(&[
            ("a", &[stack("default:stone", 111)]),
            ("b", &[stack("default:stone", 98), stack("default:brick", 10)]),
        ]);
        mv(&mut inv, 111, None);
        assert_eq!(inv.lists[0].items, [stack("default:stone", 110)]);
        assert_eq!(inv.lists[1].items[1], stack("default:brick", 10));
    }

    #[test]
    fn different_items_swap_whole_stacks() {
        let mut inv = inventory(&[
            ("a", &[stack("default:stone", 50)]),
            ("b", &[stack("default:brick", 60)]),
        ]);
        mv(&mut inv, 5, Some(0));
        assert_eq!(inv.lists[0].items, [stack("default:brick", 60)]);
        assert_eq!(inv.lists[1].items, [stack("default:stone", 50)]);
        // A slot that does not exist changes nothing.
        let before = inv.clone();
        mv(&mut inv, 0, Some(5));
        assert_eq!(inv, before);
    }

    #[test]
    fn drop_items_and_foreign_inventories() {
        let mut inv = inventory(&[("a", &[stack("default:stone", 6)])]);
        let drop = |count, from| InventoryAction::Drop {
            count,
            from,
            from_list: "a".into(),
            from_slot: 0,
        };
        assert!(!predict(&drop(1, InventoryLocation::Player("you".into())), "me", &mut inv, &defs()));
        assert!(predict(&drop(1, InventoryLocation::Player("me".into())), "me", &mut inv, &defs()));
        assert_eq!(inv.lists[0].items, [stack("default:stone", 5)]);
        predict(&drop(0, InventoryLocation::CurrentPlayer), "me", &mut inv, &defs());
        assert_eq!(inv.lists[0].items, [ItemStack::default()]);
    }

    #[test]
    fn metadata_overrides() {
        let mut defs = defs();
        let mut s = stack("default:pick", 1);
        assert_eq!(description(&s, &defs), "default:pick");
        defs.items.get_mut("default:pick").unwrap().description = "Pick\nDigs".into();
        assert_eq!(short_description(&s, &defs), "Pick");
        s.meta.insert("description".into(), b"${other}".to_vec());
        s.meta.insert("other".into(), b"Better\nPick".to_vec());
        assert_eq!(short_description(&s, &defs), "Better");
        s.meta.insert("range".into(), b"7.5".to_vec());
        assert_eq!(tool_range(&s, &ItemStack::default(), &defs), 7.5);
        assert_eq!(tool_range(&stack("default:stone", 1), &s, &defs), 7.5);
        s.meta.insert("color".into(), b"#f00".to_vec());
        assert_eq!(color(&s, &defs, None), Color::argb(255, 255, 0, 0));
        s.meta.insert("wield_scale".into(), b"(1, 2.5,3)".to_vec());
        assert_eq!(wield_scale(&s, &defs), glam::Vec3::new(1.0, 2.5, 3.0));

        let json = br#"{"full_punch_interval":0.5,"max_drop_level":3.0,"groupcaps":
            {"cracky":{"maxlevel":2,"uses":30,"times":[null,4.0,1]}},"damage_groups":{"fleshy":4}}"#;
        s.meta.insert("tool_capabilities".into(), json.to_vec());
        let caps = tool_capabilities(&s, None, &defs).into_owned();
        assert_eq!((caps.full_punch_interval, caps.max_drop_level), (0.5, 3));
        assert_eq!(caps.group_caps["cracky"].times, [(1, 4.0), (2, 1.0)]);
        assert_eq!(caps.damage_groups["fleshy"], 4);
    }

    #[test]
    fn wear_bar_colors() {
        let defs = defs();
        let mut s = stack("default:pick", 1);
        assert_eq!(wear_bar(&s, &defs), None);
        // floor(1/65535*600)=0, +10; floor(0.5*600)=300, +10; red at the end.
        for (wear, c) in [(1, (10, 255)), (32768, (255, 201)), (65535, (255, 0))] {
            s.wear = wear;
            assert_eq!(wear_bar(&s, &defs).unwrap().1, Color::argb(255, c.0, c.1, 0));
        }
        let json = br##"{"blend":"linear","color_stops":{"0":"#000000","1.0":"#ffffff"}}"##;
        s.meta.insert("wear_color".into(), json.to_vec());
        s.wear = 13107;
        assert_eq!(wear_bar(&s, &defs).unwrap().1, Color::argb(255, 204, 204, 204));
    }

    #[test]
    fn predictions_are_undone_after_ten_seconds() {
        let mut p = PlayerInventory::default();
        let mut inv = crate::defaults::player_inventory();
        inv.lists[0].items[0] = stack("default:stone", 6);
        p.set_from_server(inv);
        p.current.lists[0].items[0].count = 5;
        assert!(!p.step(9.0, false));
        assert!(!p.step(9.0, true));
        assert_eq!(p.wielded().0.count, 5);
        assert!(p.step(1.5, false));
        assert_eq!(p.wielded().0.count, 6);
        p.set_wield_index(20);
        assert_eq!(p.wield_index(), 8);
    }

    #[test]
    fn numbers_from_text() {
        assert_eq!(["12a", "-3", " 7", "", "x"].map(leading_int), [12, -3, 7, 0, 0]);
        assert_eq!(["1.5x", "-2", "", ".5e"].map(leading_float), [1.5, -2.0, 0.0, 0.5]);
    }
}
