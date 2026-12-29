use crate::item::groups;
use crate::read::Get;
use crate::{Error, Reader, Result};
use ruanti_types::*;

impl Get for TileAnimation {
    fn get(r: &mut Reader) -> Result<Self> {
        Ok(match r.get::<u8>()? {
            1 => TileAnimation::VerticalFrames {
                aspect_w: r.get()?,
                aspect_h: r.get()?,
                length: r.get()?,
            },
            2 => TileAnimation::Sheet2d {
                frames_w: r.get()?,
                frames_h: r.get()?,
                frame_length: r.get()?,
            },
            _ => TileAnimation::None,
        })
    }
}

impl Get for TileDef {
    fn get(r: &mut Reader) -> Result<Self> {
        let version = r.get::<u8>()?;
        if version < 6 {
            return Err(Error::Unsupported { what: "tile", version });
        }
        let name = r.get()?;
        let animation = r.get()?;
        let flags = r.get::<u16>()?;
        let has = |bit: u16| flags & 1 << bit != 0;
        Ok(TileDef {
            name,
            animation,
            backface_culling: has(0),
            tileable_horizontal: has(1),
            tileable_vertical: has(2),
            color: if has(3) { Some(rgb(r)?) } else { None },
            scale: if has(4) { r.get()? } else { 0 },
            align_style: if has(5) {
                AlignStyle::from_u8(r.get()?).unwrap_or(AlignStyle::Node)
            } else {
                AlignStyle::Node
            },
        })
    }
}

fn rgb(r: &mut Reader) -> Result<Color> {
    let [red, green, blue] = r.array()?;
    Ok(Color::argb(255, red, green, blue))
}

fn tiles(r: &mut Reader) -> Result<[TileDef; 6]> {
    Ok([r.get()?, r.get()?, r.get()?, r.get()?, r.get()?, r.get()?])
}

fn boxes(r: &mut Reader) -> Result<Vec<Aabb>> {
    let n = r.get::<u16>()?;
    (0..r.count(n.into(), 24)?).map(|_| r.get()).collect()
}

fn box_sides(r: &mut Reader) -> Result<[Vec<Aabb>; 6]> {
    Ok([boxes(r)?, boxes(r)?, boxes(r)?, boxes(r)?, boxes(r)?, boxes(r)?])
}

impl Get for NodeBox {
    fn get(r: &mut Reader) -> Result<Self> {
        let version = r.get::<u8>()?;
        if version < 6 {
            return Err(Error::Unsupported { what: "node box", version });
        }
        Ok(match r.get::<u8>()? {
            1 => NodeBox::Fixed(boxes(r)?),
            2 => NodeBox::WallMounted { top: r.get()?, bottom: r.get()?, side: r.get()? },
            3 => NodeBox::Leveled(boxes(r)?),
            4 => NodeBox::Connected {
                fixed: boxes(r)?,
                boxes: Box::new(ConnectedBoxes {
                    connect: box_sides(r)?,
                    disconnected: box_sides(r)?,
                    disconnected_all: boxes(r)?,
                    disconnected_sides: boxes(r)?,
                }),
            },
            _ => NodeBox::Regular,
        })
    }
}

fn alpha_from_legacy(drawtype: DrawType, alpha: u8) -> AlphaMode {
    match (drawtype, alpha) {
        (DrawType::Normal | DrawType::Liquid | DrawType::FlowingLiquid, 255) => AlphaMode::Opaque,
        (DrawType::Normal, _) => AlphaMode::Clip,
        (DrawType::Liquid | DrawType::FlowingLiquid, _) => AlphaMode::Blend,
        (_, 255) => AlphaMode::Clip,
        _ => AlphaMode::Blend,
    }
}

