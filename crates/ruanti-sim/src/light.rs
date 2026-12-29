//! Light levels, the display curve, and the day/night cycle.

use ruanti_types::{Color, LIGHT_MAX, LIGHT_SUN, MapNode, NodeDef, NodeDefs, ParamType};

/// The two light values stored per node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightBank {
    Day,
    Night,
}

impl LightBank {
    pub const BOTH: [LightBank; 2] = [LightBank::Day, LightBank::Night];
}

/// The parts of a node definition that matter for light.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LightingFlags {
    /// `param1` holds light.
    pub has_light: bool,
    pub light_propagates: bool,
    pub sunlight_propagates: bool,
    pub light_source: u8,
}

impl LightingFlags {
    pub fn of(def: &NodeDef) -> Self {
        LightingFlags {
            has_light: def.param_type == ParamType::Light,
            light_propagates: def.light_propagates,
            sunlight_propagates: def.sunlight_propagates,
            light_source: def.light_source.min(LIGHT_MAX),
        }
    }
}

/// Stored light, without what the node itself emits.
pub fn raw_light(n: MapNode, bank: LightBank, f: LightingFlags) -> u8 {
    match bank {
        _ if !f.has_light => 0,
        LightBank::Day => n.param1 & 0x0F,
        LightBank::Night => n.param1 >> 4,
    }
}

/// Light level 0..=15 including the node's own emission.
pub fn light(n: MapNode, bank: LightBank, f: LightingFlags) -> u8 {
    raw_light(n, bank, f).max(f.light_source)
}

/// Store a light level; ignored for nodes whose `param1` is not light.
pub fn set_light(n: &mut MapNode, bank: LightBank, level: u8, f: LightingFlags) {
    if !f.has_light {
        return;
    }
    n.param1 = match bank {
        LightBank::Day => n.param1 & 0xF0 | level & 0x0F,
        LightBank::Night => n.param1 & 0x0F | (level & 0x0F) << 4,
    };
}

/// Mix day and night light. `ratio` is 0..=1000.
pub fn blend_light(ratio: u32, day: u8, night: u8) -> u8 {
    let ratio = ratio.min(1000);
    ((ratio * day as u32 + (1000 - ratio) * night as u32) / 1000).min(LIGHT_SUN as u32) as u8
}

/// Light level of a node at the given day/night ratio.
pub fn node_light_blend(ratio: u32, n: MapNode, f: LightingFlags) -> u8 {
    blend_light(ratio, light(n, LightBank::Day, f), light(n, LightBank::Night, f))
}

/// User settings that shape the light curve.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightCurveSettings {
    pub alpha: f32,
    pub beta: f32,
    pub boost: f32,
    pub boost_center: f32,
    pub boost_spread: f32,
    pub gamma: f32,
}

impl Default for LightCurveSettings {
    fn default() -> Self {
        LightCurveSettings {
            alpha: 0.0,
            beta: 1.5,
            boost: 0.2,
            boost_center: 0.5,
            boost_spread: 0.2,
            gamma: 1.0,
        }
    }
}

/// Table from light level to display brightness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LightCurve {
    table: [u8; LIGHT_SUN as usize + 1],
}

impl Default for LightCurve {
    fn default() -> Self {
        Self::new(&LightCurveSettings::default())
    }
}

impl LightCurve {
    pub fn new(s: &LightCurveSettings) -> Self {
        let alpha = s.alpha.clamp(0.0, 3.0);
        let beta = s.beta.clamp(0.0, 3.0);
        let a = alpha + beta - 2.0;
        let b = 3.0 - 2.0 * alpha - beta;
        let c = alpha;
        let boost = s.boost.clamp(0.0, 0.4);
        let center = s.boost_center.clamp(0.0, 1.0);
        let sigma = s.boost_spread.clamp(0.0, 0.4);
        let gamma = s.gamma.clamp(0.33, 3.0);

        let brightness = |x: f32| -> f32 {
            let mut v = ((a * x + b) * x + c) * x;
            let d = (x - center) / sigma;
            v += boost * (-0.5 * (d * d)).exp();
            if v <= 0.0 {
                0.0
            } else if v >= 1.0 {
                1.0
            } else {
                v.powf(1.0 / gamma)
            }
        };

        let mut table = [0; LIGHT_SUN as usize + 1];
        table[LIGHT_SUN as usize] = 255;
        for i in 1..LIGHT_SUN as usize {
            table[i] = (255.0 * brightness(i as f32 / LIGHT_SUN as f32)) as u8;
            // Every level must be brighter than the one before.
            if table[i] <= table[i - 1] {
                table[i] = table[i - 1].min(254) + 1;
            }
        }
        LightCurve { table }
    }

    /// The table by light level, 0..=15.
    pub fn table(&self) -> &[u8; 16] {
        &self.table
    }

    /// Brightness 0..=255 of a light level.
    pub fn decode(&self, level: u8) -> u8 {
        self.table[level.min(LIGHT_SUN) as usize]
    }

