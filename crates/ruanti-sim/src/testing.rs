//! Node definitions and blocks shared by the tests, modelled on the reference's own
//! unit test content.

use ruanti_types::*;

pub struct Ids {
    pub stone: u16,
    pub grass: u16,
    pub torch: u16,
    pub water: u16,
    pub lava: u16,
    pub brick: u16,
}

pub fn block_filled(n: MapNode) -> MapBlock {
    MapBlock {
        nodes: Box::new([n; NODES_PER_BLOCK]),
        is_underground: false,
        generated: true,
        lighting_complete: 0xFFFF,
        meta: Default::default(),
    }
}

pub fn defs() -> (NodeDefs, Ids) {
    let mut defs = NodeDefs::default();
    let ids = Ids { stone: 1, grass: 2, torch: 3, water: 4, lava: 5, brick: 6 };
    let solid = |name: &str, groups: &[(&str, i32)]| NodeDef {
        name: name.into(),
        groups: groups.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
        is_ground_content: true,
        ..Default::default()
    };
    defs.insert(ids.stone, solid("default:stone", &[("cracky", 3)]));
    defs.insert(ids.grass, solid("default:dirt_with_grass", &[("crumbly", 3)]));
    defs.insert(
        ids.torch,
        NodeDef {
            name: "default:torch".into(),
            param_type: ParamType::Light,
            light_propagates: true,
            sunlight_propagates: true,
            light_source: LIGHT_MAX - 1,
            ..Default::default()
        },
    );
    defs.insert(
        ids.water,
        NodeDef {
            name: "default:water".into(),
            groups: [("cools_lava".to_string(), 1)].into(),
            param_type: ParamType::Light,
            light_propagates: true,
            liquid_type: LiquidType::Source,
            liquid_viscosity: 4,
            walkable: false,
            ..Default::default()
        },
    );
    defs.insert(
        ids.lava,
        NodeDef {
            name: "default:lava".into(),
            liquid_type: LiquidType::Source,
            liquid_viscosity: 7,
            light_source: LIGHT_MAX - 1,
            walkable: false,
            ..Default::default()
        },
    );
    defs.insert(ids.brick, solid("default:brick", &[("cracky", 3)]));
    (defs, ids)
}
