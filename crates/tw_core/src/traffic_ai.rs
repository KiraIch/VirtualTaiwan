//! Dual-mode driving physics parameters and `tw_chaos` (0.0..=1.0) Taiwanese traffic AI.
//!
//! Pure headless implementation with zero rendering, windowing, or audio dependencies.

use crate::contracts::RoadClass;
use crate::crowd::cruise_at;
use crate::pcg_interior::SplitMix64;
use crate::road_graph::{RoadEdge, RoadGraph};
use crate::signals::{axis_of, heads, Lamp};

/// Dual-mode driving feel toggle (`Arcade` for casual sightseeing, `Simulation` for realism).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrivingMode {
    Arcade,
    Simulation,
}

impl DrivingMode {
    pub fn toggle(self) -> Self {
        match self {
            Self::Arcade => Self::Simulation,
            Self::Simulation => Self::Arcade,
        }
    }
}

/// Drivable vehicle categories in Virtual Taiwan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VehicleKind {
    Scooter125cc,
    SedanTaxi,
    CityBus,
    YouBike,
    PrivateCar,
    /// Small delivery truck (小貨車).
    Truck,
}

/// Physics parameters tailored per vehicle and driving mode.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VehiclePhysicsParams {
    pub max_speed_mps: f32,
    pub accel_mps2: f32,
    pub brake_mps2: f32,
    pub steer_rate_rad_s: f32,
    pub lateral_grip: f32,
    pub mass_kg: f32,
}

impl VehiclePhysicsParams {
    pub fn for_vehicle(kind: VehicleKind, mode: DrivingMode) -> Self {
        let sim_scale = match mode {
            DrivingMode::Arcade => 1.0,
            DrivingMode::Simulation => 0.78,
        };
        match kind {
            VehicleKind::Scooter125cc => Self {
                max_speed_mps: 20.0,
                accel_mps2: 4.2 * sim_scale,
                brake_mps2: 7.5 * sim_scale,
                steer_rate_rad_s: 2.6 * sim_scale,
                lateral_grip: 0.92 * sim_scale,
                mass_kg: 115.0,
            },
            VehicleKind::SedanTaxi => Self {
                max_speed_mps: 26.0,
                accel_mps2: 3.4 * sim_scale,
                brake_mps2: 8.2 * sim_scale,
                steer_rate_rad_s: 1.8 * sim_scale,
                lateral_grip: 0.95 * sim_scale,
                mass_kg: 1350.0,
            },
            VehicleKind::PrivateCar => Self {
                max_speed_mps: 38.0,
                accel_mps2: 4.4 * sim_scale,
                brake_mps2: 8.6 * sim_scale,
                steer_rate_rad_s: 1.8 * sim_scale,
                lateral_grip: 0.96 * sim_scale,
                mass_kg: 1450.0,
            },
            VehicleKind::Truck => Self {
                max_speed_mps: 25.0,
                accel_mps2: 2.2 * sim_scale,
                brake_mps2: 6.2 * sim_scale,
                steer_rate_rad_s: 1.4 * sim_scale,
                lateral_grip: 0.88 * sim_scale,
                mass_kg: 3500.0,
            },
            VehicleKind::CityBus => Self {
                max_speed_mps: 16.5,
                accel_mps2: 1.8 * sim_scale,
                brake_mps2: 5.5 * sim_scale,
                steer_rate_rad_s: 1.1 * sim_scale,
                lateral_grip: 0.85 * sim_scale,
                mass_kg: 11_500.0,
            },
            VehicleKind::YouBike => Self {
                max_speed_mps: 7.5,
                accel_mps2: 2.2 * sim_scale,
                brake_mps2: 5.0 * sim_scale,
                steer_rate_rad_s: 2.9 * sim_scale,
                lateral_grip: 0.88 * sim_scale,
                mass_kg: 18.0,
            },
        }
    }
}

/// Active red-line illegal parking event triggered when `tw_chaos > 0`.
#[derive(Debug, Clone)]
pub struct IllegalParkingEvent {
    pub edge_id: usize,
    pub position_m: f64,
    pub remaining_s: f64,
}

/// Interpolated world-space vehicle pose ready for rendering (`[east_m, north_m]`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VehicleWorldPose {
    pub id: usize,
    pub kind: VehicleKind,
    pub position: [f64; 2],
    pub heading_rad: f32,
    pub detouring: bool,
    pub lane_splitting: bool,
    /// Roadway height interpolated between the edge ends.
    pub z: f32,
    /// `z` is authoritative (deck, ramp, tunnel); otherwise the vehicle follows the ground.
    pub graded: bool,
    pub speed_mps: f32,
    /// Stop lamps are lit.
    pub braking: bool,
    /// Turn signal that is on.
    pub signal: Option<Side>,
    /// On an emergency run.
    pub siren: bool,
    /// Knock-fly ballistic offset `[east, north, up]` (m) and tumble spin (rad).
    pub launch_off: [f32; 3],
    pub launch_spin: f32,
    pub burning: bool,
    pub exploded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// The police car and the ambulance among the private cars.
pub fn is_emergency_unit(kind: VehicleKind, id: usize) -> bool {
    kind == VehicleKind::PrivateCar && matches!(id % 12, 7 | 10)
}

/// Interpolated world-space pose for an active red-line illegal parking hazard.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParkingHazardPose {
    pub position: [f64; 2],
    pub heading_rad: f32,
}

#[derive(Debug, Clone)]
pub struct TrafficVehicle {
    pub id: usize,
    pub kind: VehicleKind,
    pub edge_id: usize,
    pub progress_m: f64,
    pub wait_time_s: f64,
    pub detouring: bool,
    pub lane_splitting: bool,
    pub speed_mps: f64,
    /// How long somebody has been standing in front of the vehicle.
    pub blocked_s: f64,
    /// Remaining time of an evasive manoeuvre around that person.
    pub bypass_s: f64,
    /// How much longer the stop lamps stay lit.
    pub brake_s: f64,
    pub signal: Option<Side>,
    /// How long the driver has been signalling to pull out.
    pub pull_out_s: f64,
    /// Road chosen for the junction ahead.
    pub next_edge: Option<usize>,
    /// Remaining time of an emergency run.
    pub siren_s: f64,
    /// Remaining time at the kerb to let an emergency vehicle pass.
    pub make_way_s: f64,
    pub damage: f32,
    pub burning_s: f32,
    pub exploded: bool,
    pub launch_vel: [f32; 3],
    pub launch_off: [f32; 3],
    pub launch_spin: f32,
}

/// Headless traffic simulator executing AI vehicles on `RoadGraph`.
#[derive(Debug, Clone)]
pub struct TrafficSimulator {
    pub vehicles: Vec<TrafficVehicle>,
    pub illegal_parkings: Vec<IllegalParkingEvent>,
    pub total_illegal_parking_events: u64,
    pub successful_detours: u64,
    pub scooter_lane_splits: u64,
    pub bus_pull_in_events: u64,
    pub completed_edge_trips: u64,
    pub max_wait_s: f64,
    /// People and the player's vehicle; drivers stop for them. Refreshed by the client before each step.
    pub blockers: Vec<Blocker>,
    pending_explosions: Vec<[f64; 3]>,
    rng: SplitMix64,
    parking_cooldown_s: f64,
    siren_cooldown_s: f64,
}

