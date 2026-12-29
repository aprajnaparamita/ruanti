//! Light propagation after node changes, as the client does it for predicted and
//! server-sent single node updates. Whole blocks arrive with light already computed.

use crate::light::{LightBank, LightingFlags, light, raw_light, set_light};
use crate::map::Map;
use crate::math::block_and_offset;
use glam::I16Vec3;
use ruanti_types::{CONTENT_IGNORE, LIGHT_SUN, MapNode, NodeDefs};
use std::collections::BTreeSet;

/// Directions; two of them are opposite when their indices add up to 5.
const DIRS: [I16Vec3; 6] =
    [I16Vec3::X, I16Vec3::Y, I16Vec3::Z, I16Vec3::NEG_Z, I16Vec3::NEG_Y, I16Vec3::NEG_X];
const NO_DIR: u8 = 6;
const DOWN: u8 = 4;

#[derive(Clone, Copy)]
struct Change {
    pos: I16Vec3,
    /// Direction from the node that caused this change to this node.
    from: u8,
}

/// Work list that hands out the brightest entries first.
struct LightQueue {
    levels: [Vec<Change>; LIGHT_SUN as usize + 1],
    max: usize,
}

impl LightQueue {
    fn new() -> Self {
        LightQueue { levels: Default::default(), max: LIGHT_SUN as usize }
    }
    fn push(&mut self, level: u8, pos: I16Vec3, from: u8) {
        self.levels[level as usize].push(Change { pos, from });
    }
    fn next(&mut self) -> Option<(u8, Change)> {
        loop {
            if let Some(c) = self.levels[self.max].pop() {
                return Some((self.max as u8, c));
            }
            self.max = self.max.checked_sub(1)?;
        }
    }
}

struct Updater<'a> {
    map: &'a mut Map,
    defs: &'a NodeDefs,
    bank: LightBank,
    modified: &'a mut BTreeSet<[i16; 3]>,
}

