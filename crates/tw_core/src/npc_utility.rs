//! Utility AI daily scheduler (commuting, waiting for transit, buying bento, opening umbrellas).
//!
//! Pure headless implementation with zero rendering, windowing, or audio dependencies.

use crate::contracts::{WeatherState, SECONDS_PER_DAY};
use crate::pcg_interior::SplitMix64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NpcActivity {
    AtHome,
    CommutingToStop,
    WaitingForTransit,
    RidingTransit,
    WorkingOrStudying,
    BuyingBento,
    ReturningHome,
}

#[derive(Debug, Clone)]
pub struct NpcAgent {
    pub id: usize,
    pub activity: NpcActivity,
    pub position: [f64; 2],
    pub umbrella_open: bool,
    pub prefers_arcade: bool,
    pub commute_depart_s: f64,
    pub lunch_s: f64,
    pub return_depart_s: f64,
    pub state_timer_s: f64,
    pub visited_transit: bool,
    pub visited_activity: bool,
    pub saw_rain_umbrella: bool,
    pub completed_cycle_today: bool,
}

/// Headless Utility AI simulation managing 200+ synchronized NPCs.
#[derive(Debug, Clone)]
pub struct NpcUtilitySim {
    pub npcs: Vec<NpcAgent>,
    pub completed_full_day_cycles: u64,
    pub umbrellas_opened_in_rain: u64,
}

impl NpcUtilitySim {
    pub fn new(count: usize, seed: u64) -> Self {
        let mut rng = SplitMix64::new(seed);
        let mut npcs = Vec::with_capacity(count);
        for id in 0..count {
            let x = 260.0 + rng.next_f32() as f64 * 900.0;
            let y = 260.0 + rng.next_f32() as f64 * 900.0;
            npcs.push(NpcAgent {
                id,
                activity: NpcActivity::AtHome,
                position: [x, y],
                umbrella_open: false,
                prefers_arcade: false,
                commute_depart_s: 7.0 * 3600.0 + rng.next_f32() as f64 * 3600.0,
                lunch_s: 12.0 * 3600.0 + rng.next_f32() as f64 * 2400.0,
                return_depart_s: 17.5 * 3600.0 + rng.next_f32() as f64 * 5400.0,
                state_timer_s: 0.0,
                visited_transit: false,
                visited_activity: false,
                saw_rain_umbrella: false,
                completed_cycle_today: false,
            });
        }
        Self {
            npcs,
            completed_full_day_cycles: 0,
            umbrellas_opened_in_rain: 0,
        }
    }

