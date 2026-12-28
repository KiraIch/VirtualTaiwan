//! First-person cockpits: scooter and YouBike handlebars, and a left-hand-drive car interior. The speedometer
//! needle and the digits show the actual speed; handlebar and wheel follow the steering.

use bevy::camera::RenderTarget;
use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat, TextureUsages};
use tw_core::fuel::{FuelSpec, LOW_FUEL};
use tw_core::contracts::WeatherState;
use tw_core::traffic_ai::VehicleKind;
use tw_debug::DebugOverlayState;

use crate::camera_photo::{CameraViewMode, PhotoModeState};
use crate::mesh_kit::{rgb, shade, MeshBuf};
use crate::sky::Atmosphere;
use crate::tier_config::{PerformanceTier, TierConfig};
use crate::vehicle_ctrl::VehicleControlState;
use crate::weather::{rain_strength, Shelter, Surroundings};
use crate::world_stream::{OriginSet, PlayerExplorer, PlayerImpact, SharedVisualPalette};

/// Dial sweep: from lower left to lower right.
const SWEEP_RAD: f32 = 1.5 * std::f32::consts::PI;
const WHITE: [f32; 4] = [0.95, 0.97, 1.0, 1.0];
const AMBER: [f32; 4] = [1.0, 0.55, 0.12, 1.0];
const RED: [f32; 4] = [1.0, 0.12, 0.06, 1.0];
const BLUE: [f32; 4] = [0.16, 0.56, 1.0, 1.0];
const GREEN_OK: [f32; 4] = [0.18, 0.94, 0.42, 1.0];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cabin {
    Scooter,
    Bike,
    Car,
    Bus,
    Truck,
}

impl Cabin {
    fn of(kind: VehicleKind) -> Option<Self> {
        match kind {
            VehicleKind::Scooter125cc => Some(Self::Scooter),
            VehicleKind::YouBike => Some(Self::Bike),
            VehicleKind::SedanTaxi | VehicleKind::PrivateCar => Some(Self::Car),
            VehicleKind::CityBus => Some(Self::Bus),
            VehicleKind::Truck => Some(Self::Truck),
        }
    }

    /// Full scale of the speedometer in km/h.
    fn dial_kmh(self) -> f32 {
        match self {
            Self::Scooter => 120.0,
            Self::Bike => 40.0,
            Self::Car => 180.0,
            Self::Bus => 100.0,
            Self::Truck => 120.0,
        }
    }

    fn has_mirror_pip(self) -> bool {
        matches!(self, Self::Car | Self::Bus | Self::Truck)
    }
}

#[derive(Component)]
struct CockpitRoot;

#[derive(Component)]
struct CabinPart(Cabin);

/// Turns with the steering, around the local axis; the factor converts the steering value to radians.
#[derive(Component)]
struct Steered {
    rest: Quat,
    axis: Vec3,
    factor: f32,
}

#[derive(Component)]
struct Needle(Cabin);

/// Engine speed needle of the car.
#[derive(Component)]
struct RevNeedle;

/// Decimal place of a speed readout.
#[derive(Component)]
struct Digit(u32);

/// Swings over the windscreen when it rains.
#[derive(Component)]
struct Wiper;

/// Arrow of the instrument panel; `true` points right.
#[derive(Component)]
struct Arrow(bool);

#[derive(Component)]
struct WindshieldCrack;

#[derive(Component)]
struct Airbag;

/// Lever of the turn signals.
#[derive(Component)]
struct Stalk;

#[derive(Component)]
struct FuelBar(u8);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LampKind {
    CheckEngine,
    Handbrake,
    HighBeam,
    LowFuel,
    TireWarn,
    TempWarn,
}

#[derive(Component)]
struct DashLamp(LampKind);

#[derive(Component)]
struct GearDigit;

#[derive(Component)]
struct TaxiMeter;

#[derive(Component)]
struct FareDigit(u32);

#[derive(Component)]
struct MilkTea;

#[derive(Component)]
struct MirrorCamera;

#[derive(Component)]
struct CockpitHood;

#[derive(Component)]
struct CockpitDoor;

#[derive(Component)]
struct HeldConsumable(u8);

#[derive(Component)]
struct WindshieldRain(usize);

#[derive(Component)]
struct HelmetVisor;

#[derive(Resource)]
struct DashGlowMat(Handle<StandardMaterial>);

/// Returns how many of the 5 fuel/battery bars should be lit for `fuel_level` (`0.0..=1.0`).
fn fuel_bars_lit(fuel_level: f32) -> u8 {
    if fuel_level <= 0.01 {
        0
    } else {
        (fuel_level.clamp(0.0, 1.0) * 5.0).ceil().clamp(1.0, 5.0) as u8
    }
}

/// Taiwan taxi fare meter calculation in NTD (base 85 NTD + 5 NTD per 200 m, +20 NTD night surcharge 23:00–06:00).
fn taxi_fare_ntd(trip_m: f32, world_time_s: f64) -> u32 {
    let hour = ((world_time_s / 3600.0) as u32) % 24;
    let night = if !(6..23).contains(&hour) { 20 } else { 0 };
    85 + night + (trip_m.max(0.0) / 200.0).floor() as u32 * 5
}

/// Gear display index matching the 5-speed rev band (`0` = P/stopped, `1..=5` = forward gears, `10` = reverse).
fn gear_for_speed(speed_mps: f32) -> Option<usize> {
    let kmh = speed_mps * 3.6;
    if kmh < -0.8 {
        None
    } else if kmh.abs() <= 0.8 {
        Some(0)
    } else {
        Some(((kmh / 34.0).floor() as usize + 1).clamp(1, 5))
    }
}

/// Plane of the windscreen, towards the driver.
const SCREEN_NORMAL: Vec3 = Vec3::new(0.0, -0.79, 0.613);
const WIPE_RAD: f32 = 1.55;

/// Turn signals and wheels of the vehicle the player drives.
#[derive(Debug, Default, Resource)]
pub struct PlayerSignals {
    /// Indicated side, `true` for right.
    side: Option<bool>,
    /// Set by the lever, not by steering.
    by_hand: bool,
    /// The wheel was turned to the indicated side.
    turned: bool,
    held_s: f32,
    clock_s: f32,
    /// -1..=1, positive to the left.
    pub steer: f32,
    pub rolled_m: f64,
}

impl PlayerSignals {
    /// Whether either turn signal is currently armed.
    pub fn is_active(&self) -> bool {
        self.side.is_some()
    }

    /// Side whose lamps are lit in this moment.
    pub fn lit(&self) -> Option<bool> {
        self.side.filter(|_| (self.clock_s * 1.5).fract() < 0.5)
    }

    fn toggle(&mut self, right: bool) {
        self.side = if self.side == Some(right) { None } else { Some(right) };
        (self.by_hand, self.turned, self.clock_s) = (true, false, 0.0);
    }

    /// Whoever turns without the lever has it set for him; straightening the wheel puts it back.
    fn step(&mut self, dt: f32, turn_rate: f32, speed_mps: f32) {
        self.clock_s += dt;
        self.rolled_m += f64::from(speed_mps * dt);
        self.steer += ((turn_rate * 0.9).clamp(-1.0, 1.0) - self.steer) * (8.0 * dt).min(1.0);
        let turns = (self.steer.abs() > 0.35 && speed_mps > 1.0).then_some(self.steer < 0.0);
        match self.side {
            None => {
                self.held_s = if turns.is_some() { self.held_s + dt } else { 0.0 };
                if self.held_s > 0.25 {
                    (self.side, self.by_hand, self.turned, self.held_s, self.clock_s) = (turns, false, true, 0.0, 0.0);
                }
            }
            Some(side) => {
                self.turned |= turns == Some(side);
                let straight = self.steer.abs() < 0.12 || turns == Some(!side);
                self.held_s = if straight && self.turned { self.held_s + dt } else { 0.0 };
                if self.held_s > if self.by_hand { 0.3 } else { 0.7 } {
                    (self.side, self.held_s) = (None, 0.0);
                }
            }
        }
    }
}

/// Angle of the wipers above their rest, `t` seconds after they started.
fn wiper_angle(t: f32, strength: f32) -> f32 {
    // Drizzle: one stroke, then a pause.
    let stroke = 0.75;
    let pause = if strength < 0.6 { 1.3 } else if strength < 0.9 { 0.25 } else { 0.0 };
    let s = t.rem_euclid(stroke * 2.0 + pause);
    if s > stroke * 2.0 { 0.0 } else { WIPE_RAD * 0.5 * (1.0 - (s / stroke * std::f32::consts::PI).cos()) }
}

#[derive(Resource)]
struct DigitMeshes([Handle<Mesh>; 10]);

pub struct CockpitPlugin;

impl Plugin for CockpitPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PlayerSignals>()
            .add_systems(PostStartup, spawn_cockpits)
            .add_systems(Update, (drive_cockpit, signal_and_wipe, update_dashboard_lamps, update_mirror_and_panels, crash_cockpit_fx).chain().after(OriginSet));
    }
}

/// Cabin the player looks out of right now.
fn shown_cabin(ctrl: &VehicleControlState, view: CameraViewMode, photo: &PhotoModeState) -> Option<Cabin> {
    ctrl.active_vehicle.and_then(Cabin::of).filter(|_| view == CameraViewMode::FirstPerson && !photo.active && ctrl.riding.is_none())
}

/// The lower middle of the picture belongs to instruments.
pub fn is_shown(ctrl: &VehicleControlState, view: CameraViewMode, photo: &PhotoModeState) -> bool {
    shown_cabin(ctrl, view, photo).is_some()
}

/// Needle angle around the dial normal, counter-clockwise from the top.
fn needle_angle(value: f32, full: f32) -> f32 {
    SWEEP_RAD * (0.5 - (value / full).clamp(0.0, 1.0))
}

/// Box between two points.
pub fn beam(m: &mut MeshBuf, a: Vec3, b: Vec3, w: f32, h: f32, col: [f32; 4]) {
    let axis = (b - a).normalize_or(Vec3::Z);
    let side = axis.cross(if axis.y.abs() > 0.9 { Vec3::X } else { Vec3::Y }).normalize() * w * 0.5;
    let up = side.cross(axis).normalize() * h * 0.5;
    let ring = |c: Vec3| [c - side - up, c + side - up, c + side + up, c - side + up];
    let (p, q) = (ring(a), ring(b));
    for i in 0..4 {
        let j = (i + 1) % 4;
        m.quad([p[i], q[i], q[j], p[j]], col);
    }
    m.quad([p[0], p[1], p[2], p[3]], col);
    m.quad([q[3], q[2], q[1], q[0]], col);
}