/// Something on or beside the road that must not be run over.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Blocker {
    pub pos: [f64; 2],
    pub radius_m: f64,
    /// Barrier of a level crossing: nobody drives around it.
    pub gate: bool,
}

/// Drivers steer around somebody who keeps standing in their lane for this long.
const PATIENCE_S: f64 = 9.0;
/// Time to get past them.
const BYPASS_S: f64 = 5.0;
/// Vehicles stop this far before the center of a junction.
const STOP_LINE_M: f64 = 6.0;
/// Comfortable and hardest deceleration in front of a light.
const COMFORT_BRAKE_MPS2: f64 = 2.5;
const HARD_BRAKE_MPS2: f64 = 5.0;
/// Stop lamps go out this long after the pedal is released.
const LAMP_HOLD_S: f64 = 0.4;
/// Drivers signal at least this long before they pull out, and give up waiting for a gap after a while.
const SIGNAL_S: f64 = 1.0;
const PULL_OUT_S: f64 = 4.0;
/// Distance to a junction at which the way is chosen and signalled.
const TURN_NOTICE_M: f64 = 38.0;
/// Emergency vehicles are noticed this far behind.
const SIREN_REACH_M: f64 = 60.0;
const SIREN_RUN_S: f64 = 70.0;

/// Another vehicle beside or shortly behind that would be cut off by pulling out to the left.
fn left_is_taken(me: &VehicleWorldPose, others: &[VehicleWorldPose]) -> bool {
    let (sin, cos) = f64::from(me.heading_rad).sin_cos();
    others.iter().any(|o| {
        let d = [o.position[0] - me.position[0], o.position[1] - me.position[1]];
        let (ahead, right) = (d[0] * sin + d[1] * cos, d[0] * cos - d[1] * sin);
        let closing = f64::from((o.speed_mps - me.speed_mps).max(0.0));
        o.id != me.id && (o.heading_rad - me.heading_rad).cos() > 0.6 && (o.z - me.z).abs() < 3.0 && (-4.2..-0.9).contains(&right) && ahead < 4.0 && ahead > -(6.0 + closing * 2.5)
    })
}

/// Direction of the turn from one edge into another; nothing for going straight on.
fn turn_side(graph: &RoadGraph, from: usize, to: usize) -> Option<Side> {
    let dir = |e: &RoadEdge| {
        let (a, b) = (graph.nodes[e.from].position, graph.nodes[e.to].position);
        [(b[0] - a[0]) / e.length_m.max(1e-6), (b[1] - a[1]) / e.length_m.max(1e-6)]
    };
    let (a, b) = (dir(&graph.edges[from]), dir(&graph.edges[to]));
    let cross = a[0] * b[1] - a[1] * b[0];
    (cross.abs() > 0.45 || a[0] * b[0] + a[1] * b[1] < 0.0).then_some(if cross > 0.0 { Side::Left } else { Side::Right })
}

/// Way to take at the end of an edge; `None` where the road leaves the simulated area.
fn onward(graph: &RoadGraph, rng: &mut SplitMix64, edge_id: usize) -> Option<usize> {
    let edge = &graph.edges[edge_id];
    let outgoing = &graph.outgoing[edge.to];
    let ways = || outgoing.iter().copied().filter(|e| graph.edges[*e].to != edge.from);
    let count = ways().count();
    if count == 0 {
        return outgoing.first().copied();
    }
    // Mostly keep to the current street; never turn back while another way is open.
    let straight = ways().find(|e| !edge.name.is_empty() && graph.edges[*e].name == edge.name);
    let turn = ways().nth(rng.gen_range_usize(count));
    match straight {
        Some(s) if rng.next_f32() < 0.7 => Some(s),
        _ => turn,
    }
}

/// Free distance ahead of a vehicle's front bumper until the closest blocker or vehicle in its path.
fn room_ahead(me: &VehicleWorldPose, id: usize, others: &[VehicleWorldPose], blockers: &[Blocker]) -> (f64, bool) {
    let (sin, cos) = f64::from(me.heading_rad).sin_cos();
    let (half_len, half_width) = (vehicle_length(me.kind) * 0.5, vehicle_width(me.kind) * 0.5);
    let look = 8.0 + f64::from(me.speed_mps).powi(2) / 6.0;
    let gap = |p: [f64; 2], along: f64, aside: f64| {
        let d = [p[0] - me.position[0], p[1] - me.position[1]];
        let (u, v) = (d[0] * sin + d[1] * cos, (d[0] * cos - d[1] * sin).abs());
        (u > 0.0 && u < half_len + along + look && v < half_width + aside).then_some(u - half_len - along)
    };
    let mut best = (f64::MAX, false);
    for b in blockers {
        if let Some(g) = gap(b.pos, b.radius_m, b.radius_m + 0.35) {
            if g < best.0 {
                best = (g, !b.gate);
            }
        }
    }
    for o in others {
        // Cross traffic is regulated by signals; following applies to vehicles going the same way.
        if o.id == id || (o.heading_rad - me.heading_rad).cos() < 0.6 || (o.z - me.z).abs() > 3.0 {
            continue;
        }
        if let Some(g) = gap(o.position, vehicle_length(o.kind) * 0.5, vehicle_width(o.kind) * 0.5) {
            // Two vehicles side by side do not wait for each other.
            if g > -half_len && g < best.0 {
                best = (g, false);
            }
        }
    }
    best
}

impl TrafficSimulator {
    /// Compute world-space poses for all simulated AI vehicles with right-hand lane & detour offsets.
    pub fn vehicle_world_poses(&self, graph: &RoadGraph) -> Vec<VehicleWorldPose> {
        let mut out = Vec::with_capacity(self.vehicles.len());
        for v in &self.vehicles {
            let Some(edge) = graph.edges.get(v.edge_id) else {
                continue;
            };
            let a = graph.nodes[edge.from].position;
            let b = graph.nodes[edge.to].position;
            let len = edge.length_m.max(1e-6);
            let t = (v.progress_m / len).clamp(0.0, 1.0);
            let dir_x = (b[0] - a[0]) / len;
            let dir_y = (b[1] - a[1]) / len;
            // Right-hand side perpendicular vector in (east, north) plane
            let right_x = dir_y;
            let right_y = -dir_x;
            let lane_offset = lane_center(edge, v.kind, v.id)
                + if v.make_way_s > 0.0 {
                    1.0
                } else {
                    0.0
                }
                - if v.detouring {
                    2.4
                } else if v.lane_splitting {
                    1.1
                } else {
                    0.0
                };
            out.push(VehicleWorldPose {
                id: v.id,
                kind: v.kind,
                position: [
                    a[0] + (b[0] - a[0]) * t + right_x * lane_offset,
                    a[1] + (b[1] - a[1]) * t + right_y * lane_offset,
                ],
                heading_rad: dir_x.atan2(dir_y) as f32,
                detouring: v.detouring,
                lane_splitting: v.lane_splitting,
                z: edge.z[0] + (edge.z[1] - edge.z[0]) * t as f32,
                graded: edge.graded,
                speed_mps: v.speed_mps as f32,
                braking: v.brake_s > 0.0,
                signal: v.signal,
                siren: v.siren_s > 0.0,
                launch_off: v.launch_off,
                launch_spin: v.launch_spin,
                burning: v.burning_s > 0.0,
                exploded: v.exploded,
            });
        }
        out
    }

