//! Item strings, inventories, tool capabilities and item definitions.
use crate::json::Json;
use crate::read::{Get, lossy};
use crate::{Error, Reader, Result};
use ruanti_types::*;
use std::collections::{BTreeMap, HashMap};

// ---- item strings ----

/// C's `atoi`: leading digits, or zero when there are none.
fn atoi(s: &[u8]) -> i32 {
    let s = s.trim_ascii_start();
    let (neg, digits) = match s {
        [b'-', d @ ..] => (true, d),
        [b'+', d @ ..] => (false, d),
        d => (false, d),
    };
    let n = digits
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .fold(0i32, |n, b| n.saturating_mul(10).saturating_add((b - b'0').into()));
    if neg { -n } else { n }
}

/// Reads a word up to the next space, or a quoted string. Leaves the space unread.
fn json_string_if_needed(r: &mut Reader) -> Result<Vec<u8>> {
    let s = r.peek_rest();
    if s.first() != Some(&b'"') {
        let n = s.iter().position(|&b| b == b' ').unwrap_or(s.len());
        return Ok(r.take(n)?.to_vec());
    }
    let mut out = Vec::new();
    r.take(1)?;
    loop {
        match r.get::<u8>()? {
            b'"' => return Ok(out),
            b'\\' => out.push(match r.get::<u8>()? {
                b'b' => 8,
                b'f' => 12,
                b'n' => b'\n',
                b'r' => b'\r',
                b't' => b'\t',
                b'u' => {
                    let hex = std::str::from_utf8(r.take(4)?).ok();
                    let n = hex.and_then(|h| u32::from_str_radix(h, 16).ok());
                    // Only the low byte counts: this is a byte string, not real JSON.
                    n.ok_or(Error::Invalid("bad \\u escape in item string"))? as u8
                }
                c => c,
            }),
            c => out.push(c),
        }
    }
}

fn write_json_string_if_needed(out: &mut Vec<u8>, s: &[u8]) {
    if !s.iter().any(|&b| b <= 0x20 || b >= 0x7F || b == b'"') {
        out.extend(s);
        return;
    }
    out.push(b'"');
    for &b in s {
        match b {
            b'"' | b'\\' => out.extend([b'\\', b]),
            8 => out.extend(b"\\b"),
            12 => out.extend(b"\\f"),
            b'\n' => out.extend(b"\\n"),
            b'\r' => out.extend(b"\\r"),
            b'\t' => out.extend(b"\\t"),
            0..32 | 127 => out.extend(format!("\\u{b:04x}").into_bytes()),
            _ => out.push(b),
        }
    }
    out.push(b'"');
}

const META_START: u8 = 1;
const META_KV: u8 = 2;
const META_PAIR: u8 = 3;

fn parse_item_meta(s: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut meta = BTreeMap::new();
    match s.split_first() {
        None => {}
        Some((&META_START, pairs)) => {
            let mut r = Reader::new(pairs);
            while r.has_more() {
                let key = lossy(r.until(META_KV));
                meta.insert(key, r.until(META_PAIR).to_vec());
            }
        }
        // From before metadata had fields.
        Some(_) => {
            meta.insert(String::new(), s.to_vec());
        }
    }
    meta
}

/// Parses an item string such as `default:dirt 5` or `"a b" 1 100 "\u0001k\u0002v\u0003"`.
/// Aliases are not applied: see [`normalize_stack`].
pub fn parse_item_string(s: &[u8]) -> Result<ItemStack> {
    let mut r = Reader::new(s);
    let name = lossy(&json_string_if_needed(&mut r)?);
    if !r.until(b' ').is_empty() {
        return Err(Error::Invalid("unexpected text after item name"));
    }
    let mut stack = ItemStack { name, count: 1, ..Default::default() };
    match stack.name.as_str() {
        "MaterialItem" | "MaterialItem2" | "MBOItem" => {
            return Err(Error::Invalid("item format from 2011 is not supported"));
        }
        // Formats from before 2012, still accepted by the reference.
        "node" | "NodeItem" | "MaterialItem3" | "craft" | "CraftItem" | "tool" | "ToolItem" => {
            let tool = matches!(stack.name.as_str(), "tool" | "ToolItem");
            let all = r.rest();
            let mut r = Reader::new(all);
            r.until(b'"');
            let name = if r.has_more() {
                r.until(b'"')
            } else {
                r = Reader::new(all);
                r.until(b' ')
            };
            stack.name = lossy(name);
            let n = atoi(r.rest());
            if tool {
                stack.wear = n as u16;
            } else {
                stack.count = if n as u16 == 0 { 1 } else { n as u16 };
            }
        }
        _ => {
            let count = r.until(b' ');
            if !count.is_empty() {
                stack.count = atoi(count) as u16;
                let wear = r.until(b' ');
                if !wear.is_empty() {
                    stack.wear = atoi(wear) as u16;
                    stack.meta = parse_item_meta(&json_string_if_needed(&mut r)?);
                }
            }
        }
    }
    if stack.name.is_empty() || stack.count == 0 {
        stack = ItemStack::default();
    }
    Ok(stack)
}