/// Ring in the x/y plane facing +z.
fn torus(m: &mut MeshBuf, c: Vec3, r: f32, tube: f32, col: [f32; 4]) {
    const SEG: usize = 36;
    const SIDES: usize = 8;
    let at = |i: usize, k: usize| {
        let (a, b) = (i as f32 / SEG as f32 * std::f32::consts::TAU, k as f32 / SIDES as f32 * std::f32::consts::TAU);
        let out = Vec3::new(a.cos(), a.sin(), 0.0);
        let n = out * b.cos() + Vec3::Z * b.sin();
        (c + out * r + n * tube, n)
    };
    let base = m.pos.len() as u32;
    for i in 0..=SEG {
        for k in 0..=SIDES {
            let (p, n) = at(i, k);
            m.vertex(p, n, [0.0, 0.0], col);
        }
    }
    let w = SIDES as u32 + 1;
    for i in 0..SEG as u32 {
        for k in 0..SIDES as u32 {
            let q = base + i * w + k;
            m.idx.extend_from_slice(&[q, q + w, q + w + 1, q, q + w + 1, q + 1]);
        }
    }
}

fn disc(m: &mut MeshBuf, c: Vec3, r: f32, col: [f32; 4]) {
    const SEG: usize = 32;
    let p = |k: usize| {
        let a = k as f32 / SEG as f32 * std::f32::consts::TAU;
        c + Vec3::new(a.cos() * r, a.sin() * r, 0.0)
    };
    for k in 0..SEG {
        m.flat_tri(c, p(k), p(k + 1), col);
    }
}

/// Bar in the x/y plane facing +z, from `a` to `b`.
fn stroke(m: &mut MeshBuf, a: Vec2, b: Vec2, w: f32, z: f32, col: [f32; 4]) {
    let n = (b - a).normalize_or(Vec2::X).perp() * w * 0.5;
    m.quad([a - n, b - n, b + n, a + n].map(|p| p.extend(z)), col);
}

/// Seven-segment digit of height 1 and width 0.5 centered on `at`.
fn digit(m: &mut MeshBuf, d: usize, at: Vec2, size: f32, z: f32, col: [f32; 4]) {
    const LIT: [u8; 10] = [0b111_0111, 0b010_0100, 0b101_1101, 0b110_1101, 0b010_1110, 0b110_1011, 0b111_1011, 0b010_0101, 0b111_1111, 0b110_1111];
    let (w, h) = (0.25, 0.5);
    // Top, upper left, upper right, middle, lower left, lower right, bottom.
    let seg = [
        [(-w, h), (w, h)],
        [(-w, 0.0), (-w, h)],
        [(w, 0.0), (w, h)],
        [(-w, 0.0), (w, 0.0)],
        [(-w, -h), (-w, 0.0)],
        [(w, -h), (w, 0.0)],
        [(-w, -h), (w, -h)],
    ];
    for (i, s) in seg.iter().enumerate() {
        if LIT[d] >> i & 1 == 1 {
            let [a, b] = s.map(|(x, y)| at + Vec2::new(x, y) * size);
            let gap = (b - a).normalize() * size * 0.05;
            stroke(m, a + gap, b - gap, size * 0.13, z, col);
        }
    }
}

/// Seven-segment number facing +z.
pub fn number(m: &mut MeshBuf, n: u32, at: Vec2, size: f32, z: f32, col: [f32; 4]) {
    let text = n.to_string();
    for (i, ch) in text.bytes().enumerate() {
        let x = (i as f32 - (text.len() as f32 - 1.0) * 0.5) * size * 0.72;
        digit(m, usize::from(ch - b'0'), at + Vec2::new(x, 0.0), size, z, col);
    }
}

/// Scale of a round instrument: ticks and numbers up to `full`.
fn dial(body: &mut MeshBuf, glow: &mut MeshBuf, c: Vec2, r: f32, full: f32, step: f32, red_from: f32) {
    disc(body, c.extend(0.0), r, rgb([12, 13, 16]));
    torus(body, c.extend(0.0), r, r * 0.05, rgb([150, 154, 160]));
    let minor = (full / step).round() as usize * 2;
    for i in 0..=minor {
        let v = full * i as f32 / minor as f32;
        let a = needle_angle(v, full);
        let out = Vec2::new(-a.sin(), a.cos());
        let (inner, w) = if i % 2 == 0 { (0.80, 0.030) } else { (0.88, 0.016) };
        stroke(glow, c + out * r * inner, c + out * r * 0.95, r * w, 0.001, if v >= red_from { RED } else { WHITE });
        if i % 2 == 0 {
            number(glow, v.round() as u32, c + out * r * 0.63, r * 0.13, 0.001, WHITE);
        }
    }
}

fn hand(m: &mut MeshBuf, grip: Vec3, s: f32, sleeve: [f32; 4]) {
    let skin = rgb([222, 178, 146]);
    m.block(grip + Vec3::new(0.0, -0.012, -0.018), Vec3::new(0.085, 0.046, 0.055), 0.0, 0.85, skin);
    m.block(grip + Vec3::new(-s * 0.035, -0.022, 0.024), Vec3::new(0.026, 0.024, 0.05), 0.0, 1.0, shade(skin, 0.92));
    beam(m, grip + Vec3::new(0.0, 0.0, 0.01), grip + Vec3::new(s * 0.03, -0.05, 0.13), 0.06, 0.05, skin);
    beam(m, grip + Vec3::new(s * 0.028, -0.045, 0.12), grip + Vec3::new(s * 0.10, -0.22, 0.52), 0.095, 0.09, sleeve);
}

fn mirror(m: &mut MeshBuf, foot: Vec3, c: Vec3, size: Vec2, turn: f32) {
    let dark = rgb([26, 27, 30]);
    beam(m, foot, c - Vec3::Y * size.y * 0.4, 0.012, 0.012, dark);
    m.block(c - Vec3::Y * size.y * 0.5, Vec3::new(size.x, size.y, 0.024), turn, 1.0, dark);
    // Sky above, road below: enough of a reflection for a moving glance.
    let rot = Quat::from_rotation_y(turn);
    let at = |x: f32, y: f32| c + rot * Vec3::new(x * size.x * 0.46, y * size.y * 0.43, 0.0135);
    m.quad([at(-1.0, 0.0), at(1.0, 0.0), at(1.0, 1.0), at(-1.0, 1.0)], rgb([168, 190, 208]));
    m.quad([at(-1.0, -0.25), at(1.0, -0.25), at(1.0, 0.0), at(-1.0, 0.0)], rgb([124, 132, 124]));
    m.quad([at(-1.0, -1.0), at(1.0, -1.0), at(1.0, -0.25), at(-1.0, -0.25)], rgb([84, 86, 90]));
}

/// Handlebar of the scooter around its steering axis at the origin.
fn scooter_bar() -> MeshBuf {
    let mut m = MeshBuf::default();
    let (dark, steel, paint) = (rgb([28, 29, 32]), rgb([140, 144, 150]), rgb([36, 88, 156]));
    // Cowl with the headlight housing, visor and the bars growing out of it.
    m.block(Vec3::new(0.0, -0.15, -0.09), Vec3::new(0.34, 0.12, 0.17), 0.0, 0.86, paint);
    m.block(Vec3::new(0.0, -0.05, -0.13), Vec3::new(0.27, 0.12, 0.05), 0.0, 0.8, shade(paint, 0.55));
    for s in [-1.0f32, 1.0] {
        beam(&mut m, Vec3::new(s * 0.13, -0.075, -0.05), Vec3::new(s * 0.36, -0.045, 0.02), 0.03, 0.03, steel);
        beam(&mut m, Vec3::new(s * 0.255, -0.058, -0.012), Vec3::new(s * 0.39, -0.042, 0.028), 0.044, 0.044, dark);
        // Switch housing and brake lever.
        m.block(Vec3::new(s * 0.215, -0.09, -0.025), Vec3::new(0.06, 0.055, 0.06), 0.0, 0.9, dark);
        beam(&mut m, Vec3::new(s * 0.2, -0.05, -0.075), Vec3::new(s * 0.375, -0.05, -0.035), 0.014, 0.012, steel);
        mirror(&mut m, Vec3::new(s * 0.22, -0.04, -0.03), Vec3::new(s * 0.365, 0.155, -0.05), Vec2::new(0.15, 0.095), -s * 0.28);
        hand(&mut m, Vec3::new(s * 0.325, -0.045, 0.012), s, rgb([58, 74, 104]));
    }
    // Bubble tea moved to its own swinging child entity (`MilkTea`).
    let hook = Vec3::new(-0.13, -0.13, 0.015);
    beam(&mut m, hook + Vec3::new(0.0, 0.03, -0.03), hook, 0.012, 0.012, steel);
    // Ignition keyhole and key fob on the right side of the inner cowl.
    let ign = Vec3::new(0.115, -0.145, 0.018);
    m.column(ign, [0.036, 0.036], 0.016, 10, 1.0, steel);
    m.block(ign + Vec3::new(0.0, -0.02, 0.022), Vec3::new(0.026, 0.038, 0.012), 0.25, 1.0, rgb([22, 24, 28]));
    m.block(ign + Vec3::new(0.008, -0.056, 0.026), Vec3::new(0.022, 0.032, 0.006), -0.2, 1.0, rgb([206, 48, 36]));
    m
}

/// Separate mesh for the swinging bubble tea cup hanging from the scooter hook.
fn milk_tea_mesh() -> MeshBuf {
    let mut m = MeshBuf::default();
    for s in [-1.0f32, 1.0] {
        beam(&mut m, Vec3::ZERO, Vec3::new(s * 0.036, -0.1, 0.0), 0.004, 0.003, rgb([236, 226, 226]));
    }
    m.column(-Vec3::Y * 0.235, [0.066, 0.066], 0.115, 12, 1.22, rgb([188, 138, 92]));
    m.column(-Vec3::Y * 0.235, [0.0665, 0.0665], 0.03, 12, 1.05, rgb([62, 38, 28]));
    m.column(-Vec3::Y * 0.12, [0.084, 0.084], 0.008, 12, 1.0, rgb([232, 108, 132]));
    beam(&mut m, -Vec3::Y * 0.12, Vec3::new(0.012, -0.05, 0.02), 0.009, 0.009, rgb([240, 206, 60]));
    m
}

