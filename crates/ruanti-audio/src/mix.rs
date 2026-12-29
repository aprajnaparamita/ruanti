//! The arithmetic OpenAL does for the reference client.

use ruanti_types::Vec3;

/// How one voice sounds, before the master volume.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mix {
    /// Gain to apply ahead of the distance attenuation.
    pub gain: f32,
    /// Set when the voice is spatialized: the backend then attenuates by
    /// [`Mix::attenuation`] and pans towards this point (nodes, left-handed).
    pub panned_at: Option<Vec3>,
    attenuation: f32,
}

impl Mix {
    /// `AL_INVERSE_DISTANCE_CLAMPED` with reference distance 1 and rolloff 1.
    pub fn attenuation(&self) -> f32 {
        self.attenuation
    }

    /// What reaches the output, at most 1.
    pub fn total(&self) -> f32 {
        self.gain * self.attenuation
    }
}

/// `gain` is the sound's own gain; `position` is `None` for local sounds.
///
/// Positional sounds get three times the gain (the reference distance was once
/// 3 nodes). OpenAL clamps the gain to 1 *after* attenuation, so a loud sound
/// stays at full volume out to `3 * gain` nodes. A stereo file is never
/// spatialized, though it keeps the factor of three.
pub fn mix(gain: f32, position: Option<Vec3>, listener: Vec3, channels: u32) -> Mix {
    let gain = gain.max(0.0) * if position.is_some() { 3.0 } else { 1.0 };
    match position.filter(|_| channels == 1) {
        Some(p) => {
            let distance = p.distance(listener).max(1.0);
            Mix {
                gain: gain.min(distance),
                panned_at: Some(p),
                attenuation: 1.0 / distance,
            }
        }
        None => Mix {
            gain: gain.min(1.0),
            panned_at: None,
            attenuation: 1.0,
        },
    }
}

/// Left-handed to right-handed and back, as the reference does for OpenAL.
pub fn swap_handedness(v: Vec3) -> Vec3 {
    Vec3::new(-v.x, v.y, v.z)
}

/// Where playback of a sound of `length` seconds begins, or `None` when a
/// one-shot is already over.
pub fn start_offset(start_time: f32, length: f32, looped: bool) -> Option<f32> {
    if length.is_nan() || length <= 0.0 {
        return None;
    }
    let start = if start_time.is_finite() {
        start_time
    } else {
        0.0
    };
    if looped {
        let t = start - (start / length).floor() * length;
        Some(if t < length { t.max(0.0) } else { 0.0 })
    } else if start < 0.0 {
        Some((start + length).max(0.0))
    } else {
        (start < length).then_some(start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const O: Vec3 = Vec3::ZERO;
    fn at(d: f32) -> Option<Vec3> {
        Some(Vec3::new(0.0, 0.0, d))
    }

    #[test]
    fn gain_is_defined_at_three_nodes() {
        assert_eq!(mix(0.5, at(3.0), O, 1).total(), 0.5);
        assert_eq!(mix(0.5, at(6.0), O, 1).total(), 0.25);
        assert!((mix(1.0, at(30.0), O, 1).total() - 0.1).abs() < 1e-6);
    }

    #[test]
    fn close_sounds_clamp_at_one_node_and_at_full_gain() {
        // Inside one node nothing changes.
        assert_eq!(mix(0.2, at(0.0), O, 1).total(), 0.2 * 3.0);
        assert_eq!(mix(0.2, at(1.0), O, 1).total(), 0.2 * 3.0);
        // gain 2: 3 * 2 / d stays above 1 up to 6 nodes.
        assert_eq!(mix(2.0, at(0.5), O, 1).total(), 1.0);
        assert_eq!(mix(2.0, at(5.0), O, 1).total(), 1.0);
        assert_eq!(mix(2.0, at(12.0), O, 1).total(), 0.5);
    }

    #[test]
    fn local_and_stereo_sounds_are_not_attenuated() {
        let local = mix(0.4, None, O, 1);
        assert_eq!((local.total(), local.panned_at), (0.4, None));
        assert_eq!(mix(5.0, None, O, 1).total(), 1.0);
        let stereo = mix(0.2, at(100.0), O, 2);
        assert_eq!((stereo.total(), stereo.panned_at), (0.2 * 3.0, None));
        assert_eq!(mix(f32::NAN, at(2.0), O, 1).total(), 0.0);
    }

    #[test]
    fn start_time_rules() {
        assert_eq!(start_offset(0.0, 2.0, false), Some(0.0));
        assert_eq!(start_offset(1.5, 2.0, false), Some(1.5));
        assert_eq!(start_offset(2.0, 2.0, false), None);
        assert_eq!(start_offset(-0.5, 2.0, false), Some(1.5));
        assert_eq!(start_offset(-9.0, 2.0, false), Some(0.0));
        assert_eq!(start_offset(5.0, 2.0, true), Some(1.0));
        assert_eq!(start_offset(-0.5, 2.0, true), Some(1.5));
        assert_eq!(start_offset(f32::INFINITY, 2.0, false), Some(0.0));
        assert_eq!(start_offset(0.0, 0.0, true), None);
    }
}