/// The item string of a stack; empty for an empty stack.
pub fn item_string(stack: &ItemStack) -> Vec<u8> {
    let mut out = Vec::new();
    if stack.is_empty() {
        return out;
    }
    write_json_string_if_needed(&mut out, stack.name.as_bytes());
    let has_meta = !stack.meta.is_empty();
    if has_meta || stack.wear != 0 || stack.count != 1 {
        out.extend(format!(" {}", stack.count).into_bytes());
    }
    if has_meta || stack.wear != 0 {
        out.extend(format!(" {}", stack.wear).into_bytes());
    }
    if has_meta {
        let mut meta = vec![META_START];
        for (k, v) in &stack.meta {
            if !k.is_empty() || !v.is_empty() {
                meta.extend(k.as_bytes());
                meta.push(META_KV);
                meta.extend(v);
                meta.push(META_PAIR);
            }
        }
        out.push(b' ');
        write_json_string_if_needed(&mut out, &meta);
    }
    out
}

/// Applies aliases and the rule that tools never stack. The reference does this while
/// reading any item stack; it needs the item definitions, so here it is a separate step.
pub fn normalize_stack(stack: &mut ItemStack, defs: &ItemDefs) {
    if stack.is_empty() {
        return;
    }
    if let Some(real) = defs.aliases.get(&stack.name) {
        stack.name.clone_from(real);
    }
    if stack.name.is_empty() {
        *stack = ItemStack::default();
    } else if defs.get(&stack.name).is_some_and(|d| d.kind == ItemType::Tool) {
        stack.count = 1;
    }
}

/// Tool capabilities set in the metadata of a single item, which replace those of its type.
pub fn tool_capabilities_override(stack: &ItemStack) -> Option<ToolCapabilities> {
    let text = stack.meta.get("tool_capabilities").filter(|t| !t.is_empty())?;
    let json = Json::parse(text).unwrap_or(Json::Null);
    let mut caps = ToolCapabilities::default();
    if let Some(v) = json.at("full_punch_interval").f32() {
        caps.full_punch_interval = v;
    }
    if let Some(v) = json.at("max_drop_level").i32() {
        caps.max_drop_level = v;
    }
    if let Some(v) = json.at("punch_attack_uses").i32() {
        caps.punch_attack_uses = v;
    }
    if let Json::Object(groups) = json.at("groupcaps") {
        for (name, cap) in groups {
            let mut times = Vec::new();
            // The index is the rating; ratings without a time are null.
            if let Json::Array(list) = cap.at("times") {
                times.extend(
                    list.iter().enumerate().filter_map(|(i, t)| Some((i as i32, t.f32()?))),
                );
            }
            let cap = ToolGroupCap {
                times,
                maxlevel: cap.at("maxlevel").i32().unwrap_or(1),
                uses: cap.at("uses").i32().unwrap_or(20),
            };
            caps.group_caps.insert(name.clone(), cap);
        }
    }
    if let Json::Object(groups) = json.at("damage_groups") {
        for (name, v) in groups {
            if let Some(v) = v.i32() {
                caps.damage_groups.insert(name.clone(), v as i16);
            }
        }
    }
    Some(caps)
}