pub fn parse_node_def(data: &[u8]) -> Result<NodeDef> {
    let r = &mut Reader::new(data);
    let version = r.get::<u8>()?;
    if version < 13 {
        return Err(Error::Unsupported { what: "node definition", version });
    }
    let mut d = NodeDef {
        name: r.get()?,
        groups: groups(r)?,
        param_type: ParamType::from_u8(r.get()?).unwrap_or(ParamType::None),
        param_type_2: ParamType2::from_u8(r.get()?).unwrap_or(ParamType2::None),
        drawtype: DrawType::from_u8(r.get()?).unwrap_or(DrawType::Normal),
        mesh: r.get()?,
        visual_scale: r.get()?,
        ..Default::default()
    };
    if r.get::<u8>()? != 6 {
        return Err(Error::Invalid("unsupported tile count"));
    }
    d.tiles = tiles(r)?;
    d.overlay_tiles = tiles(r)?;
    if r.get::<u8>()? != 6 {
        return Err(Error::Invalid("unsupported special tile count"));
    }
    d.special_tiles = tiles(r)?;
    d.alpha = alpha_from_legacy(d.drawtype, r.get()?);
    d.color = rgb(r)?;
    d.palette_name = r.get()?;
    d.waving = r.get()?;
    d.connect_sides = r.get()?;
    let n = r.get::<u16>()?;
    d.connects_to = (0..r.count(n.into(), 2)?).map(|_| r.get()).collect::<Result<_>>()?;
    d.post_effect_color = r.get()?;
    d.leveled = r.get()?;

    d.light_propagates = r.get()?;
    d.sunlight_propagates = r.get()?;
    d.light_source = r.get::<u8>()?.min(LIGHT_MAX);
    d.is_ground_content = r.get()?;

    d.walkable = r.get()?;
    d.pointable = r.get()?;
    d.diggable = r.get()?;
    d.climbable = r.get()?;
    d.buildable_to = r.get()?;
    d.rightclickable = r.get()?;
    d.damage_per_second = r.get()?;

    d.liquid_type = LiquidType::from_u8(r.get()?).unwrap_or(LiquidType::None);
    d.liquid_move_physics = d.liquid_type != LiquidType::None;
    d.liquid_alternative_flowing = r.get()?;
    d.liquid_alternative_source = r.get()?;
    d.liquid_viscosity = r.get()?;
    d.move_resistance = d.liquid_viscosity;
    d.liquid_renewable = r.get()?;
    d.liquid_range = r.get()?;
    d.drowning = r.get()?;
    d.floodable = r.get()?;

    d.node_box = r.get()?;
    d.selection_box = r.get()?;
    d.collision_box = r.get()?;

    d.sound_footstep = r.get()?;
    d.sound_dig = r.get()?;
    d.sound_dug = r.get()?;

    d.legacy_facedir_simple = r.get()?;
    d.legacy_wallmounted = r.get()?;
    d.node_dig_prediction = r.get()?;
    node_def_tail(r, &mut d)?;
    r.finish("node definition");
    Ok(d)
}

/// Fields added over time; each group is present only if there is data left.
fn node_def_tail(r: &mut Reader, d: &mut NodeDef) -> Result<()> {
    if !r.has_more() {
        return Ok(());
    }
    d.leveled_max = r.get()?; // 5.3
    if !r.has_more() {
        return Ok(());
    }
    d.alpha = match AlphaMode::from_u8(r.get()?) {
        Some(AlphaMode::LegacyCompat) | None => AlphaMode::Opaque,
        Some(mode) => mode, // 5.4
    };
    if !r.has_more() {
        return Ok(());
    }
    d.move_resistance = r.get()?; // 5.5
    d.liquid_move_physics = r.get()?;
    if !r.has_more() {
        return Ok(());
    }
    d.post_effect_color_shaded = r.get()?; // 5.8
    Ok(())
}

/// Parses the decompressed payload of the node definition packet.
pub fn parse_node_defs(data: &[u8]) -> Result<NodeDefs> {
    let r = &mut Reader::new(data);
    let version = r.get::<u8>()?;
    if version < 1 {
        return Err(Error::Unsupported { what: "node definitions", version });
    }
    let count = r.get::<u16>()?;
    let mut list = Reader::new(r.bytes32()?);
    r.finish("node definitions");
    let r = &mut list;
    let mut defs = NodeDefs::default();
    for _ in 0..count {
        let id = r.get::<u16>()?;
        let def = parse_node_def(r.bytes16()?)?;
        if matches!(id, CONTENT_IGNORE | CONTENT_AIR | CONTENT_UNKNOWN) {
            log::warn!("server tried to change built-in node {id}");
        } else if def.name.is_empty() {
            log::warn!("node {id} has no name");
        } else if defs.id(&def.name).is_some_and(|other| other != id) {
            log::warn!("node {:?} is already defined with another id", def.name);
        } else {
            defs.insert(id, def);
        }
    }
    r.finish("node definition list");
    resolve_liquids(&mut defs);
    Ok(defs)
}

/// The ids of a liquid's flowing and source forms are not sent, only their names.
fn resolve_liquids(defs: &mut NodeDefs) {
    let resolved: Vec<_> = defs
        .iter()
        .filter(|(_, d)| d.is_liquid() || d.is_liquid_render())
        .map(|(id, d)| {
            let find = |name: &str| defs.id(name).unwrap_or(CONTENT_IGNORE);
            (id, find(&d.liquid_alternative_flowing), find(&d.liquid_alternative_source))
        })
        .collect();
    for (id, flowing, source) in resolved {
        if let Some(d) = defs.get_mut(id) {
            d.liquid_alternative_flowing_id = flowing;
            d.liquid_alternative_source_id = source;
        }
    }
}
