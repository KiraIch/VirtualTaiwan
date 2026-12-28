//! Dithered cross-fade between two levels of detail of the same place.
//!
//! Bevy fades meshes by their distance from the camera ([`VisibilityRange`]). Here the fade runs over time: ranges
//! a thousand kilometers wide make the distance irrelevant, so that each of a few fixed ranges stands for one of the
//! 16 steps of the dither pattern. Only the parts of a tile that is fading use the shader variant that discards
//! pixels; everything else keeps the plain one. The renderer never forgets a range, which is why they must not
//! depend on the distance.

use bevy::camera::visibility::VisibilityRange;
use bevy::prelude::*;

pub const FADE_S: f32 = 0.3;
const STEPS: i32 = 16;
const STEP_M: f32 = 1.0e6;
const NEVER_M: f32 = 1.0e9;

/// On the root of a tile or landmark: its children appear or vanish pixel by pixel. Two roots that start in the
/// same frame, one in each direction, complement each other exactly.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct LodFade {
    done: f32,
    leaving: bool,
    step: i32,
}

impl LodFade {
    pub const ARRIVING: Self = Self { done: 0.0, leaving: false, step: -1 };
    pub const LEAVING: Self = Self { done: 0.0, leaving: true, step: -1 };

    /// Something that has not completely appeared yet goes back the same way.
    pub fn leave(&mut self) {
        if !self.leaving {
            *self = Self { done: 1.0 - self.done, leaving: true, step: self.step };
        }
    }

    fn step_now(&self) -> i32 {
        ((self.done * STEPS as f32).ceil() as i32).clamp(1, STEPS)
    }
}

/// Range that draws `step` sixteenths of the pixels, or with `leaving` the remaining ones.
pub fn range(step: i32, leaving: bool) -> VisibilityRange {
    let ramp = -(step as f32) * STEP_M..(STEPS - step) as f32 * STEP_M;
    if leaving {
        VisibilityRange { start_margin: -NEVER_M..-NEVER_M, end_margin: ramp, use_aabb: false }
    } else {
        VisibilityRange { start_margin: ramp, end_margin: NEVER_M..2.0 * NEVER_M, use_aabb: false }
    }
}

pub fn advance(mut commands: Commands, time: Res<Time>, mut fades: Query<(Entity, &mut LodFade, &Children)>, mut meshes: Query<&mut Mesh3d>) {
    for (root, mut fade, parts) in &mut fades {
        let first = fade.step < 0;
        if !first {
            // A long frame must not skip the whole fade.
            fade.done = (fade.done + time.delta_secs().min(0.05) / FADE_S).min(1.0);
        }
        let over = fade.done >= 1.0;
        if over && fade.leaving {
            commands.entity(root).despawn();
            continue;
        }
        let step = fade.step_now();
        if !over && step == fade.step {
            continue;
        }
        fade.step = step;
        for part in parts {
            if first || over {
                // The renderer picks another shader variant only for meshes that changed.
                if let Ok(mut m) = meshes.get_mut(*part) {
                    m.set_changed();
                }
            }
            if over {
                commands.entity(*part).remove::<VisibilityRange>();
            } else {
                commands.entity(*part).insert(range(step, fade.leaving));
            }
        }
        if over {
            commands.entity(root).remove::<LodFade>();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `get_visibility_range_dither_level` of the renderer.
    fn dither(r: &VisibilityRange, distance: f32) -> i32 {
        let far = distance >= r.end_margin.start;
        let b = if far { &r.end_margin } else { &r.start_margin };
        (if far { 0 } else { -16 }) + (((distance - b.start) / (b.end - b.start) * 16.0).round() as i32).clamp(0, 16)
    }

    /// `visibility_range_dither` of the renderer.
    fn drawn(dither: i32, threshold: i32) -> bool {
        dither == 0 || !(dither <= -16 || dither >= 16 || (dither >= 0 && dither + threshold >= 16) || (dither < 0 && 1 + dither + threshold <= 0))
    }

    #[test]
    fn two_levels_share_the_pixels_at_any_distance() {
        for step in 1..=STEPS {
            for d in [0.0, 300.0, 14_000.0, 60_000.0] {
                let (new, old) = (range(step, false), range(step, true));
                assert!(new.is_visible_at_all(d) && !new.is_abrupt() && !old.is_abrupt());
                let count = (0..16).filter(|t| drawn(dither(&new, d), *t)).count();
                assert_eq!(count, step as usize, "at {d}");
                assert!((0..16).all(|t| drawn(dither(&new, d), t) != drawn(dither(&old, d), t)), "step {step} at {d}");
            }
        }
    }

    #[test]
    fn a_fade_ends_and_removes_the_old_level() {
        let mut app = App::new();
        app.insert_resource(Time::<()>::default()).add_systems(Update, advance);
        let root = |app: &mut App, f: LodFade| {
            let e = app.world_mut().spawn((Transform::default(), f)).id();
            let part = app.world_mut().spawn((Mesh3d::default(), ChildOf(e))).id();
            (e, part)
        };
        let (new, new_part) = root(&mut app, LodFade::ARRIVING);
        let (old, _) = root(&mut app, LodFade::LEAVING);
        app.update();
        assert!(app.world().get::<VisibilityRange>(new_part).is_some());
        for _ in 0..20 {
            app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_millis(20));
            app.update();
        }
        assert!(app.world().get_entity(old).is_err());
        assert!(app.world().get::<LodFade>(new).is_none() && app.world().get::<VisibilityRange>(new_part).is_none());
    }

    #[test]
    fn turning_back_starts_from_what_is_visible() {
        let mut f = LodFade { done: 0.25, leaving: false, step: 4 };
        f.leave();
        assert_eq!((f.done, f.leaving), (0.75, true));
        f.leave();
        assert_eq!(f.done, 0.75);
    }
}
