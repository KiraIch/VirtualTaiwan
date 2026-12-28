//! `tw_render --capture <dir> [name lat lon heading_deg hour altitude_m pitch_deg [rain third scooter|taxi|bike drive]]`
//! renders fixed viewpoints off-screen, prints scene statistics and frame time percentiles, and saves
//! screenshots. A shot starts once chunks, tiles, terrain and road network are loaded; `drive` moves the
//! viewer forward while measuring, so streaming costs show up; `inside` enters the nearest building and `crossing`
//! goes to the nearest traffic light; `flash` waits for lightning before the screenshot,
//! `see-<item>` stands in front of the nearest street item of that kind, `gate` before the nearest level crossing
//! while a train passes, `ride` boards the nearest train and `bus` the nearest bus,
//! `expose` takes a long exposure of four seconds, `dust` drops something in front of the camera, `fade` freezes all
//! tiles halfway through their cross-fade, `after` leaves the puddles of a thunderstorm. `VT_SSAO=1` turns on ambient occlusion. `VT_CAPTURE_UI=1` includes the HUD.
//! Frames above [`SPIKE_MS`] are listed with the time of each stage, as `wall/processor` milliseconds: a stage
//! that took long without using the processor was waiting or had been suspended by the system.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use bevy::app::MainScheduleOrder;
use bevy::asset::RenderAssetUsages;
use bevy::camera::RenderTarget;
use bevy::ecs::schedule::ScheduleLabel;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat, TextureUsages};
use bevy::render::view::window::screenshot::{save_to_disk, Screenshot};
use bevy::render::{Render, RenderApp, RenderSystems};
use tw_core::contracts::WeatherState;
use tw_core::street_layout::ItemKind;
use tw_core::traffic_ai::VehicleKind;
use tw_core::world_region::latlon_to_world_region;

use crate::camera_photo::{CameraViewMode, PhotoModeState};
use crate::physics_bridge::{oriented_room, Landed};
use crate::tier_config::{PerformanceTier, TierConfig};
use crate::vehicle_ctrl::{Ambient, Ride, VehicleControlState};
use crate::weather::{Storm, StreetWater};
use crate::world_stream::{Journey, PlayerExplorer, StreamedTiles, TravelRequest, WorldAnchor, WorldTileStore};

const MEASURED_FRAMES: usize = 600;
/// Forward speed of shots with the `drive` flag.
const DRIVE_MPS: f32 = 30.0;

const SPIKE_MS: f32 = 60.0;

/// Processor time of the calling thread in nanoseconds; 0 where it is not available.
fn thread_cpu_ns() -> u64 {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            safe fn clock_gettime_nsec_np(clock: u32) -> u64;
        }
        const CLOCK_THREAD_CPUTIME_ID: u32 = 16;
        clock_gettime_nsec_np(CLOCK_THREAD_CPUTIME_ID)
    }
    #[cfg(not(target_os = "macos"))]
    0
}

/// Splits frames into stages.
struct StageClock {
    wall: Instant,
    cpu_ns: u64,
    /// Stage name, wall time and processor time in milliseconds.
    stages: Vec<(&'static str, f32, f32)>,
    /// Processor time of whole frames; hardly depends on other programs, unlike frame times.
    busy_ms: Vec<f32>,
}

impl StageClock {
    fn new() -> Self {
        Self { wall: Instant::now(), cpu_ns: thread_cpu_ns(), stages: Vec::new(), busy_ms: Vec::new() }
    }

    /// Ends the current stage.
    fn mark(&mut self, stage: &'static str) {
        let cpu = thread_cpu_ns();
        self.stages.push((stage, self.wall.elapsed().as_secs_f32() * 1000.0, cpu.saturating_sub(self.cpu_ns) as f32 / 1e6));
        (self.wall, self.cpu_ns) = (Instant::now(), cpu);
    }

