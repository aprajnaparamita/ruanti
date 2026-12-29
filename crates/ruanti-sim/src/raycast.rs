//! What the player points at: a ray through nodes and objects.

use crate::boxes::{self, SelectionReach};
use crate::light::{LightCurve, encode_light, final_color_blend, sunlight_color};
use crate::map::Map;
use crate::math::{Rotation, float_to_int, int_to_float, length_sq};
use glam::{I16Vec3, IVec3, Vec3};
use ruanti_types::{
    Aabb, BS, Color, Groups, Hit, MapNode, NodeDefs, Pointabilities, PointabilityType,
    PointedThing,
};
use std::collections::HashMap;

/// Tool range in nodes when neither the item nor the hand sets one.
pub const DEFAULT_RANGE: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    pub start: Vec3,
    pub end: Vec3,
}

impl Line {
    pub fn vector(&self) -> Vec3 {
        self.end - self.start
    }
}

/// Walks the voxels a line passes, one face neighbour at a time.
///
/// Lengths are in voxels, whose centres are at whole coordinates.
#[derive(Clone, Copy, Debug)]
pub struct VoxelLine {
    /// Line parameter at which the next boundary is crossed, per axis.
    next_crossing: Vec3,
    crossing_step: Vec3,
    direction: IVec3,
    start: IVec3,
    pub current: IVec3,
    pub index: i32,
    pub last_index: i32,
}

impl VoxelLine {
    pub fn new(start: Vec3, vector: Vec3) -> Self {
        let first = float_to_int(start, 1.0).as_ivec3();
        let mut line = VoxelLine {
            next_crossing: Vec3::splat(10000.0),
            crossing_step: Vec3::splat(10000.0),
            direction: IVec3::ONE,
            start: first,
            current: first,
            index: 0,
            last_index: 0,
        };
        line.last_index = line.index_of(float_to_int(start + vector, 1.0).as_ivec3());
        for a in 0..3 {
            let v = vector[a];
            if v > 0.0 {
                line.next_crossing[a] = (first[a] as f32 + 0.5 - start[a]) / v;
                line.crossing_step[a] = 1.0 / v;
            } else if v < 0.0 {
                line.next_crossing[a] = (first[a] as f32 - 0.5 - start[a]) / v;
                line.crossing_step[a] = -1.0 / v;
                line.direction[a] = -1;
            }
        }
        line
    }

    pub fn has_next(&self) -> bool {
        self.index < self.last_index
    }

    pub fn advance(&mut self) {
        self.index += 1;
        let c = self.next_crossing;
        let axis = if c.x < c.y && c.x < c.z {
            0
        } else if c.y < c.z {
            1
        } else {
            2
        };
        self.next_crossing[axis] += self.crossing_step[axis];
        self.current[axis] += self.direction[axis];
    }

    /// Number of steps from the start to a voxel.
    pub fn index_of(&self, voxel: IVec3) -> i32 {
        (voxel - self.start).abs().element_sum()
    }
}

/// First point where a line enters a box, with the face normal. Starting inside gives
/// the start point and a zero normal.
pub fn box_line_collision(b: &Aabb, start: Vec3, dir: Vec3) -> Option<(Vec3, Vec3)> {
    let inside = |p: Vec3, a: usize| p[a] >= b.min[a] && p[a] <= b.max[a];
    if (0..3).all(|a| inside(start, a)) {
        return Some((start, Vec3::ZERO));
    }
    for a in 0..3 {
        if dir[a] == 0.0 {
            continue;
        }
        let face = if dir[a] > 0.0 { b.min[a] } else { b.max[a] };
        let m = (face - start[a]) / dir[a];
        if (0.0..=1.0).contains(&m) {
            let p = start + dir * m;
            if inside(p, (a + 1) % 3) && inside(p, (a + 2) % 3) {
                let mut normal = Vec3::ZERO;
                normal[a] = if dir[a] > 0.0 { -1.0 } else { 1.0 };
                return Some((p, normal));
            }
        }
    }
    None
}

/// Like [`box_line_collision`] for a rotated box around the origin. Also returns the
/// normal before rotation.
pub fn rotated_box_line_collision(
    b: &Aabb,
    rotation: &Rotation,
    start: Vec3,
    dir: Vec3,
) -> Option<(Vec3, Vec3, Vec3)> {
    let (point, raw) =
        box_line_collision(b, rotation.rotate_inverse(start), rotation.rotate_inverse(dir))?;
    Some((rotation.rotate(point), rotation.rotate(raw), raw))
}