/// Panoramic Taiwan city bus cockpit with coin farebox, EasyCard reader, and overhead LED route bar.
fn bus_interior() -> MeshBuf {
    let mut m = MeshBuf::default();
    let (dash, dark, steel, green) = (rgb([42, 46, 52]), rgb([20, 22, 26]), rgb([142, 146, 152]), rgb([36, 128, 72]));
    let (l, r) = (-0.68, 1.38);
    // Flat deep front dashboard and instrument binnacle.
    m.quad([Vec3::new(l, -0.34, -0.92), Vec3::new(r, -0.34, -0.92), Vec3::new(r, -0.28, -1.35), Vec3::new(l, -0.28, -1.35)], dash);
    m.block(Vec3::new(0.0, -0.44, -0.94), Vec3::new(0.46, 0.22, 0.16), 0.0, 1.0, dark);
    // Wide panoramic A-pillars and overhead header housing.
    beam(&mut m, Vec3::new(l, -0.34, -1.34), Vec3::new(l + 0.04, 0.56, -0.78), 0.09, 0.08, dark);
    beam(&mut m, Vec3::new(r, -0.34, -1.34), Vec3::new(r - 0.04, 0.56, -0.78), 0.09, 0.08, dark);
    m.block(Vec3::new(0.35, 0.48, -0.82), Vec3::new(2.1, 0.22, 0.24), 0.0, 1.0, shade(dash, 0.85));
    // Coin farebox and EasyCard IC reader on the right side near the front door.
    m.block(Vec3::new(0.76, -0.85, -0.84), Vec3::new(0.28, 0.72, 0.28), 0.0, 1.0, steel);
    m.block(Vec3::new(0.76, -0.14, -0.84), Vec3::new(0.3, 0.12, 0.24), 0.0, 1.0, green);
    // Yellow passenger grab pole.
    beam(&mut m, Vec3::new(0.95, -0.75, -0.92), Vec3::new(0.95, 0.48, -0.92), 0.04, 0.04, rgb([242, 198, 28]));
    m
}

/// Cab-over heavy truck interior with tall flat dash, upright pillars, and twin grab handles.
fn truck_interior() -> MeshBuf {
    let mut m = MeshBuf::default();
    let (dash, dark, trim) = (rgb([54, 54, 56]), rgb([24, 24, 28]), rgb([112, 114, 118]));
    let (l, r) = (-0.64, 1.24);
    m.quad([Vec3::new(l, -0.36, -0.86), Vec3::new(r, -0.36, -0.86), Vec3::new(r, -0.26, -1.16), Vec3::new(l, -0.26, -1.16)], dash);
    m.block(Vec3::new(0.0, -0.44, -0.86), Vec3::new(0.44, 0.22, 0.14), 0.0, 1.0, dark);
    for (x, s) in [(l, -1.0f32), (r, 1.0)] {
        beam(&mut m, Vec3::new(x, -0.36, -1.15), Vec3::new(x + s * 0.02, 0.50, -0.82), 0.08, 0.08, shade(dash, 0.78));
        // Vertical entry grab handle along each A-pillar.
        beam(&mut m, Vec3::new(x - s * 0.08, -0.05, -0.92), Vec3::new(x - s * 0.08, 0.28, -0.84), 0.024, 0.024, trim);
    }
    m.block(Vec3::new(0.30, 0.44, -0.82), Vec3::new(1.94, 0.18, 0.28), 0.0, 1.0, shade(dash, 0.8));
    m
}

fn bike_bar() -> MeshBuf {
    let mut m = MeshBuf::default();
    let (dark, yellow) = (rgb([30, 31, 34]), rgb([250, 196, 20]));
    beam(&mut m, Vec3::new(0.0, -0.4, 0.05), Vec3::new(0.0, -0.05, -0.02), 0.05, 0.05, yellow);
    beam(&mut m, Vec3::new(-0.2, -0.05, -0.02), Vec3::new(0.2, -0.05, -0.02), 0.028, 0.028, dark);
    // Basket in front.
    for s in [-1.0f32, 1.0] {
        beam(&mut m, Vec3::new(s * 0.19, -0.05, -0.02), Vec3::new(s * 0.32, -0.03, 0.09), 0.03, 0.03, dark);
        beam(&mut m, Vec3::new(s * 0.2, -0.09, -0.06), Vec3::new(s * 0.2, -0.07, -0.34), 0.014, 0.014, dark);
        hand(&mut m, Vec3::new(s * 0.29, -0.036, 0.062), s, rgb([90, 140, 180]));
    }
    for i in 0..7 {
        let x = -0.2 + i as f32 * 0.4 / 6.0;
        beam(&mut m, Vec3::new(x, -0.075, -0.34), Vec3::new(x * 0.8, -0.3, -0.3), 0.007, 0.007, dark);
    }
    for (y, z) in [(-0.075, -0.34), (-0.18, -0.32)] {
        beam(&mut m, Vec3::new(-0.2, y, z), Vec3::new(0.2, y, z), 0.012, 0.012, dark);
    }
    // Bell and the housing of the display.
    m.dome(Vec3::new(0.12, -0.035, -0.02), Vec3::new(0.05, 0.03, 0.05), 0.0, 10, rgb([180, 184, 190]));
    m.block(Vec3::new(0.0, -0.045, -0.045), Vec3::new(0.13, 0.05, 0.07), 0.0, 0.9, dark);
    m
}

/// Everything of the car that does not move; the driver's eye is the origin, the car's middle lies to the right.
fn car_interior() -> MeshBuf {
    let mut m = MeshBuf::default();
    let (dash, trim, dark, light, paint) = (rgb([46, 47, 51]), rgb([92, 88, 82]), rgb([20, 21, 24]), rgb([188, 184, 176]), rgb([198, 200, 202]));
    let (l, r) = (-0.56, 1.12);
    // Dashboard: padded top, face, trim strip.
    let q = |y: f32, z: f32| [Vec3::new(l, y, z), Vec3::new(r, y, z)];
    let rows = [(-0.60, -0.66), (-0.40, -0.70), (-0.29, -0.76), (-0.255, -0.82), (-0.25, -1.22)];
    for (i, w) in rows.windows(2).enumerate() {
        let ([a, b], [d, c]) = (q(w[0].0, w[0].1), q(w[1].0, w[1].1));
        m.quad([a, b, c, d], shade(dash, [0.7, 0.85, 1.05, 0.9][i]));
    }
    m.block(Vec3::new(0.36, -0.385, -0.712), Vec3::new(1.5, 0.02, 0.02), 0.0, 1.0, trim);
    // Instrument binnacle.
    m.block(Vec3::new(0.0, -0.40, -0.84), Vec3::new(0.40, 0.215, 0.12), 0.0, 1.0, dark);
    m.block(Vec3::new(0.0, -0.186, -0.79), Vec3::new(0.43, 0.02, 0.18), 0.0, 0.92, shade(dash, 0.8));
    // Air vents, screen and centre console.
    for x in [-0.40, 0.34, 0.78, 0.98] {
        m.block(Vec3::new(x, -0.365, -0.735), Vec3::new(0.14, 0.06, 0.02), 0.0, 1.0, dark);
        for k in 0..3 {
            m.block(Vec3::new(x, -0.355 + k as f32 * 0.018, -0.722), Vec3::new(0.125, 0.004, 0.006), 0.0, 1.0, trim);
        }
    }
    m.block(Vec3::new(0.56, -0.40, -0.76), Vec3::new(0.26, 0.17, 0.03), 0.0, 1.0, dark);
    // Illuminated infotainment screen face and center-console gear shifter stalk.
    m.quad(
        [Vec3::new(0.45, -0.38, -0.742), Vec3::new(0.67, -0.38, -0.742), Vec3::new(0.67, -0.25, -0.742), Vec3::new(0.45, -0.25, -0.742)],
        rgb([24, 58, 86]),
    );
    m.block(Vec3::new(0.56, -0.62, -0.60), Vec3::new(0.24, 0.24, 0.26), 0.0, 0.9, shade(dash, 0.8));
    beam(&mut m, Vec3::new(0.56, -0.50, -0.58), Vec3::new(0.54, -0.36, -0.55), 0.016, 0.016, trim);
    m.block(Vec3::new(0.54, -0.37, -0.55), Vec3::new(0.044, 0.052, 0.046), 0.0, 0.85, dark);
    // A-pillars, header rail, sun visors, and roof lining.
    beam(&mut m, Vec3::new(l - 0.04, -0.28, -1.22), Vec3::new(l + 0.07, 0.31, -0.46), 0.075, 0.07, light);
    beam(&mut m, Vec3::new(r + 0.04, -0.28, -1.22), Vec3::new(r - 0.07, 0.31, -0.46), 0.075, 0.07, light);
    m.quad([Vec3::new(l, 0.285, -0.56), Vec3::new(r, 0.285, -0.56), Vec3::new(r, 0.33, -0.5), Vec3::new(l, 0.33, -0.5)], shade(light, 0.7));
    m.quad([Vec3::new(l, 0.285, -0.56), Vec3::new(l, 0.33, 0.6), Vec3::new(r, 0.33, 0.6), Vec3::new(r, 0.285, -0.56)], light);
    for vx in [-0.08, 0.72] {
        m.block(Vec3::new(vx, 0.235, -0.53), Vec3::new(0.36, 0.07, 0.02), 0.0, 1.0, shade(light, 0.9));
    }
    // Subtle eTag sticker on the upper windscreen.
    m.quad(
        [Vec3::new(0.28, 0.22, -0.635), Vec3::new(0.40, 0.22, -0.635), Vec3::new(0.40, 0.245, -0.635), Vec3::new(0.28, 0.245, -0.635)],
        rgb([196, 224, 240]),
    );
    // Doors, sills and B-pillars.
    for (x, s) in [(l - 0.03, -1.0f32), (r + 0.03, 1.0)] {
        let (a, b) = (Vec3::new(x, -0.75, -1.2), Vec3::new(x, -0.75, 0.5));
        let up = Vec3::Y * 0.46;
        m.quad(if s < 0.0 { [b, a, a + up, b + up] } else { [a, b, b + up, a + up] }, shade(dash, 0.8));
        beam(&mut m, a + up, b + up, 0.09, 0.03, dash);
        beam(&mut m, Vec3::new(x, -0.3, 0.3), Vec3::new(x - s * 0.08, 0.32, 0.34), 0.05, 0.1, light);
        beam(&mut m, Vec3::new(x - s * 0.07, 0.31, -0.46), Vec3::new(x - s * 0.08, 0.33, 0.4), 0.05, 0.05, light);
        // Outside mirrors.
        let c = Vec3::new(x + s * 0.17, -0.2, -0.98);
        m.block(c - Vec3::new(0.0, 0.075, 0.03), Vec3::new(0.22, 0.15, 0.08), 0.0, 0.92, paint);
        mirror(&mut m, c - Vec3::new(s * 0.1, 0.06, 0.0), c + Vec3::Z * 0.02, Vec2::new(0.2, 0.125), -s * 0.25);
    }
    // Rear-view mirror.
    mirror(&mut m, Vec3::new(0.34, 0.27, -0.58), Vec3::new(0.34, 0.185, -0.6), Vec2::new(0.23, 0.065), -0.35);
    // Bonnet with a crease on both sides.
    let hood = |x: f32, k: f32| Vec3::new(x, -0.315 - 0.13 * k, -1.24 - 1.05 * k);
    for (x0, x1, c) in [(l - 0.02, l + 0.22, 0.86), (l + 0.22, r - 0.22, 1.0), (r - 0.22, r + 0.02, 0.86)] {
        for (k0, k1) in [(0.0, 0.5), (0.5, 1.0)] {
            m.quad([hood(x0, k0), hood(x1, k0), hood(x1, k1), hood(x0, k1)], shade(paint, c));
        }
    }
    m
}