    /// Drain world positions `[east, north, z]` of vehicles that exploded since the last call.
    pub fn take_explosions(&mut self) -> Vec<[f64; 3]> {
        std::mem::take(&mut self.pending_explosions)
    }

    /// Briefly halt an AI vehicle and light its brake lamps after a player collision.
    pub fn bump_vehicle(&mut self, id: usize) {
        if let Some(v) = self.vehicles.iter_mut().find(|v| v.id == id) {
            v.speed_mps = 0.0;
            v.brake_s = 1.8;
            v.blocked_s = 0.0;
        }
    }

    /// Damage, knock-fly, ignite, or detonate an AI vehicle after an impact.
    /// Light bumps cause minor scrapes only; repeated or high-speed crashes ignite and explode.
    pub fn hit_vehicle(&mut self, graph: &RoadGraph, id: usize, dir: [f32; 2], impact_speed_mps: f32) {
        let len = dir[0].hypot(dir[1]).max(1e-4);
        let (ux, uy) = (dir[0] / len, dir[1] / len);
        let Some(pos) = self.vehicle_world_poses(graph).into_iter().find(|p| p.id == id) else {
            return;
        };
        let Some(v) = self.vehicles.iter_mut().find(|v| v.id == id) else {
            return;
        };
        v.speed_mps = 0.0;
        v.brake_s = 2.0;
        v.blocked_s = 0.0;
        if impact_speed_mps < 7.5 {
            v.damage = (v.damage + (impact_speed_mps / 100.0).clamp(0.02, 0.07)).min(1.5);
            return;
        }
        v.damage = (v.damage + ((impact_speed_mps - 6.5) / 36.0).clamp(0.06, 0.38)).min(1.5);
        if impact_speed_mps > 9.5 {
            let push = (impact_speed_mps * 0.65).clamp(3.5, 13.0);
            v.launch_vel = [ux * push, uy * push, (impact_speed_mps * 0.38).clamp(2.4, 8.2)];
        }
        if !v.exploded && v.damage >= 1.15 {
            v.exploded = true;
            v.burning_s = 0.0;
            v.launch_vel[2] = v.launch_vel[2].max(9.5);
            self.pending_explosions.push([pos.position[0], pos.position[1], f64::from(pos.z)]);
        } else if !v.exploded && v.damage >= 0.78 && v.burning_s <= 0.0 {
            v.burning_s = 5.5;
        }
    }

    /// Cool down and extinguish burning vehicles within `radius_m` of `center`.
    pub fn extinguish_near(&mut self, graph: &RoadGraph, center: [f64; 2], radius_m: f64) -> usize {
        let mut count = 0usize;
        let ids: Vec<usize> = self
            .vehicle_world_poses(graph)
            .into_iter()
            .filter(|p| p.burning && (p.position[0] - center[0]).hypot(p.position[1] - center[1]) < radius_m)
            .map(|p| p.id)
            .collect();
        for v in &mut self.vehicles {
            if ids.contains(&v.id) && v.burning_s > 0.0 {
                v.burning_s = 0.0;
                v.damage = v.damage.min(0.5);
                count += 1;
            }
        }
        count
    }

    /// Clear exploded vehicle wrecks within `radius_m` of `center` (called when a tow truck arrives).
    pub fn clear_wreck_near(&mut self, graph: &RoadGraph, center: [f64; 2], radius_m: f64) -> usize {
        let ids: Vec<usize> = self
            .vehicle_world_poses(graph)
            .into_iter()
            .filter(|p| p.exploded && (p.position[0] - center[0]).hypot(p.position[1] - center[1]) < radius_m)
            .map(|p| p.id)
            .collect();
        let before = self.vehicles.len();
        self.vehicles.retain(|v| !ids.contains(&v.id));
        before - self.vehicles.len()
    }

    /// Blast nearby AI vehicles from an explosion center (enabling chain reactions).
    pub fn blast(&mut self, graph: &RoadGraph, center: [f64; 2], radius_m: f64) {
        let poses = self.vehicle_world_poses(graph);
        let mut hits = Vec::new();
        for p in poses {
            let dx = p.position[0] - center[0];
            let dy = p.position[1] - center[1];
            let d = dx.hypot(dy);
            if d > 0.2 && d < radius_m {
                let falloff = (1.0 - d / radius_m) as f32;
                hits.push((p.id, [(dx / d) as f32, (dy / d) as f32], (14.0 * falloff).max(5.5)));
            }
        }
        for (id, dir, spd) in hits {
            self.hit_vehicle(graph, id, dir, spd);
        }
    }

    /// Compute curbside world-space poses for active red-line illegal parking hazards.
    pub fn illegal_parking_world_poses(&self, graph: &RoadGraph) -> Vec<ParkingHazardPose> {
        let mut out = Vec::with_capacity(self.illegal_parkings.len());
        for ev in &self.illegal_parkings {
            let Some(edge) = graph.edges.get(ev.edge_id) else {
                continue;
            };
            let a = graph.nodes[edge.from].position;
            let b = graph.nodes[edge.to].position;
            let len = edge.length_m.max(1e-6);
            let t = (ev.position_m / len).clamp(0.0, 1.0);
            let dir_x = (b[0] - a[0]) / len;
            let dir_y = (b[1] - a[1]) / len;
            let right_x = dir_y;
            let right_y = -dir_x;
            let curb_offset = (f64::from(edge.width_m) * 0.5 - 1.2).max(1.0);
            out.push(ParkingHazardPose {
                position: [
                    a[0] + (b[0] - a[0]) * t + right_x * curb_offset,
                    a[1] + (b[1] - a[1]) * t + right_y * curb_offset,
                ],
                heading_rad: dir_x.atan2(dir_y) as f32,
            });
        }
        out
    }

    pub fn new(graph: &RoadGraph, vehicle_count: usize, seed: u64) -> Self {
        let mut rng = SplitMix64::new(seed);
        let mut vehicles = Vec::with_capacity(vehicle_count);
        for id in 0..vehicle_count {
            vehicles.push(new_vehicle(graph, &mut rng, id));
        }

        Self {
            vehicles,
            illegal_parkings: Vec::new(),
            total_illegal_parking_events: 0,
            successful_detours: 0,
            scooter_lane_splits: 0,
            bus_pull_in_events: 0,
            completed_edge_trips: 0,
            max_wait_s: 0.0,
            blockers: Vec::new(),
            pending_explosions: Vec::new(),
            rng,
            parking_cooldown_s: 20.0,
            siren_cooldown_s: 45.0,
        }
    }

