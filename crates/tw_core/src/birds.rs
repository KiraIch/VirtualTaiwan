//! Small flocks near the player: gulls over the harbour, egrets along rivers, pigeons on squares.

use std::f64::consts::TAU;

use crate::pcg_interior::SplitMix64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BirdKind {
    Gull,
    Egret,
    Pigeon,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BirdPose {
    pub pos: [f64; 2],
    /// Height above the ground or water below.
    pub height_m: f32,
    /// Unit vector `[east, north]`.
    pub dir: [f64; 2],
    /// Roll into the curve, radians.
    pub bank: f32,
    /// Phase of the wing beat, 0..1; `None` with folded wings.
    pub wing: Option<f32>,
}

#[derive(Debug, Clone)]
struct Bird {
    /// Personal differences, 0..=1.
    traits: [f64; 4],
    /// Seconds since a pigeon took off; negative while it is on the ground.
    airborne_s: f64,
}

/// Pigeons take off when somebody comes this close and are back after a while.
const SCARE_M: f64 = 4.5;
const FLIGHT_S: f64 = 16.0;

#[derive(Debug, Clone)]
pub struct Flock {
    pub kind: BirdKind,
    pub home: [f64; 2],
    birds: Vec<Bird>,
    clock_s: f64,
}

impl Flock {
    pub fn new(kind: BirdKind, home: [f64; 2], seed: u64) -> Self {
        let mut rng = SplitMix64::new(seed);
        let count = match kind {
            BirdKind::Gull => 7,
            BirdKind::Egret => 4,
            BirdKind::Pigeon => 11,
        };
        let birds = (0..count).map(|_| Bird { traits: std::array::from_fn(|_| f64::from(rng.next_f32())), airborne_s: -1.0 }).collect();
        Self { kind, home, birds, clock_s: 0.0 }
    }

    pub fn step(&mut self, dt_s: f64, viewer: [f64; 2]) {
        self.clock_s += dt_s;
        if self.kind != BirdKind::Pigeon {
            return;
        }
        let clock = self.clock_s;
        let home = self.home;
        let near = |b: &Bird| {
            let p = pecking(b, home, clock).0;
            (p[0] - viewer[0]).hypot(p[1] - viewer[1])
        };
        let startled = self.birds.iter().any(|b| b.airborne_s < 0.0 && near(b) < SCARE_M);
        for b in &mut self.birds {
            if b.airborne_s >= 0.0 {
                b.airborne_s += dt_s;
                if b.airborne_s > FLIGHT_S + b.traits[3] * 3.0 {
                    // Nobody lands at the feet of the player.
                    b.airborne_s = if (home[0] - viewer[0]).hypot(home[1] - viewer[1]) > 3.0 * SCARE_M { -1.0 } else { FLIGHT_S * 0.3 };
                }
            } else if startled {
                b.airborne_s = 0.0;
            }
        }
    }

    pub fn poses(&self) -> impl Iterator<Item = BirdPose> + '_ {
        self.birds.iter().map(|b| match self.kind {
            BirdKind::Gull => circling(b, self.home, self.clock_s, [14.0, 34.0], [9.0, 22.0], 7.5, 0.35),
            BirdKind::Egret => circling(b, self.home, self.clock_s, [50.0, 90.0], [6.0, 12.0], 8.0, 1.0),
            BirdKind::Pigeon if b.airborne_s < 0.0 => {
                let (pos, dir) = pecking(b, self.home, self.clock_s);
                BirdPose { pos, height_m: 0.0, dir, bank: 0.0, wing: None }
            }
            BirdKind::Pigeon => {
                let whole = FLIGHT_S + b.traits[3] * 3.0;
                let t = b.airborne_s;
                // Up and away, around the square, and down again.
                let lift = (t / 2.5).min(1.0).min((whole - t).max(0.0) / 3.0);
                let lift = lift * lift * (3.0 - 2.0 * lift);
                let (ground, facing) = pecking(b, self.home, self.clock_s);
                let air = circling(b, self.home, self.clock_s, [13.0, 20.0], [7.0, 11.0], 9.0, 1.0);
                let pos = std::array::from_fn(|k| ground[k] + (air.pos[k] - ground[k]) * lift);
                BirdPose { pos, height_m: air.height_m * lift as f32, dir: if lift < 0.05 { facing } else { air.dir }, ..air }
            }
        })
    }
}

