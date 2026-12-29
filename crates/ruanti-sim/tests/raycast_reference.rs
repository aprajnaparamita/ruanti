//! Compares pointing at nodes with the reference implementation, bit for bit.
//!
//! The data was written by a small program around the original `raycast.cpp`,
//! `VoxelLineIterator` and `Environment::continueRaycast`: the reach of all selection
//! boxes, then one line per ray with the node under, above and really under the hit,
//! box number, hit point and squared distance as raw `f32` bits, and the normal.
//!
//! Set `RAYCAST_REFERENCE` to compare with a longer recording.

mod common;

use common::{Random, b, defs};
use ruanti_sim::boxes::SelectionReach;
use ruanti_sim::map::Map;
use ruanti_sim::raycast::*;
use ruanti_types::*;

#[test]
fn matches_reference_bit_for_bit() {
    let expected = match std::env::var("RAYCAST_REFERENCE") {
        Ok(path) => std::fs::read_to_string(path).unwrap(),
        Err(_) => include_str!("data/raycast_reference.txt").to_string(),
    };
    let mut lines = expected.lines();

    let plain = defs();
    let mut defs = NodeDefs::default();
    for i in 0..18 {
        let mut d = plain.get(i).clone();
        d.selection_box = d.node_box.clone();
        d.pointable = match i {
            4 | 12 => PointabilityType::Not,
            13 => PointabilityType::Blocking,
            _ => PointabilityType::Pointable,
        };
        if i == 2 {
            d.selection_box = NodeBox::Fixed(vec![
                b([-5., -5., -5., 5., 12., 5.]),
                b([-9., -2., -1., 5., 1., 2.]),
            ]);
        }
        defs.insert(i, d);
    }
    let reach = SelectionReach::of(&defs);
    let shown = format!(
        "{} {} {} {} {} {}",
        reach.min.x, reach.min.y, reach.min.z, reach.max.x, reach.max.y, reach.max.z
    );
    assert_eq!(Some(shown.as_str()), lines.next());

    let mut r = Random(4242);
    let mut map = Map::new();
    for z in -1..=1 {
        for y in -1..=1 {
            for x in -1..=1 {
                let mut nodes = Box::new([MapNode::AIR; NODES_PER_BLOCK]);
                for n in nodes.iter_mut() {
                    if r.one_in(12) {
                        let content = 1 + r.below(17) as u16;
                        *n = MapNode { content, param1: 0, param2: r.below(256) as u8 };
                    }
                }
                let block = MapBlock {
                    nodes,
                    is_underground: false,
                    generated: true,
                    lighting_complete: 0,
                    meta: Default::default(),
                };
                map.insert_block(I16Vec3::new(x, y, z), block);
            }
        }
    }

    for (i, want) in lines.enumerate() {
        let start = Vec3::from_array([(); 3].map(|_| r.f(3000) / 10.0 - 100.0));
        let mut dir = Vec3::from_array([(); 3].map(|_| r.f(1600) / 10.0 - 80.0));
        if r.one_in(6) {
            dir.x = 0.0;
        }
        if r.one_in(6) {
            dir.y = 0.0;
        }
        let pointing = Pointing {
            map: &map,
            defs: &defs,
            reach: &reach,
            liquids_pointable: r.flag(),
            pointabilities: None,
        };
        let got = match point(&pointing, &Line { start, end: start + dir }, Vec::new()) {
            PointedThing::Node { under: u, above: a, real_under: q, box_id, hit } => format!(
                "{} {} {} {} {} {} {} {} {} {box_id} {:08x} {:08x} {:08x} {:08x} {} {} {}",
                u.x, u.y, u.z, a.x, a.y, a.z, q.x, q.y, q.z,
                hit.point.x.to_bits(),
                hit.point.y.to_bits(),
                hit.point.z.to_bits(),
                hit.distance_sq.to_bits(),
                hit.normal.x, hit.normal.y, hit.normal.z
            ),
            _ => "-".to_string(),
        };
        assert_eq!(got, want, "ray {i} from {start} along {dir}");
    }
}