/// Arm and blade around the pivot at the origin, at rest towards +x.
fn wiper() -> MeshBuf {
    let mut m = MeshBuf::default();
    let dark = rgb([20, 21, 24]);
    beam(&mut m, Vec3::ZERO, Vec3::new(0.36, 0.0, 0.012), 0.014, 0.01, dark);
    beam(&mut m, Vec3::new(0.12, 0.004, 0.004), Vec3::new(0.6, 0.004, 0.004), 0.01, 0.014, shade(dark, 0.7));
    m
}

/// Arrow of the turn signals in the x/y plane.
fn arrow(right: bool) -> MeshBuf {
    let (mut m, s) = (MeshBuf::default(), if right { 1.0f32 } else { -1.0 });
    let green = [0.12, 1.0, 0.25, 1.0];
    let p = |x: f32, y: f32| Vec3::new(x * s, y, 0.0);
    if right {
        m.flat_tri(p(0.0, -0.009), p(0.012, 0.0), p(0.0, 0.009), green);
    } else {
        m.flat_tri(p(0.0, 0.009), p(0.012, 0.0), p(0.0, -0.009), green);
    }
    stroke(&mut m, Vec2::new(-0.01 * s, 0.0), Vec2::new(0.001 * s, 0.0), 0.008, 0.0, green);
    m
}

/// Steering wheel in the x/y plane, facing the driver.
fn steering_wheel() -> MeshBuf {
    let mut m = MeshBuf::default();
    let (dark, trim) = (rgb([26, 27, 30]), rgb([120, 122, 126]));
    torus(&mut m, Vec3::ZERO, 0.185, 0.0145, dark);
    for (x, y) in [(-0.178, 0.012), (0.178, 0.012), (0.0, -0.178)] {
        beam(&mut m, Vec3::new(x * 0.25, y * 0.25, -0.012), Vec3::new(x, y, 0.0), 0.034, 0.014, dark);
        beam(&mut m, Vec3::new(x * 0.4, y * 0.4, -0.002), Vec3::new(x * 0.85, y * 0.85, 0.005), 0.016, 0.008, trim);
    }
    disc(&mut m, Vec3::Z * 0.012, 0.058, shade(dark, 1.5));
    torus(&mut m, Vec3::Z * 0.004, 0.056, 0.012, dark);
    disc(&mut m, Vec3::Z * 0.0135, 0.016, trim);
    // Hands at ten to two.
    for s in [-1.0f32, 1.0] {
        let grip = Vec3::new(s * 0.166, 0.085, 0.004);
        let skin = rgb([222, 178, 146]);
        beam(&mut m, grip + Vec3::new(s * 0.006, -0.045, 0.012), grip + Vec3::new(-s * 0.004, 0.04, 0.012), 0.036, 0.04, skin);
        beam(&mut m, grip + Vec3::new(-s * 0.004, 0.02, 0.012), grip + Vec3::new(-s * 0.03, 0.05, 0.02), 0.02, 0.02, shade(skin, 0.92));
    }
    m
}

fn needle(r: f32) -> MeshBuf {
    let mut m = MeshBuf::default();
    let (w, tip) = (r * 0.045, Vec3::new(0.0, r * 0.86, 0.0));
    m.flat_tri(Vec3::new(-w, -r * 0.16, 0.0), Vec3::new(w, -r * 0.16, 0.0), tip, RED);
    disc(&mut m, Vec3::Z * 0.0004, r * 0.09, [0.25, 0.04, 0.03, 1.0]);
    m
}

fn part<M: Material>(m: MeshBuf, mat: &Handle<M>, tf: Transform, meshes: &mut Assets<Mesh>) -> impl Bundle {
    (Mesh3d(meshes.add(m.build())), MeshMaterial3d(mat.clone()), tf, NotShadowCaster)
}