    /// Follows the time of day: vehicles join and leave only beyond `clear_m` of the viewer.
    pub fn populate(&mut self, graph: &RoadGraph, count: usize, viewer: [f64; 2], clear_m: f64) {
        if graph.edges.is_empty() {
            return;
        }
        let far = |v: &TrafficVehicle| {
            graph.edges.get(v.edge_id).is_none_or(|e| {
                let (a, b) = (graph.nodes[e.from].position, graph.nodes[e.to].position);
                let t = (v.progress_m / e.length_m.max(1e-6)).clamp(0.0, 1.0);
                (a[0] + (b[0] - a[0]) * t - viewer[0]).hypot(a[1] + (b[1] - a[1]) * t - viewer[1]) > clear_m
            })
        };
        let mut surplus = self.vehicles.len().saturating_sub(count);
        for i in (0..self.vehicles.len()).rev() {
            if surplus == 0 {
                break;
            }
            let v = &self.vehicles[i];
            if !is_emergency_unit(v.kind, v.id) && far(v) {
                self.vehicles.remove(i);
                surplus -= 1;
            }
        }
        let mut id = 0;
        while self.vehicles.len() < count {
            while self.vehicles.iter().any(|v| v.id == id) {
                id += 1;
            }
            let Some(v) = (0..12).map(|_| new_vehicle(graph, &mut self.rng, id)).find(|v| far(v)) else { return };
            self.vehicles.push(v);
        }
    }

    /// Move the simulation onto a rebuilt graph after tiles streamed in or out.
    ///
    /// Vehicles whose road still exists keep their exact place; the rest reappear elsewhere, but never
    /// within `clear_m` of `viewer` so nothing pops up in plain sight.
    pub fn rebind(&mut self, old: &RoadGraph, new: &RoadGraph, viewer: [f64; 2], clear_m: f64) {
        self.illegal_parkings.clear();
        if new.edges.is_empty() {
            self.vehicles.clear();
            return;
        }
        let kept = old.matching_edges(new);
        for v in &mut self.vehicles {
            v.next_edge = None;
            if let Some(id) = kept.get(v.edge_id).copied().flatten() {
                v.edge_id = id;
                continue;
            }
            for _ in 0..12 {
                let id = pick_edge(new, &mut self.rng, v.kind).unwrap_or_else(|| self.rng.gen_range_usize(new.edges.len()));
                v.edge_id = id;
                v.progress_m = f64::from(self.rng.next_f32()) * new.edges[id].length_m;
                v.detouring = false;
                v.wait_time_s = 0.0;
                let p = new.nodes[new.edges[id].from].position;
                if (p[0] - viewer[0]).hypot(p[1] - viewer[1]) > clear_m {
                    break;
                }
            }
        }
    }

