//! What the player hears. The scene is judged ten times per second and turned into a few looping voices and
//! one-shots; `native` mixes them itself, `web` hands them to the browser.

#[cfg(not(target_arch = "wasm32"))]
mod native;
mod synth;
#[cfg(target_arch = "wasm32")]
mod web;

use std::collections::HashSet;

use bevy::prelude::*;
use bevy::tasks::{block_on, futures_lite::future, AsyncComputeTaskPool, Task};
use tw_core::collision::MoverKind;
use tw_core::contracts::WeatherState;
use tw_core::map_chunk::{Cover, RailKind};
use tw_core::signals::{heads, offset_group, WALK_FLASH_S};
use tw_core::street_layout::ItemKind;
use tw_core::traffic_ai::VehicleKind;
use tw_core::world_tile::SIGNAL_CYCLE_S;
use tw_debug::DebugOverlayState;

#[cfg(not(target_arch = "wasm32"))]
use native as output;
#[cfg(target_arch = "wasm32")]
use web as output;

use crate::frame_gate::next_frame;
use crate::physics_bridge::InteractionToast;
use crate::sky::Atmosphere;
use crate::vehicle_ctrl::{Ambient, LiveTransitSim, PlayerHorn, Ride, VehicleControlState};
use crate::weather::{rain_strength, Shelter, Storm, StreetWater, Surroundings};
use crate::world_stream::{body_position, ExplosionEvent, OriginSet, PlayerExplorer, PlayerImpact, WallImpact, WorldTileStore};
use synth::Sound;

/// Looping voices: the player's own vehicle, traffic, rain, waves, trains and nature.
const CHANNELS: usize = 8;
const OWN: usize = 0;
const TRAFFIC: usize = 1;
const TRAFFIC_VOICES: usize = 3;
const RAIN: usize = 4;
const WAVES: usize = 5;
const TRAIN: usize = 6;
const AMBIENT_NATURE: usize = 7;

const TICK_S: f32 = 0.1;
/// What walls let through.
const WALLS: f32 = 0.35;

/// `pan` goes from -1 (left) to 1, `rate` is the playback speed.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Voice {
    gain: f32,
    pan: f32,
    rate: f32,
}

const SILENCE: Voice = Voice { gain: 0.0, pan: 0.0, rate: 1.0 };

enum Command {
    Volume(f32),
    Loop(usize, Sound, Voice),
    /// Lets what a looping voice plays fade out by itself.
    Release(usize),
    Play(Sound, Voice),
}

/// Volume keys: `X` mutes, `,` and `.` change the level.
#[derive(Debug, Resource)]
struct SoundSettings {
    volume: f32,
    muted: bool,
}

#[derive(Resource, Default)]
struct Speakers {
    bank: Option<Task<Vec<Vec<f32>>>>,
    output: Option<output::Output>,
    failed: bool,
    /// What each looping voice plays, to send changes only.
    playing: [Option<(Sound, Voice)>; CHANNELS],
}

impl Speakers {
    fn set(&mut self, channel: usize, sound: Sound, v: Voice) {
        let v = if v.gain < 0.004 { SILENCE } else { v };
        let old = self.playing[channel];
        let same = |a: f32, b: f32| (a - b).abs() < 0.004;
        if old.is_none_or(|o| o.1 == SILENCE) && v == SILENCE {
            return;
        }
        if old.is_some_and(|(s, o)| s == sound && same(o.gain, v.gain) && same(o.pan, v.pan) && same(o.rate, v.rate) && (v == SILENCE) == (o == SILENCE)) {
            return;
        }
        self.playing[channel] = Some((sound, v));
        if let Some(out) = &self.output {
            out.send(Command::Loop(channel, sound, v));
        }
    }

    /// The next [`Speakers::set`] of this channel starts a new track instead of bending the old one.
    fn release(&mut self, channel: usize) {
        if self.playing[channel].take().is_some_and(|(_, v)| v != SILENCE) {
            if let Some(out) = &self.output {
                out.send(Command::Release(channel));
            }
        }
    }

    fn play(&self, sound: Sound, v: Voice) {
        if let (Some(out), true) = (&self.output, v.gain > 0.01) {
            out.send(Command::Play(sound, v));
        }
    }
}