/// Wear bar colours set in the metadata of a single item.
pub fn wear_bar_override(stack: &ItemStack) -> Option<WearBarParams> {
    let json = Json::parse(stack.meta.get("wear_color")?)?;
    let blend = match json.at("blend") {
        Json::Str(s) if s == "constant" => WearBlend::Constant,
        Json::Str(s) if s == "linear" => WearBlend::Linear,
        _ => return None,
    };
    let Json::Object(stops) = json.at("color_stops") else { return None };
    let mut out = Vec::new();
    for (key, color) in stops {
        let at: f32 = key.trim().parse().ok().filter(|k| (0.0..=1.0).contains(k))?;
        if let Json::Str(s) = color {
            out.push((at, parse_color(s, 255)?));
        }
    }
    sorted_stops(out, blend)
}

fn sorted_stops(mut stops: Vec<(f32, Color)>, blend: WearBlend) -> Option<WearBarParams> {
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    stops.dedup_by_key(|s| s.0);
    (!stops.is_empty()).then_some(WearBarParams { stops, blend })
}

// ---- inventories ----

/// An inventory as sent: possibly only the differences to the one we have.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InventoryUpdate {
    pub lists: Vec<ListUpdate>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ListUpdate {
    /// The list did not change.
    Keep(String),
    Set {
        name: String,
        width: u32,
        size: u32,
        /// `None` keeps the item in that slot. Slots past the end become empty.
        slots: Vec<Option<ItemStack>>,
    },
}

/// Empty slots a message may ask for beyond what its length justifies.
const SPARE_SLOTS: usize = 1 << 16;

/// How many inventory slots a message of `len` bytes may create.
pub(crate) fn slot_budget(len: usize) -> usize {
    len + SPARE_SLOTS
}

fn parse_u32(s: &[u8]) -> Option<u32> {
    let s = s.trim_ascii_start();
    let n = s.iter().position(|b| !b.is_ascii_digit()).unwrap_or(s.len());
    std::str::from_utf8(&s[..n]).ok()?.parse().ok()
}

impl InventoryUpdate {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        let update = Self::read(&mut r, &mut slot_budget(data.len()))?;
        r.finish("inventory");
        Ok(update)
    }

    pub(crate) fn read(r: &mut Reader, budget: &mut usize) -> Result<Self> {
        let mut lists = Vec::new();
        while r.has_more() {
            let mut line = Reader::new(r.line());
            match line.until(b' ') {
                b"EndInventory" | b"end" => return Ok(InventoryUpdate { lists }),
                b"List" => {
                    let name = lossy(line.until(b' '));
                    let size = parse_u32(line.rest()).ok_or(Error::Invalid("bad list size"))?;
                    *budget = budget
                        .checked_sub(size as usize)
                        .ok_or(Error::TooLarge("inventory list"))?;
                    lists.push(read_list(r, name, size)?);
                }
                b"KeepList" => lists.push(ListUpdate::Keep(lossy(line.until(b' ')))),
                _ => {}
            }
        }
        Err(Error::Truncated)
    }

    /// Updates `inv` in place. Lists that the message does not mention are removed.
    pub fn apply(self, inv: &mut Inventory, defs: Option<&ItemDefs>) {
        let mut mentioned = Vec::with_capacity(self.lists.len());
        for update in self.lists {
            match update {
                ListUpdate::Keep(name) => {
                    if inv.list(&name).is_none() {
                        log::warn!("server kept inventory list {name:?}, which does not exist");
                    }
                    mentioned.push(name);
                }
                ListUpdate::Set { name, width, size, slots } => {
                    if inv.list(&name).is_none() {
                        inv.lists.push(InventoryList { name: name.clone(), ..Default::default() });
                    }
                    let Some(list) = inv.list_mut(&name) else { continue };
                    list.width = width;
                    list.items.resize_with(size as usize, ItemStack::default);
                    let mut slots = slots.into_iter();
                    for item in &mut list.items {
                        match slots.next() {
                            Some(None) => {}
                            Some(Some(mut stack)) => {
                                if let Some(defs) = defs {
                                    normalize_stack(&mut stack, defs);
                                }
                                *item = stack;
                            }
                            None => *item = ItemStack::default(),
                        }
                    }
                    mentioned.push(name);
                }
            }
        }
        inv.lists.retain(|l| mentioned.contains(&l.name));
    }

    /// The result of applying this to an empty inventory.
    pub fn into_inventory(self) -> Inventory {
        let mut inv = Inventory::default();
        self.apply(&mut inv, None);
        inv
    }
}