/// Pointability by group: "pointable" beats "not", which beats "blocking".
fn match_groups(
    groups: &Groups,
    rules: &HashMap<String, PointabilityType>,
) -> Option<PointabilityType> {
    let rank = |p: &PointabilityType| match p {
        PointabilityType::Pointable => 2,
        PointabilityType::Not => 1,
        PointabilityType::Blocking => 0,
    };
    rules
        .iter()
        .filter(|(name, _)| groups.get(*name).is_some_and(|v| *v > 0))
        .map(|(_, p)| *p)
        .max_by_key(rank)
}

pub fn match_node(p: &Pointabilities, name: &str, groups: &Groups) -> Option<PointabilityType> {
    p.nodes.get(name).copied().or_else(|| match_groups(groups, &p.node_groups))
}

pub fn match_object(p: &Pointabilities, name: &str, armor: &Groups) -> Option<PointabilityType> {
    p.objects.get(name).copied().or_else(|| match_groups(armor, &p.object_groups))
}

/// Players have no entity name, so only armor groups count.
pub fn match_player(p: &Pointabilities, armor: &Groups) -> Option<PointabilityType> {
    match_groups(armor, &p.object_groups)
}

fn node_pointability(
    n: MapNode,
    defs: &NodeDefs,
    liquids_pointable: bool,
    pointabilities: Option<&Pointabilities>,
) -> PointabilityType {
    let def = defs.get(n.content);
    if let Some(p) = pointabilities.and_then(|p| match_node(p, &def.name, &def.groups)) {
        return p;
    }
    if def.is_liquid() && liquids_pointable {
        return PointabilityType::Pointable;
    }
    def.pointable
}

fn hit_of(p: &PointedThing) -> Option<&Hit> {
    match p {
        PointedThing::Nothing => None,
        PointedThing::Node { hit, .. } | PointedThing::Object { hit, .. } => Some(hit),
    }
}

/// Whether `a` comes before `b`. Objects win over nodes up to one node further away.
fn is_nearer(a: &PointedThing, b: &PointedThing) -> bool {
    use PointedThing::{Node, Object};
    let (Some(ha), Some(hb)) = (hit_of(a), hit_of(b)) else { return hit_of(a).is_some() };
    let da = ha.distance_sq
        + match (a, b) {
            (Object { .. }, Node { .. }) => -BS * BS,
            (Node { .. }, Object { .. }) => BS * BS,
            _ => 0.0,
        };
    let db = hb.distance_sq;
    if da != db {
        return da < db;
    }
    match (a, b) {
        (Object { id: a, .. }, Object { id: b, .. }) => a > b,
        (Node { under: a, .. }, Node { under: b, .. }) => a.to_array() > b.to_array(),
        (Object { .. }, _) => true,
        _ => false,
    }
}

/// How to look for a target.
#[derive(Clone, Copy)]
pub struct Pointing<'a> {
    pub map: &'a Map,
    pub defs: &'a NodeDefs,
    pub reach: &'a SelectionReach,
    pub liquids_pointable: bool,
    pub pointabilities: Option<&'a Pointabilities>,
}

/// Find the first pointable thing on a line. `objects` are the objects it meets, from
/// `Objects::pointed`; leave them out while the dig button is held on a node.
pub fn point(p: &Pointing, line: &Line, objects: Vec<PointedThing>) -> PointedThing {
    let mut best = PointedThing::Nothing;
    for o in objects {
        if is_nearer(&o, &best) {
            best = o;
        }
    }

    let mut voxels = VoxelLine::new(line.start / BS, line.vector() / BS);
    let mut last_index = voxels.last_index;
    if let Some(hit) = hit_of(&best) {
        last_index = voxels.index_of(float_to_int(hit.point, BS).as_ivec3());
    }

    // A node's box may reach into its neighbours, so nodes around the line count too.
    let (reach_min, reach_max) = (-p.reach.max, -p.reach.min);
    let mut previous = voxels.current;
    while voxels.index <= last_index {
        let mut min = reach_min + voxels.current;
        let mut max = reach_max + voxels.current;
        // Only the layer that was not seen in the last step.
        let delta = voxels.current - previous;
        if let Some(a) = (0..3).find(|a| delta[*a] != 0) {
            if delta[a] > 0 {
                min[a] = max[a];
            } else {
                max[a] = min[a];
            }
        }
        if max.max_element() >= i16::MAX as i32 || min.min_element() <= i16::MIN as i32 {
            break;
        }
        for z in min.z..=max.z {
            for y in min.y..=max.y {
                for x in min.x..=max.x {
                    let np = I16Vec3::new(x as i16, y as i16, z as i16);
                    let Some(found) = point_at_node(p, line, np) else { continue };
                    if let PointedThing::Node { real_under, .. } = &found {
                        last_index = last_index.min(voxels.index_of(real_under.as_ivec3()));
                    }
                    if is_nearer(&found, &best) {
                        best = found;
                    }
                }
            }
        }
        previous = voxels.current;
        voxels.advance();
    }

    match hit_of(&best) {
        Some(hit) if hit.pointability != PointabilityType::Blocking => best,
        _ => PointedThing::Nothing,
    }
}

