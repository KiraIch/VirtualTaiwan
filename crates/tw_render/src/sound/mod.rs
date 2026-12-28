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
use tw_core::contracts::WeatherState;
use tw_core::map_chunk::RailKind;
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
use crate::vehicle_ctrl::{Ambient, LiveTransitSim, Ride, VehicleControlState};
use crate::weather::{rain_strength, Shelter, Storm, Surroundings};
use crate::world_stream::{body_position, OriginSet, PlayerExplorer, WorldTileStore};
use synth::Sound;

/// Looping voices: the player's own vehicle, traffic, rain, waves and trains.
const CHANNELS: usize = 7;
const OWN: usize = 0;
const TRAFFIC: usize = 1;
const TRAFFIC_VOICES: usize = 3;
const RAIN: usize = 4;
const WAVES: usize = 5;
const TRAIN: usize = 6;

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
        app.insert_resource(SoundSettings { volume: 0.7, muted: false }).init_resource::<Speakers>().add_systems(Update, (open_output, volume_keys, listen).chain().after(OriginSet));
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
    /// Thunder on its way: remaining seconds and distance.
    thunder: Vec<(f32, f32)>,
}

#[allow(clippy::too_many_arguments)]
fn listen(
    time: Res<Time>,
    mut memory: Local<Memory>,
    mut speakers: ResMut<Speakers>,
    store: Res<WorldTileStore>,
    ctrl: Res<VehicleControlState>,
    debug: Res<DebugOverlayState>,
    ambient: Res<Ambient>,
    transit: Res<LiveTransitSim>,
    around: Res<Surroundings>,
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
    let scaled = |v: Voice, k: f32| Voice { gain: v.gain * k, ..v };

    // The player's own vehicle. Engines work harder while they accelerate.
    let speed = ex.current_speed_mps.abs();
    let pull = ((speed - m.speed_mps) / dt / 4.0).clamp(0.0, 1.0);
    m.speed_mps = speed;
    let own = match (ctrl.riding, ctrl.active_vehicle) {
        (Some(Ride::Train { .. }), _) => (Sound::Train, Voice { gain: 0.35, ..SILENCE }),
        (Some(_), _) => (Sound::Car, Voice { gain: 0.3, rate: 0.85, ..SILENCE }),
        (None, Some(VehicleKind::Scooter125cc)) => (Sound::Scooter, Voice { gain: 0.34 + 0.3 * pull, rate: 1.0 + 2.6 * (speed / 20.0).min(1.3) + 0.35 * pull, ..SILENCE }),
        (None, Some(VehicleKind::YouBike) | None) => (Sound::Scooter, SILENCE),
        (None, Some(_)) => (Sound::Car, Voice { gain: 0.2 + 0.25 * pull, rate: 1.0 + 1.9 * (speed / 26.0).min(1.4) + 0.3 * pull, ..SILENCE }),
    };
    speakers.set(OWN, own.0, own.1);

    let mut near: Vec<(f32, usize, Sound, Voice)> = ambient
        .vehicles()
        .iter()
        .filter(|v| v.kind != VehicleKind::YouBike)
        .filter_map(|v| {
            let p = store.to_local(v.position[0], v.position[1]);
            let d = Vec3::new(p.x - ear.x, if v.graded { v.z - ear.y } else { -1.0 }, p.y - ear.z);
            let two_wheels = v.kind == VehicleKind::Scooter125cc;
            let voice = heard(d, right, 3.5, 55.0);
            let rate = (0.9 + 1.5 * v.speed_mps / 14.0 + 0.012 * (v.id % 13) as f32) * if matches!(v.kind, VehicleKind::CityBus | VehicleKind::Truck) { 0.72 } else { 1.0 };
            (voice.gain > 0.01).then_some((d.length_squared(), v.id, if two_wheels { Sound::Scooter } else { Sound::Car }, Voice { gain: voice.gain * 0.5 * outside, rate, ..voice }))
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
    let (sound, k) = match around.shelter {
        Shelter::None => (Sound::Rain, 0.5),
        Shelter::House { arcade: true, .. } => (Sound::Rain, 0.38),
        Shelter::House { .. } => (Sound::RainIndoors, 0.3),
        Shelter::Vault => (Sound::RainIndoors, 0.12),
    };
    speakers.set(RAIN, sound, Voice { gain: rain * k, rate: 0.92 + 0.12 * rain, ..SILENCE });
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
