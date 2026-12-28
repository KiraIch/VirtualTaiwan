//! Headlight of the player's vehicle: one spot light that is reused for every vehicle.

use bevy::prelude::*;
use tw_core::contracts::WeatherState;
use tw_core::traffic_ai::VehicleKind;
use tw_debug::DebugOverlayState;

use crate::sky::Atmosphere;
use crate::vehicle_ctrl::VehicleControlState;
use crate::weather::{Shelter, Surroundings};
use crate::world_stream::{body_position, OriginSet, PlayerExplorer};

#[derive(Component)]
struct Headlight;

pub struct HeadlightPlugin;

impl Plugin for HeadlightPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn).add_systems(Update, aim.after(OriginSet));
    }
}

fn spawn(mut commands: Commands) {
    commands.spawn((
        SpotLight {
            color: Color::srgb(1.0, 0.95, 0.84),
            intensity: 0.0,
            range: 55.0,
            inner_angle: 0.16,
            outer_angle: 0.62,
            shadow_maps_enabled: false,
            ..default()
        },
        Transform::default(),
        Visibility::Hidden,
        Headlight,
    ));
}

/// Height and distance in front of the driver, and lumens as the renderer counts them.
fn lamp_of(kind: VehicleKind) -> (f32, f32, f32) {
    match kind {
        VehicleKind::Scooter125cc => (0.85, 0.75, 2_600_000.0),
        VehicleKind::YouBike => (0.8, 0.8, 500_000.0),
        VehicleKind::SedanTaxi | VehicleKind::PrivateCar => (0.66, 2.35, 5_000_000.0),
        VehicleKind::Truck | VehicleKind::CityBus => (0.9, 3.6, 5_000_000.0),
    }
}

fn aim(
    ctrl: Res<VehicleControlState>,
    debug: Res<DebugOverlayState>,
    atmo: Res<Atmosphere>,
    around: Res<Surroundings>,
    player: Query<(&Transform, &PlayerExplorer), Without<Headlight>>,
    mut lamp: Single<(&mut SpotLight, &mut Transform, &mut Visibility), With<Headlight>>,
) {
    let (light, at, vis) = &mut *lamp;
    let Some((tf, ex)) = player.iter().next() else { return };
    let raining = debug.weather_override.unwrap_or(ctrl.weather) != WeatherState::Sunny;
    let dark = atmo.night > 0.3 || raining || around.shelter == Shelter::Vault;
    let Some(kind) = ctrl.active_vehicle.filter(|_| dark && ctrl.riding.is_none()) else {
        vis.set_if_neq(Visibility::Hidden);
        return;
    };
    vis.set_if_neq(Visibility::Inherited);
    let (up, front, lumens) = lamp_of(kind);
    if light.intensity != lumens {
        light.intensity = lumens;
    }
    let forward = Vec3::new(-ex.yaw_rad.sin(), 0.0, -ex.yaw_rad.cos());
    let body = body_position(tf, ex);
    let from = Vec3::new(body.x, ex.foot_y + ex.floor_offset_m + up, body.z) + forward * front;
    at.set_if_neq(Transform::from_translation(from).looking_to(forward - Vec3::Y * 0.07, Vec3::Y));
}