    /// Brightness 0..=1 of a fractional light level given as 0..=1.
    pub fn decode_f(&self, level: f32) -> f32 {
        let v = level.max(0.0) * LIGHT_SUN as f32;
        if v >= LIGHT_SUN as f32 {
            return self.table[LIGHT_SUN as usize] as f32 / 255.0;
        }
        let i = v.trunc() as usize;
        let fr = v.fract();
        (self.table[i] as f32 * (1.0 - fr) + self.table[i + 1] as f32 * fr) / 255.0
    }

    /// Day and night brightness inside a node, `increment` levels brighter.
    pub fn interior(&self, n: MapNode, defs: &NodeDefs, increment: i32) -> (u8, u8) {
        let f = LightingFlags::of(defs.get(n.content));
        let get = |bank| {
            let l = (light(n, bank, f) as i32).saturating_add(increment);
            self.decode(l.clamp(0, LIGHT_SUN as i32) as u8)
        };
        (get(LightBank::Day), get(LightBank::Night))
    }
}

/// Pack day and night brightness into a vertex colour: RGB is the average, alpha the
/// share of sunlight. `emissive` is the node's own light source level or an object's glow.
pub fn encode_light(day: u8, night: u8, emissive: u8) -> Color {
    let night = ((night as f32 + emissive as f32 * 2.5) as u32).min(255);
    // Day light that the night bank also has is taken to be artificial.
    let day = (day as u32).saturating_sub(night);
    let sum = day + night;
    let sun = (day * 255).checked_div(sum).unwrap_or(0) as u8;
    let b = (sum / 2) as u8;
    Color::argb(sun, b, b, b)
}

/// RGB of sunlight at a day/night ratio.
pub fn sunlight_color(ratio: u32) -> [f32; 3] {
    let rg = ratio as f32 / 1000.0 - 0.04;
    let b = (0.98 * ratio as f32) / 1000.0 + 0.078;
    [rg, rg, b]
}

/// Colour of light packed by [`encode_light`] as seen at a day/night ratio.
///
/// The alpha of the result is that of `light`.
pub fn final_color_blend(light: Color, day_light: [f32; 3]) -> Color {
    const ARTIFICIAL: f32 = 1.04;
    // Dark places get a bit more blue; one entry covers eight brightness steps.
    const EMPHASE_BLUE: [u8; 32] = [
        1, 4, 6, 6, 6, 5, 4, 3, 2, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0,
    ];
    let inv = 1.0f32 / 255.0;
    let sun = light.a() as f32 * inv;
    let n = 1.0 - sun;
    let mix = |c: u8, day: f32| c as f32 * inv * (sun * day + n * ARTIFICIAL) * 2.0;
    let r = mix(light.r(), day_light[0]);
    let g = mix(light.g(), day_light[1]);
    let mut b = mix(light.b(), day_light[2]);
    let level = (((r + g + b) / 3.0 * 255.0) as i32).clamp(0, 255) as usize;
    b += EMPHASE_BLUE[level / 8] as f32 / 255.0;
    Color::argb(light.a(), (r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8)
}

/// Day/night ratio (0..=1000) from the time of day in 0..24000.
pub fn time_to_daynight_ratio(time_of_day: f32) -> u32 {
    const STEPS: [(f32, f32); 9] = [
        (4375.0, 175.0),
        (4625.0, 175.0),
        (4875.0, 250.0),
        (5125.0, 350.0),
        (5375.0, 500.0),
        (5625.0, 675.0),
        (5875.0, 875.0),
        (6125.0, 1000.0),
        (6375.0, 1000.0),
    ];
    let mut t = time_of_day.rem_euclid(24000.0);
    if t > 12000.0 {
        t = 24000.0 - t;
    }
    if t <= 4625.0 {
        return STEPS[0].1 as u32;
    }
    if t >= 6125.0 {
        return 1000;
    }
    for w in STEPS.windows(2) {
        let ((t0, v0), (t1, v1)) = (w[0], w[1]);
        if t1 > t {
            let f = (t - t0) / (t1 - t0);
            return (f * v1 + (1.0 - f) * v0) as u32;
        }
    }
    1000
}

/// The world clock, advanced locally between updates from the server.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DayClock {
    /// Whole time units, 0..24000.
    time: u32,
    /// Smooth time, 0..=1.
    time_f: f32,
    /// Game seconds per real second.
    speed: f32,
    skew: f32,
    ratio_override: Option<u32>,
}

impl Default for DayClock {
    fn default() -> Self {
        DayClock {
            time: 6125,
            time_f: 6125.0 / 24000.0,
            speed: 0.0,
            skew: 0.0,
            ratio_override: None,
        }
    }
}

impl DayClock {
    /// Apply a time update from the server.
    pub fn set(&mut self, time: u16, speed: f32) {
        self.time = time as u32 % 24000;
        self.time_f = (self.time as f32 as f64 / 24000.0) as f32;
        self.speed = if speed.is_finite() { speed } else { 0.0 };
    }

    /// Ratio forced by the server, 0..=1000.
    pub fn set_ratio_override(&mut self, ratio: Option<u32>) {
        self.ratio_override = ratio.map(|r| r.min(1000));
    }

