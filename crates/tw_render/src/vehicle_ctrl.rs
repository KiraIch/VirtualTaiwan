//! Arcade/Sim dual-mode vehicle control (scooter, taxi, YouBike), transit boarding (bus, metro, rail),
//! live AI traffic, pedestrians and trains around the player, and a throttled 5 Hz live status HUD.

use std::collections::HashMap;
use std::sync::Arc;

use bevy::prelude::*;
use bevy::tasks::{block_on, futures_lite::future, AsyncComputeTaskPool, Task};
use tw_core::contracts::{PlayerTransform, TransitV1, WeatherState, SCHEMA_VERSION_V1};
use tw_core::collision::Mover;
use tw_core::crowd::{activity_at, queue_places, traffic_at, without_umbrella, Crowd, QueueFor, WalkNet, WalkerPose};
use tw_core::level_crossing::is_closed;
use tw_core::map_chunk::ShopKind;
use tw_core::delta_save::DeltaStore;
use tw_core::npc_utility::NpcUtilitySim;
use tw_core::rail_network::{RailNetwork, TrainCar};
use tw_core::road_graph::RoadGraph;
use tw_core::road_surface::on_carriageway;
use tw_core::street_layout::{ItemKind, SignKind};
use tw_core::traffic_ai::{vehicle_length, vehicle_width, Blocker, DrivingMode, Side, TrafficSimulator, VehicleKind, VehicleWorldPose};
use tw_core::transit_sim::TransitSimulator;
use tw_core::world_region::county_and_district_at;
use tw_core::world_tile::WorldTile;
use tw_debug::hud::{HudPanels, HudSlot};
use tw_debug::DebugOverlayState;

use crate::actors::{braking, bus_variant, cabin_model, person_model, rainy_scooter_model, sitting_model, train_model, turn_model, vehicle_model, wheel_tag, Actors, HAZARD_LIGHTS};
use crate::big_map::Navigator;
use crate::frame_gate::next_frame;
use crate::physics_bridge::{ActiveDeltaStore, InteractionToast};
use crate::props::WALK_POSES;
use crate::scenery::Cabin;
use crate::storage;
use crate::tier_config::TierConfig;
use crate::world_stream::{body_of, body_position, source_label, JsonAsset, Obstacles, OriginSet, PlayerExplorer, StreamedTiles, TravelRequest, WorldTileStore};

const BOARDING_RANGE_M: f64 = 24.0;
const TRAIN_RANGE_M: f64 = 1_600.0;

/// Vehicle the player rides as a passenger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ride {
    /// Scheduled bus of [`LiveTransitSim`].
    Bus(usize),
    /// Bus of the ambient traffic.
    StreetBus(usize),
    Train { line: usize, train: u32, car: u8 },
}

/// Active player driving state.
#[derive(Debug, Resource)]
pub struct VehicleControlState {
    pub driving_mode: DrivingMode,
    pub active_vehicle: Option<VehicleKind>,
    pub riding: Option<Ride>,
    pub world_time_s: f64,
    pub time_scale: f32,
    pub weather: WeatherState,
    pub menu_open: bool,
}

impl Default for VehicleControlState {
    fn default() -> Self {
        Self {
            driving_mode: DrivingMode::Arcade,
            active_vehicle: None,
            riding: None,
            world_time_s: 9.5 * 3600.0,
            time_scale: 1.0,
            weather: WeatherState::Sunny,
            menu_open: false,
        }
    }
}

/// Road graph of the tiles around the player.
#[derive(Debug, Resource)]
pub struct LiveRoadGraph(pub RoadGraph);

/// Live headless transit simulator resource driven each frame.
#[derive(Debug, Resource)]
pub struct LiveTransitSim(pub TransitSimulator);

/// Live headless traffic simulator resource (taxis, scooters, red-line parking, detours).
#[derive(Debug, Resource)]
pub struct LiveTrafficSim(pub TrafficSimulator);

/// Live headless 200-NPC Utility AI simulator; decides who carries an umbrella.
#[derive(Debug, Resource)]
pub struct LiveNpcSim(pub NpcUtilitySim);

/// Pedestrians and trains near the player.
#[derive(Resource)]
pub struct Ambient {
    crowd: Crowd,
    walkers: Vec<WalkerPose>,
    /// People standing in line near the player.
    queues: Vec<Waiting>,
    rail: Option<RailNetwork>,
    cars: Vec<TrainCar>,
    vehicles: Vec<VehicleWorldPose>,
    /// Drawn poses: they glide around corners and between lanes instead of jumping.
    shown: Vec<ShownVehicle>,
    /// Last height of every scheduled bus, so that it stays on the bridge it drove onto, and its wheels.
    buses: HashMap<usize, (f32, ShownVehicle)>,
    graph_task: Option<Task<(RoadGraph, WalkNet)>>,
    graph_revision: u64,
    /// Tiles the road graph was built from.
    graph_tiles: Vec<Arc<WorldTile>>,
    graph_age_s: f32,
    clock_s: f64,
}

#[derive(Debug, Clone, Copy)]
struct ShownVehicle {
    id: usize,
    pos: [f64; 2],
    heading_rad: f32,
    /// Distance covered, for the wheels.
    rolled_m: f64,
    steer_rad: f32,
    /// Two-wheelers lie into the curve; positive to the left.
    lean_rad: f32,
}

impl ShownVehicle {
    fn new(id: usize, pos: [f64; 2], heading_rad: f32) -> Self {
        Self { id, pos, heading_rad, rolled_m: 0.0, steer_rad: 0.0, lean_rad: 0.0 }
    }