impl Updater<'_> {
    fn flags(&self, n: MapNode) -> LightingFlags {
        LightingFlags::of(self.defs.get(n.content))
    }

    fn store(&mut self, p: I16Vec3, n: MapNode) {
        let (bp, rel) = block_and_offset(p);
        if let Some(b) = self.map.block_mut(bp) {
            b.set_node(rel, n);
            self.modified.insert(bp.to_array());
        }
    }

    /// The neighbour in a direction. Without one, the block is noted as not fully lit.
    fn neighbor(&mut self, p: I16Vec3, dir: u8) -> Option<(I16Vec3, MapNode)> {
        let p2 = p.checked_add(DIRS[dir as usize]);
        let node = p2.and_then(|p2| Some((p2, self.map.try_node(p2)?)));
        if node.is_none()
            && let Some(b) = self.map.block_mut(crate::math::block_of(p))
        {
            b.mark_light_incomplete(self.bank, dir);
        }
        node
    }

    /// Remove light that came from the given nodes; collect what must light up again.
    fn unspread(&mut self, from: &mut LightQueue, sources: &mut LightQueue) {
        while let Some((current_light, current)) = from.next() {
            let f = self.flags(self.map.node(current.pos));
            let mut source_dir = NO_DIR;
            // A node that emits light behaves as if it had a brighter neighbour.
            let mut brightest = f.light_source + 1;
            for dir in 0..6 {
                // The cause of this change is dark already.
                if current.from + dir == 5 {
                    continue;
                }
                let Some((p2, mut n2)) = self.neighbor(current.pos, dir) else { continue };
                let f2 = self.flags(n2);
                let l2 = raw_light(n2, self.bank, f2);
                if f2.light_propagates && l2 < current_light {
                    if l2 > 0 {
                        set_light(&mut n2, self.bank, 0, f2);
                        self.store(p2, n2);
                        from.push(l2, p2, dir);
                    }
                } else {
                    let l2 = l2.max(f2.light_source);
                    if brightest < l2 {
                        brightest = l2;
                        source_dir = dir;
                    }
                }
            }
            if brightest > 1 && f.light_propagates {
                let back = if source_dir == NO_DIR { NO_DIR } else { 5 - source_dir };
                sources.push(brightest - 1, current.pos, back);
            }
        }
    }

    fn spread(&mut self, sources: &mut LightQueue) {
        while let Some((level, current)) = sources.next() {
            let Some(spreading) = level.checked_sub(1) else { continue };
            for dir in 0..6 {
                if current.from + dir == 5 {
                    continue;
                }
                let Some((p2, mut n2)) = self.neighbor(current.pos, dir) else { continue };
                let f2 = self.flags(n2);
                if f2.light_propagates && raw_light(n2, self.bank, f2) < spreading {
                    set_light(&mut n2, self.bank, spreading, f2);
                    self.store(p2, n2);
                    sources.push(spreading, p2, dir);
                }
            }
        }
    }

    fn sunlight_above(&self, p: I16Vec3) -> bool {
        let above = p.saturating_add(I16Vec3::Y);
        let (bp, rel) = block_and_offset(above);
        match self.map.block(bp) {
            None => self
                .map
                .block(crate::math::block_of(p))
                .is_some_and(|b| !b.data().is_underground),
            Some(b) => {
                let n = b.node(rel);
                if n.content == CONTENT_IGNORE {
                    !b.data().is_underground
                } else {
                    light(n, LightBank::Day, self.flags(n)) == LIGHT_SUN
                }
            }
        }
    }

    /// Nodes straight below `p` that are loaded, top to bottom.
    fn below(p: I16Vec3) -> impl Iterator<Item = I16Vec3> {
        (i16::MIN..p.y).rev().map(move |y| I16Vec3::new(p.x, y, p.z))
    }

    fn run(&mut self, changed: &[(I16Vec3, MapNode)]) {
        let bank = self.bank;
        let mut disappearing = LightQueue::new();
        let mut sources = LightQueue::new();

        // Nodes brighter than the brightest changed node did not get their light from
        // it. With a single change that also holds for equally bright ones.
        let mut min_safe = changed.iter().map(|(_, n)| light(*n, bank, self.flags(*n))).max().unwrap_or(0);
        if changed.len() > 1 {
            min_safe += 1;
        }

        for &(p, old) in changed {
            let Some(mut n) = self.map.try_node(p) else { continue };
            self.modified.insert(crate::math::block_of(p).to_array());
            let old_light = light(old, bank, self.flags(old));
            let f = self.flags(n);

            let mut new_light = f.light_source;
            if f.light_propagates {
                if bank == LightBank::Day && f.sunlight_propagates && self.sunlight_above(p) {
                    new_light = LIGHT_SUN;
                } else {
                    for d in DIRS {
                        let Some(n2) = p.checked_add(d).and_then(|p2| self.map.try_node(p2)) else {
                            continue;
                        };
                        let spread = light(n2, bank, self.flags(n2));
                        if spread > new_light && spread >= min_safe {
                            new_light = spread - 1;
                        }
                    }
                }
            }
            if new_light > 0 {
                sources.push(new_light, p, NO_DIR);
            }

            if new_light < old_light {
                set_light(&mut n, bank, 0, f);
                self.store(p, n);
                disappearing.push(old_light, p, NO_DIR);
                if bank == LightBank::Day && old_light == LIGHT_SUN {
                    for p2 in Self::below(p) {
                        let Some(mut n2) = self.map.try_node(p2) else { break };
                        let f2 = self.flags(n2);
                        if light(n2, bank, f2) != LIGHT_SUN {
                            break;
                        }
                        set_light(&mut n2, bank, 0, f2);
                        self.store(p2, n2);
                        disappearing.push(LIGHT_SUN, p2, DOWN);
                    }
                }
            } else if new_light > old_light && bank == LightBank::Day && new_light == LIGHT_SUN {
                for p2 in Self::below(p) {
                    let Some(n2) = self.map.try_node(p2) else { break };
                    let f2 = self.flags(n2);
                    if light(n2, bank, f2) == LIGHT_SUN || !f2.sunlight_propagates {
                        break;
                    }
                    sources.push(LIGHT_SUN, p2, DOWN);
                }
            }
        }

        self.unspread(&mut disappearing, &mut sources);
        for level in 0..=LIGHT_SUN {
            for p in sources.levels[level as usize].iter().map(|s| s.pos) {
                if let Some(mut n) = self.map.try_node(p) {
                    let f = self.flags(n);
                    set_light(&mut n, bank, level, f);
                    self.store(p, n);
                }
            }
        }
        self.spread(&mut sources);
    }
}