fn read_list(r: &mut Reader, name: String, size: u32) -> Result<ListUpdate> {
    let mut width = 0;
    let mut slots = Vec::new();
    while r.has_more() {
        let mut line = Reader::new(r.line());
        let slot = match line.until(b' ') {
            b"EndInventoryList" | b"end" => {
                return Ok(ListUpdate::Set { name, width, size, slots });
            }
            b"Width" => {
                width = parse_u32(line.rest()).ok_or(Error::Invalid("bad list width"))?;
                continue;
            }
            b"Item" => Some(parse_item_string(line.rest())?),
            b"Empty" => Some(ItemStack::default()),
            b"Keep" => None,
            _ => continue,
        };
        if slots.len() < size as usize {
            slots.push(slot);
        } else if slot.is_some() {
            return Err(Error::Invalid("too many items in inventory list"));
        }
    }
    Err(Error::Truncated)
}

// ---- item definitions ----

pub(crate) fn groups(r: &mut Reader) -> Result<Groups> {
    let n = r.get::<u16>()?;
    (0..n).map(|_| Ok((r.get()?, r.get::<i16>()?.into()))).collect()
}

impl Get for PointabilityType {
    fn get(r: &mut Reader) -> Result<Self> {
        Ok(PointabilityType::from_u8(r.get()?).unwrap_or(PointabilityType::Pointable))
    }
}

impl Get for ToolCapabilities {
    fn get(r: &mut Reader) -> Result<Self> {
        let version = r.get::<u8>()?;
        if version < 4 {
            return Err(Error::Unsupported { what: "tool capabilities", version });
        }
        let mut caps = ToolCapabilities {
            full_punch_interval: r.get()?,
            max_drop_level: r.get::<i16>()?.into(),
            ..Default::default()
        };
        for _ in 0..r.get::<u32>()? {
            let name = r.get()?;
            let uses = r.get::<i16>()?.into();
            let maxlevel = r.get::<i16>()?.into();
            let n = r.get::<u32>()?;
            let times = (0..n)
                .map(|_| Ok((r.get::<i16>()?.into(), r.get()?)))
                .collect::<Result<Vec<(i32, f32)>>>()?;
            caps.group_caps.insert(name, ToolGroupCap { times, maxlevel, uses });
        }
        for _ in 0..r.get::<u32>()? {
            caps.damage_groups.insert(r.get()?, r.get()?);
        }
        if version >= 5 {
            caps.punch_attack_uses = r.get::<u16>()?.into();
        }
        Ok(caps)
    }
}

impl Get for Pointabilities {
    fn get(r: &mut Reader) -> Result<Self> {
        let version = r.get::<u8>()?;
        if version != 0 {
            return Err(Error::Unsupported { what: "pointabilities", version });
        }
        let mut map = || -> Result<HashMap<String, PointabilityType>> {
            let n = r.get::<u32>()?;
            (0..n).map(|_| Ok((r.get()?, r.get()?))).collect()
        };
        Ok(Pointabilities {
            nodes: map()?,
            node_groups: map()?,
            objects: map()?,
            object_groups: map()?,
        })
    }
}

impl Get for WearBarParams {
    fn get(r: &mut Reader) -> Result<Self> {
        let version = r.get::<u8>()?;
        if version > 1 {
            return Err(Error::Unsupported { what: "wear bar", version });
        }
        let blend =
            WearBlend::from_u8(r.get()?).ok_or(Error::Invalid("bad wear bar blend mode"))?;
        let n = r.get::<u16>()?;
        let mut stops = Vec::new();
        for _ in 0..n {
            let at = r.get()?;
            if !(0.0..=1.0).contains(&at) {
                return Err(Error::Invalid("wear bar stop out of range"));
            }
            stops.push((at, r.get()?));
        }
        sorted_stops(stops, blend).ok_or(Error::Invalid("wear bar without stops"))
    }
}

/// Animated item images arrived with protocol 51.
fn item_image(r: &mut Reader, protocol: u16) -> Result<ItemImage> {
    let name = r.get()?;
    let animation = if protocol >= 51 { r.get()? } else { TileAnimation::None };
    Ok(ItemImage { name, animation })
}

