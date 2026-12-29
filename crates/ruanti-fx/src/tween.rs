//! Random ranges and values that change over time, as particles use them.

use crate::Rng;
use glam::{Vec2, Vec3};
use ruanti_types::{Range, Tween, TweenStyle};

pub(crate) trait Param: Copy {
    /// `a` at 0, `b` at 1.
    fn lerp(a: Self, b: Self, f: f32) -> Self;
}

impl Param for f32 {
    fn lerp(a: f32, b: f32, f: f32) -> f32 {
        a + (b - a) * f
    }
}

impl Param for Vec2 {
    fn lerp(a: Vec2, b: Vec2, f: f32) -> Vec2 {
        let (f, inv) = (f as f64, 1.0 - f as f64);
        Vec2::new(
            (a.x as f64 * inv + b.x as f64 * f) as f32,
            (a.y as f64 * inv + b.y as f64 * f) as f32,
        )
    }
}

impl Param for Vec3 {
    fn lerp(a: Vec3, b: Vec3, f: f32) -> Vec3 {
        let (f, inv) = (f as f64, 1.0 - f as f64);
        let mix = |a: f32, b: f32| (a as f64 * inv + b as f64 * f) as f32;
        Vec3::new(mix(a.x, b.x), mix(a.y, b.y), mix(a.z, b.z))
    }
}

impl<T: Param> Param for Range<T> {
    fn lerp(a: Self, b: Self, f: f32) -> Self {
        Range { min: T::lerp(a.min, b.min, f), max: T::lerp(a.max, b.max, f), bias: a.bias }
    }
}

/// A random number 0..=1 that prefers low (`bias` > 0) or high values (`bias` < 0).
fn biased(rng: &mut Rng, bias: f32) -> f32 {
    let r = rng.unit();
    let r = if bias == 0.0 { r } else { r.powf(bias.abs() + 1.0) };
    if bias < 0.0 { 1.0 - r } else { r }
}

/// Picks a value within a range.
pub(crate) trait Pick<T> {
    fn pick(&self, rng: &mut Rng) -> T;
}

impl Pick<f32> for Range<f32> {
    fn pick(&self, rng: &mut Rng) -> f32 {
        f32::lerp(self.min, self.max, biased(rng, self.bias))
    }
}

impl Pick<Vec3> for Range<Vec3> {
    fn pick(&self, rng: &mut Rng) -> Vec3 {
        let mut axis = |a: f32, b: f32| f32::lerp(a, b, biased(rng, self.bias));
        Vec3::new(
            axis(self.min.x, self.max.x),
            axis(self.min.y, self.max.y),
            axis(self.min.z, self.max.z),
        )
    }
}

/// The value at `time`, which runs from 0 to 1. Only flickering needs random numbers.
pub(crate) fn blend<T: Param>(t: &Tween<T>, time: f32, rng: &mut Rng) -> T {
    let mut f = time;
    if f > t.beginning {
        f = (f - t.beginning) / (1.0 - t.beginning) * t.reps as f32;
        if f > 1.0 {
            f -= f as u16 as f32;
        }
        match t.style {
            TweenStyle::Fwd => {}
            TweenStyle::Rev => f = 1.0 - f,
            TweenStyle::Pulse | TweenStyle::Flicker => {
                f = if f > 0.5 { 1.0 - (f * 2.0 - 1.0) } else { f * 2.0 };
                if t.style == TweenStyle::Flicker {
                    f *= rng.range_f(0.7, 1.0);
                }
            }
        }
        f = crate::math::rangelim(f, 0.0, 1.0);
    } else {
        f = if t.style == TweenStyle::Rev { 1.0 } else { 0.0 };
    }
    T::lerp(t.start, t.end, f)
}
