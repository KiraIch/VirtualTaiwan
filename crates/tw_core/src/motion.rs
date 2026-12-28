//! Weight of the player's body and vehicle: spring suspension and walking inertia.

use crate::traffic_ai::VehicleKind;

/// How a vehicle body answers to forces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SuspensionSpec {
    /// Natural frequency in rad/s and damping ratio.
    pub frequency: f32,
    pub damping: f32,
    /// Radians per m/s² of acceleration, forwards and sideways.
    pub pitch: f32,
    pub roll: f32,
    /// Share of a vertical jolt that reaches the body.
    pub heave: f32,
}

impl SuspensionSpec {
    pub fn of(kind: VehicleKind) -> Self {
        let s = |frequency, damping, pitch, roll, heave| Self { frequency, damping, pitch, roll, heave };
        match kind {
            // Two-wheelers lean by themselves, their forks only dive.
            VehicleKind::Scooter125cc => s(11.0, 0.42, 0.0050, 0.0, 0.5),
            VehicleKind::YouBike => s(16.0, 0.6, 0.0020, 0.0, 0.7),
            VehicleKind::SedanTaxi | VehicleKind::PrivateCar => s(8.5, 0.38, 0.0042, 0.0050, 0.35),
            VehicleKind::Truck => s(7.5, 0.35, 0.0040, 0.0065, 0.45),
            VehicleKind::CityBus => s(6.0, 0.4, 0.0035, 0.0070, 0.3),
        }
    }
}

/// Deflection of the body: `pitch` up at the front, `roll` to the right (radians), `heave` upwards (meters).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Suspension {
    pub pitch: f32,
    pub roll: f32,
    pub heave: f32,
    velocity: [f32; 3],
}

const MAX_TILT: f32 = 0.09;
const MAX_HEAVE_M: f32 = 0.09;

impl Suspension {
    /// `accel` forwards and `lateral` to the left in m/s².
    pub fn step(&mut self, spec: &SuspensionSpec, dt_s: f32, accel: f32, lateral: f32) {
        // Small steps keep the spring stable at any frame rate.
        let n = (dt_s * 120.0).ceil().clamp(1.0, 24.0);
        let h = (dt_s / n).min(1.0 / 60.0);
        let want = [(accel * spec.pitch).clamp(-MAX_TILT, MAX_TILT), (lateral * spec.roll).clamp(-MAX_TILT, MAX_TILT), 0.0];
        for _ in 0..n as usize {
            for (k, (x, limit)) in [(&mut self.pitch, MAX_TILT), (&mut self.roll, MAX_TILT), (&mut self.heave, MAX_HEAVE_M)].into_iter().enumerate() {
                let v = &mut self.velocity[k];
                *v += (spec.frequency * spec.frequency * (want[k] - *x) - 2.0 * spec.damping * spec.frequency * *v) * h;
                *x += *v * h;
                if x.abs() > limit {
                    *x = x.clamp(-limit, limit);
                    *v = 0.0;
                }
            }
        }
    }

    /// Bridge joint, kerb or pothole: `up` is the vertical speed the wheels were given, m/s.
    pub fn jolt(&mut self, spec: &SuspensionSpec, up: f32) {
        self.velocity[2] += (up * spec.heave).clamp(-0.8, 0.8);
        self.velocity[0] += (up * spec.heave * 0.4).clamp(-0.4, 0.4);
    }

    /// Collision that took `lost_mps` of speed; the front dives and the body rocks.
    pub fn impact(&mut self, lost_mps: f32) {
        let k = (lost_mps / 10.0).clamp(-1.0, 1.0);
        self.velocity[0] -= 1.1 * k;
        self.velocity[1] += 0.5 * k;
        self.velocity[2] += 0.5 * k.abs();
    }

    pub fn at_rest(&self) -> bool {
        let still = |v: f32| v.abs() < 1e-4;
        still(self.pitch) && still(self.roll) && still(self.heave) && self.velocity.iter().all(|v| v.abs() < 1e-3)
    }
}

/// Moves a walking velocity towards the wanted one; stopping is quicker than starting.
pub fn walk_velocity(now: [f32; 2], want: [f32; 2], dt_s: f32) -> [f32; 2] {
    let size = |v: [f32; 2]| v[0].hypot(v[1]);
    let d = [want[0] - now[0], want[1] - now[1]];
    let gap = size(d);
    // About a fifth of a second to any pace, a little less to a stop.
    let rate = if size(want) < size(now) { size(now).max(6.0) / 0.16 } else { size(want).max(2.0) / 0.22 };
    let step = rate * dt_s;
    if gap <= step || gap < 1e-4 {
        return want;
    }
    [now[0] + d[0] / gap * step, now[1] + d[1] / gap * step]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn braking_dives_and_the_spring_comes_to_rest() {
        let spec = SuspensionSpec::of(VehicleKind::SedanTaxi);
        for dt in [1.0 / 144.0, 1.0 / 30.0, 0.1] {
            let mut s = Suspension::default();
            let mut lowest = 0.0f32;
            for _ in 0..(1.5 / dt) as usize {
                s.step(&spec, dt, -8.0, 0.0);
                lowest = lowest.min(s.pitch);
            }
            assert!((-MAX_TILT..-0.03).contains(&lowest), "{dt}: {lowest}");
            assert!((s.pitch + 8.0 * spec.pitch).abs() < 0.01);
            for _ in 0..(6.0 / dt) as usize {
                s.step(&spec, dt, 0.0, 0.0);
            }
            assert!(s.at_rest(), "{dt}: {s:?}");
        }
    }

    #[test]
    fn cars_roll_outwards_and_two_wheelers_do_not() {
        let turn = |kind| {
            let mut s = Suspension::default();
            for _ in 0..120 {
                s.step(&SuspensionSpec::of(kind), 1.0 / 60.0, 0.0, 4.0);
            }
            s.roll
        };
        // Acceleration to the left tips the body to the right.
        assert!(turn(VehicleKind::PrivateCar) > 0.01 && turn(VehicleKind::Scooter125cc) == 0.0);
    }

    #[test]
    fn jolts_and_impacts_stay_within_limits() {
        let spec = SuspensionSpec::of(VehicleKind::Scooter125cc);
        let mut s = Suspension::default();
        s.jolt(&spec, 50.0);
        s.impact(40.0);
        for _ in 0..600 {
            s.step(&spec, 0.01, 0.0, 0.0);
            assert!(s.pitch.abs() <= MAX_TILT && s.heave.abs() <= MAX_HEAVE_M);
        }
        assert!(s.at_rest());
    }

    #[test]
    fn walking_starts_and_stops_within_a_quarter_second() {
        let mut v = [0.0; 2];
        v = walk_velocity(v, [6.0, 0.0], 0.05);
        assert!(v[0] > 0.5 && v[0] < 3.0);
        for _ in 0..5 {
            v = walk_velocity(v, [6.0, 0.0], 0.05);
        }
        assert_eq!(v, [6.0, 0.0]);
        for _ in 0..4 {
            v = walk_velocity(v, [0.0; 2], 0.05);
        }
        assert_eq!(v, [0.0; 2]);
    }
}