pub fn parse_item_def(data: &[u8], protocol: u16) -> Result<ItemDef> {
    let r = &mut Reader::new(data);
    let version = r.get::<u8>()?;
    if version < 6 {
        return Err(Error::Unsupported { what: "item definition", version });
    }
    let mut d = ItemDef {
        kind: ItemType::from_u8(r.get()?).unwrap_or(ItemType::None),
        name: r.get()?,
        description: r.get()?,
        inventory_image: item_image(r, protocol)?,
        wield_image: item_image(r, protocol)?,
        wield_scale: r.get()?,
        stack_max: r.get()?,
        usable: r.get()?,
        liquids_pointable: r.get()?,
        ..Default::default()
    };
    let caps = r.bytes16()?;
    if !caps.is_empty() {
        let mut r = Reader::new(caps);
        d.tool_capabilities = Some(r.get()?);
        r.finish("tool capabilities");
    }
    d.groups = groups(r)?;
    d.node_placement_prediction = r.get()?;
    d.sound_place = r.get()?;
    d.sound_place_failed = r.get()?;
    d.range = r.get()?;
    d.palette_image = r.get()?;
    d.color = r.get()?;
    d.inventory_overlay = item_image(r, protocol)?;
    d.wield_overlay = item_image(r, protocol)?;
    item_def_tail(r, &mut d, protocol)?;
    r.finish("item definition");
    Ok(d)
}

/// Fields added over time; each group is present only if there is data left.
fn item_def_tail(r: &mut Reader, d: &mut ItemDef, protocol: u16) -> Result<()> {
    if !r.has_more() {
        return Ok(());
    }
    d.short_description = r.get()?; // 5.4
    if !r.has_more() {
        return Ok(());
    }
    if protocol <= 43 {
        // 5.5. Zero may mean "0" or "none"; the reference assumes none.
        d.place_param2 = Some(r.get()?).filter(|&p| p != 0);
    }
    if !r.has_more() {
        return Ok(());
    }
    d.sound_use = r.get()?; // 5.7
    d.sound_use_air = r.get()?;
    if !r.has_more() {
        return Ok(());
    }
    if r.get()? {
        d.place_param2 = Some(r.get()?); // 5.8
    }
    if !r.has_more() {
        return Ok(());
    }
    d.wallmounted_rotate_vertical = r.get()?; // 5.9
    let mut touch = || Ok(TouchMode::from_u8(r.get()?).unwrap_or(TouchMode::User));
    d.touch = TouchInteraction { nothing: touch()?, node: touch()?, object: touch()? };
    let pointabilities = r.bytes16()?;
    if !pointabilities.is_empty() {
        let mut r = Reader::new(pointabilities);
        d.pointabilities = Some(r.get()?);
        r.finish("pointabilities");
    }
    if r.get()? {
        d.wear_bar = Some(r.get()?);
    }
    Ok(())
}