    /// Moves a part `glide` of the way to the simulated pose.
    fn follow(&mut self, pos: [f64; 2], heading_rad: f32, glide: f32, dt: f32, kind: VehicleKind) {
        let step = [0, 1].map(|k| (pos[k] - self.pos[k]) * f64::from(glide));
        for (p, d) in self.pos.iter_mut().zip(step) {
            *p += d;
        }
        let turn = ((heading_rad - self.heading_rad + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI) * glide;
        self.heading_rad += turn;
        let moved = step[0].hypot(step[1]);
        self.rolled_m += moved;
        let speed = moved as f32 / dt.max(1e-3);
        if speed < 0.3 {
            self.lean_rad *= 1.0 - (6.0 * dt).min(1.0);
            return;
        }
        // Headings are clockwise, steering and leaning are positive to the left.
        let steer = (-turn / moved as f32 * vehicle_length(kind) as f32 * 0.62).atan().clamp(-0.6, 0.6);
        let ease = (5.0 * dt).min(1.0);
        self.steer_rad += (steer - self.steer_rad) * ease;
        let lean = if matches!(kind, VehicleKind::Scooter125cc | VehicleKind::YouBike) { (-turn / dt.max(1e-3) * speed / 9.81).atan().clamp(-0.45, 0.45) } else { 0.0 };
        self.lean_rad += (lean - self.lean_rad) * ease;
    }
}

impl Ambient {
    /// Traffic around the player as simulated.
    pub fn vehicles(&self) -> &[VehicleWorldPose] {
        &self.vehicles
    }

    pub fn train_cars(&self) -> &[TrainCar] {
        &self.cars
    }

    pub fn rail(&self) -> Option<&RailNetwork> {
        self.rail.as_ref()
    }

    /// The road graph matches the loaded tiles.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn graph_is_current(&self, store: &WorldTileStore) -> bool {
        self.graph_task.is_none() && self.graph_revision == store.revision
    }
}

/// Map documents that arrive after startup.
#[derive(Resource)]
struct PendingDocs {
    transit: Option<Handle<JsonAsset>>,
    rail: Option<Handle<JsonAsset>>,
}

/// Plugin simulating dynamic buses, metro schedules, live traffic AI, 200 NPCs, and live HUD.
pub struct VehicleControlPlugin;

impl Plugin for VehicleControlPlugin {
    fn build(&self, app: &mut App) {
        let empty = TransitV1 {
            schema_version: SCHEMA_VERSION_V1.to_string(),
            region: "taiwan".into(),
            bus_routes: Vec::new(),
            mrt_lines: Vec::new(),
            youbike_stations: Vec::new(),
        };
        let graph = RoadGraph::from_tiles(&[]);
        app.init_resource::<VehicleControlState>()
            .insert_resource(LiveTransitSim(TransitSimulator::from_contract(&empty)))
            .insert_resource(LiveTrafficSim(TrafficSimulator::new(&graph, 0, 2026)))
            .insert_resource(LiveRoadGraph(graph))
            .insert_resource(LiveNpcSim(NpcUtilitySim::new(200, 1337)))
            .insert_resource(Ambient {
                crowd: Crowd::new(7),
                walkers: Vec::new(),
                queues: Vec::new(),
                rail: None,
                cars: Vec::new(),
                vehicles: Vec::new(),
                shown: Vec::new(),
                buses: HashMap::new(),
                graph_task: None,
                graph_revision: 0,
                graph_tiles: Vec::new(),
                graph_age_s: 0.0,
                clock_s: 0.0,
            })
            .add_systems(Startup, request_docs)
            .add_systems(
                Update,
                (
                    receive_docs,
                    handle_driving_and_boarding_inputs,
                    handle_quicksave_load,
                    refresh_road_graph,
                    step_simulations,
                    sync_actors,
                    update_status_hud_throttled,
                )
                    .chain()
                    .after(OriginSet),
            );
    }
}

fn request_docs(mut commands: Commands, server: Res<AssetServer>) {
    commands.insert_resource(PendingDocs {
        transit: Some(server.load("map/transit.json")),
        rail: Some(server.load("map/rail_lines.json")),
    });
}

fn receive_docs(mut docs: ResMut<PendingDocs>, jsons: Res<Assets<JsonAsset>>, mut transit: ResMut<LiveTransitSim>, mut ambient: ResMut<Ambient>) {
    if docs.transit.is_none() && docs.rail.is_none() {
        return;
    }
    if let Some(d) = docs.transit.as_ref().and_then(|h| jsons.get(h)) {
        match serde_json::from_slice::<TransitV1>(&d.0) {
            Ok(t) => transit.0 = TransitSimulator::from_contract(&t),
            Err(e) => error!("map/transit.json is invalid: {e}"),
        }
        docs.transit = None;
    }
    if let Some(d) = docs.rail.as_ref().and_then(|h| jsons.get(h)) {
        match RailNetwork::from_json_slice(&d.0) {
            Ok(r) => ambient.rail = Some(r),
            Err(e) => error!("map/rail_lines.json is invalid: {e}"),
        }
        docs.rail = None;
    }
}