pub struct SoundPlugin;

impl Plugin for SoundPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(SoundSettings { volume: 0.7, muted: false }).init_resource::<Speakers>().add_systems(Update, (open_output, volume_keys, impact_sounds, listen).chain().after(OriginSet));
    }
}

/// Computes the sounds in the background as soon as the platform lets us play them.
fn open_output(mut speakers: ResMut<Speakers>, settings: Res<SoundSettings>) {
    if speakers.output.is_some() || speakers.failed {
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if crate::capture::requested().is_some() {
        speakers.failed = true;
        return;
    }
    if speakers.bank.is_none() {
        if output::allowed() {
            speakers.bank = Some(AsyncComputeTaskPool::get().spawn(async {
                let mut bank = Vec::with_capacity(synth::SOUNDS.len());
                for s in synth::SOUNDS {
                    bank.push(synth::render(s));
                    next_frame().await;
                }
                bank
            }));
        }
        return;
    }
    if let Some(bank) = speakers.bank.as_mut().and_then(|t| block_on(future::poll_once(t))) {
        speakers.bank = None;
        speakers.output = output::start(bank);
        speakers.failed = speakers.output.is_none();
        speakers.playing = default();
        if let Some(out) = &speakers.output {
            out.send(Command::Volume(level(&settings)));
            info!("Sound is on");
        }
    }
}

fn level(s: &SoundSettings) -> f32 {
    // Hearing is roughly logarithmic.
    if s.muted { 0.0 } else { s.volume * s.volume }
}

fn volume_keys(keys: Res<ButtonInput<KeyCode>>, ctrl: Res<VehicleControlState>, mut settings: ResMut<SoundSettings>, speakers: Res<Speakers>, mut toast: ResMut<InteractionToast>) {
    let step = f32::from(keys.just_pressed(KeyCode::Period)) - f32::from(keys.just_pressed(KeyCode::Comma));
    let mute = keys.just_pressed(KeyCode::KeyX);
    if ctrl.menu_open || (step == 0.0 && !mute) {
        return;
    }
    if mute {
        settings.muted = !settings.muted;
    } else {
        settings.volume = (settings.volume + step * 0.1).clamp(0.0, 1.0);
        settings.muted = false;
    }
    toast.message = if settings.muted { "已靜音（X 恢復）".to_string() } else { format!("音量 {:.0}%", settings.volume * 100.0) };
    toast.timer_s = 1.5;
    if let Some(out) = &speakers.output {
        out.send(Command::Volume(level(&settings)));
    }
}

#[allow(clippy::too_many_arguments)]
fn impact_sounds(
    time: Res<Time>,
    speakers: Res<Speakers>,
    ctrl: Res<VehicleControlState>,
    mut impacts: MessageReader<PlayerImpact>,
    mut wall_impacts: MessageReader<WallImpact>,
    mut horns: MessageReader<PlayerHorn>,
    mut landings: MessageReader<crate::physics_bridge::Landed>,
    mut explosions: MessageReader<ExplosionEvent>,
    player: Query<(&Transform, &PlayerExplorer)>,
    mut cooldown_s: Local<f32>,
) {
    *cooldown_s = (*cooldown_s - time.delta_secs()).max(0.0);
    if let Some((ptf, ex)) = player.iter().next() {
        let ear = body_position(ptf, ex);
        let right = Vec3::new(ex.yaw_rad.cos(), 0.0, -ex.yaw_rad.sin());
        for ev in explosions.read() {
            let mut v = heard(ev.at - ear, right, 16.0, 180.0);
            v.gain = v.gain.clamp(0.0, 0.95);
            speakers.play(Sound::Explosion, v);
        }
    } else {
        for _ in explosions.read() {}
    }
    for _ in horns.read() {
        match ctrl.active_vehicle {
            Some(VehicleKind::YouBike) => {
                speakers.play(Sound::CrossingBell, Voice { gain: 0.48, pan: 0.0, rate: 1.55 });
            }
            Some(VehicleKind::Scooter125cc) => {
                speakers.play(Sound::Horn, Voice { gain: 0.65, pan: 0.0, rate: 1.22 });
            }
            _ => {
                speakers.play(Sound::Horn, Voice { gain: 0.65, pan: 0.0, rate: 1.0 });
            }
        }
    }
    if let Some((ptf, ex)) = player.iter().next() {
        let ear = body_position(ptf, ex);
        let right = Vec3::new(ex.yaw_rad.cos(), 0.0, -ex.yaw_rad.sin());
        for ev in landings.read() {
            let mut v = heard(ev.at - ear, right, 3.5, 24.0);
            if v.gain <= 0.02 {
                continue;
            }
            let (sound, rate, gain_scale) = if ev.mass_kg < 1.0 {
                (Sound::Footstep, 1.45 + 0.25 * ev.force, 0.42 * ev.force.max(0.25))
            } else if ev.mass_kg <= 3.0 {
                (Sound::Footstep, 0.95 + 0.20 * ev.force, 0.58 * ev.force.max(0.3))
            } else {
                (Sound::Crash, 0.72 + 0.16 * ev.force, (0.25 + 0.30 * ev.force).clamp(0.25, 0.55))
            };
            v.rate = rate;
            v.gain = (v.gain * gain_scale).min(0.8);
            speakers.play(sound, v);
        }
    } else {
        for _ in landings.read() {}
    }
    for ev in wall_impacts.read() {
        if *cooldown_s <= 0.0 {
            *cooldown_s = 0.35;
            let gain = (ev.speed_mps / 16.0).clamp(0.32, 0.95);
            speakers.play(Sound::Crash, Voice { gain, pan: 0.0, rate: 0.92 });
        }
    }
    for ev in impacts.read() {
        if *cooldown_s > 0.0 {
            continue;
        }
        *cooldown_s = 0.35;
        match ev.hit.kind {
            MoverKind::Vehicle | MoverKind::Train => {
                let gain = (ev.speed_mps / 12.0).clamp(0.25, 0.95);
                speakers.play(Sound::Crash, Voice { gain, pan: 0.0, rate: 1.0 });
                if ev.speed_mps > 2.2 {
                    speakers.play(Sound::Horn, Voice { gain: 0.55, pan: 0.0, rate: 1.0 });
                }
            }
            MoverKind::Pedestrian => {
                let gain = (ev.speed_mps / 14.0).clamp(0.18, 0.55);
                speakers.play(Sound::Crash, Voice { gain, pan: 0.0, rate: 1.25 });
            }
        }
    }
}

/// Level and direction of something `d` away from an ear with the given right-hand direction. `full` is the
/// distance of full volume, nothing is left at `reach`.
fn heard(d: Vec3, right: Vec3, full: f32, reach: f32) -> Voice {
    let r = d.length();
    let k = (1.0 - r / reach).max(0.0);
    let gain = k * full / (full + (r - full).max(0.0));
    Voice { gain, pan: (d.dot(right) / r.max(4.0) * 0.8).clamp(-0.8, 0.8), rate: 1.0 }
}

/// Every vehicle keeps the voice it has; voices of those no longer among the nearest (`near`, nearest first)
/// are freed for newcomers. Returns which voices lost their vehicle.
fn assign(held: &mut [Option<usize>; TRAFFIC_VOICES], near: &[usize]) -> [bool; TRAFFIC_VOICES] {
    let near = &near[..near.len().min(TRAFFIC_VOICES)];
    let mut freed = [false; TRAFFIC_VOICES];
    for (slot, freed) in held.iter_mut().zip(&mut freed) {
        if slot.is_some_and(|id| !near.contains(&id)) {
            (*slot, *freed) = (None, true);
        }
    }
    for id in near {
        if !held.contains(&Some(*id)) {
            if let Some(slot) = held.iter_mut().find(|s| s.is_none()) {
                *slot = Some(*id);
            }
        }
    }
    freed
}

/// Remembered between two ticks.
#[derive(Default)]
struct Memory {
    age_s: f32,
    speed_mps: f32,
    /// Vehicle heard on each traffic voice.
    voices: [Option<usize>; TRAFFIC_VOICES],
    /// Buses standing at a stop with open doors.
    open_doors: HashSet<usize>,
    metro_near: bool,
    arrivals: u64,
    next_call_s: f32,
    crossing_bell_s: f32,
    garbage_chime_s: f32,
    siren_s: f32,
    screech_s: f32,
    plate_clang_s: f32,
    bridge_dist_m: f32,
    last_bob_sin: f32,
    last_blinker_lit: bool,
    was_airborne: bool,
    /// Thunder on its way: remaining seconds and distance.
    thunder: Vec<(f32, f32)>,
}

#[allow(clippy::too_many_arguments)]
fn listen(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mut memory: Local<Memory>,
    mut speakers: ResMut<Speakers>,
    store: Res<WorldTileStore>,
    ctrl: Res<VehicleControlState>,
    debug: Res<DebugOverlayState>,
    ambient: Res<Ambient>,
    transit: Res<LiveTransitSim>,
    (around, water, atmo, signals): (Res<Surroundings>, Res<StreetWater>, Res<Atmosphere>, Res<crate::cockpit::PlayerSignals>),
    mut storm: ResMut<Storm>,
    player: Query<(&Transform, &PlayerExplorer)>,
) {
    let m = &mut *memory;
    m.age_s += time.delta_secs();
    if !storm.strikes.is_empty() {
        m.thunder.extend(storm.strikes.drain(..).map(|d| (d / 343.0, d)));
    }
    if m.age_s < TICK_S {
        return;
    }
    let dt = std::mem::take(&mut m.age_s);
    if speakers.output.is_none() {
        m.thunder.clear();
        return;
    }
    let Some((tf, ex)) = player.iter().next() else { return };
    let ear = body_position(tf, ex);
    let right = Vec3::new(ex.yaw_rad.cos(), 0.0, -ex.yaw_rad.sin());
    let outside = if around.shelter.indoors() { WALLS } else { 1.0 };
    let in_tunnel = matches!(around.shelter, Shelter::Vault);
    let tunnel_rate = if in_tunnel { 0.90 } else { 1.0 };
    let tunnel_gain = if in_tunnel { 1.22 } else { 1.0 };
    let scaled = |v: Voice, k: f32| Voice { gain: v.gain * k, ..v };

    // The player's own vehicle. Engines work harder while they accelerate; 4-wheelers shift through 5 gears.
    let speed = ex.current_speed_mps.abs();
    let decel = (m.speed_mps - speed) / dt;
    let pull = ((speed - m.speed_mps) / dt / 4.0).clamp(0.0, 1.0);
    m.speed_mps = speed;
    let kmh = speed * 3.6;
    let gear_rate = if kmh > 1.0 {
        0.95 + 0.55 * (kmh / 120.0).min(1.0) + 0.95 * (kmh / 34.0).fract() + 0.18 * pull
    } else {
        0.95
    };
    let own = match (ctrl.riding, ctrl.active_vehicle) {
        (Some(Ride::Train { .. }), _) => (Sound::Train, Voice { gain: 0.35 * tunnel_gain, rate: tunnel_rate, ..SILENCE }),
        (Some(_), _) => (Sound::Car, Voice { gain: 0.3 * tunnel_gain, rate: 0.85 * tunnel_rate, ..SILENCE }),
        (None, Some(VehicleKind::Scooter125cc)) => (Sound::Scooter, Voice { gain: (0.34 + 0.3 * pull) * tunnel_gain, rate: (1.0 + 2.6 * (speed / 20.0).min(1.3) + 0.35 * pull) * tunnel_rate, ..SILENCE }),
        (None, Some(VehicleKind::YouBike) | None) => (Sound::Scooter, SILENCE),
        (None, Some(_)) => (Sound::Car, Voice { gain: (0.2 + 0.25 * pull) * tunnel_gain, rate: gear_rate * tunnel_rate, ..SILENCE }),
    };
    speakers.set(OWN, own.0, own.1);

    // Turn-signal mechanical relay click-clack.
    let blinker_lit = ctrl.active_vehicle.is_some() && ctrl.riding.is_none() && signals.lit().is_some();
    if blinker_lit && !m.last_blinker_lit {
        speakers.play(Sound::Blinker, Voice { gain: 0.24, pan: 0.0, rate: 1.08 });
    } else if !blinker_lit && m.last_blinker_lit && signals.is_active() {
        speakers.play(Sound::Blinker, Voice { gain: 0.18, pan: 0.0, rate: 0.88 });
    }
    m.last_blinker_lit = blinker_lit;

    // Dry-road tire skid screech during hard braking or handbrake turns.
    m.screech_s = (m.screech_s - dt).max(0.0);
    let wetness = water.0.film.max(water.0.puddles);
    let skidding_audio = matches!(ctrl.active_vehicle, Some(k) if k != VehicleKind::YouBike)
        && ctrl.riding.is_none()
        && wetness < 0.45
        && speed > 5.0
        && (decel > 5.0 || keys.pressed(KeyCode::Space));
    if skidding_audio && m.screech_s <= 0.0 {
        m.screech_s = 0.42;
        speakers.play(Sound::Screech, Voice { gain: (speed / 26.0).clamp(0.22, 0.52), pan: 0.0, rate: 0.92 + (speed / 45.0).min(0.25) });
    }

    let mut near: Vec<(f32, usize, Sound, Voice)> = ambient
        .vehicles()
        .iter()
        .filter(|v| v.kind != VehicleKind::YouBike)
        .filter_map(|v| {
            let p = store.to_local(v.position[0], v.position[1]);
            let d = Vec3::new(p.x - ear.x, if v.graded { v.z - ear.y } else { -1.0 }, p.y - ear.z);
            let two_wheels = v.kind == VehicleKind::Scooter125cc;
            let voice = heard(d, right, 3.5, 55.0);
            let rate = (0.9 + 1.5 * v.speed_mps / 14.0 + 0.012 * (v.id % 13) as f32) * if matches!(v.kind, VehicleKind::CityBus | VehicleKind::Truck) { 0.72 } else { 1.0 } * tunnel_rate;
            (voice.gain > 0.01).then_some((d.length_squared(), v.id, if two_wheels { Sound::Scooter } else { Sound::Car }, Voice { gain: voice.gain * 0.5 * outside * tunnel_gain, rate, ..voice }))
        })
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    let ids: Vec<usize> = near.iter().take(TRAFFIC_VOICES).map(|n| n.1).collect();
    let freed = assign(&mut m.voices, &ids);
    for (k, (id, freed)) in m.voices.iter().zip(freed).enumerate() {
        if freed {
            speakers.release(TRAFFIC + k);
        }
        let (sound, voice) = id.and_then(|id| near.iter().find(|n| n.1 == id)).map_or((Sound::Car, SILENCE), |n| (n.2, n.3));
        speakers.set(TRAFFIC + k, sound, voice);
    }

    let weather = debug.weather_override.unwrap_or(ctrl.weather);
    let rain = rain_strength(weather);
    let wind_rush = if ctrl.active_vehicle.is_some() && ctrl.riding.is_none() && !around.shelter.indoors() && speed > 13.0 {
        ((speed - 13.0) / 22.0).clamp(0.0, 1.0) * 0.24
    } else {
        0.0
    };
    let (sound, k) = match around.shelter {
        Shelter::None => (Sound::Rain, 0.5),
        Shelter::House { arcade: true, .. } => (Sound::Rain, 0.38),
        Shelter::House { .. } => (Sound::RainIndoors, 0.3),
        Shelter::Vault => (Sound::RainIndoors, 0.12),
    };
    if rain > 0.01 {
        speakers.set(RAIN, sound, Voice { gain: (rain * k + wind_rush).min(0.65), rate: 0.92 + 0.12 * rain, ..SILENCE });
    } else {
        speakers.set(RAIN, Sound::Rain, Voice { gain: wind_rush, rate: 1.35, ..SILENCE });
    }
    let cover = store.cover_at(ear.x, ear.z);
    let in_closed_cabin = matches!(ctrl.active_vehicle, Some(VehicleKind::SedanTaxi | VehicleKind::PrivateCar | VehicleKind::CityBus | VehicleKind::Truck));
    let nature_gain = if matches!(cover, Cover::Park | Cover::Forest) && rain < 0.25 && !in_closed_cabin {
        (if atmo.night > 0.4 { 0.04 } else { 0.06 }) * outside * (1.0 - rain * 2.0).max(0.0)
    } else {
        0.0
    };
    let nature_rate = if atmo.night > 0.4 { 0.85 } else { 1.0 };
    speakers.set(AMBIENT_NATURE, Sound::Cicada, Voice { gain: nature_gain, rate: nature_rate, ..SILENCE });
    m.thunder.retain_mut(|(wait, far)| {
        *wait -= dt;
        if *wait <= 0.0 {
            let k = 1.0 - *far / 5_000.0;
            speakers.play(Sound::Thunder, Voice { gain: 0.95 * k * if outside < 1.0 { 0.6 } else { 1.0 }, pan: (*far * 0.013).sin() * 0.5, rate: 0.75 + 0.35 * k });
        }
        *wait > 0.0
    });

    let height = (ear.y - 2.0).max(0.0);
    let surf = around.sea_m.map_or(0.0, |d| (1.0 - d.hypot(height) / 420.0).max(0.0).powi(2));
    speakers.set(WAVES, Sound::Waves, Voice { gain: 0.6 * surf * outside, ..SILENCE });

    // Trains; a metro train that comes close announces itself.
    let nearest = |metro: bool| {
        let cars = ambient.train_cars().iter().filter(|c| !metro || c.kind == RailKind::Metro);
        let at = cars.map(|c| {
            let p = store.to_local(c.pos[0], c.pos[1]);
            Vec3::new(p.x - ear.x, c.pos[2] as f32 - ear.y, p.y - ear.z)
        });
        at.min_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))
    };
    let aboard = matches!(ctrl.riding, Some(Ride::Train { .. }));
    let rolling = nearest(false).filter(|_| !aboard).map_or(SILENCE, |d| scaled(heard(d, right, 12.0, 160.0), 0.7 * outside));
    speakers.set(TRAIN, Sound::Train, rolling);
    let metro = nearest(true).filter(|d| d.length() < 40.0 && !aboard);
    if let (Some(d), false) = (metro, m.metro_near) {
        speakers.play(Sound::Arrival, scaled(heard(d, right, 15.0, 60.0), 0.6 * outside));
    }
    m.metro_near = metro.is_some();
    // Underground stations are heard through their exits.
    let arrivals = transit.0.mrt_train_arrivals;
    if arrivals != m.arrivals {
        let first = std::mem::replace(&mut m.arrivals, arrivals) == 0;
        let exit = store
            .tiles_around(store.tile_of(ear.x, ear.z), 1)
            .flat_map(|t| {
                let c = store.tile_corner(t.tile.tile_id);
                t.detail.items.iter().filter(|i| i.kind == ItemKind::MetroExit).map(move |i| c + Vec3::new(i.pos[0], i.pos[2], -i.pos[1]) - ear)
            })
            .min_by(|a, b| a.length_squared().total_cmp(&b.length_squared()));
        if let (Some(d), false, true) = (exit, first, metro.is_none()) {
            speakers.play(Sound::Arrival, scaled(heard(d, right, 8.0, 60.0), 0.45 * outside));
        }
    }

    // Bus doors open at the beginning of a stop and close at its end.
    let mut open = HashSet::new();
    for b in &transit.0.buses {
        let p = store.to_local(b.position[0], b.position[1]);
        let d = Vec3::new(p.x - ear.x, 0.0, p.y - ear.z);
        if d.length_squared() > 45.0 * 45.0 {
            continue;
        }
        let stands = b.dwell_remaining_s > 0.0;
        if stands {
            open.insert(b.id);
        }
        if stands != m.open_doors.contains(&b.id) {
            speakers.play(Sound::BusDoor, scaled(heard(d, right, 5.0, 45.0), 0.6 * outside));
        }
    }
    m.open_doors = open;

    // Acoustic signal of the closest crossing, faster while the green man blinks.
    m.next_call_s -= dt;
    if m.next_call_s <= 0.0 && ctrl.time_scale > 0.0 {
        m.next_call_s = 1.0;
        let post = store
            .tiles_around(store.tile_of(ear.x, ear.z), 1)
            .flat_map(|t| {
                let c = store.tile_corner(t.tile.tile_id);
                t.detail.junctions.iter().filter(|j| j.signal).map(move |j| c + Vec3::new(j.pos[0], j.z + 2.5, -j.pos[1]))
            })
            .min_by(|a, b| a.distance_squared(ear).total_cmp(&b.distance_squared(ear)));
        if let Some(at) = post.filter(|p| p.distance(ear) < 45.0) {
            let state = heads(SIGNAL_CYCLE_S, offset_group(store.to_world(at.x, at.z)), ctrl.world_time_s);
            if let Some(axis) = (0..2).find(|a| state[*a].walk_s > 0.0) {
                if state[axis].walk_s < WALK_FLASH_S {
                    m.next_call_s = 0.5;
                }
                let v = scaled(heard(at - ear, right, 7.0, 45.0), 0.22 * outside);
                speakers.play(if axis == 0 { Sound::Cuckoo } else { Sound::Chirp }, v);
            }
        }
    }
    // Footsteps synced to the walking head-bob cycle, modulated by surface cover and wetness.
    let wet = water.0.film.max(water.0.puddles) > 0.25 || rain > 0.2;
    let (surf_rate, surf_gain): (f32, f32) = if wet && !around.shelter.indoors() {
        (1.28, 0.26)
    } else {
        match cover {
            Cover::Park | Cover::Forest | Cover::Farmland => (0.78, 0.15),
            Cover::Beach => (0.85, 0.17),
            _ => (1.0, 0.22),
        }
    };
    let bob_sin = ex.walk_bob_phase.sin();
    let airborne = ex.jump_offset_m > 0.02;
    if ctrl.active_vehicle.is_none() && ctrl.riding.is_none() {
        if m.was_airborne && !airborne {
            speakers.play(Sound::Footstep, Voice { gain: (surf_gain * 1.35).min(0.45), pan: 0.0, rate: surf_rate * 0.88 });
        } else if !airborne && ex.current_speed_mps > 0.45 && m.last_bob_sin <= 0.0 && bob_sin > 0.0 {
            let rate = surf_rate + (ex.walk_bob_phase * 1.7).sin().abs() * 0.12;
            speakers.play(Sound::Footstep, Voice { gain: surf_gain, pan: 0.0, rate });
        }
    }
    m.was_airborne = airborne;
    m.last_bob_sin = bob_sin;

    // Bridge expansion joint "ka-thunk" every ~28 m when driving on an elevated deck.
    let ground_y = store.base_height(store.to_world(ear.x, ear.z)[0], store.to_world(ear.x, ear.z)[1]);
    if ctrl.active_vehicle.is_some() && ctrl.riding.is_none() && speed > 6.0 && ex.foot_y - ground_y > 2.5 && ex.floor_offset_m < 0.5 {
        m.bridge_dist_m += speed * dt;
        if m.bridge_dist_m >= 28.0 {
            m.bridge_dist_m -= 28.0;
            speakers.play(Sound::JointThunk, Voice { gain: (0.28 + speed / 60.0).min(0.55), pan: 0.0, rate: 0.92 + (speed / 50.0).min(0.2) });
        }
    } else if speed < 1.0 {
        m.bridge_dist_m = 0.0;
    }

    // Metallic clang when driving across flush utility steel plates on local roads.
    m.plate_clang_s = (m.plate_clang_s - dt).max(0.0);
    if ctrl.active_vehicle.is_some() && ctrl.riding.is_none() && speed > 2.5 && m.plate_clang_s <= 0.0 {
        let on_plate = store.tiles_around(store.tile_of(ear.x, ear.z), 0).any(|t| {
            let c = store.tile_corner(t.tile.tile_id);
            t.detail.items.iter().any(|i| {
                i.kind == ItemKind::SteelPlate && Vec2::new(c.x + i.pos[0] - ear.x, c.z - i.pos[1] - ear.z).length() < 2.2
            })
        });
        if on_plate {
            m.plate_clang_s = 0.35;
            speakers.play(Sound::JointThunk, Voice { gain: (0.32 + speed / 45.0).min(0.62), pan: 0.0, rate: 1.55 });
        }
    }

    // Emergency vehicle Doppler siren when an active siren vehicle passes within 85 m.
    m.siren_s -= dt;
    if m.siren_s <= 0.0 {
        let player_vel = Vec3::new(-ex.yaw_rad.sin() * ex.current_speed_mps, 0.0, -ex.yaw_rad.cos() * ex.current_speed_mps);
        let emg = ambient
            .vehicles()
            .iter()
            .filter(|v| v.siren)
            .map(|v| {
                let p = store.to_local(v.position[0], v.position[1]);
                let d = Vec3::new(p.x - ear.x, if v.graded { v.z - ear.y } else { 0.0 }, p.y - ear.z);
                let v_vel = Vec3::new(-v.heading_rad.sin() * v.speed_mps, 0.0, -v.heading_rad.cos() * v.speed_mps);
                (d, v_vel)
            })
            .min_by(|a, b| a.0.length_squared().total_cmp(&b.0.length_squared()));
        if let Some((d, v_vel)) = emg.filter(|(d, _)| d.length() < 85.0) {
            m.siren_s = 1.3;
            let dist = d.length().max(1.0);
            let closing = (player_vel - v_vel).dot(d / dist);
            let doppler = (343.0 / (343.0 - closing.clamp(-40.0, 40.0))).clamp(0.88, 1.14);
            let mut v = scaled(heard(d, right, 10.0, 85.0), 0.55 * outside);
            v.rate = doppler;
            speakers.play(Sound::Siren, v);
        }
    }

    // Level-crossing warning bell when barriers close nearby.
    m.crossing_bell_s -= dt;
    if m.crossing_bell_s <= 0.0 {
        let closed_crossing = store
            .tiles_around(store.tile_of(ear.x, ear.z), 1)
            .flat_map(|t| {
                let c = store.tile_corner(t.tile.tile_id);
                t.detail.crossings.iter().map(move |x| c + Vec3::new(x.pos[0], 0.0, -x.pos[1]))
            })
            .filter(|at| tw_core::level_crossing::is_closed(ambient.train_cars(), store.to_world(at.x, at.z)))
            .min_by(|a, b| a.distance_squared(ear).total_cmp(&b.distance_squared(ear)));
        if let Some(at) = closed_crossing.filter(|p| p.distance(ear) < 55.0) {
            m.crossing_bell_s = 0.45;
            speakers.play(Sound::CrossingBell, scaled(heard(at - ear, right, 6.0, 55.0), 0.42 * outside));
        }
    }

    // Taiwan garbage truck chime motif when one passes nearby.
    m.garbage_chime_s -= dt;
    if m.garbage_chime_s <= 0.0 {
        let truck = ambient
            .vehicles()
            .iter()
            .filter(|v| v.kind == VehicleKind::Truck && (v.id % 12) / 4 >= 2)
            .map(|v| {
                let p = store.to_local(v.position[0], v.position[1]);
                Vec3::new(p.x - ear.x, if v.graded { v.z - ear.y } else { 0.0 }, p.y - ear.z)
            })
            .min_by(|a, b| a.length_squared().total_cmp(&b.length_squared()));
        if let Some(d) = truck.filter(|d| d.length() < 65.0) {
            m.garbage_chime_s = 2.4;
            speakers.play(Sound::GarbageChime, scaled(heard(d, right, 9.0, 65.0), 0.48 * outside));
        }
    }

    // Clear weather ends the storm for the ears as well.
    if weather == WeatherState::Sunny {
        m.thunder.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vehicles_keep_their_voice_when_their_order_changes() {
        let mut held = [None; TRAFFIC_VOICES];
        assert_eq!(assign(&mut held, &[7, 3, 9, 1]), [false; 3]);
        assert_eq!(held, [Some(7), Some(3), Some(9)]);
        assert_eq!(assign(&mut held, &[9, 7, 3]), [false; 3]);
        assert_eq!(held, [Some(7), Some(3), Some(9)]);
        assert_eq!(assign(&mut held, &[1, 9, 7]), [false, true, false]);
        assert_eq!(held, [Some(7), Some(1), Some(9)]);
        assert_eq!(assign(&mut held, &[]), [true; 3]);
    }

    #[test]
    fn sounds_fade_with_distance_and_come_from_their_side() {
        let right = Vec3::X;
        let at = |x: f32| heard(Vec3::new(x, 0.0, -1.0), right, 3.5, 55.0);
        assert!(at(2.0).gain > 0.9 && at(10.0).gain < 0.5 && at(60.0).gain == 0.0);
        assert!(at(20.0).pan > 0.7 && at(-20.0).pan < -0.7);
        assert!(heard(Vec3::ZERO, right, 3.5, 55.0).pan == 0.0);
    }
}