/// Parses the decompressed payload of the item definition packet. The four built-in items
/// (hand, unknown, air, ignore) are always present, as in the reference.
pub fn parse_item_defs(data: &[u8], protocol: u16) -> Result<ItemDefs> {
    let node =
        |name: &str| ItemDef { kind: ItemType::Node, name: name.into(), ..Default::default() };
    let hand = ItemDef {
        wield_image: ItemImage { name: "wieldhand.png".into(), ..Default::default() },
        tool_capabilities: Some(ToolCapabilities::default()),
        ..Default::default()
    };
    let mut defs = ItemDefs::default();
    for d in [hand, node("unknown"), node("air"), node("ignore")] {
        defs.items.insert(d.name.clone(), d);
    }

    let r = &mut Reader::new(data);
    let version = r.get::<u8>()?;
    if version != 0 {
        return Err(Error::Unsupported { what: "item definitions", version });
    }
    for _ in 0..r.get::<u16>()? {
        let mut d = parse_item_def(r.bytes16()?, protocol)?;
        if d.name.is_empty() {
            // Everything that digs falls back to the hand, so it must have capabilities.
            d.tool_capabilities.get_or_insert_default();
        }
        defs.items.insert(d.name.clone(), d);
    }
    for _ in 0..r.get::<u16>()? {
        let (name, target) = (r.get::<String>()?, r.get()?);
        if !defs.items.contains_key(&name) {
            defs.aliases.insert(name, target);
        }
    }
    r.finish("item definitions");
    Ok(defs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_strings() {
        let p = |s: &str| parse_item_string(s.as_bytes());
        let stack = |name: &str, count, wear| ItemStack {
            name: name.into(),
            count,
            wear,
            ..Default::default()
        };
        assert_eq!(p("default:dirt").unwrap(), stack("default:dirt", 1, 0));
        assert_eq!(p("default:dirt 5").unwrap(), stack("default:dirt", 5, 0));
        assert_eq!(p("default:pick 1 21323").unwrap(), stack("default:pick", 1, 21323));
        assert_eq!(p("\"a \\\"b\\\\\" 2").unwrap(), stack("a \"b\\", 2, 0));
        assert_eq!(p("").unwrap(), ItemStack::default());
        assert_eq!(p("x 0").unwrap(), ItemStack::default());
        assert_eq!(p("x 65537").unwrap().count, 1); // assigned to a u16
        assert_eq!(p("node \"default:stone\" 7").unwrap(), stack("default:stone", 7, 0));
        assert_eq!(p("NodeItem default:stone").unwrap(), stack("default:stone", 1, 0));
        assert_eq!(p("ToolItem \"default:pick\" 99").unwrap(), stack("default:pick", 1, 99));
        assert!(p("\"a\"b").is_err());
        assert!(p("\"a").is_err());
        assert!(p("MaterialItem 1 2").is_err());
    }

    #[test]
    fn item_metadata() {
        let text = br#"a:b 1 2 "\u0001color\u0002red\u0003d e\u0002x\n\"\u0003""#;
        let s = parse_item_string(text).unwrap();
        assert_eq!(s.wear, 2);
        assert_eq!(s.meta["color"], b"red");
        assert_eq!(s.meta["d e"], b"x\n\"");
        assert_eq!(item_string(&s), text);
        let old = parse_item_string(b"a:b 1 0 text").unwrap();
        assert_eq!(old.meta[""], b"text");
        // An empty metadata string is quoted by nobody, but means no fields.
        assert!(parse_item_string(b"a:b 1 0 \"\"").unwrap().meta.is_empty());
    }

    #[test]
    fn json_escapes_match_reference() {
        // The expected text follows testSerializeJsonString in test_serialization.cpp.
        let all: Vec<u8> = (0..=255).collect();
        let mut out = Vec::new();
        write_json_string_if_needed(&mut out, &all);
        let expect: Vec<u8> = [
            &b"\"\\u0000\\u0001\\u0002\\u0003\\u0004\\u0005\\u0006\\u0007\\b\\t\\n\\u000b\\f\\r\\u000e\\u000f"[..],
            b"\\u0010\\u0011\\u0012\\u0013\\u0014\\u0015\\u0016\\u0017\\u0018\\u0019\\u001a\\u001b\\u001c\\u001d\\u001e\\u001f",
            b" !\\\"", &all[0x23..0x5C], b"\\\\", &all[0x5D..0x7F], b"\\u007f", &all[0x80..], b"\"",
        ]
        .concat();
        assert_eq!(out, expect);
        assert_eq!(json_string_if_needed(&mut Reader::new(&out)).unwrap(), all);
        // "X\"\u004d..." with escapes the writer never makes, from the same test.
        let mut r = Reader::new(br#""\u0058\/\q" x"#);
        assert_eq!(json_string_if_needed(&mut r).unwrap(), b"X/q");
        assert_eq!(r.rest(), b" x");
    }

    /// From the reference's test_inventory.cpp.
    const INVENTORY: &str = "List 0 10\nWidth 3\nEmpty\nEmpty\nItem default:cobble 61\nEmpty\n\
        Empty\nItem default:dirt 71\nEmpty\nItem default:dirt 99\nItem default:cobble 38\nEmpty\n\
        EndInventoryList\nList abc 1\nItem default:stick 3\nWidth 0\nEndInventoryList\nEndInventory\n";

    #[test]
    fn inventory_full_and_incremental() {
        let mut inv = InventoryUpdate::parse(INVENTORY.as_bytes()).unwrap().into_inventory();
        assert_eq!(inv.lists.len(), 2);
        let main = inv.list("0").unwrap();
        assert_eq!((main.width, main.items.len()), (3, 10));
        assert_eq!((main.items[7].name.as_str(), main.items[7].count), ("default:dirt", 99));
        assert!(main.items[9].is_empty());

        let before = inv.clone();
        let keep = InventoryUpdate::parse(b"KeepList 0\nKeepList abc\nEndInventory\n").unwrap();
        keep.apply(&mut inv, None);
        assert_eq!(inv, before);

        // Kept slots, a new size, slots left out, a list that vanishes and one that is new.
        let text =
            b"List new 1\nItem a\nEndInventoryList\nList 0 4\nWidth 0\nKeep\nItem b 2\nKeep\n\
            EndInventoryList\nEndInventory\n";
        InventoryUpdate::parse(text).unwrap().apply(&mut inv, None);
        assert_eq!(inv.lists.iter().map(|l| &l.name[..]).collect::<Vec<_>>(), ["0", "new"]);
        let names: Vec<_> = inv.lists[0].items.iter().map(|i| &i.name[..]).collect();
        assert_eq!(names, ["", "b", "default:cobble", ""]);
    }

    #[test]
    fn inventory_errors() {
        let p = |s: &str| InventoryUpdate::parse(s.as_bytes());
        assert_eq!(
            p("List a 1\nEmpty\nEmpty\nEndInventoryList\nEndInventory\n"),
            Err(Error::Invalid("too many items in inventory list"))
        );
        assert_eq!(p("List a 1\nEmpty\nEndInventoryList\n"), Err(Error::Truncated));
        assert_eq!(
            p("List a 4000000000\nEndInventoryList\nEndInventory\n"),
            Err(Error::TooLarge("inventory list"))
        );
        // Unknown lines are skipped since protocol 38.
        assert!(p("Future 1\nList a 0\nFuture\nEndInventoryList\nEndInventory").is_ok());
    }

    #[test]
    fn aliases_and_tools() {
        let mut defs = ItemDefs::default();
        defs.items.insert("t".into(), ItemDef { kind: ItemType::Tool, ..Default::default() });
        defs.aliases.insert("old".into(), "t".into());
        let mut s = parse_item_string(b"old 5").unwrap();
        normalize_stack(&mut s, &defs);
        assert_eq!((s.name.as_str(), s.count), ("t", 1));
    }

    #[test]
    fn capability_override() {
        // In the form fastWriteJson gives, with JsonCpp's spelling of infinity.
        let caps = br#"{"damage_groups":{"fleshy":4},"full_punch_interval":1.5,"groupcaps":{"cracky":{"maxlevel":2,"times":[null,4.0,1e+9999],"uses":30}},"max_drop_level":0,"punch_attack_uses":7}"#;
        let mut s = ItemStack { name: "p".into(), count: 1, ..Default::default() };
        assert_eq!(tool_capabilities_override(&s), None);
        s.meta.insert("tool_capabilities".into(), caps.to_vec());
        let s = parse_item_string(&item_string(&s)).unwrap();
        let c = tool_capabilities_override(&s).unwrap();
        assert_eq!((c.full_punch_interval, c.max_drop_level, c.punch_attack_uses), (1.5, 0, 7));
        assert_eq!(c.group_caps["cracky"].times, [(1, 4.0), (2, f32::INFINITY)]);
        assert_eq!((c.group_caps["cracky"].maxlevel, c.group_caps["cracky"].uses), (2, 30));
        assert_eq!(c.damage_groups["fleshy"], 4);
    }

    #[test]
    fn wear_override() {
        let mut s = ItemStack::default();
        let json =
            br##"{"blend":"linear","color_stops":{"1.000000":"#00FF00FF","0.500000":"red"}}"##;
        s.meta.insert("wear_color".into(), json.to_vec());
        let w = wear_bar_override(&s).unwrap();
        assert_eq!(w.blend, WearBlend::Linear);
        assert_eq!(w.stops, [(0.5, Color(0xFFFF_0000)), (1.0, Color(0xFF00_FF00))]);
        s.meta.insert("wear_color".into(), br#"{"blend":"x","color_stops":{"1":"red"}}"#.to_vec());
        assert_eq!(wear_bar_override(&s), None);
    }
}
