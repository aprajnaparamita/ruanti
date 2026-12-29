//! Light tables and the colour maths that ends up in vertices (`light.cpp`, `mapblock_mesh.cpp`
//! and `mesh.cpp` in Luanti).
use glam::Vec3;
use ruanti_types::{LIGHT_SUN, MapNode, NodeDef, ParamType};

/// The `lighting_*` settings and `display_gamma`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightCurve {
    pub alpha: f32,
    pub beta: f32,
    pub boost: f32,
    pub center: f32,
    pub spread: f32,
    pub gamma: f32,
}

impl Default for LightCurve {
    fn default() -> Self {
        LightCurve {
            alpha: 0.0,
            beta: 1.5,
            boost: 0.2,
            center: 0.5,
            spread: 0.2,
            gamma: 1.0,
        }
    }
}

impl LightCurve {
    fn at(&self, x: f32) -> f32 {
        if x >= 1.0 {
            return 1.0;
        }
        let x = x.max(0.0);
        let a = self.alpha + self.beta - 2.0;
        let b = 3.0 - 2.0 * self.alpha - self.beta;
        let mut v = ((a * x + b) * x + self.alpha) * x;
        let d = (x - self.center) / self.spread;
        v += self.boost * (-0.5 * (d * d)).exp();
        if v <= 0.0 {
            0.0
        } else if v >= 1.0 {
            1.0
        } else {
            v.powf(1.0 / self.gamma)
        }
    }

    /// Brightness of each light level. Out-of-range settings are clamped as Luanti does.
    pub fn table(&self) -> LightTable {
        let c = LightCurve {
            alpha: self.alpha.clamp(0.0, 3.0),
            beta: self.beta.clamp(0.0, 3.0),
            boost: self.boost.clamp(0.0, 0.4),
            center: self.center.clamp(0.0, 1.0),
            spread: self.spread.clamp(0.0, 0.4),
            gamma: self.gamma.clamp(0.33, 3.0),
        };
        let mut t = [0u8; 16];
        t[15] = 255;
        for i in 1..15 {
            t[i] = (255.0 * c.at(i as f32 / 15.0)) as i32 as u8;
            // Every level must be brighter than the one below.
            if t[i] <= t[i - 1] {
                t[i] = t[i - 1].min(254) + 1;
            }
        }
        LightTable(t)
    }
}

/// Maps light levels 0..=15 to brightness 0..=255.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LightTable(pub [u8; 16]);

impl Default for LightTable {
    fn default() -> Self {
        LightCurve::default().table()
    }
}

impl LightTable {
    pub fn decode(&self, level: u8) -> u8 {
        self.0[level.min(LIGHT_SUN) as usize]
    }

    /// Brightness of a level between 0 and 1, interpolated.
    pub fn decode_f(&self, level: f32) -> f32 {
        let l = level.max(0.0) * LIGHT_SUN as f32;
        let i = l as usize;
        if i >= LIGHT_SUN as usize {
            return self.0[15] as f32 / 255.0;
        }
        let fr = l.fract();
        (self.0[i] as f32 * (1.0 - fr) + self.0[i + 1] as f32 * fr) / 255.0
    }

    /// Light inside a node, plus `increment` levels (an entity's glow, for example).
    pub fn interior(&self, n: MapNode, def: &NodeDef, increment: i32) -> LightPair {
        let level = |l: u8| (l as i32 + increment).clamp(0, LIGHT_SUN as i32) as u8;
        let (day, night) = light_levels(n, def);
        LightPair {
            day: self.decode(level(day)),
            night: self.decode(level(night)),
        }
    }

    /// Flat lighting of the face between two nodes: the brighter side wins.
    pub(crate) fn face(&self, n: MapNode, f: &NodeDef, n2: MapNode, f2: &NodeDef) -> LightPair {
        let (d1, n1) = light_levels(n, f);
        let (d2, n2) = light_levels(n2, f2);
        LightPair {
            day: self.decode(d1.max(d2)),
            night: self.decode(n1.max(n2)),
        }
    }
}

/// Day and night light level of a node, including what it emits.
pub(crate) fn light_levels(n: MapNode, def: &NodeDef) -> (u8, u8) {
    let (day, night) = if def.param_type == ParamType::Light {
        (n.param1 & 15, n.param1 >> 4)
    } else {
        (0, 0)
    };
    (day.max(def.light_source), night.max(def.light_source))
}

/// Brightness from the sun-lit and the artificial light bank.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LightPair {
    pub day: u8,
    pub night: u8,
}

impl LightPair {
    pub(crate) fn from_f32(day: f32, night: f32) -> Self {
        LightPair {
            day: round_u8(day),
            night: round_u8(night),
        }
    }
    pub(crate) fn diff(self, o: LightPair) -> u32 {
        self.day.abs_diff(o.day) as u32 + self.night.abs_diff(o.night) as u32
    }
}

pub(crate) fn round_u8(v: f32) -> u8 {
    // The cast saturates, which is the clamp.
    (v + 0.5).floor() as u8
}

/// Packs light into a vertex colour: RGB is half the brightness, A the share of sunlight.
/// `emissive` is the node's own light, 0..=15.
pub fn encode_light(light: LightPair, emissive: u8) -> [u8; 4] {
    let night = ((light.night as f32 + emissive as f32 * 2.5) as u32).min(255);
    let day = (light.day as u32).saturating_sub(night);
    let sum = day + night;
    let share = (day * 255).checked_div(sum).unwrap_or(0);
    let b = (sum / 2) as u8;
    [b, b, b, share as u8]
}

fn shade(color: &mut [u8; 4], factor: f32) {
    for c in &mut color[..3] {
        *c = round_u8(*c as f32 * factor);
    }
}

/// Darkens a colour by the direction the face points. A zero normal means "no shading".
pub fn apply_face_shading(color: &mut [u8; 4], normal: Vec3) {
    let sq = normal * normal;
    if normal.y < 0.0 {
        shade(color, 0.670820 * sq.x + 0.447213 * sq.y + 0.836660 * sq.z);
    } else if sq.x as f64 > 1e-3 || sq.z as f64 > 1e-3 {
        shade(color, 0.670820 * sq.x + 1.0 * sq.y + 0.836660 * sq.z);
    }
}

/// Colour of sunlight at a day/night ratio of 0..=1000.
pub fn sunlight_color(daynight_ratio: u32) -> Vec3 {
    let r = daynight_ratio as f32;
    let rg = r / 1000.0 - 0.04;
    Vec3::new(rg, rg, (0.98 * r) / 1000.0 + 0.078)
}

/// What the node shader makes of an encoded colour, for things drawn without it.
pub fn final_color(encoded: [u8; 4], sunlight: Vec3) -> [u8; 3] {
    const BLUE_WHEN_DARK: [u8; 32] = [
        1, 4, 6, 6, 6, 5, 4, 3, 2, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0,
    ];
    let [r, g, b, a] = encoded.map(|c| c as f32 / 255.0);
    let mut c = Vec3::new(r, g, b) * (a * sunlight + (1.0 - a) * Vec3::splat(1.04)) * 2.0;
    let level = (((c.x + c.y + c.z) / 3.0 * 255.0) as i32).clamp(0, 255);
    c.z += BLUE_WHEN_DARK[level as usize / 8] as f32 / 255.0;
    c.to_array().map(|v| (v * 255.0) as u8)
}