    /// Advance all NPC daily schedules and weather reactions.
    pub fn step(&mut self, dt_s: f64, world_time_s: f64, weather: WeatherState) {
        let t = world_time_s.rem_euclid(SECONDS_PER_DAY);
        let raining = weather != WeatherState::Sunny;

        for npc in &mut self.npcs {
            // Weather utility: open umbrella and prefer arcade (騎樓) when raining
            if raining {
                npc.prefers_arcade = true;
                npc.umbrella_open = true;
                if !npc.saw_rain_umbrella {
                    npc.saw_rain_umbrella = true;
                    self.umbrellas_opened_in_rain += 1;
                }
            } else {
                npc.prefers_arcade = false;
                npc.umbrella_open = false;
            }

            npc.state_timer_s = (npc.state_timer_s - dt_s).max(0.0);

            match npc.activity {
                NpcActivity::AtHome => {
                    if !npc.completed_cycle_today && t >= npc.commute_depart_s && t < npc.return_depart_s {
                        npc.activity = NpcActivity::CommutingToStop;
                        npc.state_timer_s = 180.0;
                    }
                }
                NpcActivity::CommutingToStop => {
                    npc.position[0] += 0.35 * dt_s;
                    if npc.state_timer_s <= 0.0 {
                        npc.activity = NpcActivity::WaitingForTransit;
                        npc.state_timer_s = 120.0;
                    }
                }
                NpcActivity::WaitingForTransit => {
                    if npc.state_timer_s <= 0.0 {
                        npc.activity = NpcActivity::RidingTransit;
                        npc.visited_transit = true;
                        npc.state_timer_s = 300.0;
                    }
                }
                NpcActivity::RidingTransit => {
                    npc.position[1] += 0.8 * dt_s;
                    if npc.state_timer_s <= 0.0 {
                        npc.activity = NpcActivity::WorkingOrStudying;
                        npc.visited_activity = true;
                    }
                }
                NpcActivity::WorkingOrStudying => {
                    if t >= npc.lunch_s && t < npc.lunch_s + 1800.0 {
                        npc.activity = NpcActivity::BuyingBento;
                        npc.state_timer_s = 600.0;
                    } else if t >= npc.return_depart_s {
                        npc.activity = NpcActivity::ReturningHome;
                        npc.state_timer_s = 360.0;
                    }
                }
                NpcActivity::BuyingBento => {
                    if npc.state_timer_s <= 0.0 {
                        npc.activity = NpcActivity::WorkingOrStudying;
                    }
                }
                NpcActivity::ReturningHome => {
                    npc.position[0] -= 0.25 * dt_s;
                    npc.position[1] -= 0.45 * dt_s;
                    if npc.state_timer_s <= 0.0 {
                        npc.activity = NpcActivity::AtHome;
                        if npc.visited_transit && npc.visited_activity && !npc.completed_cycle_today {
                            npc.completed_cycle_today = true;
                            self.completed_full_day_cycles += 1;
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::{TileV1, TransitV1};
    use crate::road_graph::RoadGraph;
    use crate::traffic_ai::TrafficSimulator;
    use crate::transit_sim::TransitSimulator;
    use std::path::PathBuf;

    fn load_world() -> (RoadGraph, TransitV1) {
        let baked_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("assets")
            .join("baked_tiles");
        let mut tiles = Vec::new();
        for entry in std::fs::read_dir(&baked_dir).unwrap() {
            let path = entry.unwrap().path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with("tile_") && name.ends_with(".json") {
                let raw = std::fs::read_to_string(&path).unwrap();
                let tile: TileV1 = serde_json::from_str(&raw).unwrap();
                tiles.push(tile);
            }
        }
        let transit_raw = std::fs::read_to_string(baked_dir.join("transit.json")).unwrap();
        let transit: TransitV1 = serde_json::from_str(&transit_raw).unwrap();
        (RoadGraph::from_tiles(&tiles), transit)
    }

    #[test]
    fn simulate_24_hours_gongguan_ecosystem() {
        let (graph, transit_contract) = load_world();

        // Gate 1: Zero illegal parking when tw_chaos = 0.0
        let mut clean_traffic = TrafficSimulator::new(&graph, 30, 42);
        for step in 0..600 {
            clean_traffic.step(&graph, 2.0, step as f64 * 2.0, 0.0);
        }
        assert_eq!(
            clean_traffic.total_illegal_parking_events, 0,
            "tw_chaos=0.0 must never trigger illegal parking"
        );

        // Gate 2: Full 24-hour ecosystem with tw_chaos = 1.0, 200 NPCs, afternoon thunderstorm
        let mut transit = TransitSimulator::from_contract(&transit_contract);
        let mut traffic = TrafficSimulator::new(&graph, 60, 2026);
        let mut npcs = NpcUtilitySim::new(200, 1337);

        let dt = 2.0;
        let total_steps = (SECONDS_PER_DAY / dt) as usize;
        for i in 0..total_steps {
            let t = i as f64 * dt;
            let hour = t / 3600.0;
            let weather = if (14.0..=16.0).contains(&hour) {
                WeatherState::AfternoonThunderstorm
            } else {
                WeatherState::Sunny
            };
            transit.step(dt, t, 1.0);
            traffic.step(&graph, dt, t, 1.0);
            npcs.step(dt, t, weather);
        }

        assert!(
            transit.total_bus_arrivals > 100,
            "expected > 100 bus arrivals in 24h, got {}",
            transit.total_bus_arrivals
        );
        assert!(
            transit.on_time_rate() >= 0.85,
            "bus on-time rate {:.2}% below 85%",
            transit.on_time_rate() * 100.0
        );
        assert!(
            transit.mrt_train_arrivals > 100,
            "expected > 100 MRT arrivals, got {}",
            transit.mrt_train_arrivals
        );
        assert!(
            traffic.max_wait_s < 240.0,
            "possible intersection deadlock: max_wait_s = {:.1}s",
            traffic.max_wait_s
        );
        assert!(
            traffic.total_illegal_parking_events > 0,
            "tw_chaos=1.0 must trigger illegal parking events"
        );
        assert!(
            traffic.successful_detours > 0,
            "trailing vehicles must detour around illegal parking"
        );
        assert!(
            npcs.umbrellas_opened_in_rain >= 150,
            "expected >= 150 NPCs to open umbrellas in thunderstorm, got {}",
            npcs.umbrellas_opened_in_rain
        );
        assert!(
            npcs.completed_full_day_cycles >= 150,
            "expected >= 150 NPCs to finish full day cycle, got {}",
            npcs.completed_full_day_cycles
        );
    }

    #[test]
    fn npcs_toggle_umbrellas_and_arcade_preference_with_weather() {
        let mut sim = NpcUtilitySim::new(10, 99);
        sim.step(1.0, 9.0 * 3600.0, WeatherState::Sunny);
        assert!(sim.npcs.iter().all(|n| !n.umbrella_open && !n.prefers_arcade));

        sim.step(1.0, 9.0 * 3600.0 + 1.0, WeatherState::PlumRain);
        assert!(sim.npcs.iter().all(|n| n.umbrella_open && n.prefers_arcade));
        assert_eq!(sim.umbrellas_opened_in_rain, 10);

        sim.step(1.0, 9.0 * 3600.0 + 2.0, WeatherState::Sunny);
        assert!(sim.npcs.iter().all(|n| !n.umbrella_open && !n.prefers_arcade));
    }

    #[test]
    fn stress_test_500_npcs_and_120_vehicles() {
        let (graph, _) = load_world();
        let mut traffic = TrafficSimulator::new(&graph, 120, 4242);
        let mut npcs = NpcUtilitySim::new(500, 9001);

        for tick in 0..1000 {
            let t = 7.0 * 3600.0 + tick as f64;
            let weather = if (300..600).contains(&tick) {
                WeatherState::Typhoon
            } else {
                WeatherState::Sunny
            };
            traffic.step(&graph, 1.0, t, 0.8);
            npcs.step(1.0, t, weather);
        }

        let poses = traffic.vehicle_world_poses(&graph);
        assert_eq!(poses.len(), 120);
        assert!(poses.iter().all(|p| p.position[0].is_finite() && p.position[1].is_finite()));
        assert!(traffic.max_wait_s < 240.0);
        assert_eq!(npcs.umbrellas_opened_in_rain, 500);
    }
}