    /// Advance vehicles, signal compliance, red-line illegal parking, and lateral detours.
    pub fn step(&mut self, graph: &RoadGraph, dt_s: f64, world_time_s: f64, tw_chaos: f32) {
        if graph.edges.is_empty() {
            return;
        }
        let chaos = tw_chaos.clamp(0.0, 1.0);

        // Decay existing illegal parking events
        for ev in &mut self.illegal_parkings {
            ev.remaining_s -= dt_s;
        }
        self.illegal_parkings.retain(|ev| ev.remaining_s > 0.0);

        // Trigger Taiwanese traffic events only when tw_chaos > 0
        if chaos > 0.0 {
            self.parking_cooldown_s -= dt_s;
            if self.parking_cooldown_s <= 0.0 {
                let roll = self.rng.next_f32();
                if roll < chaos && self.illegal_parkings.len() < 12 {
                    let edge_id = self.rng.gen_range_usize(graph.edges.len());
                    let edge_len = graph.edges[edge_id].length_m;
                    self.illegal_parkings.push(IllegalParkingEvent {
                        edge_id,
                        position_m: edge_len * (0.25 + self.rng.next_f32() as f64 * 0.5),
                        remaining_s: 35.0 + self.rng.next_f32() as f64 * 45.0,
                    });
                    self.total_illegal_parking_events += 1;
                }
                self.parking_cooldown_s = (180.0 / (0.3 + f64::from(chaos) * 2.0)).max(45.0);
            }
        }

        // Gap to the next vehicle in the same lane of the same edge.
        let mut order: Vec<(usize, usize, f64, usize)> = self
            .vehicles
            .iter()
            .enumerate()
            .map(|(i, v)| (v.edge_id, lane_index(&graph.edges[v.edge_id], v.kind, v.id), v.progress_m, i))
            .collect();
        order.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)).then(a.2.total_cmp(&b.2)));
        let mut gaps = vec![f64::MAX; self.vehicles.len()];
        for w in order.windows(2) {
            if (w[0].0, w[0].1) == (w[1].0, w[1].1) {
                let room = 0.5 * (vehicle_length(self.vehicles[w[0].3].kind) + vehicle_length(self.vehicles[w[1].3].kind));
                gaps[w[0].3] = w[1].2 - w[0].2 - room;
            }
        }

        // Now and then the police car or the ambulance is called out.
        self.siren_cooldown_s -= dt_s;
        if self.siren_cooldown_s <= 0.0 {
            self.siren_cooldown_s = 160.0 + f64::from(self.rng.next_f32()) * 200.0;
            let units: Vec<usize> = (0..self.vehicles.len()).filter(|i| is_emergency_unit(self.vehicles[*i].kind, self.vehicles[*i].id)).collect();
            if !units.is_empty() {
                let pick = units[self.rng.gen_range_usize(units.len())];
                self.vehicles[pick].siren_s = SIREN_RUN_S;
            }
        }

        // Looking around only makes sense for real-time steps.
        let mut blocked = vec![false; self.vehicles.len()];
        let mut boxed_in = vec![false; self.vehicles.len()];
        if dt_s < 1.0 {
            let poses = self.vehicle_world_poses(graph);
            for (i, me) in poses.iter().enumerate() {
                let (room, person) = room_ahead(me, me.id, &poses, &self.blockers);
                // Vehicles on an emergency run leave their lane, so only what is really in front of them counts.
                gaps[i] = if me.siren { room } else { gaps[i].min(room) };
                blocked[i] = person && room < 2.5;
                let v = &mut self.vehicles[i];
                if v.pull_out_s > 0.0 && !v.detouring {
                    boxed_in[i] = left_is_taken(me, &poses);
                }
                v.make_way_s = (v.make_way_s - dt_s).max(0.0);
            }
            for s in poses.iter().filter(|p| p.siren) {
                let (sin, cos) = f64::from(s.heading_rad).sin_cos();
                let mut passes = false;
                for (i, o) in poses.iter().enumerate().filter(|(_, o)| !o.siren && (o.heading_rad - s.heading_rad).cos() > 0.7 && (o.z - s.z).abs() < 3.0) {
                    let d = [o.position[0] - s.position[0], o.position[1] - s.position[1]];
                    let (ahead, right) = (d[0] * sin + d[1] * cos, d[0] * cos - d[1] * sin);
                    if (-4.0..SIREN_REACH_M).contains(&ahead) && right.abs() < 9.0 {
                        self.vehicles[i].make_way_s = 1.6;
                        // Until it is alongside, and then until it is past.
                        passes |= ahead < 26.0 && (-1.5..4.6).contains(&right);
                    }
                }
                if let Some(v) = self.vehicles.iter_mut().find(|v| v.id == s.id).filter(|_| passes) {
                    v.bypass_s = v.bypass_s.max(1.5);
                }
            }
        }

        let mut new_blasts: Vec<[f64; 3]> = Vec::new();
        for (vi, v) in self.vehicles.iter_mut().enumerate() {
            let edge = &graph.edges[v.edge_id];
            // Advance ballistic knock-fly physics even for burning/exploded vehicles.
            if v.launch_off[2] > 0.0 || v.launch_vel[2] > 0.0 || v.launch_vel[0].hypot(v.launch_vel[1]) > 0.1 {
                v.launch_off[0] = (v.launch_off[0] + v.launch_vel[0] * dt_s as f32).clamp(-24.0, 24.0);
                v.launch_off[1] = (v.launch_off[1] + v.launch_vel[1] * dt_s as f32).clamp(-24.0, 24.0);
                v.launch_off[2] += v.launch_vel[2] * dt_s as f32;
                v.launch_vel[2] -= 12.0 * dt_s as f32;
                if v.launch_off[2] > 0.0 {
                    v.launch_spin += 4.2 * dt_s as f32;
                } else {
                    v.launch_off[2] = 0.0;
                    if v.launch_vel[2] < -3.0 {
                        v.launch_vel[2] = -v.launch_vel[2] * 0.35;
                    } else {
                        v.launch_vel[2] = 0.0;
                    }
                    let g_drag = (-5.5 * dt_s as f32).exp();
                    v.launch_vel[0] *= g_drag;
                    v.launch_vel[1] *= g_drag;
                }
            }
            if v.burning_s > 0.0 && !v.exploded {
                v.burning_s -= dt_s as f32;
                v.speed_mps = 0.0;
                if v.burning_s <= 0.0 {
                    v.burning_s = 0.0;
                    v.exploded = true;
                    v.launch_vel[2] = v.launch_vel[2].max(9.5);
                    let a = graph.nodes[edge.from].position;
                    let b = graph.nodes[edge.to].position;
                    let t = (v.progress_m / edge.length_m.max(1e-6)).clamp(0.0, 1.0);
                    let bx = a[0] + (b[0] - a[0]) * t + f64::from(v.launch_off[0]);
                    let by = a[1] + (b[1] - a[1]) * t + f64::from(v.launch_off[1]);
                    let bz = f64::from(edge.z[0] + (edge.z[1] - edge.z[0]) * t as f32);
                    new_blasts.push([bx, by, bz]);
                }
                continue;
            }
            if v.exploded {
                v.speed_mps = 0.0;
                continue;
            }
            if blocked[vi] {
                v.blocked_s += dt_s;
            } else {
                v.blocked_s = (v.blocked_s - dt_s * 2.0).max(0.0);
            }
            let siren = v.siren_s > 0.0;
            v.siren_s = (v.siren_s - dt_s).max(0.0);
            let base_speed = (f64::from(edge.speed_limit_kph) / 3.6) * 0.72 * f64::from(cruise_at(world_time_s)) * if siren { 1.3 } else { 1.0 };
            let parked = self.illegal_parkings.iter().filter(|p| p.edge_id == v.edge_id).map(|p| p.position_m - v.progress_m);
            let (mut seen, mut beside) = (false, false);
            for d in parked {
                seen |= (-16.0..34.0).contains(&d);
                beside |= d.abs() < 16.0;
            }
            // Signal first, then pull out into a gap.
            v.pull_out_s = if seen { v.pull_out_s + dt_s } else { 0.0 };
            let free = v.pull_out_s >= PULL_OUT_S || (v.pull_out_s >= SIGNAL_S && !boxed_in[vi]);
            let blocked_by_parked = beside && (v.detouring || free || dt_s >= 1.0);
            let hesitates = beside && !blocked_by_parked;

            if v.blocked_s > PATIENCE_S {
                (v.blocked_s, v.bypass_s) = (0.0, BYPASS_S);
            }
            v.bypass_s = (v.bypass_s - dt_s).max(0.0);
            if blocked_by_parked || v.bypass_s > 0.0 {
                if !v.detouring {
                    v.detouring = true;
                    self.successful_detours += 1;
                }
            } else {
                v.detouring = false;
            }

            if chaos > 0.5 && v.kind == VehicleKind::Scooter125cc && self.rng.next_f32() < chaos * 0.002 {
                v.lane_splitting = true;
                self.scooter_lane_splits += 1;
            } else {
                v.lane_splitting = false;
            }

            if chaos > 0.5 && v.kind == VehicleKind::CityBus && edge.has_bus_lane && self.rng.next_f32() < chaos * 0.001 {
                self.bus_pull_in_events += 1;
            }

            // Choose the way through the next junction early enough to signal it.
            if v.next_edge.is_none() && dt_s < 1.0 && edge.length_m - v.progress_m < TURN_NOTICE_M {
                v.next_edge = onward(graph, &mut self.rng, v.edge_id);
            }
            v.signal = if v.make_way_s > 0.0 {
                Some(Side::Right)
            } else if v.detouring || v.pull_out_s > 0.0 {
                // Back into the lane once the obstacle is passed.
                Some(if v.detouring && !beside && v.bypass_s < 1.2 { Side::Right } else { Side::Left })
            } else {
                v.next_edge.and_then(|n| turn_side(graph, v.edge_id, n))
            };

            // Signal check near end of edge
            let to_line = edge.length_m - STOP_LINE_M - v.progress_m;
            let target_node = &graph.nodes[edge.to];
            let from = graph.nodes[edge.from].position;
            let dir = [target_node.position[0] - from[0], target_node.position[1] - from[1]];
            let must_stop = !siren && target_node.has_traffic_signal
                && match heads(target_node.signal_cycle_s, target_node.signal_group, world_time_s)[axis_of(dir)].vehicles {
                    Lamp::Green => false,
                    // Too close and too fast to stop: clear the junction while it is yellow.
                    Lamp::Yellow => dt_s >= 1.0 || v.speed_mps < 2.0 || v.speed_mps.powi(2) <= 2.0 * HARD_BRAKE_MPS2 * to_line.max(0.0),
                    Lamp::Red => true,
                };
            let red_light = must_stop && to_line <= 0.0;
            let speed_before = v.speed_mps;

            // Anti-deadlock clearance if waited beyond 120s
            if red_light && v.wait_time_s < 120.0 {
                v.wait_time_s += dt_s;
                self.max_wait_s = self.max_wait_s.max(v.wait_time_s);
                v.speed_mps = 0.0;
                v.brake_s = LAMP_HOLD_S;
                continue;
            }

            v.wait_time_s = 0.0;
            let speed_mult = if siren { 1.0 } else if v.detouring { 0.62 } else if v.lane_splitting { 1.15 } else { 1.0 };
            let speed_mult = speed_mult * if v.make_way_s > 0.0 { 0.3 } else if hesitates { 0.4 } else { 1.0 };
            // Emergency vehicles slow down to look before they cross a junction.
            let speed_mult = if siren && target_node.has_traffic_signal && (-2.0..14.0).contains(&to_line) { speed_mult * 0.45 } else { speed_mult };
            let desired = base_speed * speed_mult;
            // Close in on a leader at most until 2 m remain; coarse 1 s+ steps skip car following.
            let limit = if dt_s < 1.0 { ((gaps[vi] - 2.0) / 1.2).max(0.0) } else { f64::MAX };
            // Roll up to a red light instead of stopping dead at the line.
            let approach = if must_stop && dt_s < 1.0 && v.wait_time_s < 120.0 {
                (2.0 * COMFORT_BRAKE_MPS2 * to_line.max(0.0)).sqrt().max(0.8)
            } else {
                f64::MAX
            };
            let target = desired.min(limit).min(approach);
            // Pull away gently, brake hard; coarse steps jump to the target.
            v.speed_mps = if dt_s < 1.0 { target.min(v.speed_mps + 2.6 * dt_s) } else { target };
            v.progress_m += v.speed_mps * dt_s;
            v.brake_s = if speed_before - v.speed_mps > 0.8 * dt_s || v.speed_mps < 0.05 { LAMP_HOLD_S } else { (v.brake_s - dt_s).max(0.0) };

            // Short edges may be crossed several at a time.
            for _ in 0..8 {
                let edge = &graph.edges[v.edge_id];
                if v.progress_m < edge.length_m {
                    break;
                }
                v.progress_m -= edge.length_m;
                v.detouring = false;
                self.completed_edge_trips += 1;
                if let Some(next) = v.next_edge.take().or_else(|| onward(graph, &mut self.rng, v.edge_id)) {
                    v.edge_id = next;
                } else {
                    // The road leaves the simulated area: re-enter somewhere else.
                    v.edge_id = pick_edge(graph, &mut self.rng, v.kind).unwrap_or(v.edge_id);
                    v.progress_m = 0.0;
                }
            }
            v.progress_m = v.progress_m.min(graph.edges[v.edge_id].length_m);
        }
        if !new_blasts.is_empty() {
            for b in &new_blasts {
                self.pending_explosions.push(*b);
                self.blast(graph, [b[0], b[1]], 14.0);
            }
        }
    }
}