/// Recompute light after nodes changed. `changed` holds each position with the node
/// that was there before; the new nodes must already be in the map.
///
/// Returns the blocks whose content differs now.
pub fn update_lighting(
    map: &mut Map,
    defs: &NodeDefs,
    changed: &[(I16Vec3, MapNode)],
) -> Vec<I16Vec3> {
    let mut modified = BTreeSet::new();
    for bank in LightBank::BOTH {
        Updater { map, defs, bank, modified: &mut modified }.run(changed);
    }
    modified.into_iter().map(I16Vec3::from_array).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, block_filled};

    fn levels(map: &Map, defs: &NodeDefs, p: [i16; 3]) -> (u8, u8) {
        let n = map.node(I16Vec3::from_array(p));
        let f = LightingFlags::of(defs.get(n.content));
        (light(n, LightBank::Night, f), light(n, LightBank::Day, f))
    }

    /// The reference's own lighting test: a hollow stone box in sunlit air, then two
    /// holes, a torch inside, and one hole narrowed.
    #[test]
    fn reference_lighting_test() {
        let (defs, ids) = testing::defs();
        let mut map = Map::new();
        for z in -2..2 {
            for y in -2..2 {
                for x in -2..2 {
                    // Full sun; the blocks above are missing, so the sky counts as open.
                    let mut air = MapNode::AIR;
                    air.param1 = 0x0F;
                    map.insert_block(I16Vec3::new(x, y, z), block_filled(air));
                }
            }
        }
        let shell = |x: i16, y: i16, z: i16| x.abs().max(y.abs()).max(z.abs()) == 10;
        for z in -10..=10 {
            for y in (-10..=10).rev() {
                for x in -10..=10 {
                    if shell(x, y, z) {
                        map.add_node(&defs, I16Vec3::new(x, y, z), MapNode::new(ids.stone), false);
                    }
                }
            }
        }
        assert_eq!(levels(&map, &defs, [0, 0, 0]), (0, 0));

        map.add_node(&defs, I16Vec3::new(-10, 0, 0), MapNode::AIR, false);
        map.add_node(&defs, I16Vec3::new(9, 10, -9), MapNode::new(ids.water), false);
        map.add_node(&defs, I16Vec3::ZERO, MapNode::new(ids.torch), false);
        let stone = MapNode { content: ids.stone, param1: 153, param2: 0 };
        map.add_node(&defs, I16Vec3::new(-10, 1, 0), stone, false);

        assert_eq!(levels(&map, &defs, [9, 9, -9]), (0, 13));
        assert_eq!(levels(&map, &defs, [0, 1, 0]), (12, 12));
        assert_eq!(levels(&map, &defs, [-9, -1, 0]), (3, 12));
        assert_eq!(levels(&map, &defs, [-10, 0, 0]), (3, 14));
        assert_eq!(levels(&map, &defs, [-11, 0, 0]), (2, 15));
        // Opaque nodes keep whatever param1 the server gave them.
        assert_eq!(map.node(I16Vec3::new(-10, 1, 0)).param1, 153);
    }

    #[test]
    fn placing_and_removing_restores_light() {
        let (defs, ids) = testing::defs();
        let mut map = Map::new();
        let mut air = MapNode::AIR;
        air.param1 = 0x0F;
        for y in 0..2 {
            map.insert_block(I16Vec3::new(0, y, 0), block_filled(air));
        }
        let before: Vec<_> = map.block(I16Vec3::ZERO).unwrap().data().nodes.to_vec();
        let p = I16Vec3::new(8, 20, 8);
        let changed = map.add_node(&defs, p, MapNode::new(ids.stone), false);
        assert_eq!(changed, [I16Vec3::ZERO, I16Vec3::Y]);
        assert_eq!(levels(&map, &defs, [8, 19, 8]).1, 14);
        map.remove_node(&defs, p);
        assert_eq!(map.block(I16Vec3::ZERO).unwrap().data().nodes.to_vec(), before);
    }
}
