//! Headlight of the player's vehicle: one spot light that is reused for every vehicle.

use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::prelude::*;
use tw_core::contracts::WeatherState;
use tw_core::traffic_ai::VehicleKind;
use tw_debug::DebugOverlayState;

use crate::mesh_kit::MeshBuf;
use crate::sky::Atmosphere;
use crate::vehicle_ctrl::VehicleControlState;
use crate::weather::{rain_strength, Shelter, Surroundings};
use crate::world_stream::{body_position, OriginSet, PlayerExplorer};

#[derive(Component)]
struct Headlight;

#[derive(Component)]
struct HeadlightCone;

#[derive(Resource)]
struct ConeMat(Handle<StandardMaterial>);

pub struct HeadlightPlugin;

impl Plugin for HeadlightPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn).add_systems(Update, aim.after(OriginSet));
    }
}

/// Soft tapered volumetric cone along `-Z` from origin to `length` meters.
fn cone_mesh(length: f32, r_near: f32, r_far: f32) -> MeshBuf {
    let mut m = MeshBuf::default();
    const SEG: usize = 12;
    for s in 0..SEG {
        let a0 = s as f32 / SEG as f32 * std::f32::consts::TAU;
        let a1 = (s + 1) as f32 / SEG as f32 * std::f32::consts::TAU;
        let p0 = Vec3::new(a0.cos() * r_near, a0.sin() * r_near, 0.0);
        let p1 = Vec3::new(a1.cos() * r_near, a1.sin() * r_near, 0.0);
        let p2 = Vec3::new(a1.cos() * r_far, a1.sin() * r_far, -length);
        let p3 = Vec3::new(a0.cos() * r_far, a0.sin() * r_far, -length);
        let n = ((p1 - p0).cross(p3 - p0)).normalize_or(Vec3::Y);
        let base = m.pos.len() as u32;
        m.vertex(p0, n, [0.0, 0.0], [1.0, 0.94, 0.80, 0.13]);
        m.vertex(p1, n, [1.0, 0.0], [1.0, 0.94, 0.80, 0.13]);
        m.vertex(p2, n, [1.0, 1.0], [1.0, 0.94, 0.80, 0.0]);
        m.vertex(p3, n, [0.0, 1.0], [1.0, 0.94, 0.80, 0.0]);
        m.idx.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    m
}

fn spawn(mut commands: Commands, mut meshes: ResMut<Assets<Mesh>>, mut materials: ResMut<Assets<StandardMaterial>>) {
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
    let mat = materials.add(StandardMaterial {
        base_color: Color::linear_rgba(1.0, 0.94, 0.82, 0.45),
        unlit: true,
        fog_enabled: false,
        cull_mode: None,
        alpha_mode: AlphaMode::Add,
        ..default()
    });
    commands.spawn((
        Mesh3d(meshes.add(cone_mesh(14.0, 0.22, 2.9).build())),
        MeshMaterial3d(mat.clone()),
        Transform::default(),
        Visibility::Hidden,
        NotShadowCaster,
        NotShadowReceiver,
        HeadlightCone,
    ));
    commands.insert_resource(ConeMat(mat));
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

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn aim(
    ctrl: Res<VehicleControlState>,
    debug: Res<DebugOverlayState>,
    atmo: Res<Atmosphere>,
    around: Res<Surroundings>,
    cone_mat: Res<ConeMat>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    player: Query<(&Transform, &PlayerExplorer), (Without<Headlight>, Without<HeadlightCone>)>,
    mut lamp: Single<(&mut SpotLight, &mut Transform, &mut Visibility), (With<Headlight>, Without<HeadlightCone>)>,
    mut cone: Single<(&mut Transform, &mut Visibility), (With<HeadlightCone>, Without<Headlight>)>,
) {
    let (light, at, vis) = &mut *lamp;
    let (cone_tf, cone_vis) = &mut *cone;
    let Some((tf, ex)) = player.iter().next() else { return };
    let weather = debug.weather_override.unwrap_or(ctrl.weather);
    let rain = rain_strength(weather);
    let raining = weather != WeatherState::Sunny;
    let dark = atmo.night > 0.3 || raining || around.shelter == Shelter::Vault || ex.high_beam || ex.fog_lights;
    let Some(kind) = ctrl.active_vehicle.filter(|_| dark && ctrl.riding.is_none()) else {
        vis.set_if_neq(Visibility::Hidden);
        cone_vis.set_if_neq(Visibility::Hidden);
        return;
    };
    vis.set_if_neq(Visibility::Inherited);
    cone_vis.set_if_neq(Visibility::Visible);
    let (up, front, base_lumens) = lamp_of(kind);
    let lumens = base_lumens * if ex.high_beam { 1.75 } else { 1.0 } * if ex.fog_lights { 1.25 } else { 1.0 };
    let color = if ex.fog_lights && !ex.high_beam {
        Color::srgb(1.0, 0.88, 0.56)
    } else {
        Color::srgb(1.0, 0.95, 0.84)
    };
    light.color = color;
    let range = if ex.high_beam { 95.0 } else { 55.0 };
    if light.intensity != lumens {
        light.intensity = lumens;
    }
    if light.range != range {
        light.range = range;
    }
    let forward = Vec3::new(-ex.yaw_rad.sin(), 0.0, -ex.yaw_rad.cos());
    let body = body_position(tf, ex);
    let from = Vec3::new(body.x, ex.foot_y + ex.floor_offset_m + up, body.z) + forward * front;
    let aim_tf = Transform::from_translation(from).looking_to(forward - Vec3::Y * if ex.high_beam { 0.03 } else { 0.07 }, Vec3::Y);
    at.set_if_neq(aim_tf);
    cone_tf.set_if_neq(aim_tf);
    if let Some(mut m) = materials.get_mut(&cone_mat.0) {
        let strength = (0.28 + 0.72 * rain + if ex.high_beam { 0.35 } else { 0.0 }) * (base_lumens / 5_000_000.0).clamp(0.25, 1.0);
        m.base_color = Color::linear_rgba(strength, strength * 0.94, strength * 0.80, 1.0);
    }
}