/// The `id` decides the kind of vehicle, so that the mix of traffic stays the same.
fn new_vehicle(graph: &RoadGraph, rng: &mut SplitMix64, id: usize) -> TrafficVehicle {
    let kind = match id % 10 {
        0..=4 => VehicleKind::Scooter125cc,
        5 => VehicleKind::PrivateCar,
        6..=7 => VehicleKind::SedanTaxi,
        8 => if id % 20 == 8 { VehicleKind::Truck } else { VehicleKind::PrivateCar },
        _ => VehicleKind::CityBus,
    };
    let edge_id = pick_edge(graph, rng, kind).unwrap_or_else(|| rng.gen_range_usize(graph.edges.len().max(1)));
    let edge_len = graph.edges.get(edge_id).map(|e| e.length_m).unwrap_or(100.0);
    TrafficVehicle {
        id,
        kind,
        edge_id,
        progress_m: rng.next_f32() as f64 * edge_len,
        wait_time_s: 0.0,
        detouring: false,
        lane_splitting: false,
        speed_mps: 0.0,
        blocked_s: 0.0,
        bypass_s: 0.0,
        brake_s: 0.0,
        signal: None,
        pull_out_s: 0.0,
        next_edge: None,
        siren_s: 0.0,
        make_way_s: 0.0,
        damage: 0.0,
        burning_s: 0.0,
        exploded: false,
        launch_vel: [0.0; 3],
        launch_off: [0.0; 3],
        launch_spin: 0.0,
    }
}

/// Overall length used for car following, meters.
pub const fn vehicle_length(kind: VehicleKind) -> f64 {
    match kind {
        VehicleKind::Scooter125cc | VehicleKind::YouBike => 1.9,
        VehicleKind::SedanTaxi | VehicleKind::PrivateCar => 4.6,
        VehicleKind::Truck => 7.2,
        VehicleKind::CityBus => 11.8,
    }
}

/// Overall width, meters.
pub const fn vehicle_width(kind: VehicleKind) -> f64 {
    match kind {
        VehicleKind::Scooter125cc | VehicleKind::YouBike => 0.7,
        VehicleKind::SedanTaxi | VehicleKind::PrivateCar => 1.82,
        VehicleKind::Truck => 2.05,
        VehicleKind::CityBus => 2.5,
    }
}

/// Lane counted from the center line; two-wheelers and buses keep to the kerb.
fn lane_index(edge: &RoadEdge, kind: VehicleKind, id: usize) -> usize {
    let lanes = edge.lanes.max(1) as usize;
    match kind {
        VehicleKind::Scooter125cc | VehicleKind::YouBike | VehicleKind::CityBus => lanes - 1,
        _ => (id / 3) % lanes,
    }
}

/// Offset of the lane center to the right of the centerline, meters.
fn lane_center(edge: &RoadEdge, kind: VehicleKind, id: usize) -> f64 {
    let lanes = f64::from(edge.lanes.max(1));
    let width = f64::from(edge.width_m);
    let lane = lane_index(edge, kind, id) as f64;
    let (start, span) = if edge.oneway { (-width * 0.5, width) } else { (0.0, width * 0.5) };
    let center = start + (lane + 0.5) * span / lanes;
    // Scooters ride on the kerb side of their lane.
    if kind == VehicleKind::Scooter125cc {
        center + (span / lanes * 0.25).min(0.9)
    } else {
        center
    }
}