/// Order in which Tab goes through the vehicles.
fn next_vehicle(current: Option<VehicleKind>) -> Option<VehicleKind> {
    match current {
        None => Some(VehicleKind::Scooter125cc),
        Some(VehicleKind::Scooter125cc) => Some(VehicleKind::SedanTaxi),
        Some(VehicleKind::SedanTaxi) => Some(VehicleKind::PrivateCar),
        Some(VehicleKind::PrivateCar) => Some(VehicleKind::YouBike),
        Some(VehicleKind::YouBike | VehicleKind::CityBus | VehicleKind::Truck) => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_driving_and_boarding_inputs(
    keys: Res<ButtonInput<KeyCode>>,
    store: Res<WorldTileStore>,
    ambient: Res<Ambient>,
    mut ctrl: ResMut<VehicleControlState>,
    mut transit: ResMut<LiveTransitSim>,
    mut player: Query<(&Transform, &mut PlayerExplorer)>,
    obstacles: Res<Obstacles>,
    mut toast: ResMut<InteractionToast>,
) {
    let Some((tf, mut ex)) = player.iter_mut().next() else { return };
    if ctrl.menu_open {
        return;
    }
    if keys.just_pressed(KeyCode::KeyM) {
        ctrl.driving_mode = ctrl.driving_mode.toggle();
        info!("DrivingMode switched to {:?}", ctrl.driving_mode);
    }
    if keys.just_pressed(KeyCode::Tab) {
        ctrl.riding = None;
        let at = body_position(tf, &ex);
        let dir = [-ex.yaw_rad.sin(), ex.yaw_rad.cos()];
        let foot = ex.foot_y + ex.floor_offset_m;
        // Skip vehicles that would stick in a wall or in traffic here; walking is always possible.
        let mut next = next_vehicle(ctrl.active_vehicle);
        while next.is_some() && !store.fits(&obstacles.0, &body_of(next), dir, [at.x, -at.z], foot) {
            next = next_vehicle(next);
            toast.message = "這裡空間不足，略過放不下的載具".to_string();
            toast.timer_s = 1.8;
        }
        ctrl.active_vehicle = next;
        ex.current_speed_mps = 0.0;
    }
    let body = body_position(tf, &ex);
    let [e, n] = store.to_world(body.x, body.z);
    let dist = |p: [f64; 2]| (p[0] - e).hypot(p[1] - n);

    if keys.just_pressed(KeyCode::KeyB) {
        if ctrl.riding.take().is_some() {
            ctrl.active_vehicle = None;
            ex.settle = true;
        } else {
            let buses = transit.0.buses.iter().map(|b| (dist(b.position), Ride::Bus(b.id)));
            let street = ambient.vehicles.iter().filter(|v| v.kind == VehicleKind::CityBus).map(|v| (dist(v.position), Ride::StreetBus(v.id)));
            let trains = ambient.cars.iter().map(|c| {
                (
                    dist([c.pos[0], c.pos[1]]),
                    Ride::Train {
                        line: c.line,
                        train: c.train,
                        car: c.car,
                    },
                )
            });
            let best = buses.chain(street).chain(trains).filter(|(d, _)| *d < BOARDING_RANGE_M).min_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((_, ride)) = best {
                ctrl.riding = Some(ride);
                ctrl.active_vehicle = None;
                info!("Boarded {ride:?}");
            }
        }
    }

    // Rent / return YouBike 2.0 at the nearest station.
    if keys.just_pressed(KeyCode::KeyU) {
        if let Some(st) = transit.0.youbike_stations.iter_mut().find(|st| dist(st.position) < 16.0) {
            if ctrl.active_vehicle == Some(VehicleKind::YouBike) {
                if st.return_bike() {
                    ctrl.active_vehicle = None;
                    ex.current_speed_mps = 0.0;
                }
            } else if st.rent_bike() {
                ctrl.active_vehicle = Some(VehicleKind::YouBike);
            }
            info!("YouBike {} ({}/{})", st.name, st.available_bikes, st.capacity);
        }
    }
}

/// Positions are saved in world meters (`[east, height, -north]`), independent of the origin.
fn handle_quicksave_load(
    keys: Res<ButtonInput<KeyCode>>,
    store: Res<WorldTileStore>,
    mut ctrl: ResMut<VehicleControlState>,
    mut debug: ResMut<DebugOverlayState>,
    mut deltas: ResMut<ActiveDeltaStore>,
    mut travel: ResMut<TravelRequest>,
    player: Query<(&Transform, &PlayerExplorer)>,
) {
    if keys.just_pressed(KeyCode::KeyK) {
        let Some((tf, ex)) = player.iter().next() else { return };
        let body = body_position(tf, ex);
        let [e, n] = store.to_world(body.x, body.z);
        let at = PlayerTransform {
            position: [e as f32, body.y, -n as f32],
            yaw_rad: ex.yaw_rad,
            pitch_rad: ex.pitch_rad,
        };
        let weather = debug.weather_override.unwrap_or(ctrl.weather);
        let result = deltas
            .0
            .to_save_v1("quick_save", 0, ctrl.world_time_s, weather, debug.tw_chaos, at)
            .map_err(|e| e.to_string())
            .and_then(|save| serde_json::to_string(&save).map_err(|e| e.to_string()))
            .and_then(|json| storage::write("quick_save", &json));
        match result {
            Ok(()) => info!("Quick-saved {} deltas", deltas.0.len()),
            Err(e) => warn!("Quick-save failed: {e}"),
        }
    } else if keys.just_pressed(KeyCode::KeyL) {
        let Some(json) = storage::read("quick_save") else { return };
        let loaded = serde_json::from_str::<tw_core::contracts::DeltaSaveV1>(&json)
            .map_err(|e| e.to_string())
            .and_then(|save| DeltaStore::from_save_v1(&save).map(|d| (d, save)).map_err(|e| e.to_string()));
        match loaded {
            Ok((d, save)) => {
                deltas.0 = d;
                ctrl.world_time_s = save.world_time_s;
                ctrl.weather = save.weather;
                debug.weather_override = Some(save.weather);
                debug.tw_chaos = save.tw_chaos;
                let p = save.player_transform;
                travel.0 = Some(([f64::from(p.position[0]), -f64::from(p.position[2])], -p.yaw_rad));
                info!("Loaded quick-save ({} deltas)", deltas.0.len());
            }
            Err(e) => warn!("Quick-load failed: {e}"),
        }
    }
}

/// Rebuilds the road graph off-thread when the surrounding tiles changed.
fn refresh_road_graph(time: Res<Time>, store: Res<WorldTileStore>, tier: Res<TierConfig>, mut graph: ResMut<LiveRoadGraph>, mut traffic: ResMut<LiveTrafficSim>, mut ambient: ResMut<Ambient>, player: Query<&Transform, With<PlayerExplorer>>) {
    let Some(p) = player.iter().next().map(|t| t.translation) else { return };
    let viewer = store.to_world(p.x, p.z);
    if let Some((new, walks)) = ambient.graph_task.as_mut().and_then(|t| block_on(future::poll_once(t))) {
        ambient.graph_task = None;
        if !traffic.0.vehicles.is_empty() && !graph.0.edges.is_empty() {
            traffic.0.rebind(&graph.0, &new, viewer, 70.0);
        } else {
            traffic.0 = TrafficSimulator::new(&new, vehicle_target(&tier, ambient.clock_s), 2026);
        }
        ambient.crowd.rebind(walks);
        graph.0 = new;
        let count = walker_target(&tier, ambient.clock_s);
        ambient.crowd.repopulate(viewer, count, 45.0, 230.0);
    }
    ambient.graph_age_s += time.delta_secs();
    if ambient.graph_task.is_none() && ambient.graph_revision != store.revision && ambient.graph_age_s > 0.7 {
        ambient.graph_revision = store.revision;
        ambient.graph_age_s = 0.0;
        let tiles: Vec<Arc<WorldTile>> = store.tiles_around(store.tile_of(p.x, p.z), tier.traffic_radius).cloned().collect();
        // Most changes happen in the distance and leave the streets around the player alone.
        if tiles.len() == ambient.graph_tiles.len() && tiles.iter().zip(&ambient.graph_tiles).all(|(a, b)| Arc::ptr_eq(a, b)) {
            return;
        }
        ambient.graph_tiles.clone_from(&tiles);
        ambient.graph_task = Some(AsyncComputeTaskPool::get().spawn(async move {
            let tiles: Vec<&WorldTile> = tiles.iter().map(|t| &**t).collect();
            let graph = RoadGraph::from_world_tiles(tiles.iter().copied());
            next_frame().await;
            let walks = WalkNet::build(&graph, &tiles);
            (graph, walks)
        }));
    }
}

fn vehicle_target(tier: &TierConfig, time_s: f64) -> usize {
    (tier.traffic_count as f32 * traffic_at(time_s)).round() as usize
}

fn walker_target(tier: &TierConfig, time_s: f64) -> usize {
    (tier.walker_count as f32 * activity_at(time_s)).round() as usize
}

#[allow(clippy::too_many_arguments)]
fn step_simulations(
    time: Res<Time>,
    mut ctrl: ResMut<VehicleControlState>,
    debug: Res<DebugOverlayState>,
    tier: Res<TierConfig>,
    store: Res<WorldTileStore>,
    graph: Res<LiveRoadGraph>,
    mut transit: ResMut<LiveTransitSim>,
    mut traffic: ResMut<LiveTrafficSim>,
    mut npcs: ResMut<LiveNpcSim>,
    mut ambient: ResMut<Ambient>,
    mut repop: Local<f32>,
    player: Query<(&Transform, &PlayerExplorer)>,
) {
    let dt = f64::from(time.delta_secs().min(0.1) * ctrl.time_scale * debug.time_speed_multiplier);
    if dt <= 0.0 {
        return;
    }
    ctrl.world_time_s = (ctrl.world_time_s + dt).rem_euclid(86_400.0);
    ambient.clock_s = ctrl.world_time_s;
    let weather = debug.weather_override.unwrap_or(ctrl.weather);
    // Movement near the player stays plausible even at a high clock rate.
    let motion = dt.min(0.2);
    transit.0.step(dt, ctrl.world_time_s, debug.tw_chaos);
    if !graph.0.edges.is_empty() {
        // Drivers stop for people on crossings and for the player, unless he hovers above the street.
        let blockers = &mut traffic.0.blockers;
        blockers.clear();
        blockers.extend(ambient.walkers.iter().filter(|w| w.crossing).map(|w| Blocker { pos: w.pos, radius_m: 0.3, gate: false }));
        if let Some(p) = player.iter().next().map(|t| t.0.translation) {
            for t in store.tiles_around(store.tile_of(p.x, p.z), 1) {
                let c = store.tile_corner(t.tile.tile_id);
                for x in &t.detail.crossings {
                    if !is_closed(&ambient.cars, store.to_world(c.x + x.pos[0], c.z - x.pos[1])) {
                        continue;
                    }
                    for side in [-1.0f32, 1.0] {
                        // Middle of the right-hand lane before the arm; narrow lanes have only one.
                        let d = x.dir.map(|v| v * side);
                        let (u, v) = (-x.half_tracks - 1.8, if x.half_width < 2.5 { 0.0 } else { x.half_width * 0.5 });
                        let q = [x.pos[0] + d[0] * u + d[1] * v, x.pos[1] + d[1] * u - d[0] * v];
                        blockers.push(Blocker { pos: store.to_world(c.x + q[0], c.z - q[1]), radius_m: 1.2, gate: true });
                    }
                }
            }
        }
        ambient.crowd.yield_to = None;
        if let Some((tf, ex)) = player.iter().next().filter(|(_, ex)| ctrl.riding.is_none() && ex.floor_offset_m < 2.0) {
            let forward = Vec3::new(-ex.yaw_rad.sin(), 0.0, -ex.yaw_rad.cos());
            let at = body_position(tf, ex);
            let (spine, radius_m): (&[f32], f64) = match ctrl.active_vehicle {
                None => (&[0.0], 0.35),
                Some(VehicleKind::Scooter125cc | VehicleKind::YouBike) => (&[-0.6, 0.6], 0.4),
                Some(_) => (&[-1.35, 0.0, 1.35], 0.95),
            };
            for s in spine {
                let p = at + forward * *s;
                blockers.push(Blocker { pos: store.to_world(p.x, p.z), radius_m, gate: false });
            }
            ambient.crowd.yield_to = Some(store.to_world(at.x, at.z));
        }
        traffic.0.step(&graph.0, motion, ctrl.world_time_s, debug.tw_chaos);
        ambient.crowd.raining = weather != WeatherState::Sunny;
        ambient.crowd.step(motion, ctrl.world_time_s);
    }
    npcs.0.step(dt, ctrl.world_time_s, weather);
    *repop += time.delta_secs();
    if *repop > 1.0 {
        *repop = 0.0;
        if let Some(p) = player.iter().next().map(|t| t.0.translation) {
            let count = walker_target(&tier, ctrl.world_time_s);
            ambient.crowd.repopulate(store.to_world(p.x, p.z), count, 45.0, 230.0);
            traffic.0.populate(&graph.0, vehicle_target(&tier, ctrl.world_time_s), store.to_world(p.x, p.z), 160.0);
        }
    }
}

/// Collects this frame's instances and moves a riding player along.
#[allow(clippy::too_many_arguments)]
pub fn sync_actors(
    time: Res<Time>,
    store: Res<WorldTileStore>,
    graph: Res<LiveRoadGraph>,
    traffic: Res<LiveTrafficSim>,
    transit: Res<LiveTransitSim>,
    npcs: Res<LiveNpcSim>,
    mut ctrl: ResMut<VehicleControlState>,
    mut ambient: ResMut<Ambient>,
    mut actors: ResMut<Actors>,
    mut obstacles: ResMut<Obstacles>,
    debug: Res<DebugOverlayState>,
    mut queue_age_s: Local<f32>,
    mut player: Query<(&mut Transform, &mut PlayerExplorer)>,
) {
    let Some((mut ptf, mut ex)) = player.iter_mut().next() else { return };
    let raining = debug.weather_override.unwrap_or(ctrl.weather) != WeatherState::Sunny;
    let [e, n] = store.to_world(ptf.translation.x, ptf.translation.z);
    let ambient = &mut *ambient;
    let mut seat: Option<(Vec3, f32)> = None;
    let near = |x: f32, z: f32, d: f32| (x - ptf.translation.x).abs() < d && (z - ptf.translation.z).abs() < d;

    // What the player may bump into this frame.
    let solid = &mut obstacles.0;
    solid.clear();
    let mover = |p: Vec2, yaw: f32, half: [f32; 2], z: f32| Mover {
        p: [p.x, -p.y],
        dir: [-yaw.sin(), yaw.cos()],
        half,
        z,
    };
    const SOLID_RANGE_M: f32 = 30.0;

    if let Some(rail) = &ambient.rail {
        rail.cars_near(e, n, TRAIN_RANGE_M, ctrl.world_time_s, &mut ambient.cars);
        for c in &ambient.cars {
            let p = store.to_local(c.pos[0], c.pos[1]);
            let yaw = (-c.dir[0]).atan2(c.dir[1]) as f32;
            let pitch = c.dir[2].asin() as f32;
            let at = Vec3::new(p.x, c.pos[2] as f32, p.y);
            let end = if c.car == 0 { 1 } else if c.car + 1 == c.cars { 2 } else { 0 };
            let mine = matches!(ctrl.riding, Some(Ride::Train { line, train, car }) if line == c.line && train == c.train && car == c.car);
            let pose = Transform::from_translation(at).with_rotation(Quat::from_euler(EulerRot::YXZ, yaw, pitch, 0.0));
            if mine {
                seat = Some((pose * Cabin::rail(c.kind).eye(), yaw));
                actors.frame.push((cabin_model(Some(c.kind)), pose));
            }
            if near(p.x, p.y, SOLID_RANGE_M) {
                solid.push(mover(p, yaw, [9.8, 1.45], at.y));
            }
            actors.frame.push((train_model(c.kind, end), pose));
        }
    }

    let blink = (time.elapsed_secs() * 1.6).fract() < 0.5;
    ambient.vehicles = traffic.0.vehicle_world_poses(&graph.0);
    let glide = 1.0 - (-7.0 * time.delta_secs()).exp();
    for (i, v) in ambient.vehicles.iter().enumerate() {
        let fresh = ShownVehicle::new(v.id, v.position, v.heading_rad);
        if ambient.shown.len() == i {
            ambient.shown.push(fresh);
        }
        // Vehicles that left the simulation leave gaps in the list.
        if let Some(j) = (i + 1..ambient.shown.len()).find(|_| ambient.shown[i].id != v.id).and_then(|j| (j..ambient.shown.len()).find(|j| ambient.shown[*j].id == v.id)) {
            ambient.shown.swap(i, j);
        }
        let s = &mut ambient.shown[i];
        if s.id != v.id || (s.pos[0] - v.position[0]).hypot(s.pos[1] - v.position[1]) > 14.0 {
            *s = fresh;
        }
        s.follow(v.position, v.heading_rad, glide, time.delta_secs(), v.kind);
        let p = store.to_local(s.pos[0], s.pos[1]);
        if !near(p.x, p.y, 900.0) {
            continue;
        }
        // Bridges, ramps and tunnels know their height; every other road lies on the ground.
        let drawn = store.surface(p.x, p.y, v.graded.then_some(v.z));
        let y = if v.graded && (drawn - v.z).abs() > 1.2 { v.z } else { drawn };
        let at = Vec3::new(p.x, y, p.y);
        if near(p.x, p.y, SOLID_RANGE_M) {
            solid.push(mover(p, -s.heading_rad, [vehicle_length(v.kind) as f32 * 0.5, vehicle_width(v.kind) as f32 * 0.5], y));
        }
        let model = if raining && v.kind == VehicleKind::Scooter125cc { rainy_scooter_model(v.id) } else { vehicle_model(v.kind, v.id) };
        let close = near(p.x, p.y, 150.0);
        let pose = Transform::from_translation(at).with_rotation(if close { slope_pose(&store, at, -s.heading_rad, v) * Quat::from_rotation_z(s.lean_rad) } else { Quat::from_rotation_y(-s.heading_rad) });
        if ctrl.riding == Some(Ride::StreetBus(v.id)) {
            seat = Some((pose * Cabin::bus().eye(), -s.heading_rad));
            actors.frame.push((cabin_model(None), pose));
        }
        actors.push_rolling(if v.braking { braking(model) } else { model }, pose, if close { wheel_tag(s.rolled_m, s.steer_rad) } else { 0 });
        if let Some(side) = v.signal.filter(|_| blink && close) {
            actors.frame.push((turn_model(v.kind, side == Side::Right), pose));
        }
        if v.siren && (time.elapsed_secs() * 4.0).fract() < 0.5 {
            actors.frame.push((HAZARD_LIGHTS, pose));
        }
    }
    ambient.shown.truncate(ambient.vehicles.len());
    for h in traffic.0.illegal_parking_world_poses(&graph.0) {
        let p = store.to_local(h.position[0], h.position[1]);
        let tf = Transform::from_xyz(p.x, store.sample_elevation(p.x, p.y), p.y).with_rotation(Quat::from_rotation_y(-h.heading_rad));
        if near(p.x, p.y, SOLID_RANGE_M) {
            solid.push(mover(p, -h.heading_rad, [2.3, 0.9], tf.translation.y));
        }
        actors.frame.push((vehicle_model(VehicleKind::PrivateCar, 3), tf));
        if blink {
            actors.frame.push((HAZARD_LIGHTS, tf));
        }
    }
    for b in &transit.0.buses {
        let p = store.to_local(b.position[0], b.position[1]);
        let mine = ctrl.riding == Some(Ride::Bus(b.id));
        if !mine && !near(p.x, p.y, 900.0) {
            continue;
        }
        let y = store.surface(p.x, p.y, ambient.buses.get(&b.id).map(|s| s.0));
        let (height, shown) = ambient.buses.entry(b.id).or_insert((y, ShownVehicle::new(b.id, b.position, b.heading_rad)));
        *height = y;
        shown.follow(b.position, b.heading_rad, 1.0, time.delta_secs(), VehicleKind::CityBus);
        let pose = Transform::from_xyz(p.x, y, p.y).with_rotation(Quat::from_rotation_y(-b.heading_rad));
        if mine {
            seat = Some((pose * Cabin::bus().eye(), -b.heading_rad));
            actors.frame.push((cabin_model(None), pose));
        }
        if near(p.x, p.y, SOLID_RANGE_M) {
            solid.push(mover(p, -b.heading_rad, [5.9, 1.25], y));
        }
        let model = vehicle_model(VehicleKind::CityBus, bus_variant(&b.route_name));
        let halts = b.dwell_remaining_s > 0.0;
        if halts && blink && near(p.x, p.y, 150.0) {
            actors.frame.push((turn_model(VehicleKind::CityBus, true), pose));
        }
        actors.push_rolling(if halts { braking(model) } else { model }, pose, wheel_tag(shown.rolled_m, shown.steer_rad));
    }

    let walkers = &mut ambient.walkers;
    ambient.crowd.poses(walkers);
    let t = ctrl.world_time_s;
    for w in walkers.iter() {
        let p = store.to_local(w.pos[0], w.pos[1]);
        let y = store.sample_elevation(p.x, p.y);
        if near(p.x, p.y, SOLID_RANGE_M) {
            solid.push(mover(p, 0.0, [0.24, 0.24], y));
        }
        // One flipbook cycle covers a double step of 1.45 m.
        let pose = if w.speed_mps < 0.05 { 0 } else { ((t * f64::from(w.speed_mps) / 1.45 + w.id as f64 * 0.37).fract() * WALK_POSES as f64) as usize };
        let umbrella = npcs.0.npcs.get(w.id % 200).is_some_and(|a| a.umbrella_open) && !without_umbrella(w.look);
        let yaw = (-w.dir[0]).atan2(w.dir[1]) as f32;
        actors.frame.push((person_model(w.look as usize, pose, umbrella), Transform::from_xyz(p.x, y, p.y).with_rotation(Quat::from_rotation_y(yaw))));
    }

    // Lines at bus stops and food counters change slowly: once per second is plenty.
    *queue_age_s += time.delta_secs();
    if *queue_age_s > 1.0 {
        *queue_age_s = 0.0;
        ambient.queues.clear();
        collect_queues(&store, ptf.translation, t, raining, &mut ambient.queues);
    }
    for q in &ambient.queues {
        let p = store.to_local(q.pos[0], q.pos[1]);
        let y = store.sample_elevation(p.x, p.y);
        if near(p.x, p.y, SOLID_RANGE_M) {
            solid.push(mover(p, 0.0, [0.24, 0.24], y));
        }
        let model = if q.sits { sitting_model(q.look as usize) } else { person_model(q.look as usize, 0, raining && q.look % 7 < 5) };
        actors.frame.push((model, Transform::from_xyz(p.x, y, p.y).with_rotation(Quat::from_rotation_y(q.yaw))));
    }

    if ctrl.riding.is_some() {
        if let Some((at, yaw)) = seat {
            // Turn with the vehicle but keep the player's own look direction.
            ptf.translation = at;
            ex.follow_m = 0.0;
            let turn = (yaw - ex.lean_roll_rad + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
            if turn.abs() < 0.5 {
                ex.yaw_rad += turn;
            } else {
                ex.yaw_rad = yaw;
            }
            // While riding, the roll field remembers the vehicle heading.
            ex.lean_roll_rad = yaw;
            ptf.rotation = Quat::from_euler(EulerRot::YXZ, ex.yaw_rad, ex.pitch_rad, 0.0);
            ex.foot_y = at.y - 1.6;
        } else {
            // The vehicle left the simulated area (end of the line).
            ctrl.riding = None;
            ex.lean_roll_rad = 0.0;
            ex.settle = true;
        }
    }
}

/// Somebody waiting at a bus stop or a shop.
pub struct Waiting {
    pos: [f64; 2],
    yaw: f32,
    look: u32,
    sits: bool,
}

const QUEUE_RANGE_M: f32 = 90.0;
const MAX_WAITING: usize = 40;

fn collect_queues(store: &WorldTileStore, at: Vec3, time_s: f64, raining: bool, out: &mut Vec<Waiting>) {
    for t in store.tiles_around(store.tile_of(at.x, at.z), 1) {
        let c = store.tile_corner(t.tile.tile_id);
        let stops = t.detail.items.iter().filter(|i| i.kind == ItemKind::BusStop).map(|i| {
            // The line starts beside the shelter and follows the kerb.
            (QueueFor::Bus, i.pos, i.dir, 2.9, 0.1)
        });
        let counters = t
            .detail
            .signs
            .iter()
            .filter(|s| s.kind == SignKind::ShopFascia && matches!(s.shop, Some(ShopKind::BubbleTea | ShopKind::Breakfast | ShopKind::Restaurant)))
            .map(|s| (QueueFor::Food, s.pos, s.dir, 0.6, 0.9));
        // People rest on every other bench by day, on few at night and on none in the rain.
        let busy = if raining { 0 } else { (activity_at(time_s) * 6.0).ceil() as u64 };
        for i in t.detail.items.iter().filter(|i| i.kind == ItemKind::Bench) {
            let at_x = [c.x + i.pos[0], c.z - i.pos[1]];
            // Somebody else sits there every twenty minutes.
            let seed = (f64::from(i.pos[0]) * 53.0 + f64::from(i.pos[1]) * 19.0 + (time_s / 1200.0).floor() * 7.0) as u64;
            if (at_x[0] - at.x).hypot(at_x[1] - at.z) > QUEUE_RANGE_M || out.len() >= MAX_WAITING {
                continue;
            }
            for (k, side) in [-0.42f32, 0.42].into_iter().enumerate() {
                if (seed / (1 + 5 * k as u64)) % 11 < busy {
                    out.push(Waiting { pos: store.to_world(at_x[0] - i.dir[1] * side, at_x[1] - i.dir[0] * side), yaw: (-i.dir[0]).atan2(i.dir[1]), look: (seed / 3) as u32 + k as u32 * 4, sits: true });
                }
            }
        }
        let stalls = t.detail.items.iter().filter(|i| i.kind == ItemKind::FoodStall).map(|i| (QueueFor::Food, i.pos, i.dir, -0.4, 1.3));
        for (what, pos, dir, start, forward) in stops.chain(counters).chain(stalls) {
            let (dx, dz) = (c.x + pos[0] - at.x, c.z - pos[1] - at.z);
            let seed = (f64::from(t.tile.tile_id[0]) * 977.0 + f64::from(pos[0]) * 31.0 + f64::from(pos[1]) * 17.0) as i64 as u64;
            // Every third counter is popular.
            if dx.hypot(dz) > QUEUE_RANGE_M || (what == QueueFor::Food && !seed.is_multiple_of(3)) {
                continue;
            }
            let along = [-dir[1], dir[0]];
            for q in queue_places(what, seed, time_s) {
                let (u, v) = (start + q.behind_m, forward + q.aside_m);
                let p = [pos[0] + along[0] * u + dir[0] * v, pos[1] + along[1] * u + dir[1] * v];
                let z = t.detail.ground.height(p[0].clamp(0.0, 256.0), p[1].clamp(0.0, 256.0));
                let blocked = !(0.0..256.0).contains(&p[0])
                    || !(0.0..256.0).contains(&p[1])
                    || on_carriageway(&t.tile.roads, &t.detail.roads, None, p[0], p[1], 0.3)
                    || t.solids.push_out(p, 0.25, z, false).is_some();
                if blocked {
                    continue;
                }
                if out.len() >= MAX_WAITING {
                    return;
                }
                // Everybody looks towards the head of the line.
                out.push(Waiting {
                    pos: store.to_world(c.x + p[0], c.z - p[1]),
                    yaw: along[0].atan2(-along[1]) + q.turn_rad,
                    look: q.look,
                    sits: false,
                });
            }
        }
    }
}

/// Orientation of a vehicle: heading plus the pitch of the road under its axles.
fn slope_pose(store: &WorldTileStore, at: Vec3, yaw: f32, v: &VehicleWorldPose) -> Quat {
    let half = vehicle_length(v.kind) as f32 * 0.35;
    let forward = Vec3::new(-yaw.sin(), 0.0, -yaw.cos()) * half;
    let y = |p: Vec3| store.surface(p.x, p.z, Some(at.y));
    let pitch = (y(at + forward) - y(at - forward)).atan2(2.0 * half);
    Quat::from_euler(EulerRot::YXZ, yaw, if pitch.abs() < 0.3 { pitch } else { 0.0 }, 0.0)
}

fn compass_label(yaw_rad: f32) -> &'static str {
    let deg = (-yaw_rad).to_degrees().rem_euclid(360.0);
    match ((deg + 22.5) / 45.0) as usize % 8 {
        0 => "北 N",
        1 => "東北 NE",
        2 => "東 E",
        3 => "東南 SE",
        4 => "南 S",
        5 => "西南 SW",
        6 => "西 W",
        _ => "西北 NW",
    }
}

#[allow(clippy::too_many_arguments)]
fn update_status_hud_throttled(
    time: Res<Time>,
    mut timer: Local<f32>,
    store: Res<WorldTileStore>,
    streamed: Res<StreamedTiles>,
    graph: Res<LiveRoadGraph>,
    ctrl: Res<VehicleControlState>,
    mut debug: ResMut<DebugOverlayState>,
    tier: Res<TierConfig>,
    traffic: Res<LiveTrafficSim>,
    transit: Res<LiveTransitSim>,
    ambient: Res<Ambient>,
    player: Query<(&Transform, &PlayerExplorer)>,
    (mut hud, nav): (ResMut<HudPanels>, Res<Navigator>),
) {
    *timer += time.delta_secs();
    if *timer < 0.2 {
        return;
    }
    *timer = 0.0;
    let Some((tf, ex)) = player.iter().next() else { return };
    let body = body_position(tf, ex);
    let (x, z) = (body.x, body.z);
    let [e, n] = store.to_world(x, z);
    let tile = store.world_tile(store.tile_of(x, z));
    let (fallback_county, district) = county_and_district_at(e, n);
    let county = store.overview.as_ref().and_then(|o| o.county(e, n)).unwrap_or(fallback_county.label());
    let place = tile.and_then(|t| t.detail.place.as_deref()).unwrap_or(district);
    let road = graph.0.nearest_road_name(e, n).map(|r| format!("｜{r}")).unwrap_or_default();
    let mut extra = String::new();
    if let Some(b) = store.building_at(x, z) {
        let floor = (ex.floor_offset_m / 3.4).floor() as u32 + 1;
        extra.push_str(&format!("\n室內：{} ({:?}) {floor}F/{}F", b.name.as_deref().unwrap_or("建築內部"), b.usage, b.floors));
    }
    if let Some(i) = transit.0.nearest_stop_eta(e, n, 32.0) {
        extra.push_str(&format!("\n站牌：{}｜{} 路 約 {:.0} 秒進站（按 B 上車）", i.stop_name, i.route_name, i.eta_s));
    }
    if let (Some(Ride::Train { line, .. }), Some(rail)) = (ctrl.riding, &ambient.rail) {
        extra.push_str(&format!("\n搭乘：{}（按 B 下車）", rail.lines.get(line).map_or("列車", |l| l.name.as_str())));
    } else if ctrl.riding.is_none() && ambient.cars.iter().any(|c| (c.pos[0] - e).hypot(c.pos[1] - n) < BOARDING_RANGE_M) {
        extra.push_str("\n列車就在旁邊（按 B 上車）");
    }
    if let Some(text) = nav.describe([e, n], ex.yaw_rad) {
        extra.push_str(&format!("\n{text}"));
    }
    let vehicle = match (ctrl.riding, ctrl.active_vehicle) {
        (Some(Ride::Train { .. }), _) => "搭乘列車中",
        (Some(_), _) => "搭乘公車中",
        (_, None) => "步行",
        (_, Some(VehicleKind::Scooter125cc)) => "機車 125cc",
        (_, Some(VehicleKind::SedanTaxi)) => "計程車",
        (_, Some(VehicleKind::PrivateCar)) => "自小客車",
        (_, Some(VehicleKind::YouBike)) => "YouBike",
        (_, Some(VehicleKind::CityBus)) => "公車",
        (_, Some(VehicleKind::Truck)) => "貨車",
    };
    let weather = match debug.weather_override.unwrap_or(ctrl.weather) {
        WeatherState::Sunny => "晴",
        WeatherState::AfternoonThunderstorm => "午後雷陣雨",
        WeatherState::PlumRain => "梅雨",
        WeatherState::Typhoon => "颱風",
    };
    let mode = match ctrl.driving_mode {
        DrivingMode::Arcade => "街機",
        DrivingMode::Simulation => "擬真",
    };
    hud.set(
        HudSlot::Status,
        format!(
            "{county}・{place}{road}\n{} | 海拔 {:.0}m | {:02}:{:02} | {weather} | {vehicle} {:.0} km/h（{mode}）\nN 全台旅行 | I 大地圖／導航 | J 小地圖 | Tab 載具 | B 上下車 | V 視角 | P 街拍 | O 畫質 | X 靜音 , . 音量 | F1 God Mode{extra}",
            compass_label(ex.yaw_rad),
            ex.foot_y + ex.floor_offset_m,
            (ctrl.world_time_s / 3600.0) as u32,
            ((ctrl.world_time_s % 3600.0) / 60.0) as u32,
            ex.current_speed_mps.abs() * 3.6,
        ),
    );
    let source = tile.map_or("載入中", |t| source_label(t.detail.source));
    hud.set(HudSlot::Credit, format!("{}｜{source}", store.attribution));
    if debug.panel_open {
        let (r, c) = store.loaded_chunks();
        let builds = streamed.builds.max(1);
        debug.stats_line = format!(
            "分級 {} | 區塊 {r}+{c} | 圖磚建置 {builds} 次 | 車輛 {} | 行人 {} | 列車車廂 {} | 紅線臨停 {} | 成功繞道 {} | 路線公車 {}",
            tier.tier.label(),
            traffic.0.vehicles.len(),
            ambient.walkers.len(),
            ambient.cars.len(),
            traffic.0.illegal_parkings.len(),
            traffic.0.successful_detours,
            transit.0.buses.len(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scooters_lean_into_curves_and_wheels_roll() {
        let mut s = ShownVehicle::new(0, [0.0, 0.0], 0.0);
        let (dt, speed, rate) = (1.0 / 60.0, 8.0f32, 0.6f32);
        let (mut pos, mut heading) = ([0.0f64; 2], 0.0f32);
        for _ in 0..120 {
            // Clockwise, to the right.
            heading += rate * dt;
            pos[0] += f64::from(heading.sin() * speed * dt);
            pos[1] += f64::from(heading.cos() * speed * dt);
            s.follow(pos, heading, 1.0, dt, VehicleKind::Scooter125cc);
        }
        assert!((s.rolled_m - 16.0).abs() < 0.1, "{}", s.rolled_m);
        assert!((s.lean_rad + (rate * speed / 9.81).atan()).abs() < 0.03, "{}", s.lean_rad);
        assert!(s.steer_rad < -0.05);
        for _ in 0..120 {
            s.follow(pos, heading, 1.0, dt, VehicleKind::Scooter125cc);
        }
        assert!(s.lean_rad.abs() < 0.01);
    }
}