    fn take(&mut self) -> String {
        let text: Vec<String> = self.stages.drain(..).map(|(n, wall, cpu)| format!("{n}={wall:.0}/{cpu:.0}")).collect();
        text.join(" ")
    }
}

#[derive(Resource)]
struct MainClock(StageClock);

/// Stages of the last frames on the render thread.
#[derive(Resource, Clone)]
struct RenderClock(Arc<Mutex<StageClock>>);

/// Runs between two main schedules and ends the stage of the first one.
#[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
struct EndOf(&'static str);

fn install_clocks(app: &mut App) {
    fn end(app: &mut App, before: impl ScheduleLabel, stage: &'static str) {
        app.add_systems(EndOf(stage), move |mut c: ResMut<MainClock>| c.0.mark(stage));
        app.world_mut().resource_mut::<MainScheduleOrder>().insert_before(before, EndOf(stage));
    }
    app.insert_resource(MainClock(StageClock::new()));
    // The time between two main schedules: waiting for the render thread and handing the scene over.
    end(app, First, "sync");
    end(app, PreUpdate, "first");
    end(app, RunFixedMainLoop, "pre");
    end(app, Update, "fixed");
    end(app, PostUpdate, "update");

    let clock = RenderClock(Arc::new(Mutex::new(StageClock::new())));
    app.insert_resource(clock.clone());
    let Some(render) = app.get_sub_app_mut(RenderApp) else { return };
    let mark = |stage: &'static str| {
        move |c: Res<RenderClock>| {
            if let Ok(mut c) = c.0.lock() {
                c.mark(stage);
                if stage == "cleanup" {
                    let frame = c.stages.len().saturating_sub(6);
                    let busy = c.stages[frame..].iter().map(|s| s.2).sum();
                    c.busy_ms.push(busy);
                    // Two frames are enough to explain a long one.
                    c.stages.drain(..frame.saturating_sub(6));
                }
            }
        }
    };
    render.insert_resource(clock).add_systems(
        Render,
        (
            mark("idle").before(RenderSystems::ExtractCommands),
            mark("commands").after(RenderSystems::ExtractCommands).before(RenderSystems::PrepareAssets).before(RenderSystems::PrepareMeshes),
            mark("assets+queue").after(RenderSystems::PhaseSort).after(RenderSystems::PrepareAssets).before(RenderSystems::Prepare),
            mark("prepare").after(RenderSystems::Prepare).before(RenderSystems::Render),
            mark("render").after(RenderSystems::Render).before(RenderSystems::Cleanup),
            mark("cleanup").after(RenderSystems::Cleanup),
        ),
    );
}

struct Shot {
    name: String,
    lat: f64,
    lon: f64,
    heading_deg: f32,
    hour: f64,
    altitude_m: f32,
    pitch_deg: f32,
    extra: String,
}

#[derive(Resource)]
struct Capture {
    dir: PathBuf,
    target: Handle<Image>,
    shots: Vec<Shot>,
    index: usize,
    frame: u32,
    started: Instant,
    measuring: bool,
    last: Instant,
    /// Frame times while loading and while measuring.
    load_ms: Vec<f32>,
    frame_ms: Vec<f32>,
    quiet_since: Option<Instant>,
    settle_ms: f32,
    cpu_s: f32,
    done_at: Option<u32>,
    /// The picture has to wait for something.
    hold: bool,
}

/// Parses the command line; `None` without `--capture`.
pub fn requested() -> Option<(PathBuf, Vec<String>)> {
    let mut args = std::env::args().skip(1).skip_while(|a| a != "--capture");
    args.next()?;
    Some((PathBuf::from(args.next()?), args.collect()))
}

fn default_shots() -> Vec<Shot> {
    let s = |name: &str, lat, lon, heading_deg, hour, altitude_m, pitch_deg, extra: &str| Shot {
        name: name.into(),
        lat,
        lon,
        heading_deg,
        hour,
        altitude_m,
        pitch_deg,
        extra: extra.into(),
    };
    vec![
        s("gongguan_street", 25.01660, 121.53345, 340.0, 9.5, 0.0, 0.0, ""),
        s("gongguan_aerial", 25.0130, 121.5345, 10.0, 10.0, 160.0, -24.0, ""),
        s("taipei101", 25.0305, 121.5640, 5.0, 16.0, 40.0, 4.0, ""),
        s("night_street", 25.01660, 121.53345, 160.0, 19.6, 0.0, 0.0, ""),
        s("rain_scooter", 25.0170, 121.5333, 340.0, 14.0, 0.0, -2.0, "rain scooter"),
        s("central_range", 24.1430, 121.2750, 120.0, 7.5, 60.0, -3.0, ""),
        s("coast_highway", 24.2450, 121.7330, 200.0, 8.0, 120.0, -10.0, ""),
        s("kaohsiung", 22.6120, 120.2950, 20.0, 15.0, 120.0, -8.0, ""),
        s("taiwan_strait_aerial", 23.9000, 120.4000, 90.0, 9.0, 1400.0, -12.0, ""),
    ]
}

pub fn install(app: &mut App, dir: PathBuf, args: &[String]) {
    let mut shots: Vec<Shot> = args
        .chunks(8)
        .filter(|a| a.len() >= 7)
        .map(|a| {
            let num = |i: usize| a[i].parse::<f64>().unwrap_or_else(|_| panic!("'{}' is not a number", a[i]));
            Shot {
                name: a[0].clone(),
                lat: num(1),
                lon: num(2),
                heading_deg: num(3) as f32,
                hour: num(4),
                altitude_m: num(5) as f32,
                pitch_deg: num(6) as f32,
                extra: a.get(7).cloned().unwrap_or_default(),
            }
        })
        .collect();
    if shots.is_empty() {
        shots = default_shots();
    }
    install_clocks(app);
    std::fs::create_dir_all(&dir).expect("capture directory must be writable");
    app.insert_resource(Capture {
        dir,
        target: Handle::default(),
        shots,
        index: 0,
        frame: 0,
        started: Instant::now(),
        measuring: false,
        last: Instant::now(),
        load_ms: Vec::new(),
        frame_ms: Vec::with_capacity(MEASURED_FRAMES),
        quiet_since: None,
        settle_ms: 0.0,
        cpu_s: 0.0,
        done_at: None,
        hold: false,
    })
    .add_systems(PostStartup, attach_target)
    .add_systems(Last, (stage_effects, run).chain());
}

fn attach_target(mut commands: Commands, mut cap: ResMut<Capture>, mut images: ResMut<Assets<Image>>, mut tier: ResMut<TierConfig>, mut journey: ResMut<Journey>, cams: Query<Entity, With<Camera3d>>) {
    let size = Extent3d {
        width: 1280,
        height: 720,
        depth_or_array_layers: 1,
    };
    let mut img = Image::new_fill(size, TextureDimension::D2, &[0, 0, 0, 255], TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::default());
    img.texture_descriptor.usage = TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC | TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST;
    cap.target = images.add(img);
    for e in &cams {
        commands.entity(e).insert(RenderTarget::Image(cap.target.clone().into()));
        // Off by default so that frame times stay comparable with earlier measurements.
        if std::env::var_os("VT_CAPTURE_UI").is_some() {
            commands.entity(e).insert(IsDefaultUiCamera);
        }
    }
    match std::env::var("VT_TIER").as_deref() {
        Ok("web") => tier.set_tier(PerformanceTier::WebGpu),
        Ok("mobile") => tier.set_tier(PerformanceTier::Mobile),
        // Whatever the player has chosen does not matter here.
        _ => tier.set_tier(PerformanceTier::Desktop),
    }
    journey.instant = true;
    tier.ssao |= std::env::var_os("VT_SSAO").is_some();
}

/// Processor time used by this process so far; unlike frame times it hardly depends on other programs.
fn cpu_seconds() -> f32 {
    let out = std::process::Command::new("ps").args(["-o", "time=", "-p", &std::process::id().to_string()]).output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    text.split([':', '-']).fold(0.0, |s, part| s * 60.0 + part.parse::<f32>().unwrap_or(0.0))
}

/// Middle of the nearest building with generated rooms.
fn nearest_room(store: &WorldTileStore, at: Vec3) -> Option<Vec2> {
    let rooms = store.tiles_around(store.tile_of(at.x, at.z), 1).flat_map(|w| {
        let c = store.tile_corner(w.tile.tile_id);
        w.tile.buildings.iter().filter(|b| b.enterable).filter_map(move |b| {
            let (_, [x, y], _) = oriented_room(&b.footprint)?;
            Some(Vec2::new(c.x + x as f32, c.z - y as f32))
        })
    });
    rooms
        .filter(|p| store.interior_floor(p.x, p.y).is_some())
        .min_by(|a, b| a.distance(at.xz()).total_cmp(&b.distance(at.xz())))
}

/// A place on the pavement in front of the nearest traffic light, and the heading towards it.
fn nearest_signal(store: &WorldTileStore, at: Vec3) -> Option<(Vec2, f32)> {
    let masts = store.tiles_around(store.tile_of(at.x, at.z), 1).flat_map(|w| {
        let c = store.tile_corner(w.tile.tile_id);
        w.detail.items.iter().filter(|i| i.kind == ItemKind::TrafficSignal).map(move |i| {
            let (p, dir) = (Vec2::new(c.x + i.pos[0], c.z - i.pos[1]), Vec2::new(i.dir[0], -i.dir[1]));
            (p + dir * 11.0 + dir.perp() * 1.0, dir.x.atan2(dir.y))
        })
    });
    masts.min_by(|a, b| a.0.distance(at.xz()).total_cmp(&b.0.distance(at.xz())))
}

/// Place and yaw in front of the nearest item called `kind`.
fn nearest_item(store: &WorldTileStore, at: Vec3, kind: &str) -> Option<(Vec2, f32)> {
    let items = store.tiles_around(store.tile_of(at.x, at.z), 2).flat_map(|w| {
        let c = store.tile_corner(w.tile.tile_id);
        w.detail.items.iter().filter(|i| format!("{:?}", i.kind) == kind).map(move |i| {
            let (p, dir) = (Vec2::new(c.x + i.pos[0], c.z - i.pos[1]), Vec2::new(i.dir[0], -i.dir[1]));
            (p + dir * 7.0 + dir.perp() * 2.0, (dir.x + dir.perp().x * 0.28).atan2(dir.y + dir.perp().y * 0.28))
        })
    });
    items.min_by(|a, b| a.0.distance(at.xz()).total_cmp(&b.0.distance(at.xz())))
}

/// Place and yaw before the nearest level crossing, and the next time of day at which it is closed.
fn closed_gate(store: &WorldTileStore, ambient: &Ambient, at: Vec3, now: f64) -> Option<(Vec2, f32, f64)> {
    let all = store.tiles_around(store.tile_of(at.x, at.z), 2).flat_map(|w| {
        let c = store.tile_corner(w.tile.tile_id);
        w.detail.crossings.iter().map(move |x| (Vec2::new(c.x + x.pos[0], c.z - x.pos[1]), Vec2::new(x.dir[0], -x.dir[1]), x.half_tracks))
    });
    let (p, dir, half) = all.min_by(|a, b| a.0.distance(at.xz()).total_cmp(&b.0.distance(at.xz())))?;
    let [e, n] = store.to_world(p.x, p.y);
    let mut cars = Vec::new();
    let time = (0..7200).map(|s| now + f64::from(s)).find(|t| {
        if let Some(r) = ambient.rail() {
            r.cars_near(e, n, 900.0, *t, &mut cars);
        }
        tw_core::level_crossing::is_closed(&cars, [e, n])
    })?;
    Some((p - dir * (half + 9.0) + dir.perp() * 1.2, (-dir.x).atan2(-dir.y), time + 9.0))
}

/// Median, 95th and 99th percentile and maximum.
fn percentiles(ms: &mut [f32]) -> [f32; 4] {
    ms.sort_by(f32::total_cmp);
    let at = |q: f32| ms.get(((ms.len() as f32 * q) as usize).min(ms.len().saturating_sub(1))).copied().unwrap_or(0.0);
    [at(0.50), at(0.95), at(0.99), at(1.0)]
}

/// Things that only happen on demand.
#[allow(clippy::too_many_arguments)]
fn stage_effects(
    mut commands: Commands,
    mut cap: ResMut<Capture>,
    mut photo: ResMut<PhotoModeState>,
    mut ctrl: ResMut<VehicleControlState>,
    mut landed: MessageWriter<Landed>,
    player: Query<(&Transform, &PlayerExplorer)>,
    roots: Query<&Children, (With<WorldAnchor>, With<Visibility>)>,
    mut parts: Query<&mut Mesh3d>,
) {
    let cap = &mut *cap;
    let Some(shot) = cap.shots.get(cap.index).filter(|_| cap.measuring && cap.done_at.is_none()) else { return };
    let n = cap.frame_ms.len();
    if n == 1 {
        photo.active = shot.extra.contains("expose");
        ctrl.time_scale = 1.0;
        photo.open_s = photo.active.then_some(4.0);
        cap.hold = photo.active;
    }
    // Off-screen there is no window to take a picture of.
    if photo.shoot_in.is_some_and(|n| n < 3) {
        photo.shoot_in = None;
        cap.hold = false;
    }
    if n + 25 == MEASURED_FRAMES && shot.extra.contains("dust") {
        if let Some((tf, ex)) = player.iter().next() {
            landed.write(Landed { at: (tf.translation + tf.forward() * 1.6).with_y(ex.foot_y + 0.03), force: 1.0, mass_kg: 1.0 });
        }
    }
    if n + 60 == MEASURED_FRAMES && shot.extra.contains("fade") {
        for part in roots.iter().flatten() {
            if let Ok(mut m) = parts.get_mut(*part) {
                m.set_changed();
                commands.entity(*part).insert(crate::lod_fade::range(8, false));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run(
    mut commands: Commands,
    mut cap: ResMut<Capture>,
    mut travel: ResMut<TravelRequest>,
    mut ctrl: ResMut<VehicleControlState>,
    streamed: Res<StreamedTiles>,
    store: Res<WorldTileStore>,
    ambient: Res<Ambient>,
    mut view: ResMut<CameraViewMode>,
    meshes: Res<Assets<Mesh>>,
    materials: Res<Assets<StandardMaterial>>,
    entities: Query<Entity>,
    drawn: Query<(&Mesh3d, Option<&MeshMaterial3d<StandardMaterial>>, &ViewVisibility)>,
    (mut clock, render_clock, storm, mut water): (ResMut<MainClock>, Res<RenderClock>, Res<Storm>, ResMut<StreetWater>),
    mut player: Query<(&mut Transform, &mut PlayerExplorer)>,
    mut exit: MessageWriter<AppExit>,
) {
    let cap = &mut *cap;
    let ms = cap.last.elapsed().as_secs_f32() * 1000.0;
    cap.last = Instant::now();
    clock.0.mark("post");
    let busy = clock.0.stages.iter().map(|s| s.2).sum();
    clock.0.busy_ms.push(busy);
    let stages = clock.0.take();
    if ms > SPIKE_MS && cap.done_at.is_none() && cap.frame > 0 {
        let render = render_clock.0.lock().map(|mut c| c.take()).unwrap_or_default();
        println!("SPIKE {ms:.0} ms shot={} frame={} measuring={} | main {stages} | render {render}", cap.index, cap.frame, cap.measuring);
    }
    let Some(shot) = cap.shots.get(cap.index) else {
        exit.write(AppExit::Success);
        return;
    };
    cap.frame += 1;
    if cap.frame == 1 {
        cap.started = Instant::now();
        travel.0 = Some((latlon_to_world_region(shot.lat, shot.lon), shot.heading_deg.to_radians()));
        ctrl.world_time_s = shot.hour * 3600.0;
        ctrl.riding = None;
        *view = if shot.extra.contains("third") { CameraViewMode::ThirdPerson } else { CameraViewMode::FirstPerson };
        ctrl.weather = if shot.extra.contains("rain") { WeatherState::AfternoonThunderstorm } else { WeatherState::Sunny };
        ctrl.active_vehicle = [("scooter", VehicleKind::Scooter125cc), ("taxi", VehicleKind::SedanTaxi), ("bike", VehicleKind::YouBike)]
            .into_iter()
            .find(|(name, _)| shot.extra.contains(name))
            .map(|(_, kind)| kind);
        return;
    }
    if cap.frame == 3 {
        // The clock has jumped by now. Puddles after the rain, or whatever belongs to the weather.
        let past = if shot.extra.contains("after") { WeatherState::AfternoonThunderstorm } else { ctrl.weather };
        water.0 = tw_core::climate::Wetness::settled(past);
        if let Some((_, mut ex)) = player.iter_mut().next() {
            ex.floor_offset_m = shot.altitude_m;
            ex.pitch_rad = shot.pitch_deg.to_radians();
        }
    }
    if let Some(done) = cap.done_at {
        // Leave time for the screenshot readback.
        if cap.frame > done + 20 {
            cap.index += 1;
            cap.frame = 0;
            cap.done_at = None;
            cap.measuring = false;
        }
        return;
    }
    if !cap.measuring {
        cap.load_ms.push(ms);
        let waited = cap.started.elapsed().as_secs_f32();
        if cap.frame > 30 && streamed.is_idle(&store) && ambient.graph_is_current(&store) {
            if cap.quiet_since.is_none() && shot.extra.contains("inside") {
                if let Some((mut tf, _)) = player.iter_mut().next() {
                    if let Some(p) = nearest_room(&store, tf.translation) {
                        (tf.translation.x, tf.translation.z) = (p.x, p.y);
                    }
                }
            }
            if let Some((mut tf, mut ex)) = player.iter_mut().next().filter(|_| cap.quiet_since.is_none()) {
                let kind = shot.extra.split_whitespace().find_map(|w| w.strip_prefix("see-"));
                let mut spot = kind.and_then(|k| nearest_item(&store, tf.translation, k));
                if shot.extra.contains("gate") {
                    if let Some((p, yaw, time)) = closed_gate(&store, &ambient, tf.translation, ctrl.world_time_s) {
                        spot = Some((p, yaw));
                        ctrl.world_time_s = time;
                    }
                }
                if let Some((p, yaw)) = spot {
                    (tf.translation.x, tf.translation.z) = (p.x, p.y);
                    ex.yaw_rad = yaw;
                }
            }
            if ctrl.riding.is_none() && shot.extra.contains("ride") {
                ctrl.riding = ambient.train_cars().iter().find(|c| c.car == 1).map(|c| Ride::Train { line: c.line, train: c.train, car: c.car });
            } else if ctrl.riding.is_none() && shot.extra.contains("bus") {
                ctrl.riding = ambient.vehicles().iter().find(|v| v.kind == VehicleKind::CityBus).map(|v| Ride::StreetBus(v.id));
            }
            if cap.quiet_since.is_none() && shot.extra.contains("crossing") {
                if let Some((mut tf, mut ex)) = player.iter_mut().next() {
                    if let Some((p, yaw)) = nearest_signal(&store, tf.translation) {
                        (tf.translation.x, tf.translation.z) = (p.x, p.y);
                        ex.yaw_rad = yaw;
                    }
                }
            }
            let since = *cap.quiet_since.get_or_insert_with(Instant::now);
            if cap.settle_ms == 0.0 {
                cap.settle_ms = waited * 1000.0;
            }
            // Two more seconds for traffic and landmarks.
            cap.measuring = since.elapsed().as_secs_f32() > 2.0;
        } else {
            cap.quiet_since = None;
            cap.settle_ms = 0.0;
        }
        if waited > 90.0 {
            warn!("shot {} never settled", shot.name);
            cap.measuring = true;
        }
        return;
    }
    if cap.cpu_s == 0.0 {
        // Starting `ps` takes a while: this frame is not measured.
        cap.cpu_s = cpu_seconds();
        cap.last = Instant::now();
        clock.0.busy_ms.clear();
        if let Ok(mut c) = render_clock.0.lock() {
            c.busy_ms.clear();
        }
        return;
    }
    if cap.frame_ms.len() + 1 == MEASURED_FRAMES && (cap.hold || (shot.extra.contains("flash") && storm.flash < 0.4)) {
        return;
    }
    cap.frame_ms.push(ms);
    if shot.extra.contains("drive") {
        if let Some((mut tf, _)) = player.iter_mut().next() {
            let ahead = tf.forward().as_vec3().with_y(0.0).normalize_or_zero();
            tf.translation += ahead * DRIVE_MPS * (ms / 1000.0).min(0.1);
        }
    }
    if cap.frame_ms.len() == MEASURED_FRAMES {
        let avg = cap.frame_ms.iter().sum::<f32>() / MEASURED_FRAMES as f32;
        let [p50, p95, p99, max] = percentiles(&mut cap.frame_ms);
        let cpu = (cpu_seconds() - cap.cpu_s) * 1000.0 / MEASURED_FRAMES as f32;
        let [_, load95, load99, load_max] = percentiles(&mut cap.load_ms);
        let [_, _, main99, main_max] = percentiles(&mut clock.0.busy_ms);
        let [_, _, render99, render_max] = render_clock.0.lock().map(|mut c| percentiles(&mut c.busy_ms)).unwrap_or_default();
        let unique: HashSet<_> = drawn.iter().map(|d| d.0.id()).collect();
        let mats: HashSet<_> = drawn.iter().filter_map(|d| Some(d.1?.id())).collect();
        println!(
            "CAPTURE shot={} settle_ms={:.0} entities={} mesh_entities={} visible_mesh_entities={} unique_meshes={} mesh_assets={} unique_mats={} mat_assets={} tile_builds={} tile_triangles={} avg={avg:.2} p50={p50:.2} p95={p95:.2} p99={p99:.2} max={max:.2} cpu={cpu:.2} main_cpu_p99={main99:.1} max={main_max:.1} render_cpu_p99={render99:.1} max={render_max:.1} | loading p95={load95:.1} p99={load99:.1} max={load_max:.1}",
            shot.name,
            cap.settle_ms,
            entities.iter().count(),
            drawn.iter().count(),
            drawn.iter().filter(|d| d.2.get()).count(),
            unique.len(),
            meshes.len(),
            mats.len(),
            materials.len(),
            streamed.builds,
            streamed.triangles(),
        );
        commands.spawn(Screenshot::image(cap.target.clone())).observe(save_to_disk(cap.dir.join(format!("{}.png", shot.name))));
        cap.settle_ms = 0.0;
        cap.cpu_s = 0.0;
        cap.quiet_since = None;
        cap.load_ms.clear();
        cap.frame_ms.clear();
        cap.done_at = Some(cap.frame);
    }
}
