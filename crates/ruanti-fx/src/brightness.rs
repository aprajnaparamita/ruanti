//! How bright the surroundings look, and whether the open sky can be seen.

use crate::Rng;
use crate::math::{rotate, rotation_from_up};
use glam::{Mat3, Vec3};
use ruanti_sim::light::{LightBank, LightCurve, LightingFlags, light, node_light_blend};
use ruanti_sim::map::Map;
use ruanti_sim::math::{node_at, normalized};
use ruanti_types::{BS, CONTENT_IGNORE, LIGHT_SUN, NodeDefs};

const RAYS: usize = 50;

/// Samples light along rays through the view. The rays are chosen once, so that the result
/// does not flicker.
pub struct BrightnessProbe {
    rays: Vec<(Mat3, f32)>,
    values: Vec<i32>,
}

#[derive(Clone, Copy)]
pub struct ProbeInput<'a> {
    pub map: &'a Map,
    pub defs: &'a NodeDefs,
    pub curve: &'a LightCurve,
    pub daynight_ratio: u32,
    /// World position in BS units, and a unit vector.
    pub position: Vec3,
    pub direction: Vec3,
    pub max_distance: f32,
}

impl BrightnessProbe {
    pub fn new(rng: &mut Rng) -> Self {
        let rays = (0..RAYS)
            .map(|_| {
                // Made for a field of view of 72 degrees at 16:9.
                let x = (0.02 * rng.range(-100, 100) as f64) as f32;
                let z = (0.01 * rng.range(-100, 100) as f64) as f32;
                let turn = rotation_from_up(normalized(Vec3::new(x, 1.0, z)));
                (turn, (0.01 * rng.range(0, 100) as f64) as f32)
            })
            .collect();
        BrightnessProbe { rays, values: Vec::with_capacity(RAYS) }
    }

    /// Brightness 0..=255 and whether sunlight is seen. `old` is returned when nothing can be
    /// said.
    pub fn measure(&mut self, input: &ProbeInput, old: i32) -> (i32, bool) {
        let max = input.max_distance;
        let sunlight_min = ((max as f64 * 0.8) as f32).min(35.0 * BS);
        let step = if max > 35.0 * BS { (max / 35.0) as f64 * 1.5 } else { BS as f64 * 1.5 } as f32;
        let start_flags = {
            let n = input.map.node(node_at(input.position));
            (n, LightingFlags::of(input.defs.get(n.content)))
        };

        self.values.clear();
        let mut sunlight_count = 0;
        for (turn, offset) in &self.rays {
            let dir = normalized(rotate(turn, input.direction));
            let start = (max as f64 * 0.6 + (step * offset) as f64) as f32;
            let (value, sunlight) =
                sample(input, dir, step, start, sunlight_min, start_flags.1);
            sunlight_count += sunlight as u32;
            let Some(value) = value else { continue };
            self.values.push(value);
            if sunlight_count >= 20 {
                break;
            }
        }

        // Average of the middle values.
        self.values.sort_unstable();
        let n = self.values.len();
        let used = match n {
            10.. => n - n / 2,
            7.. => n - n / 3,
            _ => n,
        };
        let first = (n - used) / 2;
        let brightness = if used > 0 {
            self.values[first..first + used].iter().sum::<i32>() / used as i32
        } else if start_flags.1.has_light {
            input.curve.decode(node_light_blend(input.daynight_ratio, start_flags.0, start_flags.1)) as i32
        } else {
            old
        };
        (brightness, sunlight_count > 0)
    }
}

fn sample(
    input: &ProbeInput,
    dir: Vec3,
    step: f32,
    start: f32,
    mut sunlight_min: f32,
    camera_flags: LightingFlags,
) -> (Option<i32>, bool) {
    // Looking out of water or leaves, these must not count as walls.
    let camera_in_dim_node = camera_flags.has_light && !camera_flags.sunlight_propagates;
    let mut dim_nodes_allowed = false;
    let mut distance = start;
    let mut p = input.position + dir * distance;
    if input.map.node(node_at(p)).content == CONTENT_IGNORE {
        // Start closer, the map is not loaded that far.
        distance = 2.0 * BS;
        p = input.position + dir * 2.0 * distance;
        sunlight_min = 0.0;
    }

    let (mut sum, mut count, mut blocked) = (0, 0, 0);
    let (mut wall_seen, mut sunlight_seen, mut first) = (false, false, true);
    while distance < input.max_distance {
        p += dir * step;
        distance += step;
        let n = input.map.node(node_at(p));
        let flags = LightingFlags::of(input.defs.get(n.content));
        if std::mem::take(&mut first)
            && camera_in_dim_node
            && flags.has_light
            && !flags.sunlight_propagates
        {
            dim_nodes_allowed = true;
        }
        if !flags.has_light || !(flags.sunlight_propagates || dim_nodes_allowed) {
            wall_seen = true;
            blocked += 1;
            if blocked >= 4 {
                break;
            }
            continue;
        }
        if distance >= sunlight_min && !wall_seen && light(n, LightBank::Day, flags) == LIGHT_SUN {
            sunlight_seen = true;
        }
        blocked = 0;
        sum += input.curve.decode(node_light_blend(input.daynight_ratio, n, flags)) as i32;
        count += 1;
    }
    ((count > 0).then(|| sum / count), sunlight_seen)
}