/// Random edge this kind of vehicle is allowed on: no scooters on motorways, buses only on main roads.
fn pick_edge(graph: &RoadGraph, rng: &mut SplitMix64, kind: VehicleKind) -> Option<usize> {
    if graph.edges.is_empty() {
        return None;
    }
    for _ in 0..24 {
        let id = rng.gen_range_usize(graph.edges.len());
        let class = graph.edges[id].road_class;
        let ok = match kind {
            VehicleKind::Scooter125cc | VehicleKind::YouBike => class != RoadClass::Motorway,
            VehicleKind::CityBus | VehicleKind::Truck => {
                matches!(class, RoadClass::Motorway | RoadClass::Arterial | RoadClass::Secondary)
            }
            _ => class != RoadClass::Service || rng.next_f32() < 0.2,
        };
        if ok {
            return Some(id);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::{RoadSegment, TerrainData, TileV1, TILE_SIZE_M, SCHEMA_VERSION_V1};

    fn sample_graph() -> RoadGraph {
        let tile = TileV1 {
            schema_version: SCHEMA_VERSION_V1.to_string(),
            tile_id: [0, 0],
            origin_lat: 25.01,
            origin_lon: 121.53,
            tile_size_m: TILE_SIZE_M,
            terrain: TerrainData {
                resolution: 2,
                heights_m: vec![9.0; 4],
                min_elevation_m: 9.0,
                max_elevation_m: 9.0,
                heightmap_file: None,
            },
            roads: vec![RoadSegment {
                id: "r0".to_string(),
                name: "羅斯福路四段".to_string(),
                road_class: RoadClass::Arterial,
                oneway: false,
                lanes_forward: 2,
                lanes_backward: 2,
                speed_limit_kph: 50.0,
                has_bus_lane: true,
                has_scooter_waiting_box: true,
                width_m: 24.0,
                centerline: vec![[128.0, 0.0], [128.0, 256.0]],
            }],
            intersections: vec![],
            buildings: vec![],
            props: vec![],
        };
        RoadGraph::from_tiles(&[tile])
    }

    #[test]
    fn vehicle_world_poses_shift_laterally_when_detouring() {
        let graph = sample_graph();
        let mut sim = TrafficSimulator::new(&graph, 1, 7);
        sim.vehicles[0].edge_id = 0;
        sim.vehicles[0].progress_m = 100.0;
        sim.vehicles[0].detouring = false;
        sim.vehicles[0].lane_splitting = false;
        let normal = sim.vehicle_world_poses(&graph)[0];

        sim.vehicles[0].detouring = true;
        let detour = sim.vehicle_world_poses(&graph)[0];

        assert!(normal.position[0].is_finite() && normal.position[1].is_finite());
        assert!(
            (normal.position[0] - detour.position[0]).abs() > 2.0,
            "detouring vehicle must shift laterally off curbside lane"
        );

        sim.illegal_parkings.push(IllegalParkingEvent {
            edge_id: 0,
            position_m: 100.0,
            remaining_s: 30.0,
        });
        let hazards = sim.illegal_parking_world_poses(&graph);
        assert_eq!(hazards.len(), 1);
        assert!(hazards[0].position[0].is_finite());
    }

    #[test]
    fn vehicle_physics_params_differentiate_arcade_and_simulation() {
        for kind in [
            VehicleKind::Scooter125cc,
            VehicleKind::SedanTaxi,
            VehicleKind::CityBus,
            VehicleKind::YouBike,
        ] {
            let arc = VehiclePhysicsParams::for_vehicle(kind, DrivingMode::Arcade);
            let sim = VehiclePhysicsParams::for_vehicle(kind, DrivingMode::Simulation);
            assert!(arc.max_speed_mps > 0.0 && arc.mass_kg > 0.0);
            assert!(sim.accel_mps2 < arc.accel_mps2);
            assert!(sim.steer_rate_rad_s < arc.steer_rate_rad_s);
        }
    }

    #[test]
    fn followers_never_run_into_their_leader() {
        let graph = sample_graph();
        let mut sim = TrafficSimulator::new(&graph, 0, 3);
        for (id, progress) in [(0usize, 100.0), (3 * 2, 90.0)] {
            sim.vehicles.push(TrafficVehicle {
                id,
                kind: VehicleKind::SedanTaxi,
                edge_id: 0,
                progress_m: progress,
                wait_time_s: 0.0,
                detouring: false,
                lane_splitting: false,
                speed_mps: 0.0,
                blocked_s: 0.0,
                bypass_s: 0.0,
                brake_s: 0.0,
                signal: None,
                pull_out_s: 0.0,
                next_edge: None,
                siren_s: 0.0,
                make_way_s: 0.0,
                damage: 0.0,
                burning_s: 0.0,
                exploded: false,
                launch_vel: [0.0; 3],
                launch_off: [0.0; 3],
                launch_spin: 0.0,
            });
        }
        // A broken-down leader: rewind it every step.
        for _ in 0..200 {
            sim.vehicles[0].progress_m = 100.0;
            sim.step(&graph, 0.05, 0.0, 0.0);
            assert!(sim.vehicles[1].progress_m < 100.0 - 4.6);
        }
    }

    #[test]
    fn drivers_stop_for_people_and_then_steer_around_them() {
        let graph = sample_graph();
        let mut sim = TrafficSimulator::new(&graph, 0, 3);
        sim.vehicles.push(TrafficVehicle {
            id: 0,
            kind: VehicleKind::SedanTaxi,
            edge_id: 0,
            progress_m: 40.0,
            wait_time_s: 0.0,
            detouring: false,
            lane_splitting: false,
            speed_mps: 10.0,
            blocked_s: 0.0,
            bypass_s: 0.0,
            brake_s: 0.0,
            signal: None,
            pull_out_s: 0.0,
            next_edge: None,
            siren_s: 0.0,
            make_way_s: 0.0,
            damage: 0.0,
            burning_s: 0.0,
            exploded: false,
            launch_vel: [0.0; 3],
            launch_off: [0.0; 3],
            launch_spin: 0.0,
        });
        let start = sim.vehicle_world_poses(&graph)[0].position;
        let person = [start[0], start[1] + 45.0];
        sim.blockers = vec![Blocker { pos: person, radius_m: 0.3, gate: false }];
        for _ in 0..160 {
            sim.step(&graph, 0.05, 0.0, 0.0);
            let p = sim.vehicle_world_poses(&graph)[0].position;
            assert!(person[1] - p[1] > 2.3 + 0.3, "ran into the person at {p:?}");
        }
        assert!(sim.vehicles[0].speed_mps < 0.3);
        for _ in 0..400 {
            sim.step(&graph, 0.05, 0.0, 0.0);
        }
        assert!(sim.vehicle_world_poses(&graph)[0].position[1] > person[1], "still waiting");
    }

    #[test]
    fn nobody_drives_around_a_closed_gate() {
        let graph = signal_graph();
        let mut sim = lone_car(5.0, 8.0);
        let me = sim.vehicle_world_poses(&graph)[0];
        let (sin, cos) = f64::from(me.heading_rad).sin_cos();
        let gate = [me.position[0] + sin * 30.0, me.position[1] + cos * 30.0];
        sim.blockers = vec![Blocker { pos: gate, radius_m: 1.2, gate: true }];
        for i in 0..600 {
            sim.step(&graph, 0.05, f64::from(i) * 0.05, 0.0);
        }
        let now = sim.vehicle_world_poses(&graph)[0];
        let left = (gate[0] - now.position[0]) * sin + (gate[1] - now.position[1]) * cos;
        assert!(left > 2.0 && now.speed_mps < 0.5 && !now.detouring, "{left} {now:?}");
        sim.blockers.clear();
        for i in 0..100 {
            sim.step(&graph, 0.05, 30.0 + f64::from(i) * 0.05, 0.0);
        }
        assert!(sim.vehicles[0].speed_mps > 1.0);
    }

    #[test]
    fn rebinding_keeps_vehicles_on_surviving_roads() {
        let old = sample_graph();
        let new = sample_graph();
        let mut sim = TrafficSimulator::new(&old, 20, 5);
        let before = sim.vehicle_world_poses(&old);
        sim.rebind(&old, &new, [0.0, 0.0], 10.0);
        assert_eq!(before, sim.vehicle_world_poses(&new));
    }

    /// A 256 m avenue to the north that ends at a signalised junction.
    fn signal_graph() -> RoadGraph {
        let mut graph = sample_graph();
        let to = graph.edges[0].to;
        (graph.nodes[to].has_traffic_signal, graph.nodes[to].signal_cycle_s) = (true, 90.0);
        graph
    }

    fn lone_car(progress_m: f64, speed_mps: f64) -> TrafficSimulator {
        let mut sim = TrafficSimulator::new(&sample_graph(), 1, 3);
        sim.vehicles[0] = TrafficVehicle { kind: VehicleKind::SedanTaxi, edge_id: 0, progress_m, speed_mps, ..sim.vehicles[0].clone() };
        sim
    }

    #[test]
    fn drivers_brake_gently_for_red_and_light_their_stop_lamps() {
        let graph = signal_graph();
        let axis = axis_of([0.0, 1.0]);
        let group = graph.nodes[graph.edges[0].to].signal_group;
        let red = (0..90).map(f64::from).find(|t| heads(90.0, group, *t)[axis].vehicles == Lamp::Red).unwrap() + 1.0;
        let mut sim = lone_car(170.0, 9.0);
        let (mut last, mut lit_while_rolling) = (9.0, false);
        for i in 0..500 {
            sim.step(&graph, 0.05, red + f64::from(i) * 0.05, 0.0);
            let v = &sim.vehicles[0];
            assert!(last - v.speed_mps < 1.0, "stopped dead from {last}");
            lit_while_rolling |= v.speed_mps > 2.0 && v.brake_s > 0.0;
            last = v.speed_mps;
        }
        let v = &sim.vehicles[0];
        assert!(v.edge_id == 0 && v.speed_mps == 0.0 && (v.progress_m - (graph.edges[0].length_m - STOP_LINE_M)).abs() < 0.5);
        assert!(lit_while_rolling && sim.vehicle_world_poses(&graph)[0].braking);
    }

    #[test]
    fn yellow_stops_those_who_can_and_lets_the_others_clear_the_junction() {
        let graph = signal_graph();
        let group = graph.nodes[graph.edges[0].to].signal_group;
        let yellow = (0..900).map(|t| f64::from(t) * 0.1).find(|t| heads(90.0, group, *t)[0].vehicles == Lamp::Yellow).unwrap();
        let line = graph.edges[0].length_m - STOP_LINE_M;
        for (from, passes) in [(line - 3.0, true), (line - 25.0, false)] {
            let mut sim = lone_car(from, 9.5);
            for i in 0..80 {
                sim.step(&graph, 0.05, yellow + f64::from(i) * 0.05, 0.0);
            }
            assert_eq!(sim.completed_edge_trips > 0, passes, "started {from} m along");
        }
    }

    #[test]
    fn drivers_signal_before_they_pull_out_around_a_parked_car() {
        let graph = sample_graph();
        let mut sim = lone_car(40.0, 8.0);
        sim.illegal_parkings.push(IllegalParkingEvent { edge_id: 0, position_m: 85.0, remaining_s: 500.0 });
        let (mut signalled_at, mut out_at) = (None, None);
        for i in 0..400 {
            sim.step(&graph, 0.05, 10.0 * 3600.0, 0.0);
            let v = &sim.vehicles[0];
            if v.signal == Some(Side::Left) && signalled_at.is_none() {
                signalled_at = Some(i);
            }
            if v.detouring && out_at.is_none() {
                out_at = Some(i);
            }
        }
        let (signalled_at, out_at) = (signalled_at.unwrap(), out_at.unwrap());
        assert!(f64::from(out_at - signalled_at) * 0.05 >= SIGNAL_S * 0.95, "{signalled_at} {out_at}");
    }

    #[test]
    fn nobody_pulls_out_in_front_of_a_vehicle_alongside() {
        let pose = |id, right: f64, ahead: f64, speed_mps| VehicleWorldPose {
            id,
            kind: VehicleKind::PrivateCar,
            position: [right, ahead],
            heading_rad: 0.0,
            detouring: false,
            lane_splitting: false,
            z: 0.0,
            graded: false,
            speed_mps,
            braking: false,
            signal: None,
            siren: false,
            launch_off: [0.0; 3],
            launch_spin: 0.0,
            burning: false,
            exploded: false,
        };
        let me = pose(0, 0.0, 0.0, 5.0);
        assert!(left_is_taken(&me, &[me, pose(1, -3.0, -5.0, 5.0)]));
        assert!(left_is_taken(&me, &[me, pose(1, -3.0, -20.0, 14.0)]));
        assert!(!left_is_taken(&me, &[me, pose(1, -3.0, -20.0, 5.0)]));
        assert!(!left_is_taken(&me, &[me, pose(1, 3.0, -2.0, 5.0)]));
    }

    #[test]
    fn traffic_makes_way_for_an_emergency_vehicle() {
        let graph = sample_graph();
        let mut sim = lone_car(60.0, 8.0);
        let unit = TrafficVehicle { id: 55, kind: VehicleKind::PrivateCar, progress_m: 25.0, siren_s: 60.0, ..sim.vehicles[0].clone() };
        assert!(is_emergency_unit(unit.kind, unit.id));
        let alone = sim.vehicle_world_poses(&graph)[0].position;
        sim.vehicles.push(unit);
        for i in 0..100 {
            sim.step(&graph, 0.05, 10.0 * 3600.0 + f64::from(i) * 0.05, 0.0);
        }
        let car = &sim.vehicles[0];
        assert!(car.make_way_s > 0.0 && car.speed_mps < 4.0 && car.signal == Some(Side::Right), "{car:?}");
        let pulled_over = sim.vehicle_world_poses(&graph)[0].position;
        assert!(((alone[0] - pulled_over[0]).hypot(0.0) - 1.0).abs() < 0.05 || (alone[1] - pulled_over[1]).abs() > 0.5);
        for i in 0..160 {
            sim.step(&graph, 0.05, 10.0 * 3600.0 + 5.0 + f64::from(i) * 0.05, 0.0);
        }
        let ahead = |v: &TrafficVehicle| v.edge_id != 0 || v.progress_m > sim.vehicles[0].progress_m + 5.0;
        assert!(ahead(&sim.vehicles[1]), "{:?} {:?}", sim.vehicles[0], sim.vehicles[1]);
    }

    #[test]
    fn traffic_thins_out_at_night_beyond_the_view_of_the_player() {
        let graph = sample_graph();
        let mut sim = TrafficSimulator::new(&graph, 90, 5);
        let at = graph.nodes[graph.edges[0].from].position;
        let near = |sim: &TrafficSimulator| sim.vehicle_world_poses(&graph).iter().filter(|p| (p.position[0] - at[0]).hypot(p.position[1] - at[1]) < 60.0).count();
        let before = near(&sim);
        sim.populate(&graph, 30, at, 80.0);
        assert!(sim.vehicles.len() < 90 && near(&sim) == before);
        assert!(sim.vehicles.iter().any(|v| is_emergency_unit(v.kind, v.id)));
        sim.populate(&graph, 90, at, 80.0);
        assert!(sim.vehicles.len() == 90 && near(&sim) == before);
        let ids: std::collections::HashSet<_> = sim.vehicles.iter().map(|v| v.id).collect();
        assert_eq!(ids.len(), 90);
    }

    #[test]
    fn vehicle_damage_ignites_and_explodes() {
        let graph = sample_graph();
        let mut sim = lone_car(40.0, 0.0);
        let id = sim.vehicles[0].id;
        // Light bump must NOT ignite or launch the vehicle.
        sim.hit_vehicle(&graph, id, [1.0, 0.0], 5.0);
        assert_eq!(sim.vehicles[0].burning_s, 0.0);
        assert_eq!(sim.vehicles[0].launch_vel[2], 0.0);
        // Repeated heavy crashes should ignite, then explode after countdown.
        for _ in 0..3 {
            sim.hit_vehicle(&graph, id, [1.0, 0.0], 18.0);
        }
        assert!(sim.vehicles[0].burning_s > 0.0 && !sim.vehicles[0].exploded);
        assert!(sim.vehicles[0].launch_vel[2] > 2.0);
        for _ in 0..140 {
            sim.step(&graph, 0.05, 0.0, 0.0);
        }
        assert!(sim.vehicles[0].exploded);
        assert!(!sim.take_explosions().is_empty());
    }
}