fn point_at_node(p: &Pointing, line: &Line, np: I16Vec3) -> Option<PointedThing> {
    let n = p.map.try_node(np)?;
    let pointability = node_pointability(n, p.defs, p.liquids_pointable, p.pointabilities);
    if pointability == PointabilityType::Not {
        return None;
    }
    let mut list = Vec::new();
    let neighbors = boxes::neighbors(p.map, p.defs, np, n);
    boxes::selection_boxes(n, p.defs.get(n.content), neighbors, &mut list);

    let npf = int_to_float(np, BS);
    let rel_start = line.start - npf;
    let mut nearest: Option<(u16, Hit, Vec3)> = None;
    for (id, b) in list.iter().enumerate().take(u16::MAX as usize) {
        let Some((point, normal)) = box_line_collision(b, rel_start, line.vector()) else {
            continue;
        };
        let point = point + npf;
        let distance_sq = length_sq(point - line.start);
        if nearest.as_ref().map_or(10_000_000.0, |(_, h, _)| h.distance_sq) > distance_sq {
            let hit = Hit { point, normal, distance_sq, pointability };
            nearest = Some((id as u16, hit, (b.min + b.max) / 2.0));
        }
    }
    let (box_id, hit, center) = nearest?;

    // Step a little into the box to find the node that contains the hit surface.
    const D: f32 = 0.002 * BS;
    let center = center + npf;
    let mut inner = hit.point;
    for a in 0..3 {
        inner[a] += if inner[a] < center[a] { D } else { -D };
    }
    let real_under = float_to_int(inner, BS);
    let above = real_under.saturating_add(float_to_int(hit.normal, 1.0));
    Some(PointedThing::Node { under: np, above, real_under, box_id, hit })
}

/// Whether two results mean the same target; the exact hit point does not matter.
pub fn same_target(a: &PointedThing, b: &PointedThing) -> bool {
    use PointedThing::{Node, Nothing, Object};
    let same_kind = || hit_of(a).map(|h| h.pointability) == hit_of(b).map(|h| h.pointability);
    match (a, b) {
        (Nothing, Nothing) => true,
        (
            Node { under, above, real_under, .. },
            Node { under: u2, above: a2, real_under: r2, .. },
        ) => under == u2 && above == a2 && real_under == r2 && same_kind(),
        (Object { id, .. }, Object { id: id2, .. }) => id == id2 && same_kind(),
        _ => false,
    }
}

/// Outline boxes of a node relative to its centre, a little bigger than the node.
pub fn outline_boxes(map: &Map, defs: &NodeDefs, p: I16Vec3) -> Vec<Aabb> {
    let n = map.node(p);
    let mut list = Vec::new();
    boxes::selection_boxes(n, defs.get(n.content), boxes::neighbors(map, defs, p, n), &mut list);
    let d = Vec3::splat(0.002 * BS);
    list.iter().map(|b| Aabb::new(b.min - d, b.max + d)).collect()
}

