//! What the lamps of a signalised junction show: vehicle heads with a yellow phase, pedestrian heads with a
//! countdown, and the offsets between junctions that let platoons ride a green wave (綠波).
//!
//! Renderer, drivers and pedestrians all ask this module, so that nobody acts on a light nobody sees.

use crate::road_graph::{RoadGraph, SignalPhaseState};

/// Junctions share one of these offsets, evenly spread over the cycle.
pub const OFFSET_GROUPS: u8 = 15;
/// Speed of the green wave towards north and east.
pub const WAVE_SPEED_MPS: f64 = 11.0;
const REFERENCE_CYCLE_S: f64 = crate::world_tile::SIGNAL_CYCLE_S as f64;
/// The green man blinks for this long before the light changes.
pub const WALK_FLASH_S: f64 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lamp {
    Green,
    Yellow,
    Red,
}

/// Lamps for traffic and people moving along one axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Head {
    pub vehicles: Lamp,
    /// Seconds left to walk; 0 while the red man is lit.
    pub walk_s: f64,
}

/// Offset group of a junction at a world position (`[east, north]`).
pub fn offset_group(pos: [f64; 2]) -> u8 {
    let step = REFERENCE_CYCLE_S / f64::from(OFFSET_GROUPS);
    // A platoon arrives later the farther north or east the junction lies.
    let late = (pos[0] + pos[1]) / WAVE_SPEED_MPS / step;
    (-late.floor()).rem_euclid(f64::from(OFFSET_GROUPS)) as u8 % OFFSET_GROUPS
}

/// Time shift of an offset group for lights with the given cycle.
pub fn offset_s(cycle_s: f32, group: u8) -> f64 {
    f64::from(cycle_s) * f64::from(group % OFFSET_GROUPS) / f64::from(OFFSET_GROUPS)
}

/// Phase of a junction including its offset.
pub fn phase(cycle_s: f32, group: u8, time_s: f64) -> SignalPhaseState {
    RoadGraph::signal_phase_at(cycle_s, time_s + offset_s(cycle_s, group))
}

/// Heads for movement along north-south (`[0]`) and east-west (`[1]`).
pub fn heads(cycle_s: f32, group: u8, time_s: f64) -> [Head; 2] {
    use SignalPhaseState as P;
    let now = phase(cycle_s, group, time_s);
    let c = f64::from(cycle_s);
    let t = if c > 0.0 { (time_s + offset_s(cycle_s, group)).rem_euclid(c) } else { 0.0 };
    [(P::GreenNs, P::YellowNs, 0.0), (P::GreenEw, P::YellowEw, c * 0.5)].map(|(green, yellow, start)| {
        let vehicles = if now == green {
            Lamp::Green
        } else if now == yellow {
            Lamp::Yellow
        } else {
            Lamp::Red
        };
        let walk_s = if vehicles == Lamp::Green { (green_s(cycle_s) - (t - start)).max(0.0) } else { 0.0 };
        Head { vehicles, walk_s }
    })
}

/// Length of a green phase.
fn green_s(cycle_s: f32) -> f64 {
    let c = f64::from(cycle_s);
    c * 0.5 - (c * 0.06).clamp(2.5, 4.0)
}

/// Axis of a direction `[east, north]`: 0 north-south, 1 east-west.
pub fn axis_of(dir: [f64; 2]) -> usize {
    usize::from(dir[1].abs() <= dir[0].abs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_tile::SIGNAL_CYCLE_S;

    #[test]
    fn yellow_follows_green_and_the_axes_never_share_a_green() {
        for group in 0..OFFSET_GROUPS {
            let mut last = heads(SIGNAL_CYCLE_S, group, 0.0);
            let mut yellow = [0, 0];
            for i in 1..=900 {
                let now = heads(SIGNAL_CYCLE_S, group, f64::from(i) * 0.1);
                for a in 0..2 {
                    match (last[a].vehicles, now[a].vehicles) {
                        (Lamp::Green, Lamp::Red) | (Lamp::Red, Lamp::Yellow) | (Lamp::Yellow, Lamp::Green) => panic!("wrong order"),
                        _ => {}
                    }
                    yellow[a] += usize::from(now[a].vehicles == Lamp::Yellow);
                }
                assert!(now[0].vehicles == Lamp::Red || now[1].vehicles == Lamp::Red);
                last = now;
            }
            assert!(yellow.iter().all(|y| (38..=42).contains(y)), "{yellow:?}");
        }
    }

    #[test]
    fn the_countdown_ends_with_the_green_light() {
        let mut before = heads(SIGNAL_CYCLE_S, 4, 0.0);
        for i in 1..1_800 {
            let now = heads(SIGNAL_CYCLE_S, 4, f64::from(i) * 0.05);
            for a in 0..2 {
                assert_eq!(now[a].walk_s > 0.0, now[a].vehicles == Lamp::Green);
                if before[a].walk_s > 0.0 && now[a].walk_s > 0.0 {
                    assert!((before[a].walk_s - now[a].walk_s - 0.05).abs() < 1e-6);
                } else if before[a].walk_s > 0.0 {
                    assert!(before[a].walk_s < 0.06);
                }
            }
            before = now;
        }
    }

    #[test]
    fn a_platoon_at_wave_speed_meets_green_at_every_junction() {
        // Junctions every 180 m along an avenue, reached by a car from the middle of a platoon: offsets come in
        // steps of a few seconds, so its first and last cars may miss the light.
        for (dir, axis) in [([0.0, 1.0], 0), ([1.0, 0.0], 1)] {
            let start = [161_000.0, 280_000.0];
            let begin = (0..900).map(f64::from).map(|t| t * 0.1).find(|t| {
                (12.0..30.0).contains(&heads(SIGNAL_CYCLE_S, offset_group(start), *t)[axis].walk_s)
            });
            let begin = begin.expect("green once per cycle");
            for k in 0..12 {
                let d = f64::from(k) * 180.0;
                let at = [start[0] + dir[0] * d, start[1] + dir[1] * d];
                let head = heads(SIGNAL_CYCLE_S, offset_group(at), begin + d / WAVE_SPEED_MPS)[axis];
                assert_eq!(head.vehicles, Lamp::Green, "junction {k} along {dir:?}");
            }
        }
    }

    #[test]
    fn offsets_spread_over_all_groups() {
        let seen: std::collections::HashSet<u8> = (0..200).map(|i| offset_group([f64::from(i) * 40.0, -500.0])).collect();
        assert_eq!(seen.len(), usize::from(OFFSET_GROUPS));
        assert!(seen.iter().all(|g| *g < OFFSET_GROUPS));
    }
}