fn spawn_cockpits(
    mut commands: Commands,
    palette: Res<SharedVisualPalette>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
) {
    // Instrument lighting auto-dims at night and switches between amber and ice-blue themes.
    let lit = materials.add(StandardMaterial { unlit: true, ..default() });
    commands.insert_resource(DashGlowMat(lit.clone()));
    // Real low-resolution rear-view mirror / backup camera PiP target (192x96).
    // Uses `Rgba8UnormSrgb` + `Msaa::Off` to match Bevy 0.20 offscreen render targets and avoid magenta fallback.
    let mut mirror_img = Image::new_fill(
        Extent3d { width: 192, height: 96, depth_or_array_layers: 1 },
        TextureDimension::D2,
        &[30, 38, 48, 255],
        TextureFormat::Rgba8UnormSrgb,
        bevy::asset::RenderAssetUsages::default(),
    );
    mirror_img.texture_descriptor.usage = TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST;
    let mirror_tex = images.add(mirror_img);
    let mirror_mat = materials.add(StandardMaterial { base_color_texture: Some(mirror_tex.clone()), unlit: true, ..default() });
    commands.spawn((
        Camera3d::default(),
        Camera { order: -1, is_active: false, ..default() },
        Msaa::Off,
        RenderTarget::Image(mirror_tex.into()),
        Transform::default(),
        MirrorCamera,
    ));
    let mirror_quad = |w: f32, h: f32| {
        let mut m = MeshBuf::default();
        // Horizontal UV mirror so left/right match a real rear-view mirror.
        m.quad_uv(
            [Vec3::new(-w * 0.5, -h * 0.5, 0.0), Vec3::new(w * 0.5, -h * 0.5, 0.0), Vec3::new(w * 0.5, h * 0.5, 0.0), Vec3::new(-w * 0.5, h * 0.5, 0.0)],
            [[1.0, 1.0], [0.0, 1.0], [0.0, 0.0], [1.0, 0.0]],
            [[1.0; 4]; 4],
        );
        m
    };
    let solid = palette.props_mat.clone();
    let digits: [Handle<Mesh>; 10] = std::array::from_fn(|d| {
        let mut m = MeshBuf::default();
        digit(&mut m, d, Vec2::ZERO, 1.0, 0.0, WHITE);
        meshes.add(m.build())
    });
    let root = commands.spawn((CockpitRoot, Transform::default(), Visibility::Hidden)).id();

    // Instruments of a cabin: static dials, moving needle and digits, all in the plane of `face`.
    let gauges = |commands: &mut Commands, meshes: &mut Assets<Mesh>, cabin: Cabin, parent: Entity, face: Transform| {
        let (mut body, mut glow) = (MeshBuf::default(), MeshBuf::default());
        let (speed_at, r, digits_at, size) = match cabin {
            Cabin::Scooter => (Vec2::new(-0.045, 0.0), 0.062, Vec2::new(0.068, 0.014), 0.034),
            Cabin::Bike => (Vec2::new(-0.028, 0.0), 0.026, Vec2::new(0.034, 0.002), 0.022),
            Cabin::Car | Cabin::Bus | Cabin::Truck => (Vec2::new(-0.105, 0.0), 0.066, Vec2::new(0.0, 0.012), 0.026),
        };
        let full = cabin.dial_kmh();
        let step = match cabin {
            Cabin::Bike => 10.0,
            _ => 20.0,
        };
        let plate = match cabin {
            Cabin::Scooter => Vec2::new(0.125, 0.076),
            Cabin::Bike => Vec2::new(0.06, 0.03),
            Cabin::Car | Cabin::Bus | Cabin::Truck => Vec2::new(0.185, 0.078),
        };
        body.quad([(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(x, y)| Vec3::new(x * plate.x, y * plate.y, -0.002)), rgb([18, 19, 22]));
        dial(&mut body, &mut glow, speed_at, r, full, step, f32::INFINITY);
        if cabin.has_mirror_pip() {
            dial(&mut body, &mut glow, Vec2::new(0.105, 0.0), r, 8.0, 1.0, 6.4);
        }
        let hub = commands.spawn((face, Visibility::Inherited, ChildOf(parent))).id();
        commands.spawn((part(body, &solid, Transform::default(), meshes), ChildOf(hub)));
        commands.spawn((part(glow, &lit, Transform::default(), meshes), ChildOf(hub)));
        // Live 5-segment fuel / battery bar below the digital speed readout.
        let bar = digits_at - Vec2::Y * size * 1.25;
        for i in 0..5u8 {
            let mut bm = MeshBuf::default();
            let x = (f32::from(i) - 2.0) * size * 0.36;
            let col = if i == 0 { RED } else { AMBER };
            stroke(&mut bm, bar + Vec2::new(x - size * 0.13, 0.0), bar + Vec2::new(x + size * 0.13, 0.0), size * 0.26, 0.002, col);
            commands.spawn((part(bm, &lit, Transform::default(), meshes), FuelBar(i), ChildOf(hub)));
        }
        // Telltale warning lamps on scooter, car, bus, and truck clusters.
        if cabin != Cabin::Bike {
            let lamp_specs: &[(LampKind, Vec2, [f32; 4])] = match cabin {
                Cabin::Car | Cabin::Bus | Cabin::Truck => &[
                    (LampKind::CheckEngine, Vec2::new(-0.032, -0.056), AMBER),
                    (LampKind::Handbrake, Vec2::new(-0.011, -0.056), RED),
                    (LampKind::HighBeam, Vec2::new(0.011, -0.056), BLUE),
                    (LampKind::LowFuel, Vec2::new(0.032, -0.056), AMBER),
                    (LampKind::TireWarn, Vec2::new(-0.032, 0.050), AMBER),
                    (LampKind::TempWarn, Vec2::new(0.032, 0.050), RED),
                ],
                Cabin::Scooter => &[
                    (LampKind::CheckEngine, Vec2::new(0.042, -0.052), AMBER),
                    (LampKind::HighBeam, Vec2::new(0.068, -0.052), BLUE),
                    (LampKind::LowFuel, Vec2::new(0.094, -0.052), AMBER),
                    (LampKind::TireWarn, Vec2::new(0.068, 0.036), AMBER),
                ],
                Cabin::Bike => &[],
            };
            for &(kind, at, col) in lamp_specs {
                let mut lm = MeshBuf::default();
                disc(&mut lm, Vec3::ZERO, if cabin == Cabin::Scooter { 0.0065 } else { 0.0075 }, col);
                commands.spawn((
                    part(lm, &lit, Transform::from_translation(at.extend(0.003)), meshes),
                    Visibility::Hidden,
                    DashLamp(kind),
                    ChildOf(hub),
                ));
            }
        }
        if cabin.has_mirror_pip() {
            commands.spawn((
                Mesh3d(digits[0].clone()),
                MeshMaterial3d(lit.clone()),
                Transform::from_xyz(0.0, -0.040, 0.002).with_scale(Vec3::splat(0.016)),
                NotShadowCaster,
                GearDigit,
                ChildOf(hub),
            ));
        }
        commands.spawn((part(needle(r), &lit, Transform::from_translation(speed_at.extend(0.003)), meshes), Needle(cabin), ChildOf(hub)));
        if cabin.has_mirror_pip() {
            commands.spawn((part(needle(r), &lit, Transform::from_xyz(0.105, 0.0, 0.003), meshes), RevNeedle, ChildOf(hub)));
        }
        for (right, x) in [(false, -1.0f32), (true, 1.0)] {
            let at = match cabin {
                Cabin::Scooter => Vec2::new(0.068 + x * 0.034, 0.055),
                Cabin::Car | Cabin::Bus | Cabin::Truck => Vec2::new(x * 0.024, 0.05),
                Cabin::Bike => continue,
            };
            commands.spawn((part(arrow(right), &lit, Transform::from_translation(at.extend(0.003)), meshes), Arrow(right), ChildOf(hub))).insert(Visibility::Hidden);
        }
        for place in 0..3u32 {
            let x = digits_at.x + (1.0 - place as f32) * size * 0.74;
            commands.spawn((
                Mesh3d(digits[0].clone()),
                MeshMaterial3d(lit.clone()),
                Transform::from_xyz(x, digits_at.y, 0.002).with_scale(Vec3::splat(size)),
                NotShadowCaster,
                if place == 0 { Visibility::Inherited } else { Visibility::Hidden },
                Digit(place),
                ChildOf(hub),
            ));
        }
    };
    let cabin_root = |commands: &mut Commands, c: Cabin| commands.spawn((CabinPart(c), Transform::default(), Visibility::Hidden, ChildOf(root))).id();

    for (cabin, bar, pivot, face) in [
        (Cabin::Scooter, scooter_bar(), Vec3::new(0.0, -0.285, -0.70), Transform::from_xyz(0.0, -0.005, -0.02).with_rotation(Quat::from_rotation_x(-0.62))),
        (Cabin::Bike, bike_bar(), Vec3::new(0.0, -0.33, -0.66), Transform::from_xyz(0.0, 0.026, -0.03).with_rotation(Quat::from_rotation_x(-0.75))),
    ] {
        let group = cabin_root(&mut commands, cabin);
        let steer = Steered { rest: Quat::IDENTITY, axis: Vec3::Y, factor: 0.32 };
        let bar = commands.spawn((part(bar, &solid, Transform::from_translation(pivot), &mut meshes), steer, ChildOf(group))).id();
        gauges(&mut commands, &mut meshes, cabin, bar, face);
        if cabin == Cabin::Scooter {
            commands.spawn((part(milk_tea_mesh(), &solid, Transform::from_xyz(-0.13, -0.13, 0.015), &mut meshes), MilkTea, ChildOf(bar)));
        }
    }
    let group = cabin_root(&mut commands, Cabin::Car);
    commands.spawn((part(car_interior(), &solid, Transform::default(), &mut meshes), ChildOf(group)));
    gauges(&mut commands, &mut meshes, Cabin::Car, group, Transform::from_xyz(0.0, -0.268, -0.752).with_rotation(Quat::from_rotation_x(-0.25)));
    // Live PiP rear-view mirror screen pushed forward past the static mirror face to prevent Z-fighting.
    commands.spawn((
        part(mirror_quad(0.21, 0.056), &mirror_mat, Transform::from_xyz(0.34, 0.185, -0.576).with_rotation(Quat::from_rotation_y(-0.35)), &mut meshes),
        ChildOf(group),
    ));
    // Translucent windshield raindrop streaks that clear as the wipers sweep past.
    let rain_mat = materials.add(StandardMaterial {
        base_color: Color::srgba(0.76, 0.88, 0.98, 0.34),
        unlit: true,
        alpha_mode: AlphaMode::Blend,
        ..default()
    });
    for i in 0..8usize {
        let mut rm = MeshBuf::default();
        rm.quad([Vec3::new(-0.008, -0.055, 0.0), Vec3::new(0.008, -0.055, 0.0), Vec3::new(0.004, 0.055, 0.0), Vec3::new(-0.004, 0.055, 0.0)], [1.0; 4]);
        let x = -0.34 + i as f32 * 0.135;
        let y = -0.02 + ((i * 3) % 4) as f32 * 0.055;
        commands.spawn((
            part(rm, &rain_mat, Transform::from_xyz(x, y, -1.04).with_rotation(Quat::from_rotation_x(-0.55)), &mut meshes),
            Visibility::Hidden,
            WindshieldRain(i),
            ChildOf(group),
        ));
    }
    // Interactive driver door & front hood panels that swing open on `2` / `3`.
    let mut hood_m = MeshBuf::default();
    hood_m.block(Vec3::new(0.0, 0.0, -0.45), Vec3::new(1.25, 0.04, 0.9), 0.0, 1.0, rgb([196, 198, 202]));
    commands.spawn((part(hood_m, &solid, Transform::from_xyz(0.28, -0.32, -1.25), &mut meshes), CockpitHood, ChildOf(group)));
    let mut door_m = MeshBuf::default();
    door_m.block(Vec3::new(0.0, 0.0, 0.35), Vec3::new(0.05, 0.42, 0.72), 0.0, 1.0, rgb([142, 146, 152]));
    commands.spawn((part(door_m, &solid, Transform::from_xyz(-0.56, -0.52, -0.95), &mut meshes), CockpitDoor, ChildOf(group)));
    for x in [-0.42, 0.36] {
        commands.spawn((part(wiper(), &solid, Transform::from_xyz(x, -0.262, -1.232), &mut meshes), Wiper, ChildOf(group)));
    }
    let mut lever = MeshBuf::default();
    beam(&mut lever, Vec3::new(-0.03, 0.0, 0.0), Vec3::new(-0.15, 0.02, 0.01), 0.016, 0.012, rgb([30, 31, 34]));
    beam(&mut lever, Vec3::new(-0.15, 0.02, 0.01), Vec3::new(-0.19, 0.026, 0.013), 0.022, 0.016, rgb([52, 53, 58]));
    commands.spawn((part(lever, &solid, Transform::from_xyz(0.0, -0.335, -0.6), &mut meshes), Stalk, ChildOf(group)));
    let rest = Quat::from_rotation_x(-0.42);
    commands.spawn((
        part(steering_wheel(), &solid, Transform::from_xyz(0.0, -0.335, -0.54).with_rotation(rest), &mut meshes),
        Steered { rest, axis: Vec3::Z, factor: 1.5 },
        ChildOf(group),
    ));
    // Progressive spiderweb crack lines on the car windscreen.
    let mut crack_m = MeshBuf::default();
    let crack_col = [0.88, 0.94, 1.0, 1.0];
    for a in 0..8 {
        let ang = a as f32 * std::f32::consts::FRAC_PI_4 + 0.12;
        let tip = Vec3::new(ang.cos() * 0.24, ang.sin() * 0.16, 0.0);
        beam(&mut crack_m, Vec3::ZERO, tip, 0.004, 0.004, crack_col);
        beam(&mut crack_m, tip * 0.55, tip * 0.8 + Vec3::new(-ang.sin() * 0.05, ang.cos() * 0.04, 0.0), 0.0028, 0.0028, crack_col);
    }
    commands.spawn((
        part(crack_m, &lit, Transform::from_xyz(0.18, 0.04, -1.06).with_rotation(Quat::from_rotation_x(-0.55)), &mut meshes),
        Visibility::Hidden,
        WindshieldCrack,
        ChildOf(group),
    ));
    // Safety airbag cushion deployed on heavy car crashes.
    let bag_mat = materials.add(StandardMaterial {
        base_color: Color::srgb(0.92, 0.90, 0.86),
        perceptual_roughness: 0.95,
        ..default()
    });
    commands.spawn((
        Mesh3d(meshes.add(Sphere::new(0.24).mesh().ico(2).unwrap_or_else(|_| Sphere::new(0.24).mesh().build()))),
        MeshMaterial3d(bag_mat),
        Transform::from_xyz(0.0, -0.26, -0.44).with_scale(Vec3::splat(0.01)),
        Visibility::Hidden,
        NotShadowCaster,
        Airbag,
        ChildOf(group),
    ));
    // Taxi fare meter mounted above the center console (visible only in SedanTaxi).
    let meter = commands.spawn((TaxiMeter, Transform::from_xyz(0.56, -0.225, -0.74).with_rotation(Quat::from_rotation_x(-0.18)), Visibility::Hidden, ChildOf(group))).id();
    let mut meter_box = MeshBuf::default();
    meter_box.block(Vec3::new(0.0, -0.028, -0.025), Vec3::new(0.16, 0.056, 0.04), 0.0, 1.0, rgb([20, 21, 24]));
    meter_box.quad([Vec3::new(-0.072, -0.02, -0.004), Vec3::new(0.072, -0.02, -0.004), Vec3::new(0.072, 0.02, -0.004), Vec3::new(-0.072, 0.02, -0.004)], rgb([12, 10, 10]));
    commands.spawn((part(meter_box, &solid, Transform::default(), &mut meshes), ChildOf(meter)));
    let red_lit = materials.add(StandardMaterial { base_color: Color::linear_rgb(1.0, 0.18, 0.12), unlit: true, ..default() });
    let green_lit = materials.add(StandardMaterial { base_color: Color::linear_rgb(GREEN_OK[0], GREEN_OK[1], GREEN_OK[2]), unlit: true, ..default() });
    let mut dot_m = MeshBuf::default();
    disc(&mut dot_m, Vec3::ZERO, 0.005, GREEN_OK);
    commands.spawn((part(dot_m, &green_lit, Transform::from_xyz(-0.058, 0.0, 0.001), &mut meshes), ChildOf(meter)));
    for place in 0..4u32 {
        let x = 0.048 - place as f32 * 0.024;
        commands.spawn((
            Mesh3d(digits[0].clone()),
            MeshMaterial3d(red_lit.clone()),
            Transform::from_xyz(x, 0.0, 0.001).with_scale(Vec3::splat(0.024)),
            NotShadowCaster,
            FareDigit(place),
            ChildOf(meter),
        ));
    }
    // Bus & Truck first-person cockpits with real PiP rear-view mirror screens.
    for (cabin, mesh_fn, wheel_pos, wheel_rot, gauge_pos, mirror_pos) in [
        (Cabin::Bus, bus_interior(), Vec3::new(0.0, -0.44, -0.68), Quat::from_rotation_x(-0.78), Vec3::new(0.0, -0.34, -0.84), Vec3::new(0.55, 0.32, -0.78)),
        (Cabin::Truck, truck_interior(), Vec3::new(0.0, -0.42, -0.62), Quat::from_rotation_x(-0.70), Vec3::new(0.0, -0.34, -0.77), Vec3::new(0.45, 0.28, -0.74)),
    ] {
        let g = cabin_root(&mut commands, cabin);
        commands.spawn((part(mesh_fn, &solid, Transform::default(), &mut meshes), ChildOf(g)));
        gauges(&mut commands, &mut meshes, cabin, g, Transform::from_translation(gauge_pos).with_rotation(Quat::from_rotation_x(-0.28)));
        commands.spawn((
            part(steering_wheel(), &solid, Transform::from_translation(wheel_pos).with_rotation(wheel_rot), &mut meshes),
            Steered { rest: wheel_rot, axis: Vec3::Z, factor: 1.5 },
            ChildOf(g),
        ));
        commands.spawn((
            part(mirror_quad(0.24, 0.085), &mirror_mat, Transform::from_translation(mirror_pos).with_rotation(Quat::from_rotation_y(-0.25)), &mut meshes),
            ChildOf(g),
        ));
    }
    // First-person held consumables (bubble tea / bento) shown on foot after convenience-store checkout.
    let mut cup_m = MeshBuf::default();
    cup_m.column(Vec3::new(0.0, -0.06, 0.0), [0.065, 0.065], 0.12, 10, 1.15, rgb([198, 148, 98]));
    cup_m.column(Vec3::new(0.0, 0.06, 0.0), [0.072, 0.072], 0.012, 10, 1.0, rgb([232, 108, 132]));
    beam(&mut cup_m, Vec3::new(0.0, 0.05, 0.0), Vec3::new(0.01, 0.14, 0.01), 0.01, 0.01, rgb([242, 206, 56]));
    commands.spawn((part(cup_m, &solid, Transform::from_xyz(0.24, -0.18, -0.45), &mut meshes), Visibility::Hidden, HeldConsumable(0), ChildOf(root)));
    let mut bento_m = MeshBuf::default();
    bento_m.block(Vec3::ZERO, Vec3::new(0.18, 0.055, 0.13), 0.0, 1.0, rgb([238, 224, 198]));
    bento_m.block(Vec3::new(-0.04, 0.056, 0.0), Vec3::new(0.08, 0.015, 0.11), 0.0, 1.0, rgb([204, 72, 54]));
    bento_m.block(Vec3::new(0.04, 0.056, 0.0), Vec3::new(0.075, 0.015, 0.11), 0.0, 1.0, rgb([106, 152, 74]));
    commands.spawn((part(bento_m, &solid, Transform::from_xyz(0.24, -0.20, -0.46), &mut meshes), Visibility::Hidden, HeldConsumable(1), ChildOf(root)));
    // Subtle dark helmet visor frame shown on scooter when `helmet_on` is active.
    let visor_mat = materials.add(StandardMaterial {
        base_color: Color::srgba(0.06, 0.08, 0.10, 0.72),
        unlit: true,
        alpha_mode: AlphaMode::Blend,
        ..default()
    });
    let mut visor_m = MeshBuf::default();
    visor_m.quad([Vec3::new(-0.9, 0.25, 0.0), Vec3::new(0.9, 0.25, 0.0), Vec3::new(0.9, 0.55, 0.0), Vec3::new(-0.9, 0.55, 0.0)], [1.0; 4]);
    visor_m.quad([Vec3::new(-0.9, -0.55, 0.0), Vec3::new(0.9, -0.55, 0.0), Vec3::new(0.9, -0.34, 0.0), Vec3::new(-0.9, -0.34, 0.0)], [1.0; 4]);
    commands.spawn((part(visor_m, &visor_mat, Transform::from_xyz(0.0, 0.0, -0.38), &mut meshes), Visibility::Hidden, HelmetVisor, ChildOf(root)));
    commands.insert_resource(DigitMeshes(digits));
}

type Root<'w, 's> = Single<'w, 's, (&'static mut Transform, &'static mut Visibility), (With<CockpitRoot>, Without<PlayerExplorer>)>;
type Needles<'w, 's> = Query<'w, 's, (&'static mut Transform, Option<&'static Needle>), (Or<(With<Needle>, With<RevNeedle>)>, Without<CockpitRoot>, Without<PlayerExplorer>, Without<Steered>)>;

type Cabins<'w, 's> = Query<'w, 's, (&'static CabinPart, &'static mut Visibility), (Without<CockpitRoot>, Without<Digit>)>;
type SteeredParts<'w, 's> = Query<'w, 's, (&'static mut Transform, &'static Steered), (Without<CockpitRoot>, Without<PlayerExplorer>)>;

#[derive(Default)]
struct Motion {
    yaw: f32,
    steer: f32,
    shown_kmh: Option<u32>,
}

#[allow(clippy::too_many_arguments)]
fn drive_cockpit(
    time: Res<Time>,
    ctrl: Res<VehicleControlState>,
    view: Res<CameraViewMode>,
    photo: Res<PhotoModeState>,
    digits: Option<Res<DigitMeshes>>,
    mut motion: Local<Motion>,
    player: Single<(&Transform, &PlayerExplorer)>,
    root: Root,
    mut cabins: Cabins,
    mut steered: SteeredParts,
    mut needles: Needles,
    mut places: Query<(&Digit, &mut Mesh3d, &mut Visibility), Without<CockpitRoot>>,
) {
    let (eye, ex) = *player;
    let (mut root_tf, mut root_vis) = root.into_inner();
    let cabin = shown_cabin(&ctrl, *view, &photo);
    let dt = time.delta_secs().max(1e-3);
    let turn = (ex.yaw_rad - motion.yaw + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
    motion.yaw = ex.yaw_rad;
    let Some(cabin) = cabin else {
        root_vis.set_if_neq(Visibility::Hidden);
        return;
    };
    root_vis.set_if_neq(Visibility::Visible);
    // The cockpit keeps level with the vehicle while the head looks up and down.
    *root_tf = Transform::from_translation(eye.translation).with_rotation(Quat::from_euler(EulerRot::YXZ, ex.yaw_rad, ex.sway.pitch, ex.lean_roll_rad - ex.sway.roll));
    for (part, mut vis) in &mut cabins {
        vis.set_if_neq(if part.0 == cabin { Visibility::Inherited } else { Visibility::Hidden });
    }
    let want = (turn / dt * 0.9).clamp(-1.0, 1.0);
    motion.steer += (want - motion.steer) * (8.0 * dt).min(1.0);
    for (mut tf, s) in &mut steered {
        tf.rotation = s.rest * Quat::from_axis_angle(s.axis, motion.steer * s.factor);
    }
    let kmh = ex.current_speed_mps.abs() * 3.6;
    for (mut tf, needle) in &mut needles {
        let angle = match needle {
            Some(n) => needle_angle(kmh, n.0.dial_kmh()),
            // Revs climb within each of five gears.
            None => needle_angle(0.8 + if kmh > 1.0 { 1.0 + (kmh / 34.0).fract() * 2.6 } else { 0.0 }, 8.0),
        };
        tf.rotation = Quat::from_rotation_z(angle);
    }
    let shown = kmh.round() as u32;
    if motion.shown_kmh != Some(shown) {
        let Some(digits) = digits else { return };
        motion.shown_kmh = Some(shown);
        for (d, mut mesh, mut vis) in &mut places {
            let scale = 10u32.pow(d.0);
            mesh.0 = digits.0[(shown / scale % 10) as usize].clone();
            vis.set_if_neq(if d.0 == 0 || shown >= scale { Visibility::Inherited } else { Visibility::Hidden });
        }
    }
}

type WiperParts<'w, 's> = Query<'w, 's, &'static mut Transform, (With<Wiper>, Without<Stalk>, Without<PlayerExplorer>)>;
type StalkPart<'w, 's> = Query<'w, 's, &'static mut Transform, (With<Stalk>, Without<PlayerExplorer>)>;

/// `[` and `]` set the turn signals; wipers start with the rain.
#[allow(clippy::too_many_arguments)]
fn signal_and_wipe(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    ctrl: Res<VehicleControlState>,
    debug: Res<DebugOverlayState>,
    photo: Res<PhotoModeState>,
    around: Res<Surroundings>,
    player: Single<&PlayerExplorer>,
    mut signals: ResMut<PlayerSignals>,
    mut wipers: WiperParts,
    mut stalk: StalkPart,
    mut arrows: Query<(&Arrow, &mut Visibility)>,
    (mut last_yaw, mut wiping_s): (Local<f32>, Local<f32>),
) {
    let dt = time.delta_secs().max(1e-3);
    let turn = (player.yaw_rad - *last_yaw + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
    *last_yaw = player.yaw_rad;
    if ctrl.active_vehicle.is_none() {
        *signals = PlayerSignals::default();
        return;
    }
    if !photo.active && !ctrl.menu_open {
        for (key, right) in [(KeyCode::BracketLeft, false), (KeyCode::BracketRight, true)] {
            if keys.just_pressed(key) {
                signals.toggle(right);
            }
        }
        signals.step(dt, turn / dt, player.current_speed_mps);
    }
    let lit = if player.hazard_lights {
        ((time.elapsed_secs() * 1.5).fract() < 0.5).then_some(None)
    } else {
        signals.lit().map(Some)
    };
    for (arrow, mut vis) in &mut arrows {
        let show = match lit {
            Some(None) => true,
            Some(Some(side)) => side == arrow.0,
            None => false,
        };
        vis.set_if_neq(if show { Visibility::Inherited } else { Visibility::Hidden });
    }
    for mut tf in &mut stalk {
        let want = signals.side.map_or(0.0, |right| if right { -0.16 } else { 0.16 });
        tf.rotation = tf.rotation.slerp(Quat::from_rotation_z(want), (14.0 * dt).min(1.0));
    }
    let weather = debug.weather_override.unwrap_or(ctrl.weather);
    let rain = if weather == WeatherState::Sunny || around.shelter != Shelter::None { 0.0 } else { rain_strength(weather) };
    // The blades finish their stroke when the rain stops.
    let angle = wiper_angle(*wiping_s, rain.max(0.7));
    if rain > 0.0 || angle > 0.05 {
        *wiping_s += dt;
    } else {
        *wiping_s = 0.0;
    }
    let angle = if *wiping_s == 0.0 { 0.0 } else { wiper_angle(*wiping_s, rain.max(0.7)) };
    for mut tf in &mut wipers {
        tf.rotation = Quat::from_axis_angle(SCREEN_NORMAL.normalize(), angle);
    }
}

/// Updates live fuel/battery bars, telltale warning lamps, car gear readout, and taxi fare meter.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn update_dashboard_lamps(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    ctrl: Res<VehicleControlState>,
    atmo: Res<Atmosphere>,
    (digits, glow_mat): (Option<Res<DigitMeshes>>, Option<Res<DashGlowMat>>),
    mut materials: ResMut<Assets<StandardMaterial>>,
    player: Single<&PlayerExplorer>,
    mut bars: Query<(&FuelBar, &mut Visibility), (Without<DashLamp>, Without<TaxiMeter>, Without<FareDigit>, Without<GearDigit>)>,
    mut lamps: Query<(&DashLamp, &mut Visibility), (Without<FuelBar>, Without<TaxiMeter>, Without<FareDigit>, Without<GearDigit>)>,
    mut gear: Query<(&mut Mesh3d, &mut Visibility), (With<GearDigit>, Without<FuelBar>, Without<DashLamp>, Without<TaxiMeter>, Without<FareDigit>)>,
    mut meter: Query<&mut Visibility, (With<TaxiMeter>, Without<FuelBar>, Without<DashLamp>, Without<FareDigit>, Without<GearDigit>)>,
    mut fare_digits: Query<(&FareDigit, &mut Mesh3d, &mut Visibility), (Without<FuelBar>, Without<DashLamp>, Without<TaxiMeter>, Without<GearDigit>)>,
) {
    let Some(digits) = digits else { return };
    if let Some(gm) = glow_mat {
        if let Some(mut mat) = materials.get_mut(&gm.0) {
            let motorized = matches!(ctrl.active_vehicle, Some(VehicleKind::Scooter125cc | VehicleKind::SedanTaxi | VehicleKind::PrivateCar | VehicleKind::CityBus | VehicleKind::Truck));
            let dim = if motorized && !player.engine_on { 0.12 } else { 1.0 - atmo.night * 0.42 };
            mat.base_color = if player.dash_backlight_blue {
                Color::linear_rgb(0.64 * dim, 0.90 * dim, 1.0 * dim)
            } else {
                Color::linear_rgb(1.0 * dim, 0.84 * dim, 0.68 * dim)
            };
        }
    }
    let blink = (time.elapsed_secs() * 2.5).fract() < 0.5;
    // Bicycles have no tank.
    let has_tank = ctrl.active_vehicle.and_then(FuelSpec::of).is_some();
    let is_taxi = ctrl.active_vehicle == Some(VehicleKind::SedanTaxi);
    let fuel = if has_tank { player.fuel_level } else { 1.0 };
    let lit_bars = fuel_bars_lit(fuel);
    for (bar, mut vis) in &mut bars {
        let on = bar.0 < lit_bars && (fuel >= LOW_FUEL || blink);
        vis.set_if_neq(if on { Visibility::Inherited } else { Visibility::Hidden });
    }
    for (lamp, mut vis) in &mut lamps {
        let on = match lamp.0 {
            LampKind::CheckEngine => (player.vehicle_hp < 0.72 && (player.vehicle_hp >= 0.45 || blink)) || (player.vehicle_burning_s > 0.0 && blink),
            LampKind::Handbrake => keys.pressed(KeyCode::Space),
            LampKind::HighBeam => player.high_beam,
            LampKind::LowFuel => fuel < LOW_FUEL && blink,
            LampKind::TireWarn => player.flat_tire,
            LampKind::TempWarn => (player.vehicle_hp < 0.50 || player.vehicle_burning_s > 0.0) && blink,
        };
        vis.set_if_neq(if on { Visibility::Inherited } else { Visibility::Hidden });
    }
    let g = gear_for_speed(player.current_speed_mps);
    for (mut mesh, mut vis) in &mut gear {
        match g {
            Some(n) => {
                mesh.0 = digits.0[n].clone();
                vis.set_if_neq(Visibility::Inherited);
            }
            None => {
                mesh.0 = digits.0[0].clone();
                vis.set_if_neq(if blink { Visibility::Inherited } else { Visibility::Hidden });
            }
        }
    }
    for mut vis in &mut meter {
        vis.set_if_neq(if is_taxi { Visibility::Inherited } else { Visibility::Hidden });
    }
    if is_taxi {
        let fare = taxi_fare_ntd(player.trip_m, ctrl.world_time_s);
        for (fd, mut mesh, mut vis) in &mut fare_digits {
            let scale = 10u32.pow(fd.0);
            mesh.0 = digits.0[(fare / scale % 10) as usize].clone();
            vis.set_if_neq(if fd.0 == 0 || fare >= scale { Visibility::Inherited } else { Visibility::Hidden });
        }
    }
}

/// Updates rear-view mirror PiP camera, swinging scooter bubble tea, interactive hood/door, and held consumables.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn update_mirror_and_panels(
    time: Res<Time>,
    ctrl: Res<VehicleControlState>,
    debug: Res<DebugOverlayState>,
    (view, photo, tier, around): (Res<CameraViewMode>, Res<PhotoModeState>, Res<TierConfig>, Res<Surroundings>),
    player: Single<(&Transform, &PlayerExplorer)>,
    mut mirror_cam: Query<(&mut Camera, &mut Transform), (With<MirrorCamera>, Without<PlayerExplorer>, Without<MilkTea>, Without<CockpitHood>, Without<CockpitDoor>, Without<WindshieldRain>)>,
    mut tea: Query<&mut Transform, (With<MilkTea>, Without<PlayerExplorer>, Without<MirrorCamera>, Without<CockpitHood>, Without<CockpitDoor>, Without<WindshieldRain>)>,
    mut hood: Query<&mut Transform, (With<CockpitHood>, Without<PlayerExplorer>, Without<MirrorCamera>, Without<MilkTea>, Without<CockpitDoor>, Without<WindshieldRain>)>,
    mut door: Query<&mut Transform, (With<CockpitDoor>, Without<PlayerExplorer>, Without<MirrorCamera>, Without<MilkTea>, Without<CockpitHood>, Without<WindshieldRain>)>,
    mut rain_q: Query<(&WindshieldRain, &mut Transform, &mut Visibility), (Without<PlayerExplorer>, Without<MirrorCamera>, Without<MilkTea>, Without<CockpitHood>, Without<CockpitDoor>)>,
    mut held: Query<(&HeldConsumable, &mut Visibility), (Without<WindshieldRain>, Without<HelmetVisor>)>,
    mut visor: Query<&mut Visibility, (With<HelmetVisor>, Without<WindshieldRain>, Without<HeldConsumable>)>,
) {
    let (ptf, ex) = *player;
    let dt = time.delta_secs().min(0.05);
    let cabin = shown_cabin(&ctrl, *view, &photo);
    let weather = debug.weather_override.unwrap_or(ctrl.weather);
    let raining = weather != WeatherState::Sunny && around.shelter == Shelter::None && cabin.is_some_and(Cabin::has_mirror_pip);
    let t = time.elapsed_secs();
    for (r, mut tf, mut vis) in &mut rain_q {
        if !raining {
            vis.set_if_neq(Visibility::Hidden);
            continue;
        }
        let u = (t * 0.65 + r.0 as f32 * 0.17).fract();
        let x = -0.34 + r.0 as f32 * 0.135;
        tf.translation = Vec3::new(x, 0.16 - u * 0.34, -1.04);
        // Periodically cleared briefly when the wiper sweeps past.
        let cleared = (t * 1.15 + r.0 as f32 * 0.08).fract() < 0.22;
        vis.set_if_neq(if cleared { Visibility::Hidden } else { Visibility::Inherited });
    }
    let pip_on = tier.tier != PerformanceTier::Mobile && cabin.is_some_and(Cabin::has_mirror_pip);
    let reversing = ex.current_speed_mps < -0.4;
    let forward = Vec3::new(-ex.yaw_rad.sin(), 0.0, -ex.yaw_rad.cos());
    for (mut cam, mut tf) in &mut mirror_cam {
        cam.is_active = pip_on;
        if pip_on {
            if reversing {
                // Backup camera (倒車鏡頭): low wide rear bumper view pitched downward.
                tf.translation = ptf.translation - forward * 2.6 - Vec3::Y * 0.35;
                tf.rotation = Quat::from_euler(EulerRot::YXZ, ex.yaw_rad + std::f32::consts::PI, -0.28, 0.0);
            } else {
                // Rear-view mirror positioned outside the cabin so interior geometry never blocks it.
                tf.translation = ptf.translation - forward * 2.4 + Vec3::Y * 0.12;
                tf.rotation = Quat::from_euler(EulerRot::YXZ, ex.yaw_rad + std::f32::consts::PI, -0.04, 0.0);
            }
        }
    }
    let show_visor = ex.helmet_on && ctrl.active_vehicle == Some(VehicleKind::Scooter125cc) && *view == CameraViewMode::FirstPerson && !photo.active;
    for mut vis in &mut visor {
        vis.set_if_neq(if show_visor { Visibility::Inherited } else { Visibility::Hidden });
    }
    let swing_p = (ex.sway.pitch * 4.0).clamp(-0.38, 0.38);
    let swing_r = (ex.lean_roll_rad * 1.4 - ex.sway.roll * 3.0).clamp(-0.35, 0.35);
    for mut tf in &mut tea {
        let want = Quat::from_euler(EulerRot::XYZ, swing_p, 0.0, swing_r);
        tf.rotation = tf.rotation.slerp(want, (10.0 * dt).min(1.0));
    }
    let want_hood = Quat::from_rotation_x(if ex.hood_open { 0.62 } else { 0.0 });
    for mut tf in &mut hood {
        tf.rotation = tf.rotation.slerp(want_hood, (6.0 * dt).min(1.0));
    }
    let want_door = Quat::from_rotation_y(if ex.door_open { 0.72 } else { 0.0 });
    for mut tf in &mut door {
        tf.rotation = tf.rotation.slerp(want_door, (6.0 * dt).min(1.0));
    }
    let on_foot = ctrl.active_vehicle.is_none() && ctrl.riding.is_none() && *view == CameraViewMode::FirstPerson && !photo.active;
    for (hc, mut vis) in &mut held {
        vis.set_if_neq(if on_foot && ex.held_consumable == Some(hc.0) { Visibility::Inherited } else { Visibility::Hidden });
    }
}

/// Shows progressive windshield cracks as `vehicle_hp` drops and deploys the airbag on heavy car crashes.
#[allow(clippy::type_complexity)]
fn crash_cockpit_fx(
    time: Res<Time>,
    ctrl: Res<VehicleControlState>,
    mut impacts: MessageReader<PlayerImpact>,
    player: Single<&PlayerExplorer>,
    mut cracks: Query<(&mut Transform, &mut Visibility), (With<WindshieldCrack>, Without<Airbag>)>,
    mut bags: Query<(&mut Transform, &mut Visibility), (With<Airbag>, Without<WindshieldCrack>)>,
    mut airbag_s: Local<f32>,
) {
    let dt = time.delta_secs();
    let in_car = matches!(ctrl.active_vehicle, Some(VehicleKind::SedanTaxi | VehicleKind::PrivateCar));
    for ev in impacts.read() {
        if in_car && ev.in_vehicle && ev.speed_mps > 7.5 {
            *airbag_s = 2.2;
        }
    }
    if !in_car {
        *airbag_s = 0.0;
    } else if *airbag_s > 0.0 {
        *airbag_s = (*airbag_s - dt).max(0.0);
    }

    let hp = player.vehicle_hp;
    for (mut tf, mut vis) in &mut cracks {
        if in_car && hp <= 0.72 {
            let scale = if hp <= 0.45 { 1.45 } else { 0.95 };
            tf.scale = Vec3::splat(scale);
            vis.set_if_neq(Visibility::Inherited);
        } else {
            vis.set_if_neq(Visibility::Hidden);
        }
    }
    for (mut tf, mut vis) in &mut bags {
        if *airbag_s > 0.0 {
            let k = if *airbag_s > 1.95 { ((2.2 - *airbag_s) / 0.25).clamp(0.1, 1.0) } else { (*airbag_s / 0.45).clamp(0.0, 1.0) };
            tf.scale = Vec3::new(1.05 * k, 0.92 * k, 0.65 * k);
            vis.set_if_neq(Visibility::Inherited);
        } else {
            vis.set_if_neq(Visibility::Hidden);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wipers_sweep_up_the_windscreen_and_return() {
        let tip = |a: f32| Quat::from_axis_angle(SCREEN_NORMAL.normalize(), a) * Vec3::X * 0.6;
        // Up along the glass, which leans back towards the driver.
        assert!(tip(WIPE_RAD).y > 0.3 && tip(WIPE_RAD).z > 0.4 && tip(0.0).y.abs() < 1e-6);
        for strength in [0.45, 0.8, 1.0] {
            let sweep: Vec<f32> = (0..400).map(|i| wiper_angle(i as f32 * 0.01, strength)).collect();
            assert!(sweep.iter().all(|a| (0.0..=WIPE_RAD + 1e-4).contains(a)) && sweep.windows(2).all(|w| (w[1] - w[0]).abs() < 0.05));
            assert!(sweep.iter().any(|a| *a > WIPE_RAD * 0.98));
        }
        for m in [wiper(), arrow(true), arrow(false)] {
            assert!(!m.is_empty() && m.nor.iter().flatten().all(|v| v.is_finite()));
        }
        assert!(arrow(true).nor[0][2] > 0.9 && arrow(false).nor[0][2] > 0.9);
    }

    #[test]
    fn turn_signals_cancel_after_the_turn() {
        let run = |s: &mut PlayerSignals, seconds: f32, rate: f32| (0..(seconds * 50.0) as u32).for_each(|_| s.step(0.02, rate, 8.0));
        let mut s = PlayerSignals::default();
        s.toggle(true);
        run(&mut s, 5.0, 0.0);
        assert_eq!(s.side, Some(true), "waiting at the junction");
        run(&mut s, 2.0, -1.0);
        assert_eq!(s.side, Some(true));
        run(&mut s, 1.5, 0.0);
        assert_eq!(s.side, None);
        // Without the lever.
        run(&mut s, 1.0, 1.0);
        assert_eq!(s.side, Some(false));
        run(&mut s, 2.0, 0.0);
        assert_eq!(s.side, None);
        assert!(s.rolled_m > 80.0);
    }

    #[test]
    fn needles_sweep_clockwise_over_the_scale() {
        let tip = |v: f32| Quat::from_rotation_z(needle_angle(v, 120.0)) * Vec3::Y;
        assert!(tip(0.0).x < -0.6 && tip(0.0).y < -0.6);
        assert!(tip(60.0).distance(Vec3::Y) < 1e-5);
        assert!(tip(120.0).x > 0.6 && tip(500.0).distance(tip(120.0)) < 1e-6);
    }

    #[test]
    fn cockpit_solids_face_outwards_and_stay_small() {
        let mut m = MeshBuf::default();
        beam(&mut m, Vec3::new(-1.0, 0.2, 0.3), Vec3::new(1.0, 0.8, -0.6), 0.2, 0.1, WHITE);
        let c = Vec3::new(0.0, 0.5, -0.15);
        for t in m.idx.as_chunks::<3>().0 {
            let [a, b, d] = [t[0], t[1], t[2]].map(|i| Vec3::from_array(m.pos[i as usize]));
            assert!((b - a).cross(d - a).dot((a + b + d) / 3.0 - c) > 0.0);
        }
        for m in [scooter_bar(), bike_bar(), car_interior(), bus_interior(), truck_interior(), steering_wheel()] {
            assert!(m.triangles() < 2_500, "{}", m.triangles());
            assert!(m.pos.iter().flatten().all(|v| v.is_finite()));
        }
    }

    #[test]
    fn every_drivable_vehicle_has_a_cockpit() {
        for k in [VehicleKind::Scooter125cc, VehicleKind::YouBike, VehicleKind::SedanTaxi, VehicleKind::PrivateCar, VehicleKind::CityBus, VehicleKind::Truck] {
            let c = Cabin::of(k).expect("cockpit");
            let top = tw_core::traffic_ai::VehiclePhysicsParams::for_vehicle(k, tw_core::traffic_ai::DrivingMode::Arcade).max_speed_mps * 1.25 * 3.6;
            assert!(c.dial_kmh() >= top, "{k:?} reaches {top} km/h");
        }
    }

    #[test]
    fn taxi_fare_and_fuel_bars_track_state() {
        assert_eq!(taxi_fare_ntd(0.0, 12.0 * 3600.0), 85);
        assert_eq!(taxi_fare_ntd(199.0, 12.0 * 3600.0), 85);
        assert_eq!(taxi_fare_ntd(200.0, 12.0 * 3600.0), 90);
        assert_eq!(taxi_fare_ntd(1000.0, 12.0 * 3600.0), 110);
        // Night surcharge (+20 NTD) between 23:00 and 06:00.
        assert_eq!(taxi_fare_ntd(0.0, 23.5 * 3600.0), 105);
        assert_eq!(taxi_fare_ntd(200.0, 3.0 * 3600.0), 110);
        assert_eq!(fuel_bars_lit(0.0), 0);
        assert_eq!(fuel_bars_lit(0.15), 1);
        assert_eq!(fuel_bars_lit(0.55), 3);
        assert_eq!(fuel_bars_lit(1.0), 5);
        assert_eq!(gear_for_speed(0.0), Some(0));
        assert_eq!(gear_for_speed(-2.0), None);
        assert_eq!(gear_for_speed(15.0), Some(2));
    }
}