    pub fn step(&mut self, dtime: f32) {
        let speed = (self.speed as f64 * 24000.0 / (24.0 * 3600.0)) as f32;
        self.skew += dtime;
        let units = (self.skew * speed) as u32;
        let mut synced = false;
        if units > 0 {
            let next = self.time as u64 + units as u64;
            synced = next >= 24000;
            self.time = (next % 24000) as u32;
            if synced {
                self.time_f = (self.time as f32 as f64 / 24000.0) as f32;
            }
        }
        if speed > 0.0 {
            self.skew -= units as f32 / speed;
        }
        if !synced {
            let f = self.time_f + self.speed / 24.0 / 3600.0 * dtime;
            // One turn is enough for any sane speed; the remainder covers the rest.
            self.time_f = if (0.0..=1.0).contains(&f) { f } else { f.rem_euclid(1.0) };
        }
    }

    /// Whole time units, 0..24000.
    pub fn time(&self) -> u32 {
        self.time
    }
    /// Smooth time of day, 0..=1.
    pub fn time_f(&self) -> f32 {
        self.time_f
    }
    pub fn speed(&self) -> f32 {
        self.speed
    }
    pub fn daynight_ratio(&self) -> u32 {
        self.ratio_override.unwrap_or_else(|| time_to_daynight_ratio(self.time_f * 24000.0))
    }
}

/// Time of day as the sky shows it: follows the clock softly, but jumps on big changes.
///
/// Call once per frame with the last result.
pub fn smooth_time_of_day(shown: f32, now: f32) -> f32 {
    const MAX_LAG: f64 = 0.05;
    const RATE: f64 = 0.05f32 as f64;
    let d = (now - shown) as f64;
    let shown = if d.abs() > MAX_LAG && (d + 1.0).abs() > MAX_LAG && (d - 1.0).abs() > MAX_LAG {
        now
    } else {
        shown
    };
    let target = if shown > 0.8 && now < 0.2 { now as f64 + 1.0 } else { now as f64 };
    (shown as f64 * (1.0 - RATE) + target * RATE) as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;

    /// Written by the reference's `light.cpp`, `daynightratio.h`, `encode_light` and
    /// `final_color_blend`: curve settings with their table and three samples, day/night
    /// ratios by time, and packed light with its colour at three ratios.
    #[test]
    fn matches_reference() {
        for line in include_str!("../tests/data/light_reference.txt").lines() {
            let words: Vec<&str> = line.split(' ').collect();
            let f = |i: usize| words[i].parse::<f32>().unwrap();
            let hex = |i: usize| u32::from_str_radix(words[i], 16).unwrap();
            match words[0] {
                "curve" => {
                    let curve = LightCurve::new(&LightCurveSettings {
                        alpha: f(1),
                        beta: f(2),
                        boost: f(3),
                        boost_center: f(4),
                        boost_spread: f(5),
                        gamma: f(6),
                    });
                    for (i, v) in curve.table().iter().enumerate() {
                        assert_eq!(*v as f32, f(7 + i), "{line}");
                    }
                    for (i, x) in [0.33, 0.77, 1.2].into_iter().enumerate() {
                        assert!((curve.decode_f(x) - f(23 + i)).abs() < 2e-6, "{line}");
                    }
                }
                "ratio" => assert_eq!(time_to_daynight_ratio(f(1)) as f32, f(2), "{line}"),
                _ => {
                    let light = encode_light(f(1) as u8, f(2) as u8, f(3) as u8);
                    let argb = |c: Color| u32::from_be_bytes([c.a(), c.r(), c.g(), c.b()]);
                    assert_eq!(argb(light), hex(4), "{line}");
                    for (i, ratio) in [175, 500, 1000].into_iter().enumerate() {
                        let c = final_color_blend(light, sunlight_color(ratio));
                        // The reference leaves alpha as it was before the call.
                        assert_eq!(argb(c) & 0xffffff, hex(5 + i), "{line}");
                    }
                }
            }
        }
    }

    /// The reference's own node test.
    #[test]
    fn air_has_no_light_of_its_own() {
        let (defs, _) = testing::defs();
        let def = defs.get(ruanti_types::CONTENT_AIR);
        let f = LightingFlags::of(def);
        assert!(def.light_propagates);
        assert_eq!(LightBank::BOTH.map(|b| light(MapNode::AIR, b, f)), [0, 0]);
    }

    #[test]
    fn clock_runs_and_wraps() {
        let mut clock = DayClock::default();
        clock.set(23990, 72.0);
        // 72 times real speed is 20 units a second.
        for _ in 0..100 {
            clock.step(0.01);
        }
        assert!((9..=10).contains(&clock.time()), "{}", clock.time());
        assert!((clock.time_f() - 10.0 / 24000.0).abs() < 1e-4);
        assert_eq!(clock.daynight_ratio(), 175);
        clock.set_ratio_override(Some(5000));
        assert_eq!(clock.daynight_ratio(), 1000);
        // Midnight does not send the sun the long way round.
        let shown = smooth_time_of_day(0.99, 0.01);
        assert!((0.99..1.0).contains(&shown));
    }
}
