//! Arcade/Sim dual-mode vehicle control (scooter, taxi, YouBike), transit boarding (bus, metro, rail),
//! live AI traffic, pedestrians and trains around the player, and a throttled 5 Hz live status HUD.

use std::collections::HashMap;
use std::sync::Arc;

use bevy::prelude::*;
use bevy::tasks::{block_on, futures_lite::future, AsyncComputeTaskPool, Task};
use tw_core::fuel::{FuelSpec, LOW_FUEL};
use tw_core::contracts::{PlayerTransform, TransitV1, WeatherState, SCHEMA_VERSION_V1};
use tw_core::collision::{Mover, MoverKind};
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

use crate::actors::{braking, bus_variant, cabin_model, person_model, rainy_scooter_model, sitting_model, train_model, turn_model, vehicle_model, wheel_tag, wreck_model, Actors, HAZARD_LIGHTS};
use crate::big_map::Navigator;
use crate::frame_gate::next_frame;
use crate::physics_bridge::{ActiveDeltaStore, InteractionToast};
use crate::props::WALK_POSES;
use crate::scenery::Cabin;
use crate::storage;
use crate::tier_config::TierConfig;
use crate::world_stream::{body_of, body_position, source_label, ExplosionEvent, JsonAsset, Obstacles, OriginSet, PlayerExplorer, PlayerImpact, StreamedTiles, TravelRequest, WallImpact, WorldTileStore};

const BOARDING_RANGE_M: f64 = 24.0;
const TRAIN_RANGE_M: f64 = 1_600.0;
const PARKED_ID_BASE: usize = 2_000_000;
const QUEUE_ID_BASE: usize = 3_000_000;

/// Vehicle the player rides as a passenger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ride {
    /// Scheduled bus of [`LiveTransitSim`].
    Bus(usize),
    /// Bus of the ambient traffic.
    StreetBus(usize),
    Train { line: usize, train: u32, car: u8 },
}

/// Active player horn triggered with `H` while driving.
#[derive(Debug, Clone, Copy, Message)]
pub struct PlayerHorn;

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
    /// Remaining alarm seconds for bumped illegally-parked cars.
    parked_alarms: HashMap<usize, f32>,
    /// Recoil offset `[east, north]` and remaining seconds for bumped queued pedestrians.
    queue_recoils: HashMap<usize, ([f32; 2], f32)>,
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

    pub fn walkers(&self) -> &[WalkerPose] {
        &self.walkers
    }

    pub fn rescue_near(&mut self, center: [f64; 2], radius_m: f64) -> usize {
        self.crowd.rescue_near(center, radius_m)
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

/// Tracks visited Taiwanese landmarks for the travel stamp passport (集章護照).
#[derive(Debug, Default, Resource)]
pub struct StampPassport {
    pub visited: std::collections::HashSet<usize>,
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
            .init_resource::<StampPassport>()
            .add_message::<PlayerHorn>()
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
                parked_alarms: HashMap::new(),
                queue_recoils: HashMap::new(),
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
                    handle_player_impacts,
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
        Some(VehicleKind::PrivateCar) => Some(VehicleKind::CityBus),
        Some(VehicleKind::CityBus) => Some(VehicleKind::Truck),
        Some(VehicleKind::Truck) => Some(VehicleKind::YouBike),
        Some(VehicleKind::YouBike) => None,
    }
}

/// Returns the nearest gas pump or battery swap cabinet within `16.0 m` of `(x, z)` in Bevy space.
fn nearest_service_station(store: &WorldTileStore, x: f32, z: f32) -> Option<ItemKind> {
    let mut best: Option<(f32, ItemKind)> = None;
    for t in store.tiles_around(store.tile_of(x, z), 1) {
        let c = store.tile_corner(t.tile.tile_id);
        for item in &t.detail.items {
            if matches!(item.kind, ItemKind::FuelPump | ItemKind::BatterySwap) {
                let d = Vec2::new(c.x + item.pos[0] - x, c.z - item.pos[1] - z).length();
                if d < 16.0 && best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, item.kind));
                }
            }
        }
        // Also allow refueling right beside any building mapped as `ShopKind::Fuel`.
        for (b, ex) in t.tile.buildings.iter().zip(&t.detail.buildings) {
            if ex.shops.iter().any(|s| s.kind == ShopKind::Fuel) && !b.footprint.is_empty() {
                let n = b.footprint.len() as f64;
                let cx = b.footprint.iter().map(|p| p[0]).sum::<f64>() / n;
                let cy = b.footprint.iter().map(|p| p[1]).sum::<f64>() / n;
                let d = Vec2::new(c.x + cx as f32 - x, c.z - cy as f32 - z).length();
                if d < 22.0 && best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, ItemKind::FuelPump));
                }
            }
        }
    }
    best.map(|(_, k)| k)
}

