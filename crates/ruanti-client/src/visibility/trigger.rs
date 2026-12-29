//! When to make a new draw list.
use super::{CullCamera, block_at, node_at};
use glam::{I16Vec3, IVec3, Vec3};

/// Seconds between lists when nothing else happens.
const UPDATE_INTERVAL: f32 = 0.2;
/// How far the tip of the direction vector may move before a new list is due: about 11.5 degrees.
const MAX_TURN: f64 = 0.2;
/// Seconds between rounds of keeping blocks alive.
const TOUCH_INTERVAL: f32 = 4.0;

/// Decides when the list must be built again, like `Game::updateFrame` and
/// `ClientMap::updateCamera` do.
///
/// Nothing in Luanti asks for a new list because a mesh was added, changed or removed: that waits
/// for the timer. A block that is in the list already shows its new mesh at once, because the
/// list names blocks, not meshes.
#[derive(Clone, Debug, Default)]
pub struct UpdateTrigger {
    since_update: f32,
    since_touch: f32,
    /// Direction the last list was made for. The zero vector at the start is far from any
    /// direction, so the first frame gets a list.
    direction: Vec3,
    /// Block and offset of the camera in the last frame.
    place: Option<(IVec3, I16Vec3)>,
}

impl UpdateTrigger {
    pub fn new() -> Self {
        Self::default()
    }

    /// Call once per frame; true means that a new list is due now. `dtime` is the time since the
    /// last call in seconds (0 while the game is paused). `camera_offset` is in nodes. `forced`
    /// is for reasons that only the caller knows, such as new settings.
    ///
    /// Besides `forced`, a list is due after 0.2 seconds, when the camera has turned by more than
    /// 0.2 (length of the difference of the unit vectors) since the last list, and when it has
    /// entered another map block or the camera offset has changed since the last frame. Any of
    /// them restarts the timer.
    pub fn needs_update(
        &mut self,
        dtime: f32,
        camera: &CullCamera,
        camera_offset: I16Vec3,
        forced: bool,
    ) -> bool {
        self.since_update += dtime;
        self.since_touch += dtime;

        // The order of the list depends on the camera's block. Luanti adds the camera offset to
        // the position here although it is in there already, so where the offset is not a multiple
        // of 16 nodes it notices the crossing in the middle of the block. This is the real one.
        let place = Some((block_at(node_at(camera.position)), camera_offset));
        let moved = std::mem::replace(&mut self.place, place) != place;
        let turned = f64::from(self.direction.distance(camera.direction)) > MAX_TURN;

        let due = forced || moved || turned || self.since_update >= UPDATE_INTERVAL;
        if due {
            self.since_update = 0.0;
            self.direction = camera.direction;
        }
        due
    }

    /// True every four seconds: the blocks in [`super::ViewRange`] are in use and must not be
    /// unloaded. Ask only in frames in which [`needs_update`](Self::needs_update) said no, to
    /// spread the work like Luanti does.
    pub fn needs_touch(&mut self) -> bool {
        let due = self.since_touch > TOUCH_INTERVAL;
        if due {
            self.since_touch = 0.0;
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, direction: Vec3) -> CullCamera {
        CullCamera {
            position: Vec3::new(x, 0.0, 0.0),
            direction: direction.normalize(),
            up: Vec3::Y,
            fov_x: 1.6,
            fov_y: 1.2,
        }
    }

    /// A trigger that has just asked for a list with the camera at the origin, looking north.
    fn started() -> UpdateTrigger {
        let mut trigger = UpdateTrigger::new();
        assert!(trigger.needs_update(0.0, &at(0.0, Vec3::Z), I16Vec3::ZERO, false));
        trigger
    }

    #[test]
    fn every_fifth_of_a_second() {
        let mut trigger = started();
        let camera = at(0.0, Vec3::Z);
        // Binary fractions, so that the sums are exact: 13 / 64 is the first above 0.2.
        let mut frames = || {
            (1..).find(|_| trigger.needs_update(1.0 / 64.0, &camera, I16Vec3::ZERO, false)).unwrap()
        };
        assert_eq!([frames(), frames(), frames()], [13, 13, 13]);
        assert!(!trigger.needs_update(0.1, &camera, I16Vec3::ZERO, false));
        // The caller's reason restarts the timer as well.
        assert!(trigger.needs_update(0.0, &camera, I16Vec3::ZERO, true));
        assert!(!trigger.needs_update(0.19, &camera, I16Vec3::ZERO, false));
        assert!(trigger.needs_update(0.02, &camera, I16Vec3::ZERO, false));
        // No time passes in a paused game.
        assert!((0..1000).all(|_| !trigger.needs_update(0.0, &camera, I16Vec3::ZERO, false)));
    }

    #[test]
    fn after_a_turn() {
        // The chord of an angle a is 2 sin(a / 2): 0.2 is 11.478 degrees.
        let looking = |degrees: f32| {
            let (x, z) = degrees.to_radians().sin_cos();
            at(0.0, Vec3::new(x, 0.0, z))
        };
        let mut trigger = started();
        assert!(!trigger.needs_update(0.0, &looking(11.47), I16Vec3::ZERO, false));
        assert!(!trigger.needs_update(0.0, &looking(-11.47), I16Vec3::ZERO, false));
        assert!(trigger.needs_update(0.0, &looking(11.49), I16Vec3::ZERO, false));
        // From here on it counts from the new direction.
        assert!(!trigger.needs_update(0.0, &looking(20.0), I16Vec3::ZERO, false));
        assert!(trigger.needs_update(0.0, &looking(0.0), I16Vec3::ZERO, false));
    }

    #[test]
    fn in_another_block() {
        let mut trigger = started();
        let mut enters = |x: f32| trigger.needs_update(0.0, &at(x, Vec3::Z), I16Vec3::ZERO, false);
        // Block 0 has the nodes 0 to 15, which reach from -5 to 155.
        assert!(!enters(154.9));
        assert!(enters(155.1));
        assert!(!enters(300.0));
        assert!(enters(154.9));
        assert!(!enters(-4.9));
        assert!(enters(-5.1));
        assert!(!enters(-164.9));
        assert!(enters(-165.1));
    }

    #[test]
    fn with_another_offset() {
        let mut trigger = started();
        let camera = at(0.0, Vec3::Z);
        let offset = I16Vec3::new(-200, 0, 0);
        assert!(trigger.needs_update(0.0, &camera, offset, false));
        assert!(!trigger.needs_update(0.0, &camera, offset, false));
        assert!(trigger.needs_update(0.0, &camera, I16Vec3::ZERO, false));
    }

    #[test]
    fn blocks_are_touched_every_four_seconds() {
        let mut trigger = started();
        let camera = at(0.0, Vec3::Z);
        assert!(!trigger.needs_touch());
        for _ in 0..16 {
            assert!(trigger.needs_update(0.25, &camera, I16Vec3::ZERO, false));
        }
        // Exactly four seconds are not enough.
        assert!(!trigger.needs_touch());
        assert!(!trigger.needs_update(0.125, &camera, I16Vec3::ZERO, false));
        assert!(trigger.needs_touch());
        assert!(!trigger.needs_touch());
    }
}
