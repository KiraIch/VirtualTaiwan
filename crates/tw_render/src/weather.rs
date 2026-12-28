//! What the player notices of the weather at his place: roofs that keep the rain off, thunderstorms, and the
//! distance to the surf.

use bevy::prelude::*;
use tw_core::climate::Wetness;
use tw_core::contracts::WeatherState;
use tw_debug::DebugOverlayState;

use crate::vehicle_ctrl::VehicleControlState;
use crate::world_stream::{body_position, OriginSet, OriginShifted, PlayerExplorer, WorldTileStore};

/// Roof over a place.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Shelter {
    #[default]
    None,
    /// Inside a building or its arcade; `front` is a point of the street facade and `out` its normal, `[x, z]`.
    House { front: Vec2, out: Vec2, arcade: bool },
    /// Tunnel, or below a bridge.
    Vault,
}

impl Shelter {
    pub fn indoors(self) -> bool {
        matches!(self, Self::House { arcade: false, .. })
    }
}

/// Refreshed a few times per second.
#[derive(Debug, Default, Resource)]
pub struct Surroundings {
    pub shelter: Shelter,
    /// Distance to the open sea if it is near.
    pub sea_m: Option<f32>,
}

/// Water on the streets.
#[derive(Debug, Default, Resource)]
pub struct StreetWater(pub Wetness);

/// Lightning of the current thunderstorm.
#[derive(Debug, Default, Resource)]
pub struct Storm {
    /// Brightness of the flash, 0..=1.
    pub flash: f32,
    /// Seconds since the last strike and until the next one.
    since: f32,
    next: f32,
    seed: u32,
    /// Strength of the flash of the last strike; the nearer, the brighter.
    near: f32,
    /// Distances of strikes that have not been heard yet, for the sound.
    pub strikes: Vec<f32>,
}

/// Two flickers, over after half a second.
fn flicker(since: f32) -> f32 {
    let pulse = |at: f32, fade: f32| if since < at { 0.0 } else { (-(since - at) / fade).exp() };
    let v = 0.6 * pulse(0.0, 0.05) + pulse(0.16, 0.11);
    if since > 0.7 { 0.0 } else { v.min(1.0) }
}

impl Storm {
    fn random(&mut self) -> f32 {
        self.seed = self.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.seed >> 8) as f32 / (1 << 24) as f32
    }

    /// `gap`: shortest and longest time between strikes, `None` without thunderstorm.
    fn step(&mut self, dt: f32, gap: Option<[f32; 2]>) {
        self.since += dt;
        if let Some([shortest, longest]) = gap {
            self.next -= dt;
            if self.next <= 0.0 {
                self.next = shortest + (longest - shortest) * self.random();
                self.since = 0.0;
                let far = 600.0 + 3_400.0 * self.random();
                self.near = 1.0 - far / 8_000.0;
                self.strikes.push(far);
            }
        } else {
            self.next = 3.0;
        }
        self.flash = flicker(self.since) * self.near;
    }
}

pub fn rain_strength(w: WeatherState) -> f32 {
    match w {
        WeatherState::Sunny => 0.0,
        WeatherState::PlumRain => 0.45,
        WeatherState::AfternoonThunderstorm => 0.8,
        WeatherState::Typhoon => 1.0,
    }
}

pub struct WeatherPlugin;

impl Plugin for WeatherPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Surroundings>()
            .init_resource::<StreetWater>()
            .insert_resource(Storm { since: 9.0, next: 3.0, seed: 77, ..default() })
            .add_systems(Update, (look_around, step_storm, wet_streets).after(OriginSet));
    }
}

fn look_around(time: Res<Time>, mut age: Local<f32>, mut sea_age: Local<f32>, mut shifted: MessageReader<OriginShifted>, store: Res<WorldTileStore>, player: Query<(&Transform, &PlayerExplorer)>, mut around: ResMut<Surroundings>) {
    *age += time.delta_secs();
    *sea_age += time.delta_secs();
    // Facades are remembered in local coordinates.
    if shifted.read().count() == 0 && *age < 0.15 {
        return;
    }
    *age = 0.0;
    let Some((tf, ex)) = player.iter().next() else { return };
    let p = body_position(tf, ex);
    around.shelter = store.shelter(p.x, p.z, ex.foot_y + ex.floor_offset_m);
    if *sea_age > 1.0 {
        *sea_age = 0.0;
        around.sea_m = store.sea_distance(p.x, p.z);
    }
}

fn step_storm(time: Res<Time>, ctrl: Res<VehicleControlState>, debug: Res<DebugOverlayState>, mut storm: ResMut<Storm>) {
    let gap = match debug.weather_override.unwrap_or(ctrl.weather) {
        WeatherState::AfternoonThunderstorm => Some([5.0, 16.0]),
        WeatherState::Typhoon => Some([14.0, 40.0]),
        _ => None,
    };
    storm.step(time.delta_secs().min(0.1), gap);
}

/// Follows the clock of the world, so that skipped hours dry the streets as well.
fn wet_streets(ctrl: Res<VehicleControlState>, debug: Res<DebugOverlayState>, mut water: ResMut<StreetWater>, mut last: Local<Option<f64>>) {
    let now = ctrl.world_time_s;
    let passed = last.replace(now).map_or(0.0, |l| (now - l).rem_euclid(86_400.0));
    let next = {
        let mut w = water.0;
        w.step(passed as f32, debug.weather_override.unwrap_or(ctrl.weather));
        w
    };
    if water.0 != next {
        water.0 = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flash_keeps_its_strength_after_the_thunder_was_taken() {
        let mut heard = Storm { since: 9.0, next: 0.0, seed: 77, ..default() };
        heard.step(0.02, Some([5.0, 16.0]));
        let mut waiting = Storm { since: 9.0, next: 0.0, seed: 77, ..default() };
        waiting.step(0.02, Some([5.0, 16.0]));
        heard.strikes.clear();
        for _ in 0..20 {
            heard.step(0.02, Some([5.0, 16.0]));
            waiting.step(0.02, Some([5.0, 16.0]));
            assert_eq!(heard.flash, waiting.flash);
        }
        assert!(heard.near > 0.5 && heard.near < 0.93);
    }

    #[test]
    fn lightning_strikes_now_and_then_and_only_in_storms() {
        let mut s = Storm { since: 9.0, next: 3.0, seed: 77, ..default() };
        let mut lit = 0;
        for _ in 0..6_000 {
            s.step(0.02, Some([5.0, 16.0]));
            assert!((0.0..=1.0).contains(&s.flash));
            lit += usize::from(s.flash > 0.05);
        }
        // Two minutes with a flash every 5 to 16 seconds, dark in between.
        assert!((7..=24).contains(&s.strikes.len()), "{}", s.strikes.len());
        assert!(lit > 0 && lit < 6_000 / 10);
        let heard = s.strikes.len();
        for _ in 0..3_000 {
            s.step(0.02, None);
        }
        assert!(s.strikes.len() == heard && s.flash == 0.0);
    }
}