#[allow(clippy::too_many_arguments)]
fn handle_driving_and_boarding_inputs(
    keys: Res<ButtonInput<KeyCode>>,
    store: Res<WorldTileStore>,
    mut ambient: ResMut<Ambient>,
    mut ctrl: ResMut<VehicleControlState>,
    mut transit: ResMut<LiveTransitSim>,
    nav: Res<Navigator>,
    mut player: Query<(&Transform, &mut PlayerExplorer)>,
    obstacles: Res<Obstacles>,
    mut toast: ResMut<InteractionToast>,
    mut horn: MessageWriter<PlayerHorn>,
) {
    let Some((tf, mut ex)) = player.iter_mut().next() else { return };
    if ctrl.menu_open {
        return;
    }
    if keys.just_pressed(KeyCode::KeyH) && ctrl.active_vehicle.is_some() && ctrl.riding.is_none() {
        horn.write(PlayerHorn);
        let at = body_position(tf, &ex);
        let fwd = Vec2::new(-ex.yaw_rad.sin(), -ex.yaw_rad.cos());
        let right = Vec2::new(ex.yaw_rad.cos(), -ex.yaw_rad.sin());
        let here = store.to_world(at.x, at.z);
        let mut alerted = 0usize;
        let targets: Vec<(usize, [f64; 2])> = ambient
            .walkers
            .iter()
            .filter_map(|w| {
                let d = Vec2::new((w.pos[0] - here[0]) as f32, -(w.pos[1] - here[1]) as f32);
                let dist = d.length();
                if dist > 12.0 || dist < 0.1 || d.dot(fwd) < 0.0 {
                    return None;
                }
                let side = if d.dot(right) >= 0.0 { 1.0 } else { -1.0 };
                Some((w.id, [f64::from(right.x * side), f64::from(-right.y * side)]))
            })
            .collect();
        for (id, dir) in targets {
            ambient.crowd.knock_walker(id, dir, 1.4);
            alerted += 1;
        }
        toast.message = if alerted > 0 { format!("嗶嗶！（{alerted} 名行人讓路）") } else { "嗶嗶！".to_string() };
        toast.timer_s = 0.9;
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

    if ctrl.active_vehicle.is_some() && ctrl.riding.is_none() {
        if keys.just_pressed(KeyCode::KeyY) {
            ex.high_beam = !ex.high_beam;
            toast.message = if ex.high_beam { "🔦 遠光燈：開" } else { "🔦 遠光燈：關" }.to_string();
            toast.timer_s = 1.1;
        }
        if keys.just_pressed(KeyCode::KeyC) {
            ex.hazard_lights = !ex.hazard_lights;
            toast.message = if ex.hazard_lights { "⚠ 雙黃警示燈：開" } else { "⚠ 雙黃警示燈：關" }.to_string();
            toast.timer_s = 1.1;
        }
        if keys.just_pressed(KeyCode::KeyG) {
            if let Some(station) = nearest_service_station(&store, body.x, body.z) {
                ex.fuel_level = 1.0;
                ex.vehicle_hp = 1.0;
                ex.flat_tire = false;
                ex.vehicle_burning_s = 0.0;
                toast.message = match station {
                    ItemKind::BatterySwap => "🔋 換電完成！電量 100%",
                    _ => "⛽ 加滿油並完成車輛檢修！",
                }
                .to_string();
                toast.timer_s = 2.2;
            }
        }
        if keys.just_pressed(KeyCode::Digit1) {
            ex.dash_backlight_blue = !ex.dash_backlight_blue;
            toast.message = if ex.dash_backlight_blue { "儀表背光：冰藍" } else { "儀表背光：紅橘" }.to_string();
            toast.timer_s = 1.1;
        }
        if keys.just_pressed(KeyCode::Digit2) {
            if ctrl.active_vehicle == Some(VehicleKind::Scooter125cc) {
                ex.scooter_trunk_items = (ex.scooter_trunk_items + 1) % 3;
                ex.trunk_open = !ex.trunk_open;
                toast.message = format!("🛵 機車後箱（{}／2 件物品）", ex.scooter_trunk_items);
            } else {
                ex.door_open = !ex.door_open;
                toast.message = if ex.door_open { "🚪 車門：開啟" } else { "🚪 車門：關閉" }.to_string();
            }
            toast.timer_s = 1.3;
        }
        if keys.just_pressed(KeyCode::Digit3) {
            match (ex.hood_open, ex.trunk_open) {
                (false, false) => {
                    ex.hood_open = true;
                    toast.message = "🔧 引擎蓋：開啟".to_string();
                }
                (true, false) => {
                    ex.hood_open = false;
                    ex.trunk_open = true;
                    toast.message = "🧳 後車廂：開啟".to_string();
                }
                _ => {
                    ex.hood_open = false;
                    ex.trunk_open = false;
                    toast.message = "🔧 引擎蓋／後車廂：關閉".to_string();
                }
            }
            toast.timer_s = 1.3;
        }
        if keys.just_pressed(KeyCode::Digit4) && ctrl.active_vehicle == Some(VehicleKind::SedanTaxi) {
            ex.taxi_status = (ex.taxi_status + 1) % 3;
            if ex.taxi_status == 1 {
                ex.trip_m = 0.0;
            }
            toast.message = match ex.taxi_status {
                0 => "🚕 計程車狀態：空車",
                1 => "🚕 計程車狀態：載客（開始跳表）",
                _ => "🚕 計程車狀態：停駛",
            }
            .to_string();
            toast.timer_s = 1.5;
        }
        if keys.just_pressed(KeyCode::Digit6) {
            ex.engine_on = !ex.engine_on;
            ex.cruise_mps = None;
            ex.autopilot = false;
            toast.message = if ex.engine_on { "🔑 引擎已啟動" } else { "🔑 引擎已熄火" }.to_string();
            toast.timer_s = 1.3;
        }
        if keys.just_pressed(KeyCode::Digit7) {
            if nav.to.is_some() {
                ex.autopilot = !ex.autopilot;
                ex.cruise_mps = None;
                toast.message = if ex.autopilot { "🤖 自動駕駛至導航目的地：開" } else { "🤖 自動駕駛：關" }.to_string();
            } else if ex.cruise_mps.is_some() {
                ex.cruise_mps = None;
                toast.message = "🚗 定速巡航：關".to_string();
            } else {
                let spd = ex.current_speed_mps.max(8.0);
                ex.cruise_mps = Some(spd);
                toast.message = format!("🚗 定速巡航：{:.0} km/h", spd * 3.6);
            }
            toast.timer_s = 1.5;
        }
        if keys.just_pressed(KeyCode::Digit8) {
            ex.fog_lights = !ex.fog_lights;
            toast.message = if ex.fog_lights { "🌫 霧燈：開" } else { "🌫 霧燈：關" }.to_string();
            toast.timer_s = 1.1;
        }
        if keys.just_pressed(KeyCode::Digit9) {
            const PAINTS: [&str; 6] = ["珍珠白", "曜石黑", "鋼鐵銀", "競速紅", "寶石藍", "計程黃"];
            ex.paint_idx = (ex.paint_idx + 1) % 6;
            toast.message = format!("🎨 車身烤漆：{}", PAINTS[usize::from(ex.paint_idx)]);
            toast.timer_s = 1.2;
        }
        if keys.just_pressed(KeyCode::Digit0) {
            ex.helmet_on = !ex.helmet_on;
            toast.message = if ex.helmet_on { "🪖 安全帽／雨衣：已穿戴" } else { "🪖 安全帽／雨衣：已脫下" }.to_string();
            toast.timer_s = 1.2;
        }
        if keys.just_pressed(KeyCode::Minus) {
            const PLATES: [&str; 6] = ["TPE-8888", "ABC-1234", "NTW-5200", "RDE-0101", "EVG-9999", "KHH-6666"];
            let next = PLATES.iter().position(|p| *p == ex.license_plate).map_or(0, |i| (i + 1) % PLATES.len());
            ex.license_plate = PLATES[next].to_string();
            toast.message = format!("🪪 車牌已更換：{}", ex.license_plate);
            toast.timer_s = 1.4;
        }
        if keys.just_pressed(KeyCode::Equal) {
            if ctrl.active_vehicle == Some(VehicleKind::Scooter125cc) {
                ex.tandem_passenger = !ex.tandem_passenger;
                toast.message = if ex.tandem_passenger { "🛵 機車雙載：乘客已上車" } else { "🛵 機車雙載：乘客已下車" }.to_string();
                toast.timer_s = 1.4;
            } else if matches!(nearest_service_station(&store, body.x, body.z), Some(ItemKind::FuelPump)) {
                ex.car_wash_s = 3.5;
                ex.vehicle_hp = 1.0;
                toast.message = "🧼 自動洗車中… 車身煥然一新！".to_string();
                toast.timer_s = 2.4;
            }
        }
    } else if ctrl.riding.is_none() {
        if keys.just_pressed(KeyCode::KeyU) && (ex.swimming || store.water_level(body.x, body.z).is_some()) {
            ex.boat_mode = !ex.boat_mode;
            toast.message = if ex.boat_mode { "🚤 快艇模式：啟動" } else { "🚤 快艇模式：收起" }.to_string();
            toast.timer_s = 1.4;
        }
        if keys.just_pressed(KeyCode::ControlLeft) {
            ex.crouch_toggle = !ex.crouch_toggle;
            toast.message = if ex.crouch_toggle { "蹲下" } else { "起身" }.to_string();
            toast.timer_s = 0.8;
        }
        if keys.just_pressed(KeyCode::KeyT) {
            let near_taxi = ambient.vehicles.iter().any(|v| v.kind == VehicleKind::SedanTaxi && dist(v.position) < 12.0);
            if near_taxi {
                ctrl.active_vehicle = Some(VehicleKind::SedanTaxi);
                ex.taxi_status = 1;
                ex.trip_m = 0.0;
                toast.message = "🚕 招手攔到計程車！已上車（夜間加成自動計算）".to_string();
                toast.timer_s = 2.2;
            } else {
                let near_cvs = store.tiles_around(store.tile_of(body.x, body.z), 0).any(|t| {
                    let c = store.tile_corner(t.tile.tile_id);
                    t.tile.buildings.iter().zip(&t.detail.buildings).any(|(b, ex_b)| {
                        ex_b.shops.iter().any(|s| s.kind == ShopKind::Convenience)
                            && !b.footprint.is_empty()
                            && {
                                let n = b.footprint.len() as f64;
                                let cx = b.footprint.iter().map(|p| p[0]).sum::<f64>() / n;
                                let cy = b.footprint.iter().map(|p| p[1]).sum::<f64>() / n;
                                Vec2::new(c.x + cx as f32 - body.x, c.z - cy as f32 - body.z).length() < 12.0
                            }
                    })
                });
                if near_cvs {
                    let item = if ((ctrl.world_time_s as u64) & 1) == 0 { 0u8 } else { 1u8 };
                    ex.held_consumable = Some(item);
                    toast.message = if item == 0 {
                        "🛍 店員：「歡迎光臨！珍珠奶茶 65 元，謝謝光臨！」（按 5 飲用）"
                    } else {
                        "🛍 店員：「歡迎光臨！便當 85 元，微波好了請慢用！」（按 5 食用）"
                    }
                    .to_string();
                    toast.timer_s = 3.0;
                }
            }
        }
        if keys.just_pressed(KeyCode::Digit5) {
            if let Some(item) = ex.held_consumable.take() {
                toast.message = if item == 0 {
                    "🧋 喝完珍珠奶茶，精神百倍！"
                } else {
                    "🍱 吃完便當，體力恢復！"
                }
                .to_string();
                toast.timer_s = 2.0;
            }
        }
    }
    if keys.just_pressed(KeyCode::F7) {
        ex.dashcam_on = !ex.dashcam_on;
        toast.message = if ex.dashcam_on { "📹 行車紀錄器模式：開" } else { "📹 行車紀錄器模式：關" }.to_string();
        toast.timer_s = 1.3;
    }
    if keys.just_pressed(KeyCode::F5) {
        ex.drone_mode = !ex.drone_mode;
        if ex.drone_mode {
            ex.drone_return = tf.translation;
            toast.message = "🛸 空拍機視角：開（Space 爬升 / Ctrl 下降 / F5 返回）".to_string();
        } else {
            toast.message = "🛸 空拍機視角：關".to_string();
        }
        toast.timer_s = 1.8;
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
    mut traffic: ResMut<LiveTrafficSim>,
    transit: Res<LiveTransitSim>,
    npcs: Res<LiveNpcSim>,
    mut ctrl: ResMut<VehicleControlState>,
    mut ambient: ResMut<Ambient>,
    mut actors: ResMut<Actors>,
    mut obstacles: ResMut<Obstacles>,
    debug: Res<DebugOverlayState>,
    mut queue_age_s: Local<f32>,
    mut explosions: MessageWriter<ExplosionEvent>,
    mut toast: ResMut<InteractionToast>,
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
    let mover = |p: Vec2, yaw: f32, half: [f32; 2], z: f32, kind: MoverKind, id: usize| Mover {
        p: [p.x, -p.y],
        dir: [-yaw.sin(), yaw.cos()],
        half,
        z,
        kind,
        id,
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
                solid.push(mover(p, yaw, [9.8, 1.45], at.y, MoverKind::Train, c.train as usize));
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
        let launch = Vec3::new(v.launch_off[0], v.launch_off[2], -v.launch_off[1]);
        let at = Vec3::new(p.x, y, p.y) + launch;
        if near(p.x, p.y, SOLID_RANGE_M) && v.launch_off[2] < 1.2 && !v.exploded {
            solid.push(mover(p, -s.heading_rad, [vehicle_length(v.kind) as f32 * 0.5, vehicle_width(v.kind) as f32 * 0.5], y, MoverKind::Vehicle, v.id));
        }
        // Moving AI vehicles can knock an on-foot player flying!
        if ctrl.active_vehicle.is_none() && ctrl.riding.is_none() && v.speed_mps > 3.5 && !v.exploded && ex.jump_offset_m < 0.8 && ex.launch_vel.length_squared() < 1.0 {
            let dp = Vec2::new(ptf.translation.x - at.x, ptf.translation.z - at.z);
            if dp.length() < 1.65 && (ptf.translation.y - at.y - 1.2).abs() < 2.2 {
                let d = dp.normalize_or(Vec2::new(v.heading_rad.sin(), -v.heading_rad.cos()));
                let spd = v.speed_mps.clamp(4.0, 14.0);
                ex.launch_vel = Vec3::new(d.x * spd * 1.15, (spd * 0.65).clamp(4.5, 10.5), d.y * spd * 1.15);
                ex.sway.impact(spd);
                ex.injury_daze_s = 2.6;
                toast.message = "被車輛撞飛了！".to_string();
                toast.timer_s = 2.0;
            }
        }
        let model = if v.exploded {
            wreck_model(v.kind)
        } else if raining && v.kind == VehicleKind::Scooter125cc {
            rainy_scooter_model(v.id)
        } else {
            vehicle_model(v.kind, v.id)
        };
        let close = near(p.x, p.y, 150.0);
        let tumble = if v.launch_spin != 0.0 || v.exploded {
            Quat::from_euler(EulerRot::XZY, v.launch_spin, 0.0, v.launch_spin * 0.6)
        } else {
            Quat::IDENTITY
        };
        let pose = Transform::from_translation(at).with_rotation(if close { slope_pose(&store, at, -s.heading_rad, v) * Quat::from_rotation_z(s.lean_rad) * tumble } else { Quat::from_rotation_y(-s.heading_rad) * tumble });
        if ctrl.riding == Some(Ride::StreetBus(v.id)) {
            seat = Some((pose * Cabin::bus().eye(), -s.heading_rad));
            actors.frame.push((cabin_model(None), pose));
        }
        actors.push_rolling(if v.braking && !v.exploded { braking(model) } else { model }, pose, if close && !v.exploded { wheel_tag(s.rolled_m, s.steer_rad) } else { 0 });
        if let Some(side) = v.signal.filter(|_| blink && close && !v.exploded) {
            actors.frame.push((turn_model(v.kind, side == Side::Right), pose));
        }
        if v.siren && !v.exploded && (time.elapsed_secs() * 4.0).fract() < 0.5 {
            actors.frame.push((HAZARD_LIGHTS, pose));
        }
    }
    let dt = time.delta_secs();
    ambient.parked_alarms.retain(|_, t| {
        *t -= dt;
        *t > 0.0
    });
    ambient.queue_recoils.retain(|_, (_, t)| {
        *t -= dt;
        *t > 0.0
    });
    let alarm_blink = (time.elapsed_secs() * 5.0).fract() < 0.5;
    ambient.shown.truncate(ambient.vehicles.len());
    for (idx, h) in traffic.0.illegal_parking_world_poses(&graph.0).into_iter().enumerate() {
        let p = store.to_local(h.position[0], h.position[1]);
        let tf = Transform::from_xyz(p.x, store.sample_elevation(p.x, p.y), p.y).with_rotation(Quat::from_rotation_y(-h.heading_rad));
        let pid = PARKED_ID_BASE + idx;
        if near(p.x, p.y, SOLID_RANGE_M) {
            solid.push(mover(p, -h.heading_rad, [2.3, 0.9], tf.translation.y, MoverKind::Vehicle, pid));
        }
        actors.frame.push((vehicle_model(VehicleKind::PrivateCar, 3), tf));
        let alarmed = ambient.parked_alarms.contains_key(&pid);
        if if alarmed { alarm_blink } else { blink } {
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
            solid.push(mover(p, -b.heading_rad, [5.9, 1.25], y, MoverKind::Vehicle, usize::MAX - b.id));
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
    let mut gawk_spot: Option<[f64; 2]> = ambient
        .vehicles
        .iter()
        .find(|v| v.burning || v.exploded)
        .map(|v| v.position);
    for w in walkers.iter() {
        if gawk_spot.is_none() && w.injured == 2 {
            gawk_spot = Some(w.pos);
        }
        let p = store.to_local(w.pos[0], w.pos[1]);
        let y = store.sample_elevation(p.x, p.y);
        if near(p.x, p.y, SOLID_RANGE_M) && w.injured < 2 {
            solid.push(mover(p, 0.0, [0.24, 0.24], y, MoverKind::Pedestrian, w.id));
        }
        // One flipbook cycle covers a double step of 1.45 m.
        let pose = if w.speed_mps < 0.05 || w.injured == 2 { 0 } else { ((t * f64::from(w.speed_mps) / 1.45 + w.id as f64 * 0.37).fract() * WALK_POSES as f64) as usize };
        let umbrella = npcs.0.npcs.get(w.id % 200).is_some_and(|a| a.umbrella_open) && !without_umbrella(w.look) && w.injured < 2;
        let yaw = (-w.dir[0]).atan2(w.dir[1]) as f32;
        let (y_off, tilt) = if w.fly_z > 0.05 || w.spin_rad > 0.05 {
            (w.fly_z, Quat::from_rotation_x(-w.spin_rad) * Quat::from_rotation_z(w.spin_rad * 0.45))
        } else if w.injured == 2 {
            (0.16, Quat::from_rotation_x(std::f32::consts::FRAC_PI_2))
        } else if w.stumbled {
            (0.0, Quat::from_rotation_x(-0.36))
        } else if w.gawking {
            (0.0, Quat::from_rotation_x(0.08))
        } else {
            (0.0, Quat::IDENTITY)
        };
        actors.frame.push((person_model(w.look as usize, pose, umbrella), Transform::from_xyz(p.x, y + y_off, p.y).with_rotation(Quat::from_rotation_y(yaw) * tilt)));
    }
    ambient.crowd.gawk_at = gawk_spot;

    // Lines at bus stops and food counters change slowly: once per second is plenty.
    *queue_age_s += time.delta_secs();
    if *queue_age_s > 1.0 {
        *queue_age_s = 0.0;
        ambient.queues.clear();
        collect_queues(&store, ptf.translation, t, raining, &mut ambient.queues);
    }
    for (idx, q) in ambient.queues.iter().enumerate() {
        let qid = QUEUE_ID_BASE + idx;
        let recoil = ambient.queue_recoils.get(&qid).copied();
        let (ox, oy) = recoil.map_or((0.0, 0.0), |(off, _)| (off[0], off[1]));
        let p = store.to_local(q.pos[0] + f64::from(ox), q.pos[1] + f64::from(oy));
        let y = store.sample_elevation(p.x, p.y);
        if near(p.x, p.y, SOLID_RANGE_M) {
            solid.push(mover(p, 0.0, [0.24, 0.24], y, MoverKind::Pedestrian, qid));
        }
        let model = if q.sits { sitting_model(q.look as usize) } else { person_model(q.look as usize, 0, raining && q.look % 7 < 5) };
        let tilt = if recoil.is_some() { Quat::from_rotation_x(-0.32) } else { Quat::IDENTITY };
        actors.frame.push((model, Transform::from_xyz(p.x, y, p.y).with_rotation(Quat::from_rotation_y(q.yaw) * tilt)));
    }

    // Process player vehicle fire countdown and explosion.
    if ex.vehicle_burning_s > 0.0 && ctrl.active_vehicle.is_some() {
        ex.vehicle_burning_s -= dt;
        if ex.vehicle_burning_s <= 0.0 {
            ex.vehicle_burning_s = 0.0;
            ex.vehicle_hp = 1.0;
            let blast_pos = body_position(&ptf, &ex);
            let blast_world = store.to_world(blast_pos.x, blast_pos.z);
            explosions.write(ExplosionEvent { at: blast_pos });
            ambient.crowd.blast(blast_world, 15.0, 12.0);
            traffic.0.blast(&graph.0, blast_world, 14.0);
            ctrl.active_vehicle = None;
            ex.current_speed_mps = 0.0;
            ex.launch_vel = Vec3::new(-ex.yaw_rad.sin() * 6.5, 9.5, -ex.yaw_rad.cos() * 6.5);
            ex.sway.impact(12.0);
            ex.injury_daze_s = 2.6;
            ex.shake_s = 0.72;
            ex.shake_amp = 0.055;
            toast.message = "車輛爆炸了！".to_string();
            toast.timer_s = 2.4;
        }
    }

    // Process AI vehicle explosions (chain reactions + blast nearby walkers & player).
    for boom in traffic.0.take_explosions() {
        let lp = store.to_local(boom[0], boom[1]);
        let blast_pos = Vec3::new(lp.x, boom[2] as f32 + 0.8, lp.y);
        explosions.write(ExplosionEvent { at: blast_pos });
        ambient.crowd.blast([boom[0], boom[1]], 15.0, 12.0);
        let dp = Vec2::new(ptf.translation.x - lp.x, ptf.translation.z - lp.y);
        let d = dp.length();
        if d < 65.0 {
            let shake_k = (1.0 - d / 65.0).powi(2);
            ex.shake_s = ex.shake_s.max(0.65 * shake_k + 0.15);
            ex.shake_amp = ex.shake_amp.max(0.05 * shake_k);
        }
        if d < 14.0 && ctrl.riding.is_none() {
            let falloff = (1.0 - d / 14.0).max(0.25);
            let dir = if d > 0.1 { dp / d } else { Vec2::X };
            ex.launch_vel = Vec3::new(dir.x * 11.0 * falloff, 8.5 * falloff, dir.y * 11.0 * falloff);
            ex.sway.impact(10.0 * falloff);
            ex.injury_daze_s = 2.2;
            toast.message = "被爆炸衝擊波震飛了！".to_string();
            toast.timer_s = 2.0;
        }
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

/// React to player collisions with pedestrians or vehicles (knock-fly, damage, fire, explosions, HUD feedback).
#[allow(clippy::too_many_arguments)]
fn handle_player_impacts(
    mut events: MessageReader<PlayerImpact>,
    mut wall_events: MessageReader<WallImpact>,
    mut ambient: ResMut<Ambient>,
    graph: Res<LiveRoadGraph>,
    mut traffic: ResMut<LiveTrafficSim>,
    mut ctrl: ResMut<VehicleControlState>,
    store: Res<WorldTileStore>,
    mut explosions: MessageWriter<ExplosionEvent>,
    mut player: Query<(&Transform, &mut PlayerExplorer)>,
    mut toast: ResMut<InteractionToast>,
    mut cooldown_s: Local<f32>,
    time: Res<Time>,
) {
    *cooldown_s = (*cooldown_s - time.delta_secs()).max(0.0);
    // Severe wall/pillar crashes deal realistic durability damage too.
    for ev in wall_events.read() {
        if let Some((ptf, mut ex)) = player.iter_mut().next() {
            ex.shake_s = ex.shake_s.max(0.32);
            ex.shake_amp = ex.shake_amp.max((ev.speed_mps / 24.0).clamp(0.015, 0.042));
            ex.vehicle_hp = (ex.vehicle_hp - ((ev.speed_mps - 6.5) / 36.0).clamp(0.05, 0.34)).max(0.0);
            if ex.vehicle_hp <= 0.0 {
                let blast_pos = body_position(ptf, &ex);
                let blast_world = store.to_world(blast_pos.x, blast_pos.z);
                explosions.write(ExplosionEvent { at: blast_pos });
                ambient.crowd.blast(blast_world, 15.0, 12.0);
                traffic.0.blast(&graph.0, blast_world, 14.0);
                ex.vehicle_hp = 1.0;
                ex.vehicle_burning_s = 0.0;
                ctrl.active_vehicle = None;
                ex.current_speed_mps = 0.0;
                ex.launch_vel = Vec3::new(-ex.yaw_rad.sin() * 6.5, 9.5, -ex.yaw_rad.cos() * 6.5);
                ex.shake_s = 0.72;
                ex.shake_amp = 0.055;
                toast.message = "車輛爆炸了！".to_string();
                toast.timer_s = 2.4;
            } else if ex.vehicle_hp <= 0.25 && ex.vehicle_burning_s <= 0.0 {
                ex.vehicle_burning_s = 5.5;
                toast.message = "⚠ 車輛起火！快按 Tab 下車！".to_string();
                toast.timer_s = 2.5;
            } else if *cooldown_s <= 0.0 {
                toast.message = "猛烈撞擊牆面！".to_string();
                toast.timer_s = 1.6;
                *cooldown_s = 0.6;
            }
        }
    }
    for ev in events.read() {
        match ev.hit.kind {
            MoverKind::Pedestrian => {
                if ev.hit.id >= QUEUE_ID_BASE {
                    ambient.queue_recoils.insert(ev.hit.id, ([ev.dir[0] * 1.4, ev.dir[1] * 1.4], 1.8));
                } else {
                    let knock_dir = [f64::from(ev.dir[0]), f64::from(ev.dir[1])];
                    let impulse = if ev.in_vehicle {
                        (f64::from(ev.speed_mps) * 0.95).clamp(4.0, 13.5)
                    } else {
                        (f64::from(ev.speed_mps) * 0.9).clamp(1.8, 4.2)
                    };
                    ambient.crowd.knock_walker(ev.hit.id, knock_dir, impulse);
                }
                if *cooldown_s <= 0.0 {
                    toast.message = if ev.in_vehicle && ev.speed_mps > 3.5 {
                        "撞飛路人！請注意交通安全".to_string()
                    } else {
                        "擦撞到行人".to_string()
                    };
                    toast.timer_s = 1.6;
                    *cooldown_s = 0.6;
                }
            }
            MoverKind::Vehicle | MoverKind::Train => {
                if !ev.in_vehicle && ev.speed_mps > 3.2 {
                    if let Some((_, mut ex)) = player.iter_mut().next() {
                        ex.knockdown_s = 2.8;
                        ex.blood_vignette_s = 3.2;
                        ex.injury_daze_s = 2.6;
                        ex.launch_vel = Vec3::new(ev.dir[0] * 5.8, 5.2, -ev.dir[1] * 5.8);
                    }
                }
                if ev.hit.id >= PARKED_ID_BASE && ev.hit.id < QUEUE_ID_BASE {
                    ambient.parked_alarms.insert(ev.hit.id, 4.0);
                    if *cooldown_s <= 0.0 {
                        toast.message = "觸發違停車防盜警報！".to_string();
                        toast.timer_s = 1.8;
                        *cooldown_s = 0.6;
                    }
                } else {
                    traffic.0.hit_vehicle(&graph.0, ev.hit.id, ev.dir, ev.speed_mps);
                    if *cooldown_s <= 0.0 && (ev.in_vehicle || ev.speed_mps > 2.0) {
                        toast.message = if ev.speed_mps > 6.5 {
                            "猛烈撞飛車輛！".to_string()
                        } else if ev.speed_mps > 4.5 {
                            "碰撞車輛！".to_string()
                        } else {
                            "擦撞車輛".to_string()
                        };
                        toast.timer_s = 1.6;
                        *cooldown_s = 0.6;
                    }
                }
                // Player vehicle damage, ignition, and explosion only on severe crashes (>= 7.5 m/s).
                if ev.in_vehicle && ev.speed_mps >= 7.5 {
                    if let Some((ptf, mut ex)) = player.iter_mut().next() {
                        ex.shake_s = ex.shake_s.max(0.28);
                        ex.shake_amp = ex.shake_amp.max((ev.speed_mps / 24.0).clamp(0.012, 0.036));
                        ex.vehicle_hp = (ex.vehicle_hp - ((ev.speed_mps - 6.5) / 36.0).clamp(0.05, 0.34)).max(0.0);
                        if ev.speed_mps > 10.5 {
                            ex.launch_vel = Vec3::new(-ev.dir[0] * 4.5, 4.2, ev.dir[1] * 4.5);
                        }
                        if ev.speed_mps > 9.5
                            && !ex.flat_tire
                            && matches!(ctrl.active_vehicle, Some(VehicleKind::Scooter125cc | VehicleKind::SedanTaxi | VehicleKind::PrivateCar))
                        {
                            ex.flat_tire = true;
                            toast.message = "🛞 撞擊爆胎！請減速並前往加油站修復（按 G）".to_string();
                            toast.timer_s = 2.6;
                        }
                        if ex.vehicle_hp <= 0.0 {
                            let blast_pos = body_position(ptf, &ex);
                            let blast_world = store.to_world(blast_pos.x, blast_pos.z);
                            explosions.write(ExplosionEvent { at: blast_pos });
                            ambient.crowd.blast(blast_world, 15.0, 12.0);
                            traffic.0.blast(&graph.0, blast_world, 14.0);
                            ex.vehicle_hp = 1.0;
                            ex.vehicle_burning_s = 0.0;
                            ctrl.active_vehicle = None;
                            ex.current_speed_mps = 0.0;
                            ex.launch_vel = Vec3::new(-ex.yaw_rad.sin() * 6.5, 9.5, -ex.yaw_rad.cos() * 6.5);
                            ex.injury_daze_s = 2.6;
                            ex.shake_s = 0.72;
                            ex.shake_amp = 0.055;
                            toast.message = "車輛爆炸了！".to_string();
                            toast.timer_s = 2.4;
                        } else if ex.vehicle_hp <= 0.25 && ex.vehicle_burning_s <= 0.0 {
                            ex.vehicle_burning_s = 5.5;
                            toast.message = "⚠ 車輛起火！快按 Tab 下車！".to_string();
                            toast.timer_s = 2.5;
                        }
                    }
                }
            }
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
    (mut passport, mut toast): (ResMut<StampPassport>, ResMut<InteractionToast>),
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
    let hour = ((ctrl.world_time_s / 3600.0) as u32) % 24;
    let temp_c = match debug.weather_override.unwrap_or(ctrl.weather) {
        WeatherState::Sunny => 23 + ((hour as f32 - 5.0) * 0.2).sin().max(0.0) as u32 * 7 + (hour.saturating_sub(8).min(5)),
        WeatherState::AfternoonThunderstorm => 28,
        WeatherState::PlumRain => 24,
        WeatherState::Typhoon => 22,
    };
    if ctrl.riding.is_some() {
    } else if let Some(fuel) = ctrl.active_vehicle.and_then(FuelSpec::of) {
        let fuel_pct = (ex.fuel_level * 100.0).round() as u32;
        let (kml, range_km) = (fuel.km_per_l, fuel.range_km(ex.fuel_level));
        let odo_km = ex.odo_m / 1000.0;
        extra.push_str(&format!("\n油量：{fuel_pct}% | ODO {odo_km:.1}km | {kml:.1}km/L | 剩餘 {range_km:.0}km | {temp_c}°C"));
        if ctrl.active_vehicle == Some(VehicleKind::SedanTaxi) {
            let st = match ex.taxi_status { 0 => "空車", 1 => "載客", _ => "停駛" };
            let night = if !(6..23).contains(&hour) { "（夜間加成）" } else { "" };
            extra.push_str(&format!("｜{st}{night}"));
        }
        if ex.flat_tire {
            extra.push_str("｜⚠ 爆胎");
        }
        if ex.fuel_level < LOW_FUEL {
            extra.push_str("｜油量過低！");
        }
        if nearest_service_station(&store, x, z).is_some() {
            extra.push_str("\n⛽ 加油／換電站就在旁邊（按 G 加油換電與檢修｜按 = 洗車）");
        }
    } else if ctrl.active_vehicle == Some(VehicleKind::YouBike) {
        let rpm = (ex.current_speed_mps.abs() * 14.0).round() as u32;
        let secs = ex.youbike_ride_s as u32;
        let fee = ((secs / 1800) + 1) * 10;
        extra.push_str(&format!("\nYouBike：踩踏 {rpm} RPM | 租借 {:02}:{:02} | 扣款 NT${fee} | {temp_c}°C", secs / 60, secs % 60));
    }
    if ctrl.riding.is_none() && ctrl.active_vehicle.is_none() {
        let near_taxi = ambient.vehicles.iter().any(|v| v.kind == VehicleKind::SedanTaxi && (v.position[0] - e).hypot(v.position[1] - n) < 12.0);
        if near_taxi {
            extra.push_str("\n🚕 計程車就在旁邊（按 T 招手搭乘）");
        } else if let Some(item) = ex.held_consumable {
            extra.push_str(if item == 0 { "\n手持：珍珠奶茶（按 5 飲用）" } else { "\n手持：便當（按 5 食用）" });
        }
    }
    let near_cms = store.tiles_around(store.tile_of(x, z), 0).any(|t| {
        let c = store.tile_corner(t.tile.tile_id);
        t.detail.items.iter().any(|i| i.kind == ItemKind::CmsBoard && Vec2::new(c.x + i.pos[0] - x, c.z - i.pos[1] - z).length() < 95.0)
    });
    if near_cms {
        let accident = ambient.vehicles.iter().any(|v| v.burning || v.exploded);
        extra.push_str(if accident {
            "\n📺 CMS：【國道即時資訊】前方事故請減速慢行"
        } else {
            "\n📺 CMS：【國道即時資訊】全線車流順暢・請保持安全車距"
        });
    }
    if ctrl.active_vehicle.is_some() && ex.current_speed_mps.abs() < 0.5 {
        let near_meter = store.tiles_around(store.tile_of(x, z), 0).any(|t| {
            let c = store.tile_corner(t.tile.tile_id);
            t.detail.items.iter().any(|i| i.kind == ItemKind::ParkingMeter && Vec2::new(c.x + i.pos[0] - x, c.z - i.pos[1] - z).length() < 10.0)
        });
        if near_meter {
            extra.push_str("\n🅿 智慧停車柱計費中（收費員巡查中・每小時 40 元）");
        }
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
    // Landmark stamp passport (集章護照): unlock stamp when approaching any landmark within 85 m.
    let all_landmarks = tw_core::landmarks::all();
    for (idx, lm) in all_landmarks.iter().enumerate() {
        if !passport.visited.contains(&idx) && (lm.pos[0] - e).hypot(lm.pos[1] - n) < 85.0 {
            passport.visited.insert(idx);
            toast.message = format!("📜 集章護照解鎖：【{}】（{}/{}）", lm.name, passport.visited.len(), all_landmarks.len());
            toast.timer_s = 3.0;
        }
    }
    if !passport.visited.is_empty() {
        extra.push_str(&format!("\n📜 集章護照：{}/{}", passport.visited.len(), all_landmarks.len()));
    }
    if ex.drone_mode {
        extra.push_str("｜🛸 空拍機（Space 爬升 / Ctrl 下降 / F5 返回）");
    } else if ex.boat_mode {
        extra.push_str("｜🚤 快艇");
    } else if ex.swimming {
        extra.push_str("｜🏊 游泳中（按 U 啟動快艇）");
    } else if ctrl.active_vehicle.is_none() && ex.crouch_toggle {
        extra.push_str("｜蹲下");
    }
    if ctrl.active_vehicle.is_some() && ctrl.riding.is_none() {
        extra.push_str(&format!("｜[{}]", ex.license_plate));
        if ex.tandem_passenger && ctrl.active_vehicle == Some(VehicleKind::Scooter125cc) {
            extra.push_str("｜雙載");
        }
        if ex.car_wash_s > 0.0 {
            extra.push_str("｜🧼 洗車中");
        }
        if !ex.engine_on {
            extra.push_str("｜熄火");
        }
        if ex.autopilot {
            extra.push_str("｜自動駕駛");
        } else if let Some(c) = ex.cruise_mps {
            extra.push_str(&format!("｜定速 {:.0} km/h", c * 3.6));
        }
        if ex.fog_lights {
            extra.push_str("｜霧燈");
        }
        if ex.helmet_on {
            extra.push_str("｜安全帽");
        }
    }
    let dash_header = if ex.dashcam_on {
        let [lat, lon] = tw_core::world_region::world_region_to_latlon(e, n);
        format!(
            "● REC | 2026-12-28 {:02}:{:02}:{:02} | [{}] | {lat:.4},{lon:.4} | {:.0} km/h{road}\n",
            (ctrl.world_time_s / 3600.0) as u32 % 24,
            ((ctrl.world_time_s % 3600.0) / 60.0) as u32,
            (ctrl.world_time_s % 60.0) as u32,
            ex.license_plate,
            ex.current_speed_mps.abs() * 3.6,
        )
    } else {
        String::new()
    };
    hud.set(
        HudSlot::Status,
        format!(
            "{dash_header}{county}｜{place}{road}\n{} | 海拔 {:.0}m | {:02}:{:02} | {weather} | {vehicle} {:.0} km/h（{mode}）\nN 全台旅行 | I 大地圖／導航 | J 小地圖 | Tab 載具 | B 上下車 | V 視角 | P 街拍 | O 畫質 | X 靜音 , . 音量 | F1 God Mode{extra}",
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