/// Place and facing of a pigeon that wanders over the pavement in little steps.
fn pecking(b: &Bird, home: [f64; 2], t: f64) -> ([f64; 2], [f64; 2]) {
    let [u, v, w, s] = b.traits;
    let a = u * TAU + (t * 0.05 + s * 9.0).sin() * 1.2;
    let r = 0.6 + 2.6 * v + 0.3 * (t * 0.11 + w * 7.0).sin();
    let look = w * TAU + (t * 0.35 + v * 5.0).sin() * 1.6;
    ([home[0] + a.cos() * r, home[1] + a.sin() * r], [look.cos(), look.sin()])
}

/// Wide circles with changing radius; `beat` is the share of the time in which the wings move.
fn circling(b: &Bird, home: [f64; 2], t: f64, radius: [f64; 2], height: [f64; 2], speed: f64, beat: f64) -> BirdPose {
    let [u, v, w, s] = b.traits;
    let side = if s < 0.5 { 1.0 } else { -1.0 };
    let r = radius[0] + (radius[1] - radius[0]) * v;
    let a = u * TAU + side * t * speed / r;
    let wobble = 0.18 * (a * 2.0 + w * TAU).sin();
    let reach = r * (1.0 + wobble);
    // Derivative of the position with respect to the angle.
    let dr = r * 0.36 * (a * 2.0 + w * TAU).cos();
    let d = [side * (dr * a.cos() - reach * a.sin()), side * (dr * a.sin() + reach * a.cos())];
    let len = d[0].hypot(d[1]).max(1e-9);
    let h = height[0] + (height[1] - height[0]) * (0.5 + 0.5 * (t * 0.13 + w * TAU).sin());
    let gliding = (t * 0.21 + v * 3.0).fract() > beat;
    BirdPose {
        pos: [home[0] + a.cos() * reach, home[1] + a.sin() * reach],
        height_m: h as f32,
        dir: [d[0] / len, d[1] / len],
        bank: (side * speed * speed / (9.81 * r)).atan() as f32,
        // Held out flat while gliding.
        wing: Some(if gliding { 0.25 } else { (t * (2.4 + 1.2 * s) + u).fract() as f32 }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pigeons_flee_from_the_player_and_come_back() {
        let mut f = Flock::new(BirdKind::Pigeon, [100.0, 50.0], 3);
        let on_ground = |f: &Flock| f.poses().filter(|p| p.wing.is_none()).count();
        f.step(0.1, [200.0, 50.0]);
        assert_eq!(on_ground(&f), 11);
        f.step(0.1, [101.0, 50.0]);
        for _ in 0..30 {
            f.step(0.1, [101.0, 50.0]);
        }
        assert_eq!(on_ground(&f), 0);
        assert!(f.poses().all(|p| p.height_m > 3.0));
        // They keep circling while somebody stands there and land once he is gone.
        for _ in 0..600 {
            f.step(0.1, [101.0, 50.0]);
        }
        assert_eq!(on_ground(&f), 0);
        for _ in 0..300 {
            f.step(0.1, [200.0, 50.0]);
        }
        assert_eq!(on_ground(&f), 11);
    }

    #[test]
    fn birds_fly_steadily_in_the_direction_they_look() {
        for kind in [BirdKind::Gull, BirdKind::Egret] {
            let mut f = Flock::new(kind, [0.0, 0.0], 11);
            for _ in 0..400 {
                let before: Vec<BirdPose> = f.poses().collect();
                f.step(0.05, [0.0, 0.0]);
                for (a, b) in before.iter().zip(f.poses()) {
                    let d = [b.pos[0] - a.pos[0], b.pos[1] - a.pos[1]];
                    let speed = d[0].hypot(d[1]) / 0.05;
                    assert!((4.0..14.0).contains(&speed), "{kind:?} {speed}");
                    assert!((d[0] * a.dir[0] + d[1] * a.dir[1]) / (speed * 0.05) > 0.95);
                    assert!(b.height_m > 5.0 && b.pos[0].hypot(b.pos[1]) < 120.0);
                }
            }
        }
    }
}
