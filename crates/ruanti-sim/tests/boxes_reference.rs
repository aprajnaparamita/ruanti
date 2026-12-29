//! Compares node boxes with the reference implementation, bit for bit.
//!
//! Lines are `content param2 neighbours` and the boxes from the original
//! `MapNode::getCollisionBoxes` as raw `f32` bits, or `c from to param2` and the result
//! of `nodeboxConnects` for each of the six sides.

mod common;

use ruanti_sim::boxes::{collision_boxes, nodebox_connects};
use ruanti_types::*;

#[test]
fn boxes_match_reference() {
    let defs = common::defs();
    for line in include_str!("data/boxes_reference.txt").lines() {
        let words: Vec<&str> = line.split(' ').collect();
        let num = |i: usize| words[i].parse::<u16>().unwrap();
        if words[0] == "c" {
            let to = MapNode { content: num(2), param1: 0, param2: num(3) as u8 };
            for side in 0..6 {
                let joined = nodebox_connects(&defs, MapNode::new(num(1)), to, 1 << side);
                assert_eq!(joined, num(4 + side) == 1, "{line}, side {side}");
            }
        } else {
            let n = MapNode { content: num(0), param1: 0, param2: num(1) as u8 };
            let mut boxes = Vec::new();
            collision_boxes(n, defs.get(n.content), num(2) as u8, &mut boxes);
            let actual: Vec<String> = boxes
                .iter()
                .map(|b| {
                    let v: Vec<String> = [b.min, b.max]
                        .iter()
                        .flat_map(|v| v.to_array())
                        .map(|v| format!("{:08x}", v.to_bits()))
                        .collect();
                    v.join(",")
                })
                .collect();
            assert_eq!(actual, words[3..], "{line}");
        }
    }
}