/// Colour of the selection highlight at a node: the light around it, pulsing slowly.
pub fn highlight_color(
    map: &Map,
    defs: &NodeDefs,
    curve: &LightCurve,
    p: I16Vec3,
    daynight_ratio: u32,
    time_ms: u64,
) -> Color {
    // The reference compares day and night brightness packed into one number, so night
    // light decides first.
    let packed = |p: I16Vec3| {
        let (day, night) = curve.interior(map.node(p), defs, -1);
        (night, day)
    };
    let dirs =
        [I16Vec3::Z, I16Vec3::Y, I16Vec3::X, I16Vec3::NEG_Z, I16Vec3::NEG_Y, I16Vec3::NEG_X];
    let (night, day) =
        dirs.iter().map(|d| packed(p.saturating_add(*d))).fold(packed(p), |a, b| a.max(b));
    let c = final_color_blend(encode_light(day, night, 0), sunlight_color(daynight_ratio));

    let pi = std::f32::consts::PI;
    let t = pi * ((time_ms % 5000) as f32 / 2500.0 - 0.5);
    let pulse = |v: u8, phase: f32| {
        let f = 0.8 + 0.08 * (t + phase).sin();
        (v as f32 * f).round().clamp(0.0, 255.0) as u8
    };
    Color::argb(c.a(), pulse(c.r(), 0.0), pulse(c.g(), pi * 0.5), pulse(c.b(), pi))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, block_filled};

    /// Port of the reference's `testVoxelLineIterator`.
    #[test]
    fn voxel_line_visits_every_voxel_once() {
        let mut lines = vec![(Vec3::ZERO, Vec3::ZERO)];
        let steps = |from: f32, to: f32, by: f32| {
            let mut v = Vec::new();
            let mut x = from;
            while x < to {
                v.push(x);
                x += by;
            }
            v
        };
        for (from, to, by) in
            [([-9.1, -9.2, -9.3], 9.0, [3.124, 3.123, 3.122]), ([-3.0; 3], 3.1, [0.5; 3])]
        {
            for x in steps(from[0], to, by[0]) {
                for y in steps(from[1], to, by[1]) {
                    for z in steps(from[2], to, by[2]) {
                        let v = Vec3::new(x, y, z);
                        lines.push((-v, v));
                    }
                }
            }
        }
        for (start, end) in lines {
            let mut it = VoxelLine::new(start, end - start);
            let first = float_to_int(start, 1.0).as_ivec3();
            let last = float_to_int(end, 1.0).as_ivec3();
            assert_eq!(it.current, first);
            let mut count = 0;
            while it.has_next() {
                let old = it.current;
                it.advance();
                count += 1;
                assert_eq!((it.current - old).length_squared(), 1);
                let half = Vec3::splat(0.5 + 1e-5);
                let c = it.current.as_vec3();
                let b = Aabb::new(c - half, c + half);
                assert!(box_line_collision(&b, start, end - start).is_some());
            }
            assert_eq!(it.current, last);
            assert_eq!(count, (last - first).abs().element_sum());
        }
    }

    #[test]
    fn rules_prefer_pointable() {
        let groups: Groups = [("a".into(), 1), ("b".into(), 1), ("c".into(), 0)].into();
        let rules = |list: &[(&str, PointabilityType)]| {
            list.iter().map(|(k, v)| (k.to_string(), *v)).collect::<HashMap<_, _>>()
        };
        use PointabilityType::*;
        assert_eq!(match_groups(&groups, &rules(&[("a", Blocking), ("b", Not)])), Some(Not));
        assert_eq!(
            match_groups(&groups, &rules(&[("a", Blocking), ("b", Pointable)])),
            Some(Pointable)
        );
        assert_eq!(match_groups(&groups, &rules(&[("c", Pointable)])), None);
    }

    #[test]
    fn finds_node_face_and_respects_objects() {
        let (defs, ids) = testing::defs();
        let mut map = Map::new();
        map.insert_block(I16Vec3::ZERO, block_filled(MapNode::AIR));
        map.set_node_raw(I16Vec3::new(5, 5, 9), MapNode::new(ids.stone));
        map.set_node_raw(I16Vec3::new(5, 5, 7), MapNode::new(ids.water));
        let reach = SelectionReach::of(&defs);
        assert_eq!((reach.min, reach.max), (IVec3::ZERO, IVec3::ZERO));
        let mut pointing = Pointing {
            map: &map,
            defs: &defs,
            reach: &reach,
            liquids_pointable: false,
            pointabilities: None,
        };
        let line = Line { start: Vec3::new(50., 50., 20.), end: Vec3::new(50., 50., 120.) };

        // The test water is pointable by itself; rules can make it see-through.
        let rules = Pointabilities {
            nodes: [("default:water".to_string(), PointabilityType::Not)].into(),
            ..Default::default()
        };
        let PointedThing::Node { under, .. } = point(&pointing, &line, vec![]) else { panic!() };
        assert_eq!(under, I16Vec3::new(5, 5, 7));
        pointing.pointabilities = Some(&rules);
        let node = point(&pointing, &line, vec![]);
        let PointedThing::Node { under, above, hit, .. } = &node else { panic!() };
        assert_eq!((*under, *above), (I16Vec3::new(5, 5, 9), I16Vec3::new(5, 5, 8)));
        assert_eq!((hit.point.z, hit.normal), (85.0, Vec3::NEG_Z));

        // 65 units away; an object may be further by one node's worth of squared units.
        let object = |distance_sq: f32| PointedThing::Object {
            id: 7,
            box_id: 0,
            raw_normal: Vec3::NEG_Z,
            hit: Hit {
                point: Vec3::new(50., 50., 85.5),
                normal: Vec3::NEG_Z,
                distance_sq,
                pointability: PointabilityType::Pointable,
            },
        };
        assert_eq!(point(&pointing, &line, vec![object(4324.0)]), object(4324.0));
        assert!(same_target(&point(&pointing, &line, vec![object(4326.0)]), &node));
    }
}
