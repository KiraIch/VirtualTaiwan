//! Small moving things that belong to places: gates and lamps of level crossings, incense smoke, steam over
//! food stalls, and old signs whose tubes flicker.

use std::collections::HashMap;

use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use tw_core::contracts::WeatherState;
use tw_core::level_crossing::is_closed;
use tw_core::map_chunk::Cover;
use tw_core::street_layout::{ItemKind, SignKind};
use tw_core::traffic_ai::VehicleKind;
use tw_debug::DebugOverlayState;

use crate::actors::{person_model, vehicle_model, Actors, GATE_ARM, GATE_LAMPS, HAZARD_LIGHTS};
use crate::mesh_kit::MeshBuf;
use crate::physics_bridge::InteractionToast;
use crate::rail_detail::post;
use crate::shaders::DecalMaterial;
use crate::sign_atlas::age_code;
use crate::sky::Atmosphere;
use crate::tier_config::{PerformanceTier, TierConfig};
use crate::vehicle_ctrl::{sync_actors, Ambient, VehicleControlState};
use crate::weather::{rain_strength, Shelter, StreetWater, Surroundings};
use crate::world_stream::{body_position, ExplosionEvent, OriginShifted, PlayerExplorer, PlayerImpact, SharedVisualPalette, StreamedTiles, WallImpact, WorldAnchor, WorldTileStore};

const GATE_RANGE_M: f32 = 380.0;
const GATE_S: f32 = 5.0;
const SMOKE_RANGE_M: f32 = 45.0;
const EMITTERS: usize = 8;
const PUFFS: usize = 5;
/// Steps in which a puff fades.
const FADES: usize = 5;
const FLICKER_RANGE_M: f32 = 60.0;
const FLICKERING: usize = 6;
const FIREFLIES: usize = 20;
const LEAVES: usize = 24;
const TIRE_PUFFS: usize = 8;
const EAVE_DRIPS: usize = 16;
const SKID_MARKS: usize = 32;
const FIRE_PUFFS: usize = 16;
const WRECK_SMOKE: usize = 12;
const OIL_FIRES: usize = 6;
const DEBRIS_COUNT: usize = 32;
const TOPPLED_PROPS: usize = 16;
const WATER_JETS: usize = 12;
const HYDRANT_JETS: usize = 8;
const CORDON_CONES: usize = 4;
const BLOOD_MARKS: usize = 4;
const GLASS_PATCHES: usize = 12;
const TUNNEL_BEACONS: usize = 8;
const SKY_LANTERNS: usize = 10;
const FIREWORKS: usize = 12;
const STEAM_PUFFS: usize = 6;
/// Seconds between two searches for the nearest sources.
const SEARCH_S: f32 = 0.75;

pub struct StreetLifePlugin;

/// Queued bursts from prop destruction (glass shards, sparks, falling leaves) consumed by `simulate_debris`.
#[derive(Default, Resource)]
struct PropDebrisQueue(Vec<(Vec3, f32, u8, Vec3, bool, usize)>);

impl Plugin for StreetLifePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PropDebrisQueue>()
            .init_resource::<CamFlashState>()
            .add_systems(Startup, spawn)
            .add_systems(
                Update,
                (
                    move_gates,
                    drift_smoke,
                    flicker_signs,
                    blow_flags,
                    drift_fireflies,
                    drift_leaves,
                )
                    .after(sync_actors),
            )
            .add_systems(
                Update,
                (
                    emit_tire_puffs,
                    stamp_skid_marks,
                    drift_eave_drips,
                    burn_and_explode,
                    simulate_debris,
                    check_speed_camera,
                    knock_street_props,
                    dispatch_fire_response,
                    dispatch_ambulance,
                    dispatch_tow_truck,
                    update_scene_markers,
                    sync_delivery_scooters,
                    sync_park_life,
                    flash_tunnel_beacons,
                    stamp_glass_patches,
                    check_road_bumps_and_red_lights,
                    drift_festivals_and_steam,
                    step_earthquake_event,
                    check_oneway_and_wardens,
                )
                    .after(sync_actors),
            );
    }
}

/// Sources near the player, searched now and then only.
struct Nearby<T> {
    list: Vec<T>,
    wait_s: f32,
}

impl<T> Default for Nearby<T> {
    fn default() -> Self {
        Self { list: Vec::new(), wait_s: 0.0 }
    }
}

impl<T> Nearby<T> {
    /// `true` when the list has to be rebuilt: after [`SEARCH_S`], or at once as positions are local.
    fn due(&mut self, dt: f32, moved: bool) -> bool {
        self.wait_s -= dt;
        let due = moved || self.wait_s <= 0.0;
        if due {
            self.wait_s = SEARCH_S;
        }
        due
    }
}

/// Puff `.1` of emitter `.0`.
#[derive(Component)]
struct Puff(usize, usize);

/// Dark film over a sign whose tube is off for a moment.
#[derive(Component)]
struct DeadTube(usize);

#[derive(Component)]
struct Firefly(usize);

#[derive(Component)]
struct Leaf(usize);

#[derive(Component)]
struct TirePuff(usize);

#[derive(Component)]
struct EaveDrip(usize);

#[derive(Component)]
struct SkidMark(usize);

#[derive(Component)]
struct FirePuff(usize);

#[derive(Component)]
struct BlastFlash;

#[derive(Component)]
struct ShockRing;

#[derive(Component)]
struct FireLight;

#[derive(Component)]
struct WreckSmoke(usize);

#[derive(Component)]
struct OilFire(usize);

#[derive(Component)]
struct Debris(usize);

#[derive(Component)]
struct ToppledProp(usize);

#[derive(Component)]
struct WaterJet(usize);

#[derive(Component)]
struct HydrantJet(usize);

#[derive(Component)]
struct CordonCone(usize);

#[derive(Component)]
struct CasualtyMark(usize);

#[derive(Component)]
struct GlassPatch(usize);

#[derive(Component)]
struct FireFoam;

#[derive(Component)]
struct TunnelBeacon(usize);

#[derive(Component)]
struct CamFlash;

#[derive(Component)]
struct SkyLantern(usize);

#[derive(Component)]
struct Firework(usize);

#[derive(Component)]
struct HotSpringSteam(usize);

#[derive(Component)]
struct WardenBaton;

#[derive(Default, Resource)]
struct CamFlashState {
    active_s: f32,
    pos: Vec3,
}

#[derive(Default)]
struct HydrantGeyserState {
    active_s: f32,
    pos: Vec3,
}

#[derive(Default)]
struct AmbulanceState {
    active: bool,
    pos: Vec2,
    heading_rad: f32,
    treat_s: f32,
    target: Vec2,
    target_y: f32,
}

#[derive(Default)]
struct TowTruckState {
    active: bool,
    pos: Vec2,
    heading_rad: f32,
    hook_s: f32,
    target: Vec2,
    target_y: f32,
}

#[derive(Clone, Copy)]
struct ToppledSlot {
    pos: Vec3,
    vel: Vec3,
    rot: Vec3,
    rot_vel: Vec3,
    scale: Vec3,
    ground_y: f32,
    active: bool,
    color_idx: u8,
}

impl Default for ToppledSlot {
    fn default() -> Self {
        Self { pos: Vec3::ZERO, vel: Vec3::ZERO, rot: Vec3::ZERO, rot_vel: Vec3::ZERO, scale: Vec3::ONE, ground_y: 0.0, active: false, color_idx: 0 }
    }
}

#[derive(Resource)]
struct PropMats {
    bin: Handle<StandardMaterial>,
    cone: Handle<StandardMaterial>,
    post: Handle<StandardMaterial>,
    pole: Handle<StandardMaterial>,
    arc: Handle<StandardMaterial>,
}

#[derive(Default)]
struct FireTruckState {
    active: bool,
    pos: Vec2,
    heading_rad: f32,
    spray_s: f32,
    target: Vec2,
    target_y: f32,
}

#[derive(Clone, Copy)]
struct DebrisSlot {
    pos: Vec3,
    vel: Vec3,
    rot_vel: Vec3,
    age_s: f32,
    life_s: f32,
    scale: Vec3,
    ground_y: f32,
    spark: bool,
}

impl Default for DebrisSlot {
    fn default() -> Self {
        Self {
            pos: Vec3::ZERO,
            vel: Vec3::ZERO,
            rot_vel: Vec3::ZERO,
            age_s: 1.0,
            life_s: 0.5,
            scale: Vec3::splat(0.1),
            ground_y: 0.0,
            spark: false,
        }
    }
}

#[derive(Resource)]
struct DisasterMats {
    spark: Handle<StandardMaterial>,
    glass: Handle<StandardMaterial>,
    part: Handle<StandardMaterial>,
    drop: Handle<StandardMaterial>,
    ring: Handle<StandardMaterial>,
}

#[derive(Resource)]
struct BlastMat(Handle<StandardMaterial>);

/// Shared unlit material for pulsing fireflies.
#[derive(Resource)]
struct FireflyMat(Handle<StandardMaterial>);

#[derive(Clone, Copy)]
struct PuffSlot {
    pos: Vec3,
    vel: Vec3,
    age_s: f32,
    life_s: f32,
    size: f32,
    wet: bool,
}

impl Default for PuffSlot {
    fn default() -> Self {
        Self { pos: Vec3::ZERO, vel: Vec3::ZERO, age_s: 1.0, life_s: 0.5, size: 0.5, wet: false }
    }
}

/// Soft discs in every step of fading, shared by smoke, steam and dust. Missing on mobile devices.
#[derive(Resource)]
pub struct PuffAssets {
    smoke: Vec<Handle<Mesh>>,
    dust: Vec<Handle<Mesh>>,
    pub material: Handle<StandardMaterial>,
}

impl PuffAssets {
    /// Dust at `age` 0..1 of its life.
    pub fn dust(&self, age: f32) -> &Handle<Mesh> {
        &self.dust[((age * FADES as f32) as usize).min(FADES - 1)]
    }
}

fn spawn(mut commands: Commands, tier: Res<TierConfig>, mut meshes: ResMut<Assets<Mesh>>, mut materials: ResMut<Assets<StandardMaterial>>) {
    let film = materials.add(StandardMaterial { base_color: Color::srgba(0.01, 0.01, 0.015, 0.78), unlit: true, alpha_mode: AlphaMode::Blend, ..default() });
    let cube = meshes.add(Cuboid::from_length(1.0));
    for i in 0..FLICKERING {
        commands.spawn((Mesh3d(cube.clone()), MeshMaterial3d(film.clone()), Transform::default(), Visibility::Hidden, NotShadowCaster, DeadTube(i)));
    }
    if tier.tier == PerformanceTier::Mobile {
        return;
    }
    let mut discs = |[r, g, b]: [f32; 3], alpha: f32| -> Vec<Handle<Mesh>> {
        (0..FADES).map(|k| {
            let a = alpha * (1.0 - k as f32 / FADES as f32);
            let mut m = MeshBuf::default();
            let mid = m.vertex(Vec3::ZERO, Vec3::Y, [0.5, 0.5], [r, g, b, a]);
            for i in 0..=10u32 {
                let t = i as f32 / 10.0 * std::f32::consts::TAU;
                m.vertex(Vec3::new(t.cos(), t.sin(), 0.0) * 0.5, Vec3::Y, [0.5, 0.5], [r, g, b, 0.0]);
                if i > 0 {
                    m.idx.extend_from_slice(&[mid, mid + i, mid + i + 1]);
                }
            }
            meshes.add(m.build())
        }).collect()
    };
    let (steps, dust) = (discs([0.82, 0.82, 0.84], 0.17), discs([0.62, 0.55, 0.45], 0.30));
    let smoke = materials.add(StandardMaterial { alpha_mode: AlphaMode::Blend, perceptual_roughness: 1.0, reflectance: 0.0, ..default() });
    for e in 0..EMITTERS {
        for p in 0..PUFFS {
            commands.spawn((Mesh3d(steps[0].clone()), MeshMaterial3d(smoke.clone()), Transform::default(), Visibility::Hidden, NotShadowCaster, Puff(e, p)));
        }
    }
    let firefly_quad = meshes.add(Rectangle::new(0.09, 0.09));
    let firefly_mat = materials.add(StandardMaterial {
        base_color: Color::linear_rgb(1.4, 1.8, 0.35),
        unlit: true,
        cull_mode: None,
        alpha_mode: AlphaMode::Add,
        ..default()
    });
    for i in 0..FIREFLIES {
        commands.spawn((Mesh3d(firefly_quad.clone()), MeshMaterial3d(firefly_mat.clone()), Transform::default(), Visibility::Hidden, NotShadowCaster, Firefly(i)));
    }
    let leaf_quad = meshes.add(Rectangle::new(0.11, 0.06));
    let leaf_mat = materials.add(StandardMaterial {
        base_color: Color::srgb(0.46, 0.34, 0.16),
        cull_mode: None,
        perceptual_roughness: 0.9,
        ..default()
    });
    for i in 0..LEAVES {
        commands.spawn((Mesh3d(leaf_quad.clone()), MeshMaterial3d(leaf_mat.clone()), Transform::default(), Visibility::Hidden, NotShadowCaster, Leaf(i)));
    }
    for i in 0..TIRE_PUFFS {
        commands.spawn((Mesh3d(steps[0].clone()), MeshMaterial3d(smoke.clone()), Transform::default(), Visibility::Hidden, NotShadowCaster, TirePuff(i)));
    }
    let drip_quad = meshes.add(Rectangle::new(0.018, 0.36));
    let drip_mat = materials.add(StandardMaterial {
        base_color: Color::srgba(0.76, 0.84, 0.92, 0.42),
        unlit: true,
        cull_mode: None,
        alpha_mode: AlphaMode::Blend,
        ..default()
    });
    for i in 0..EAVE_DRIPS {
        commands.spawn((Mesh3d(drip_quad.clone()), MeshMaterial3d(drip_mat.clone()), Transform::default(), Visibility::Hidden, NotShadowCaster, EaveDrip(i)));
    }
    let skid_quad = meshes.add(Rectangle::new(0.24, 1.35));
    let skid_mat = materials.add(StandardMaterial {
        base_color: Color::srgba(0.04, 0.04, 0.05, 0.55),
        unlit: true,
        alpha_mode: AlphaMode::Blend,
        ..default()
    });
    for i in 0..SKID_MARKS {
        commands.spawn((
            Mesh3d(skid_quad.clone()),
            MeshMaterial3d(skid_mat.clone()),
            Transform::default(),
            Visibility::Hidden,
            NotShadowCaster,
            WorldAnchor { east: 0.0, north: 0.0, y: 0.0 },
            SkidMark(i),
        ));
    }
    let flame_quad = meshes.add(Rectangle::new(0.65, 0.9));
    let flame_mat = materials.add(StandardMaterial {
        base_color: Color::linear_rgb(5.5, 1.8, 0.25),
        unlit: true,
        cull_mode: None,
        alpha_mode: AlphaMode::Add,
        ..default()
    });
    for i in 0..FIRE_PUFFS {
        commands.spawn((Mesh3d(flame_quad.clone()), MeshMaterial3d(flame_mat.clone()), Transform::default(), Visibility::Hidden, NotShadowCaster, FirePuff(i)));
    }
    let blast_mat = materials.add(StandardMaterial {
        base_color: Color::linear_rgb(8.0, 3.2, 0.6),
        unlit: true,
        alpha_mode: AlphaMode::Add,
        ..default()
    });
    commands.spawn((
        Mesh3d(meshes.add(Sphere::new(1.0).mesh().ico(1).unwrap_or_else(|_| Sphere::new(1.0).mesh().build()))),
        MeshMaterial3d(blast_mat.clone()),
        Transform::default(),
        Visibility::Hidden,
        NotShadowCaster,
        BlastFlash,
    ));
    let ring_mat = materials.add(StandardMaterial {
        base_color: Color::linear_rgba(4.5, 2.2, 0.7, 1.0),
        unlit: true,
        cull_mode: None,
        alpha_mode: AlphaMode::Add,
        ..default()
    });
    commands.spawn((
        Mesh3d(meshes.add(Annulus::new(0.84, 1.0))),
        MeshMaterial3d(ring_mat.clone()),
        Transform::default(),
        Visibility::Hidden,
        NotShadowCaster,
        ShockRing,
    ));
    commands.spawn((
        PointLight {
            color: Color::srgb(1.0, 0.45, 0.14),
            intensity: 0.0,
            range: 28.0,
            shadow_maps_enabled: false,
            ..default()
        },
        Transform::from_xyz(0.0, -500.0, 0.0),
        FireLight,
    ));
    let smoke_dark_mat = materials.add(StandardMaterial {
        base_color: Color::srgba(0.08, 0.08, 0.09, 0.62),
        unlit: true,
        alpha_mode: AlphaMode::Blend,
        ..default()
    });
    let smoke_mesh = meshes.add(Sphere::new(0.55).mesh().ico(1).unwrap_or_else(|_| Sphere::new(0.55).mesh().build()));
    for i in 0..WRECK_SMOKE {
        commands.spawn((Mesh3d(smoke_mesh.clone()), MeshMaterial3d(smoke_dark_mat.clone()), Transform::default(), Visibility::Hidden, NotShadowCaster, WreckSmoke(i)));
    }
    let oil_disc = meshes.add(Circle::new(1.6));
    let oil_mat = materials.add(StandardMaterial {
        base_color: Color::linear_rgb(3.6, 1.1, 0.14),
        unlit: true,
        cull_mode: None,
        alpha_mode: AlphaMode::Add,
        ..default()
    });
    for i in 0..OIL_FIRES {
        commands.spawn((Mesh3d(oil_disc.clone()), MeshMaterial3d(oil_mat.clone()), Transform::default(), Visibility::Hidden, NotShadowCaster, OilFire(i)));
    }
    let spark_mat = materials.add(StandardMaterial { base_color: Color::linear_rgb(7.5, 4.2, 0.8), unlit: true, alpha_mode: AlphaMode::Add, ..default() });
    let glass_mat = materials.add(StandardMaterial { base_color: Color::srgba(0.70, 0.92, 1.0, 0.8), unlit: true, alpha_mode: AlphaMode::Blend, ..default() });
    let part_mat = materials.add(StandardMaterial { base_color: Color::srgb(0.14, 0.14, 0.16), perceptual_roughness: 0.7, ..default() });
    let drop_mat = materials.add(StandardMaterial { base_color: Color::srgb(0.92, 0.42, 0.18), perceptual_roughness: 0.5, ..default() });
    for i in 0..DEBRIS_COUNT {
        commands.spawn((Mesh3d(cube.clone()), MeshMaterial3d(part_mat.clone()), Transform::default(), Visibility::Hidden, NotShadowCaster, Debris(i)));
    }
    let bin_mat = materials.add(StandardMaterial { base_color: Color::srgb(0.14, 0.38, 0.68), perceptual_roughness: 0.6, ..default() });
    let cone_mat = materials.add(StandardMaterial { base_color: Color::srgb(0.92, 0.34, 0.10), perceptual_roughness: 0.5, ..default() });
    let post_mat = materials.add(StandardMaterial { base_color: Color::srgb(0.10, 0.44, 0.26), perceptual_roughness: 0.6, ..default() });
    let pole_mat = materials.add(StandardMaterial { base_color: Color::srgb(0.46, 0.48, 0.50), perceptual_roughness: 0.5, ..default() });
    let arc_mat = materials.add(StandardMaterial { base_color: Color::linear_rgb(2.4, 5.2, 8.5), unlit: true, alpha_mode: AlphaMode::Add, ..default() });
    for i in 0..TOPPLED_PROPS {
        commands.spawn((Mesh3d(cube.clone()), MeshMaterial3d(cone_mat.clone()), Transform::default(), Visibility::Hidden, NotShadowCaster, ToppledProp(i)));
    }
    let jet_mat = materials.add(StandardMaterial { base_color: Color::srgba(0.68, 0.90, 1.0, 0.72), unlit: true, alpha_mode: AlphaMode::Blend, ..default() });
    let jet_mesh = meshes.add(Sphere::new(0.22).mesh().ico(1).unwrap_or_else(|_| Sphere::new(0.22).mesh().build()));
    for i in 0..WATER_JETS {
        commands.spawn((Mesh3d(jet_mesh.clone()), MeshMaterial3d(jet_mat.clone()), Transform::default(), Visibility::Hidden, NotShadowCaster, WaterJet(i)));
    }
    for i in 0..HYDRANT_JETS {
        commands.spawn((Mesh3d(jet_mesh.clone()), MeshMaterial3d(jet_mat.clone()), Transform::default(), Visibility::Hidden, NotShadowCaster, HydrantJet(i)));
    }
    let cordon_mat = materials.add(StandardMaterial { base_color: Color::srgb(0.98, 0.40, 0.08), perceptual_roughness: 0.5, ..default() });
    let cordon_mesh = meshes.add(Cone::new(0.22, 0.68));
    for i in 0..CORDON_CONES {
        commands.spawn((Mesh3d(cordon_mesh.clone()), MeshMaterial3d(cordon_mat.clone()), Transform::default(), Visibility::Hidden, NotShadowCaster, CordonCone(i)));
    }
    let mark_mat = materials.add(StandardMaterial { base_color: Color::srgba(0.36, 0.04, 0.04, 0.72), unlit: true, alpha_mode: AlphaMode::Blend, ..default() });
    let mark_mesh = meshes.add(Circle::new(0.85));
    for i in 0..BLOOD_MARKS {
        commands.spawn((Mesh3d(mark_mesh.clone()), MeshMaterial3d(mark_mat.clone()), Transform::default(), Visibility::Hidden, NotShadowCaster, CasualtyMark(i)));
    }
    let patch_mat = materials.add(StandardMaterial {
        base_color: Color::srgba(0.76, 0.90, 0.96, 0.58),
        perceptual_roughness: 0.15,
        metallic: 0.3,
        alpha_mode: AlphaMode::Blend,
        ..default()
    });
    let patch_mesh = meshes.add(Rectangle::new(1.15, 0.95));
    for i in 0..GLASS_PATCHES {
        commands.spawn((
            Mesh3d(patch_mesh.clone()),
            MeshMaterial3d(patch_mat.clone()),
            Transform::default(),
            Visibility::Hidden,
            NotShadowCaster,
            WorldAnchor { east: 0.0, north: 0.0, y: 0.0 },
            GlassPatch(i),
        ));
    }
    let foam_mat = materials.add(StandardMaterial {
        base_color: Color::srgba(0.92, 0.95, 0.98, 0.68),
        perceptual_roughness: 0.85,
        alpha_mode: AlphaMode::Blend,
        ..default()
    });
    commands.spawn((
        Mesh3d(meshes.add(Circle::new(1.0))),
        MeshMaterial3d(foam_mat),
        Transform::default(),
        Visibility::Hidden,
        NotShadowCaster,
        FireFoam,
    ));
    let beacon_mat = materials.add(StandardMaterial {
        base_color: Color::linear_rgb(4.5, 2.2, 0.2),
        unlit: true,
        ..default()
    });
    let beacon_mesh = meshes.add(Sphere::new(0.24).mesh().ico(1).unwrap_or_else(|_| Sphere::new(0.24).mesh().build()));
    for i in 0..TUNNEL_BEACONS {
        commands.spawn((Mesh3d(beacon_mesh.clone()), MeshMaterial3d(beacon_mat.clone()), Transform::default(), Visibility::Hidden, NotShadowCaster, TunnelBeacon(i)));
    }
    let cam_flash_mat = materials.add(StandardMaterial {
        base_color: Color::linear_rgb(12.0, 12.0, 12.0),
        unlit: true,
        alpha_mode: AlphaMode::Add,
        ..default()
    });
    commands.spawn((
        Mesh3d(meshes.add(Sphere::new(0.65).mesh().ico(1).unwrap_or_else(|_| Sphere::new(0.65).mesh().build()))),
        MeshMaterial3d(cam_flash_mat),
        Transform::default(),
        Visibility::Hidden,
        NotShadowCaster,
        CamFlash,
    ));
    let lantern_mat = materials.add(StandardMaterial {
        base_color: Color::linear_rgb(4.2, 1.8, 0.35),
        unlit: true,
        ..default()
    });
    let lantern_mesh = meshes.add(Cuboid::new(0.45, 0.72, 0.45));
    for i in 0..SKY_LANTERNS {
        commands.spawn((Mesh3d(lantern_mesh.clone()), MeshMaterial3d(lantern_mat.clone()), Transform::default(), Visibility::Hidden, NotShadowCaster, SkyLantern(i)));
    }
    let fw_colors = [
        Color::linear_rgb(7.0, 1.2, 1.2),
        Color::linear_rgb(7.0, 5.2, 0.8),
        Color::linear_rgb(1.2, 6.2, 7.0),
        Color::linear_rgb(6.5, 1.5, 6.8),
    ];
    let fw_mesh = meshes.add(Sphere::new(0.55).mesh().ico(1).unwrap_or_else(|_| Sphere::new(0.55).mesh().build()));
    for i in 0..FIREWORKS {
        let mat = materials.add(StandardMaterial { base_color: fw_colors[i % fw_colors.len()], unlit: true, alpha_mode: AlphaMode::Add, ..default() });
        commands.spawn((Mesh3d(fw_mesh.clone()), MeshMaterial3d(mat), Transform::default(), Visibility::Hidden, NotShadowCaster, Firework(i)));
    }
    let steam_mesh = meshes.add(Sphere::new(1.6).mesh().ico(1).unwrap_or_else(|_| Sphere::new(1.6).mesh().build()));
    for i in 0..STEAM_PUFFS {
        commands.spawn((Mesh3d(steam_mesh.clone()), MeshMaterial3d(smoke.clone()), Transform::default(), Visibility::Hidden, NotShadowCaster, HotSpringSteam(i)));
    }
    let baton_mat = materials.add(StandardMaterial { base_color: Color::linear_rgb(8.0, 0.4, 0.2), unlit: true, ..default() });
    commands.spawn((
        Mesh3d(meshes.add(Cylinder::new(0.035, 0.58))),
        MeshMaterial3d(baton_mat),
        Transform::default(),
        Visibility::Hidden,
        NotShadowCaster,
        WardenBaton,
    ));
    commands.insert_resource(PropMats { bin: bin_mat, cone: cone_mat, post: post_mat, pole: pole_mat, arc: arc_mat });
    commands.insert_resource(DisasterMats { spark: spark_mat, glass: glass_mat, part: part_mat, drop: drop_mat, ring: ring_mat });
    commands.insert_resource(BlastMat(blast_mat));
    commands.insert_resource(FireflyMat(firefly_mat));
    commands.insert_resource(PuffAssets { smoke: steps, dust, material: smoke });
}

/// Arms go down over a few seconds once a train approaches; the lamps blink in turn until it has passed.
fn move_gates(time: Res<Time>, store: Res<WorldTileStore>, ambient: Res<Ambient>, player: Query<&Transform, With<PlayerExplorer>>, mut actors: ResMut<Actors>, mut down: Local<HashMap<([i32; 2], usize), f32>>) {
    let Some(eye) = player.iter().next().map(|t| t.translation) else { return };
    let mut seen = 0;
    for t in store.tiles_around(store.tile_of(eye.x, eye.z), 2) {
        let c = store.tile_corner(t.tile.tile_id);
        for (k, x) in t.detail.crossings.iter().enumerate() {
            let at = [c.x + x.pos[0], c.z - x.pos[1]];
            if (at[0] - eye.x).hypot(at[1] - eye.z) > GATE_RANGE_M {
                continue;
            }
            seen += 1;
            let closed = is_closed(ambient.train_cars(), store.to_world(at[0], at[1]));
            // A crossing that comes into sight is already in the right state.
            let state = down.entry((t.tile.tile_id, k)).or_insert(f32::from(closed));
            *state = (*state + if closed { 1.0 } else { -1.0 } * time.delta_secs() / GATE_S).clamp(0.0, 1.0);
            let lit = usize::from((time.elapsed_secs() * 1.4).fract() < 0.5);
            for side in [-1.0f32, 1.0] {
                let (p, d) = post(x, side);
                let turn = Quat::from_rotation_y(d[0].atan2(-d[1]));
                let foot = Vec3::new(c.x + p[0], t.detail.ground.height(p[0], p[1]), c.z - p[1]);
                let raised = (1.0 - *state) * (1.0 - *state) * (3.0 - 2.0 * (1.0 - *state));
                let arm = turn * Quat::from_rotation_y(std::f32::consts::PI) * Quat::from_rotation_z(-1.38 * raised);
                actors.frame.push((GATE_ARM, Transform::from_translation(foot + turn * Vec3::new(0.0, 1.0, 0.42)).with_rotation(arm).with_scale(Vec3::new(x.half_width * 1.25 + 0.9, 1.0, 1.0))));
                if closed || *state > 0.05 {
                    actors.frame.push((GATE_LAMPS + lit, Transform::from_translation(foot).with_rotation(turn)));
                }
            }
        }
    }
    if down.len() > seen + 64 {
        down.clear();
    }
}

/// What rises from a thing on the street: height of its source, speed and width.
fn plume(kind: ItemKind, variant: u8) -> Option<[f32; 3]> {
    match kind {
        ItemKind::TempleCourt => Some([1.6, 0.5, 0.55]),
        // Soup and grill smoke, fruit and sweets do not.
        ItemKind::FoodStall if variant % 4 != 3 && variant % 4 != 1 => Some([1.3, 0.75, 0.7]),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn drift_smoke(
    time: Res<Time>,
    store: Res<WorldTileStore>,
    steps: Option<Res<PuffAssets>>,
    streamed: Res<StreamedTiles>,
    player: Query<&Transform, With<PlayerExplorer>>,
    mut puffs: Query<(&Puff, &mut Transform, &mut Visibility, &mut Mesh3d), Without<PlayerExplorer>>,
    mut sources: Local<Nearby<(f32, Vec3, [f32; 3])>>,
    ctrl: Res<VehicleControlState>,
    debug: Res<DebugOverlayState>,
    mut shifted: MessageReader<OriginShifted>,
) {
    let moved = shifted.read().count() > 0;
    let (Some(steps), Some(eye)) = (steps, player.iter().next()) else { return };
    if sources.due(time.delta_secs(), moved) {
        let list = &mut sources.list;
        list.clear();
        for t in store.tiles_around(store.tile_of(eye.translation.x, eye.translation.z), 1) {
            let c = store.tile_corner(t.tile.tile_id);
            for i in &t.detail.items {
                let Some(shape) = plume(i.kind, i.variant) else { continue };
                let at = Vec3::new(c.x + i.pos[0], i.pos[2] + shape[0], c.z - i.pos[1]);
                let d = at.distance(eye.translation);
                if d < SMOKE_RANGE_M {
                    list.push((d, at, shape));
                }
            }
        }
        // Kitchens work from breakfast to the late snack.
        if (5.5..23.5).contains(&(ctrl.world_time_s / 3600.0)) {
            for (tid, v) in streamed.vents_around(store.tile_of(eye.translation.x, eye.translation.z)) {
                let at = store.tile_corner(tid) + *v;
                let d = at.distance(eye.translation);
                if d < SMOKE_RANGE_M {
                    list.push((d, at, [0.0, 0.62, 0.6]));
                }
            }
        }
        list.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    let wind = if debug.weather_override.unwrap_or(ctrl.weather) == WeatherState::Sunny { 0.3 } else { 0.8 };
    for (p, mut tf, mut vis, mut mesh) in &mut puffs {
        let Some((_, at, [_, speed, width])) = sources.list.get(p.0) else {
            vis.set_if_neq(Visibility::Hidden);
            continue;
        };
        let life = 1.9 / speed;
        // Each source keeps its own rhythm when the order of the list changes.
        let age = (time.elapsed_secs() / life + p.1 as f32 / PUFFS as f32 + at.y * 3.7).fract();
        let sway = (time.elapsed_secs() * 0.9 + age * 4.0 + p.1 as f32).sin() * 0.14 * age;
        *tf = Transform::from_translation(*at + Vec3::new(sway + wind * age * age * life, age * 1.9, wind * 0.4 * age * life)).with_rotation(eye.rotation).with_scale(Vec3::splat(width * (0.45 + 1.5 * age)));
        let step = &steps.smoke[(age * FADES as f32) as usize % FADES];
        if mesh.0 != *step {
            mesh.0 = step.clone();
        }
        vis.set_if_neq(Visibility::Visible);
    }
}

/// Reach of the loose edge of a flag and the pace of its waves.
fn flutter(weather: WeatherState, tier: PerformanceTier) -> Vec4 {
    let [reach, pace] = match weather {
        _ if tier == PerformanceTier::Mobile => [0.0, 0.0],
        WeatherState::Sunny => [0.05, 3.2],
        WeatherState::PlumRain => [0.035, 2.8],
        WeatherState::AfternoonThunderstorm => [0.09, 6.5],
        WeatherState::Typhoon => [0.13, 11.0],
    };
    Vec4::new(reach, pace, 0.0, 0.0)
}

/// The shader moves the cloth, so the material changes only with the weather.
fn blow_flags(ctrl: Res<VehicleControlState>, debug: Res<DebugOverlayState>, tier: Res<TierConfig>, palette: Res<SharedVisualPalette>, mut decals: ResMut<Assets<DecalMaterial>>, mut shown: Local<Vec4>) {
    let wind = flutter(debug.weather_override.unwrap_or(ctrl.weather), tier.tier);
    if wind != *shown {
        if let Some(mut m) = decals.get_mut(&palette.decal_mat) {
            m.extension.wind = wind;
            *shown = wind;
        }
    }
}

/// Tube at the end of its life: on for some seconds, then a few quick failures to start.
fn tube_is_off(t: f32, code: u32) -> bool {
    let t = t + (code % 97) as f32 * 0.31;
    let period = 3.5 + (code % 5) as f32;
    let s = t.rem_euclid(period);
    s < 1.1 && !((s * 9.0) as u32 * 7 + code).is_multiple_of(3)
}

fn flicker_signs(time: Res<Time>, store: Res<WorldTileStore>, ctrl: Res<VehicleControlState>, player: Query<&Transform, With<PlayerExplorer>>, mut films: Query<(&DeadTube, &mut Transform, &mut Visibility), Without<PlayerExplorer>>, mut near: Local<Nearby<(f32, Transform, u32)>>, mut shifted: MessageReader<OriginShifted>) {
    let hour = ctrl.world_time_s / 3600.0;
    let moved = shifted.read().count() > 0;
    let due = near.due(time.delta_secs(), moved);
    let eye = player.iter().next().map(|t| t.translation).filter(|_| !(5.8..18.0).contains(&hour));
    if eye.is_none() {
        near.list.clear();
    }
    if let Some(eye) = eye.filter(|_| due) {
        let near = &mut near.list;
        near.clear();
        for t in store.tiles_around(store.tile_of(eye.x, eye.z), 1) {
            let c = store.tile_corner(t.tile.tile_id);
            for s in t.detail.signs.iter().filter(|s| s.kind == SignKind::ShopVertical) {
                let code = age_code(s);
                let at = Vec3::new(c.x + s.pos[0], s.pos[2], c.z - s.pos[1]);
                let d = at.distance(eye);
                if !code.is_multiple_of(7) || d > FLICKER_RANGE_M {
                    continue;
                }
                let turn = Quat::from_rotation_y(s.dir[0].atan2(-s.dir[1]));
                near.push((d, Transform::from_translation(at).with_rotation(turn).with_scale(Vec3::new(s.size[0] * 1.08 + 0.03, s.size[1] * 1.03 + 0.03, 0.3)), code));
            }
        }
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    for (film, mut tf, mut vis) in &mut films {
        let off = near.list.get(film.0).filter(|n| tube_is_off(time.elapsed_secs(), n.2));
        vis.set_if_neq(if off.is_some() { Visibility::Visible } else { Visibility::Hidden });
        if let Some(n) = off {
            *tf = n.1;
        }
    }
}

/// Soft drifting fireflies in parks and forests on dry nights.
#[allow(clippy::too_many_arguments)]
fn drift_fireflies(
    time: Res<Time>,
    atmo: Res<Atmosphere>,
    store: Res<WorldTileStore>,
    ctrl: Res<VehicleControlState>,
    debug: Res<DebugOverlayState>,
    firefly_mat: Option<Res<FireflyMat>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    player: Query<(&Transform, &PlayerExplorer)>,
    mut flies: Query<(&Firefly, &mut Transform, &mut Visibility), Without<PlayerExplorer>>,
) {
    let Some((ptf, ex)) = player.iter().next() else { return };
    let weather = debug.weather_override.unwrap_or(ctrl.weather);
    let body = body_position(ptf, ex);
    let active = atmo.night > 0.45 && rain_strength(weather) < 0.2 && matches!(store.cover_at(body.x, body.z), Cover::Park | Cover::Forest);
    if !active {
        for (_, _, mut vis) in &mut flies {
            vis.set_if_neq(Visibility::Hidden);
        }
        return;
    }
    let t = time.elapsed_secs();
    if let Some(mat_res) = firefly_mat {
        if let Some(mut m) = materials.get_mut(&mat_res.0) {
            let k = (0.8 + 0.5 * (t * 2.1).sin()) * atmo.night;
            m.base_color = Color::linear_rgb(1.4 * k, 1.9 * k, 0.35 * k);
        }
    }
    for (f, mut tf, mut vis) in &mut flies {
        let i = f.0 as f32;
        let angle = i * 2.399_963 + (t * 0.22 + i * 1.1).sin() * 0.45;
        let r = 3.5 + (i * 1.73).fract() * 14.0;
        let y_off = -0.6 + (t * 0.9 + i * 2.3).sin() * 0.75 + (i * 0.618).fract() * 1.8;
        let pulse = (0.5 + 0.5 * (t * (1.8 + (i * 0.37).fract()) + i * 1.9).sin()).powi(2);
        let pos = Vec3::new(body.x + angle.cos() * r, body.y + y_off, body.z + angle.sin() * r);
        *tf = Transform::from_translation(pos).with_rotation(ptf.rotation).with_scale(Vec3::splat(0.35 + 1.15 * pulse));
        vis.set_if_neq(if pulse > 0.12 { Visibility::Visible } else { Visibility::Hidden });
    }
}

/// Wind-blown falling leaves in rain/typhoon or near parks and forests.
fn drift_leaves(
    time: Res<Time>,
    store: Res<WorldTileStore>,
    ctrl: Res<VehicleControlState>,
    debug: Res<DebugOverlayState>,
    player: Query<(&Transform, &PlayerExplorer)>,
    mut leaves: Query<(&Leaf, &mut Transform, &mut Visibility), Without<PlayerExplorer>>,
) {
    let Some((ptf, ex)) = player.iter().next() else { return };
    let weather = debug.weather_override.unwrap_or(ctrl.weather);
    let body = body_position(ptf, ex);
    let active = weather != WeatherState::Sunny || matches!(store.cover_at(body.x, body.z), Cover::Park | Cover::Forest);
    if !active {
        for (_, _, mut vis) in &mut leaves {
            vis.set_if_neq(Visibility::Hidden);
        }
        return;
    }
    let wind = match weather {
        WeatherState::Sunny => 1.1,
        WeatherState::PlumRain => 2.2,
        WeatherState::AfternoonThunderstorm => 5.5,
        WeatherState::Typhoon => 10.5,
    };
    let t = time.elapsed_secs();
    const SPAN: f32 = 22.0;
    for (l, mut tf, mut vis) in &mut leaves {
        let i = l.0 as f32;
        let sx = (i * 7.31 + t * wind).rem_euclid(SPAN) - SPAN * 0.5;
        let sz = (i * 11.17 + t * wind * 0.42 + (t * 1.3 + i).sin() * 1.4).rem_euclid(SPAN) - SPAN * 0.5;
        let sy = 5.5 - (i * 1.9 + t * (0.9 + wind * 0.12)).rem_euclid(6.5);
        let pos = Vec3::new(body.x + sx, body.y + sy, body.z + sz);
        let rot = Quat::from_euler(EulerRot::YXZ, t * 2.4 + i, t * 3.1 + i * 0.7, (t * 1.8 + i).sin() * 0.9);
        *tf = Transform::from_translation(pos).with_rotation(rot);
        vis.set_if_neq(Visibility::Visible);
    }
}

/// Tire smoke on hard braking, wet-road spray mist at high speed in rain, and post-crash hood steam/smoke.
#[allow(clippy::too_many_arguments)]
fn emit_tire_puffs(
    time: Res<Time>,
    ctrl: Res<VehicleControlState>,
    water: Res<StreetWater>,
    steps: Option<Res<PuffAssets>>,
    mut impacts: MessageReader<PlayerImpact>,
    player: Query<(&Transform, &PlayerExplorer)>,
    mut puffs: Query<(&TirePuff, &mut Transform, &mut Visibility, &mut Mesh3d), Without<PlayerExplorer>>,
    mut slots: Local<[PuffSlot; TIRE_PUFFS]>,
    mut next_slot: Local<usize>,
    mut prev_speed: Local<f32>,
    mut emit_cd: Local<f32>,
    mut engine_smoke_s: Local<f32>,
    mut last_vehicle: Local<Option<VehicleKind>>,
) {
    let (Some(steps), Some((ptf, ex))) = (steps, player.iter().next()) else { return };
    let dt = time.delta_secs().max(1e-4);
    let speed = ex.current_speed_mps.abs();
    let decel = (*prev_speed - speed) / dt;
    *prev_speed = speed;
    *emit_cd = (*emit_cd - dt).max(0.0);

    if *last_vehicle != ctrl.active_vehicle {
        *last_vehicle = ctrl.active_vehicle;
        *engine_smoke_s = 0.0;
    }
    for ev in impacts.read() {
        if ev.in_vehicle && ev.speed_mps > 5.0 && !matches!(ctrl.active_vehicle, Some(VehicleKind::YouBike) | None) {
            *engine_smoke_s = 7.5;
        }
    }
    *engine_smoke_s = (*engine_smoke_s - dt).max(0.0);

    let driving = ctrl.active_vehicle.is_some() && ctrl.riding.is_none();
    let hard_brake = driving && decel > 4.5 && speed > 3.5;
    let wet_spray = driving && speed > 9.0 && water.0.film.max(water.0.puddles) > 0.25;
    let hood_smoke = driving && *engine_smoke_s > 0.0;
    let exhaust = driving && ex.engine_on && speed > 4.0 && matches!(ctrl.active_vehicle, Some(VehicleKind::Scooter125cc | VehicleKind::CityBus | VehicleKind::Truck));
    let washing = driving && ex.car_wash_s > 0.0;
    if (hard_brake || wet_spray) && *emit_cd <= 0.0 {
        *emit_cd = if hard_brake { 0.06 } else { 0.09 };
        let body = body_position(ptf, ex);
        let back = Vec3::new(ex.yaw_rad.sin(), 0.0, ex.yaw_rad.cos());
        let side = Vec3::new(ex.yaw_rad.cos(), 0.0, -ex.yaw_rad.sin());
        let sgn = if (*next_slot).is_multiple_of(2) { 1.0 } else { -1.0 };
        slots[*next_slot] = PuffSlot {
            pos: Vec3::new(body.x, ex.foot_y + 0.22, body.z) + back * 0.9 + side * sgn * 0.45,
            vel: back * (speed * 0.15) + Vec3::new(0.0, if wet_spray { 1.1 } else { 0.65 }, 0.0) + side * sgn * 0.45,
            age_s: 0.0,
            life_s: if wet_spray { 0.45 } else { 0.72 },
            size: if wet_spray { 0.85 } else { 0.65 },
            wet: wet_spray && !hard_brake,
        };
        *next_slot = (*next_slot + 1) % TIRE_PUFFS;
    } else if washing && *emit_cd <= 0.0 {
        *emit_cd = 0.09;
        let body = body_position(ptf, ex);
        let ang = time.elapsed_secs() * 5.0;
        slots[*next_slot] = PuffSlot {
            pos: Vec3::new(body.x + ang.cos() * 1.4, ex.foot_y + 1.1, body.z + ang.sin() * 1.4),
            vel: Vec3::new(ang.cos() * 1.2, 0.8, ang.sin() * 1.2),
            age_s: 0.0,
            life_s: 0.52,
            size: 0.9,
            wet: true,
        };
        *next_slot = (*next_slot + 1) % TIRE_PUFFS;
    } else if hood_smoke && *emit_cd <= 0.0 {
        *emit_cd = 0.22;
        let body = body_position(ptf, ex);
        let fwd = Vec3::new(-ex.yaw_rad.sin(), 0.0, -ex.yaw_rad.cos());
        let front_m = match ctrl.active_vehicle {
            Some(VehicleKind::Scooter125cc) => 0.55,
            Some(VehicleKind::CityBus | VehicleKind::Truck) => 2.1,
            _ => 1.35,
        };
        slots[*next_slot] = PuffSlot {
            pos: Vec3::new(body.x, ex.foot_y + 0.85, body.z) + fwd * front_m,
            vel: Vec3::new(0.0, 1.35, 0.0) - fwd * (speed * 0.25),
            age_s: 0.0,
            life_s: 0.95,
            size: 0.72,
            wet: false,
        };
        *next_slot = (*next_slot + 1) % TIRE_PUFFS;
    } else if exhaust && *emit_cd <= 0.0 {
        *emit_cd = 0.24;
        let body = body_position(ptf, ex);
        let back = Vec3::new(ex.yaw_rad.sin(), 0.0, ex.yaw_rad.cos());
        let dist_m = if ctrl.active_vehicle == Some(VehicleKind::Scooter125cc) { 0.8 } else { 2.8 };
        slots[*next_slot] = PuffSlot {
            pos: Vec3::new(body.x, ex.foot_y + 0.28, body.z) + back * dist_m,
            vel: back * 0.8 + Vec3::Y * 0.45,
            age_s: 0.0,
            life_s: 0.55,
            size: 0.42,
            wet: false,
        };
        *next_slot = (*next_slot + 1) % TIRE_PUFFS;
    }

    for (p, mut tf, mut vis, mut mesh) in &mut puffs {
        let slot = &mut slots[p.0];
        if slot.age_s >= slot.life_s {
            vis.set_if_neq(Visibility::Hidden);
            continue;
        }
        slot.age_s += dt;
        slot.pos += slot.vel * dt;
        slot.vel *= (1.0 - 2.2 * dt).max(0.0);
        let age = (slot.age_s / slot.life_s).clamp(0.0, 0.999);
        *tf = Transform::from_translation(slot.pos).with_rotation(ptf.rotation).with_scale(Vec3::splat(slot.size * (0.55 + 1.45 * age)));
        let m = if slot.wet { steps.dust(age) } else { &steps.smoke[(age * FADES as f32) as usize % FADES] };
        if mesh.0 != *m {
            mesh.0 = m.clone();
        }
        vis.set_if_neq(Visibility::Visible);
    }
}

/// Persistent dark rubber skid marks stamped on asphalt during hard braking or handbrake turns.
#[allow(clippy::too_many_arguments)]
fn stamp_skid_marks(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    ctrl: Res<VehicleControlState>,
    store: Res<WorldTileStore>,
    player: Query<(&Transform, &PlayerExplorer)>,
    mut marks: Query<(&SkidMark, &mut Transform, &mut Visibility, &mut WorldAnchor), Without<PlayerExplorer>>,
    mut shifted: MessageReader<OriginShifted>,
    mut prev_speed: Local<f32>,
    mut dist_m: Local<f32>,
    mut next_idx: Local<usize>,
) {
    let was_shifted = shifted.read().count() > 0;
    let Some((ptf, ex)) = player.iter().next() else { return };
    let dt = time.delta_secs().max(1e-4);
    let speed = ex.current_speed_mps.abs();
    let decel = (*prev_speed - speed) / dt;
    *prev_speed = speed;

    if was_shifted {
        for (_, _, mut vis, _) in &mut marks {
            vis.set_if_neq(Visibility::Hidden);
        }
    }

    let Some(kind) = ctrl.active_vehicle.filter(|_| ctrl.riding.is_none()) else { return };
    let skidding = (decel > 4.5 && speed > 3.5) || (keys.pressed(KeyCode::Space) && speed > 2.5);
    if !skidding {
        *dist_m = 0.0;
        return;
    }
    *dist_m += speed * dt;
    if *dist_m < 0.9 {
        return;
    }
    *dist_m = 0.0;

    let body = body_position(ptf, ex);
    let back = Vec3::new(ex.yaw_rad.sin(), 0.0, ex.yaw_rad.cos());
    let right = Vec3::new(ex.yaw_rad.cos(), 0.0, -ex.yaw_rad.sin());
    let offsets: &[f32] = match kind {
        VehicleKind::Scooter125cc | VehicleKind::YouBike => &[0.0],
        VehicleKind::CityBus | VehicleKind::Truck => &[-0.9, 0.9],
        _ => &[-0.72, 0.72],
    };
    let rot = Quat::from_rotation_y(ex.yaw_rad) * Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
    for &lat in offsets {
        let idx = *next_idx;
        *next_idx = (*next_idx + 1) % SKID_MARKS;
        let pos = Vec3::new(body.x, ex.foot_y + 0.025, body.z) + back * 0.85 + right * lat;
        let [east, north] = store.to_world(pos.x, pos.z);
        for (m, mut tf, mut vis, mut anchor) in &mut marks {
            if m.0 == idx {
                *tf = Transform::from_translation(pos).with_rotation(rot);
                *anchor = WorldAnchor { east, north, y: pos.y };
                vis.set_if_neq(Visibility::Visible);
                break;
            }
        }
    }
}

/// Rainwater streaks dripping off the arcade eave edge when standing under a qilou in the rain.
fn drift_eave_drips(
    time: Res<Time>,
    ctrl: Res<VehicleControlState>,
    debug: Res<DebugOverlayState>,
    around: Res<Surroundings>,
    player: Query<(&Transform, &PlayerExplorer)>,
    mut drips: Query<(&EaveDrip, &mut Transform, &mut Visibility), Without<PlayerExplorer>>,
) {
    let rain = rain_strength(debug.weather_override.unwrap_or(ctrl.weather));
    let (Some((_, ex)), Shelter::House { front, out, arcade: true }) = (player.iter().next(), around.shelter) else {
        for (_, _, mut vis) in &mut drips {
            vis.set_if_neq(Visibility::Hidden);
        }
        return;
    };
    if rain <= 0.2 {
        for (_, _, mut vis) in &mut drips {
            vis.set_if_neq(Visibility::Hidden);
        }
        return;
    }
    let tangent = Vec2::new(-out.y, out.x);
    let t = time.elapsed_secs();
    let eave_top = ex.foot_y + 3.4;
    let speed = 4.2 + 2.4 * rain;
    for (d, mut tf, mut vis) in &mut drips {
        let i = d.0 as f32;
        let along = (i / (EAVE_DRIPS - 1) as f32 - 0.5) * 9.0 + (i * 1.73).sin() * 0.25;
        let edge = front + out * 0.15 + tangent * along;
        let fall = (t * speed + i * 0.41).rem_euclid(3.4);
        let y = eave_top - fall;
        let yaw = out.x.atan2(out.y);
        *tf = Transform::from_translation(Vec3::new(edge.x, y, edge.y)).with_rotation(Quat::from_rotation_y(yaw));
        vis.set_if_neq(Visibility::Visible);
    }
}

#[derive(Default)]
struct BlastState {
    age: f32,
    at: Vec3,
    active: bool,
}

/// Flickering flames, ground oil fires, dark smoke plumes, flickering fire light, shockwave ring, and fireball.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn burn_and_explode(
    (time, store, ambient, ctrl): (Res<Time>, Res<WorldTileStore>, Res<Ambient>, Res<VehicleControlState>),
    (blast_mat, disaster_mats): (Option<Res<BlastMat>>, Option<Res<DisasterMats>>),
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut explosions: MessageReader<ExplosionEvent>,
    player: Query<(&Transform, &PlayerExplorer)>,
    mut flames: Query<(&FirePuff, &mut Transform, &mut Visibility), (Without<PlayerExplorer>, Without<BlastFlash>, Without<ShockRing>, Without<FireLight>, Without<WreckSmoke>, Without<OilFire>)>,
    mut flash: Query<(&mut Transform, &mut Visibility), (With<BlastFlash>, Without<PlayerExplorer>, Without<FirePuff>, Without<ShockRing>, Without<FireLight>, Without<WreckSmoke>, Without<OilFire>)>,
    mut ring: Query<(&mut Transform, &mut Visibility), (With<ShockRing>, Without<PlayerExplorer>, Without<FirePuff>, Without<BlastFlash>, Without<FireLight>, Without<WreckSmoke>, Without<OilFire>)>,
    mut fire_light: Query<(&mut PointLight, &mut Transform), (With<FireLight>, Without<PlayerExplorer>, Without<FirePuff>, Without<BlastFlash>, Without<ShockRing>, Without<WreckSmoke>, Without<OilFire>)>,
    mut smoke_q: Query<(&WreckSmoke, &mut Transform, &mut Visibility), (Without<PlayerExplorer>, Without<FirePuff>, Without<BlastFlash>, Without<ShockRing>, Without<FireLight>, Without<OilFire>)>,
    mut oil_q: Query<(&OilFire, &mut Transform, &mut Visibility), (Without<PlayerExplorer>, Without<FirePuff>, Without<BlastFlash>, Without<ShockRing>, Without<FireLight>, Without<WreckSmoke>)>,
    mut blast: Local<BlastState>,
) {
    let dt = time.delta_secs();
    for ev in explosions.read() {
        blast.at = ev.at;
        blast.age = 0.0;
        blast.active = true;
    }
    if blast.active {
        blast.age += dt;
        const BLAST_LIFE_S: f32 = 0.72;
        if blast.age >= BLAST_LIFE_S {
            blast.active = false;
            for (_, mut vis) in &mut flash {
                vis.set_if_neq(Visibility::Hidden);
            }
            for (_, mut vis) in &mut ring {
                vis.set_if_neq(Visibility::Hidden);
            }
        } else {
            let k = blast.age / BLAST_LIFE_S;
            let radius = 1.4 + k * 7.8;
            let fade = (1.0 - k).powi(2);
            if let Some(bm) = blast_mat {
                if let Some(mut m) = materials.get_mut(&bm.0) {
                    m.base_color = Color::linear_rgb(9.0 * fade, 3.6 * fade * fade, 0.7 * fade * fade);
                }
            }
            for (mut tf, mut vis) in &mut flash {
                *tf = Transform::from_translation(blast.at).with_scale(Vec3::splat(radius));
                vis.set_if_neq(Visibility::Visible);
            }
            if let Some(dm) = &disaster_mats {
                if let Some(mut m) = materials.get_mut(&dm.ring) {
                    let rf = (1.0 - (k / 0.76).min(1.0)).powi(2);
                    m.base_color = Color::linear_rgba(6.0 * rf, 2.8 * rf, 0.8 * rf, 1.0);
                }
            }
            for (mut tf, mut vis) in &mut ring {
                let r_scale = 1.0 + k * 15.0;
                *tf = Transform::from_translation(blast.at - Vec3::Y * 0.55)
                    .with_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2))
                    .with_scale(Vec3::splat(r_scale));
                vis.set_if_neq(Visibility::Visible);
            }
        }
    }

    let Some((ptf, ex)) = player.iter().next() else { return };
    let mut fires: Vec<Vec3> = Vec::new();
    let mut smokes: Vec<Vec3> = Vec::new();
    let mut oils: Vec<Vec3> = Vec::new();
    if ex.vehicle_burning_s > 0.0 && ctrl.active_vehicle.is_some() {
        let body = body_position(ptf, ex);
        let fwd = Vec3::new(-ex.yaw_rad.sin(), 0.0, -ex.yaw_rad.cos());
        let at = Vec3::new(body.x, ex.foot_y + 0.9, body.z) + fwd * 1.15;
        fires.push(at);
        smokes.push(at);
        oils.push(Vec3::new(body.x, ex.foot_y + 0.05, body.z));
    }
    for v in ambient.vehicles().iter().filter(|v| v.burning || v.exploded) {
        let p = store.to_local(v.position[0], v.position[1]);
        let at = Vec3::new(p.x + v.launch_off[0], v.z + v.launch_off[2] + 0.9, p.y - v.launch_off[1]);
        smokes.push(at);
        fires.push(at);
        oils.push(Vec3::new(at.x, v.z + 0.05, at.z));
    }
    let t = time.elapsed_secs();
    for (f, mut tf, mut vis) in &mut flames {
        if fires.is_empty() {
            vis.set_if_neq(Visibility::Hidden);
            continue;
        }
        let base = fires[f.0 % fires.len()];
        let phase = (t * 3.8 + f.0 as f32 * 0.43).fract();
        let ox = (t * 7.1 + f.0 as f32 * 1.7).sin() * 0.35;
        let oz = (t * 6.3 + f.0 as f32 * 2.3).cos() * 0.35;
        let scale = (0.7 + 0.9 * (1.0 - phase)) * (0.85 + 0.25 * (t * 19.0 + f.0 as f32).sin());
        *tf = Transform::from_translation(base + Vec3::new(ox, phase * 1.5, oz))
            .with_rotation(ptf.rotation)
            .with_scale(Vec3::splat(scale));
        vis.set_if_neq(Visibility::Visible);
    }
    for (s, mut tf, mut vis) in &mut smoke_q {
        if smokes.is_empty() {
            vis.set_if_neq(Visibility::Hidden);
            continue;
        }
        let base = smokes[s.0 % smokes.len()];
        let phase = (t * 0.55 + s.0 as f32 / WRECK_SMOKE as f32).fract();
        let sway = (t * 1.4 + s.0 as f32 * 1.1).sin() * 0.9 * phase;
        *tf = Transform::from_translation(base + Vec3::new(sway + phase * 1.6, phase * 9.0, sway * 0.5))
            .with_scale(Vec3::splat(0.75 + phase * 2.6));
        vis.set_if_neq(Visibility::Visible);
    }
    for (o, mut tf, mut vis) in &mut oil_q {
        let Some(pos) = oils.get(o.0).copied() else {
            vis.set_if_neq(Visibility::Hidden);
            continue;
        };
        let pulse = 0.85 + 0.22 * (t * 11.0 + o.0 as f32 * 1.7).sin();
        *tf = Transform::from_translation(pos)
            .with_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2))
            .with_scale(Vec3::splat(pulse));
        vis.set_if_neq(Visibility::Visible);
    }
    let light_pos = if blast.active {
        Some((blast.at + Vec3::Y * 1.2, 6_000_000.0 * (1.0 - (blast.age / 0.72).min(1.0))))
    } else {
        fires.first().map(|p| (*p + Vec3::Y * 0.8, 1_400_000.0 * (0.78 + 0.35 * (t * 23.0).sin())))
    };
    for (mut l, mut tf) in &mut fire_light {
        if let Some((pos, lumens)) = light_pos {
            tf.translation = pos;
            l.intensity = lumens;
        } else {
            l.intensity = 0.0;
        }
    }
}

/// Pooled sparks, glass shards, detached vehicle parts, and dropped pedestrian items.
#[allow(clippy::too_many_arguments)]
fn simulate_debris(
    time: Res<Time>,
    mats: Option<Res<DisasterMats>>,
    mut impacts: MessageReader<PlayerImpact>,
    mut wall_impacts: MessageReader<WallImpact>,
    mut explosions: MessageReader<ExplosionEvent>,
    mut prop_queue: ResMut<PropDebrisQueue>,
    player: Query<(&Transform, &PlayerExplorer)>,
    mut debris_q: Query<(&Debris, &mut Transform, &mut Visibility, &mut MeshMaterial3d<StandardMaterial>), Without<PlayerExplorer>>,
    mut slots: Local<[DebrisSlot; DEBRIS_COUNT]>,
    mut pending_mat: Local<[u8; DEBRIS_COUNT]>,
    mut cursor: Local<usize>,
    mut seed: Local<u32>,
    mut rim_cd: Local<f32>,
) {
    let (Some(mats), Some((ptf, ex))) = (mats, player.iter().next()) else { return };
    if *seed == 0 {
        *seed = 0xCAFE_BABE;
    }
    let mut rnd = || {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 17;
        *seed ^= *seed << 5;
        (*seed as f32 / u32::MAX as f32) * 2.0 - 1.0
    };
    let mut spawn_burst = |origin: Vec3, ground_y: f32, count: usize, speed: f32, mat_kind: u8, scale: Vec3, spark: bool| {
        for _ in 0..count {
            let idx = *cursor;
            *cursor = (*cursor + 1) % DEBRIS_COUNT;
            let vel = Vec3::new(rnd() * speed, (0.45 + rnd().abs() * 0.85) * speed, rnd() * speed);
            slots[idx] = DebrisSlot {
                pos: origin,
                vel,
                rot_vel: Vec3::new(rnd() * 12.0, rnd() * 12.0, rnd() * 12.0),
                age_s: 0.0,
                life_s: if spark { 0.48 + rnd().abs() * 0.25 } else { 3.2 + rnd().abs() * 1.4 },
                scale,
                ground_y,
                spark,
            };
            pending_mat[idx] = mat_kind;
        }
    };
    let body = body_position(ptf, ex);
    for ev in impacts.read() {
        if ev.speed_mps < 3.0 {
            continue;
        }
        let fwd = Vec3::new(ev.dir[0], 0.0, -ev.dir[1]);
        let origin = Vec3::new(body.x, ex.foot_y + 0.9, body.z) + fwd * 1.2;
        if ev.hit.kind == tw_core::collision::MoverKind::Pedestrian {
            spawn_burst(origin, ex.foot_y + 0.12, 4, 4.2, 3, Vec3::new(0.26, 0.18, 0.26), false);
        } else {
            spawn_burst(origin, ex.foot_y + 0.08, 6, 7.5, 0, Vec3::new(0.08, 0.08, 0.22), true);
            spawn_burst(origin, ex.foot_y + 0.08, 4, 5.2, 1, Vec3::new(0.14, 0.04, 0.14), false);
            spawn_burst(origin, ex.foot_y + 0.16, 3, 4.8, 2, Vec3::new(0.45, 0.14, 0.28), false);
        }
    }
    for ev in explosions.read() {
        spawn_burst(ev.at, ev.at.y - 0.7, 10, 12.0, 0, Vec3::new(0.10, 0.10, 0.28), true);
        spawn_burst(ev.at, ev.at.y - 0.65, 6, 9.5, 2, Vec3::new(0.55, 0.18, 0.36), false);
    }
    for ev in wall_impacts.read() {
        spawn_burst(ev.pos, ev.pos.y - 0.72, 6, 8.0, 0, Vec3::new(0.08, 0.08, 0.22), true);
        spawn_burst(ev.pos, ev.pos.y - 0.72, 3, 5.2, 1, Vec3::new(0.14, 0.04, 0.14), false);
    }
    for (origin, speed, mat_kind, scale, spark, count) in prop_queue.0.drain(..) {
        spawn_burst(origin, ex.foot_y + 0.08, count, speed, mat_kind, scale, spark);
    }

    let dt = time.delta_secs().min(0.05);
    *rim_cd = (*rim_cd - dt).max(0.0);
    if ex.flat_tire && ex.current_speed_mps.abs() > 5.0 && *rim_cd <= 0.0 {
        *rim_cd = 0.09;
        let back = Vec3::new(ex.yaw_rad.sin(), 0.0, ex.yaw_rad.cos());
        let origin = Vec3::new(body.x, ex.foot_y + 0.14, body.z) + back * 0.9;
        spawn_burst(origin, ex.foot_y + 0.06, 2, 4.2, 0, Vec3::new(0.06, 0.06, 0.18), true);
    }
    for (d, mut tf, mut vis, mut mat) in &mut debris_q {
        let s = &mut slots[d.0];
        if s.age_s >= s.life_s {
            vis.set_if_neq(Visibility::Hidden);
            continue;
        }
        s.age_s += dt;
        s.pos += s.vel * dt;
        s.vel.y -= 12.0 * dt;
        if s.pos.y < s.ground_y {
            s.pos.y = s.ground_y;
            if s.vel.y < -1.2 {
                s.vel.y = -s.vel.y * if s.spark { 0.45 } else { 0.28 };
            } else {
                s.vel.y = 0.0;
            }
            s.vel.x *= (1.0 - 6.0 * dt).max(0.0);
            s.vel.z *= (1.0 - 6.0 * dt).max(0.0);
            s.rot_vel *= (1.0 - 5.0 * dt).max(0.0);
        }
        let target_mat = match pending_mat[d.0] {
            0 => &mats.spark,
            1 => &mats.glass,
            3 => &mats.drop,
            _ => &mats.part,
        };
        if mat.0 != *target_mat {
            mat.0 = target_mat.clone();
        }
        let rot = Quat::from_euler(EulerRot::XYZ, s.rot_vel.x * s.age_s, s.rot_vel.y * s.age_s, s.rot_vel.z * s.age_s);
        *tf = Transform::from_translation(s.pos).with_rotation(rot).with_scale(s.scale);
        vis.set_if_neq(Visibility::Visible);
    }
}

/// Flashes a warning toast and white strobe light when speeding (> 100 km/h) past a speed camera or gantry.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn check_speed_camera(
    time: Res<Time>,
    ctrl: Res<VehicleControlState>,
    store: Res<WorldTileStore>,
    mut toast: ResMut<InteractionToast>,
    mut flash_state: ResMut<CamFlashState>,
    player: Query<(&Transform, &PlayerExplorer)>,
    mut flash_q: Query<(&mut Transform, &mut Visibility), (With<CamFlash>, Without<PlayerExplorer>)>,
    mut cd_s: Local<f32>,
) {
    let dt = time.delta_secs();
    *cd_s = (*cd_s - dt).max(0.0);
    flash_state.active_s = (flash_state.active_s - dt).max(0.0);
    for (mut tf, mut vis) in &mut flash_q {
        if flash_state.active_s > 0.0 {
            *tf = Transform::from_translation(flash_state.pos).with_scale(Vec3::splat(0.8 + (0.22 - flash_state.active_s) * 6.0));
            vis.set_if_neq(Visibility::Visible);
        } else {
            vis.set_if_neq(Visibility::Hidden);
        }
    }
    if *cd_s > 0.0 || ctrl.active_vehicle.is_none() || ctrl.riding.is_some() {
        return;
    }
    let Some((ptf, ex)) = player.iter().next() else { return };
    if ex.current_speed_mps.abs() <= 28.0 {
        return;
    }
    let body = body_position(ptf, ex);
    let cam_pos = store.tiles_around(store.tile_of(body.x, body.z), 0).find_map(|t| {
        let c = store.tile_corner(t.tile.tile_id);
        t.detail.items.iter().find_map(|i| {
            let p = Vec3::new(c.x + i.pos[0], i.pos[2] + 3.0, c.z - i.pos[1]);
            (matches!(i.kind, ItemKind::HighwayLamp | ItemKind::TrafficSignal | ItemKind::SpeedCam)
                && Vec2::new(p.x - body.x, p.z - body.z).length() < 16.0)
                .then_some(p)
        })
    });
    if let Some(pos) = cam_pos {
        *cd_s = 15.0;
        let kmh = ex.current_speed_mps.abs() * 3.6;
        flash_state.pos = pos;
        flash_state.active_s = 0.22;
        toast.message = format!("📸 測速照相！時速 {kmh:.0} km/h");
        toast.timer_s = 2.6;
    }
}

/// Knocks over light street props, snaps poles with electric arcs, ruptures fire hydrants,
/// shakes leaves from trees, shatters bus-stop glass, arcs transformer boxes, and blows up gas pumps.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn knock_street_props(
    time: Res<Time>,
    ctrl: Res<VehicleControlState>,
    store: Res<WorldTileStore>,
    mats: Option<Res<PropMats>>,
    mut toast: ResMut<InteractionToast>,
    mut explosions: MessageWriter<ExplosionEvent>,
    mut prop_queue: ResMut<PropDebrisQueue>,
    mut player: Query<(&Transform, &mut PlayerExplorer)>,
    mut props_q: Query<(&ToppledProp, &mut Transform, &mut Visibility, &mut MeshMaterial3d<StandardMaterial>), (Without<PlayerExplorer>, Without<HydrantJet>)>,
    mut geyser_q: Query<(&HydrantJet, &mut Transform, &mut Visibility), (Without<PlayerExplorer>, Without<ToppledProp>)>,
    mut slots: Local<[ToppledSlot; TOPPLED_PROPS]>,
    mut cursor: Local<usize>,
    mut knocked: Local<Vec<([i32; 2], usize, f32)>>,
    mut geyser: Local<HydrantGeyserState>,
) {
    let (Some(mats), Some((ptf, mut ex))) = (mats, player.iter_mut().next()) else { return };
    let dt = time.delta_secs().min(0.05);
    knocked.retain_mut(|(_, _, t)| {
        *t -= dt;
        *t > 0.0
    });
    geyser.active_s = (geyser.active_s - dt).max(0.0);
    let speed = ex.current_speed_mps.abs();
    if ctrl.active_vehicle.is_some() && ctrl.riding.is_none() && speed > 3.0 {
        let body = body_position(ptf, &ex);
        let fwd = Vec3::new(-ex.yaw_rad.sin(), 0.0, -ex.yaw_rad.cos());
        let mut hit_pole = false;
        let mut hit_hydrant = false;
        let mut hit_transformer = false;
        let mut hit_fuel = false;
        let mut hit_bus = false;
        for t in store.tiles_around(store.tile_of(body.x, body.z), 0) {
            let c = store.tile_corner(t.tile.tile_id);
            for (idx, item) in t.detail.items.iter().enumerate() {
                if knocked.iter().any(|(tid, i, _)| *tid == t.tile.tile_id && *i == idx) {
                    continue;
                }
                let p = Vec3::new(c.x + item.pos[0], item.pos[2], c.z - item.pos[1]);
                let dist = Vec2::new(p.x - body.x, p.z - body.z).length();
                if item.kind == ItemKind::Hydrant && speed > 3.5 && dist < 1.45 {
                    knocked.push((t.tile.tile_id, idx, 25.0));
                    geyser.pos = p + Vec3::Y * 0.4;
                    geyser.active_s = 18.0;
                    hit_hydrant = true;
                    continue;
                }
                if item.kind == ItemKind::FuelPump && speed >= 11.0 && dist < 2.2 {
                    knocked.push((t.tile.tile_id, idx, 35.0));
                    explosions.write(ExplosionEvent { at: p + Vec3::Y * 1.1 });
                    ex.shake_s = ex.shake_s.max(0.75);
                    ex.shake_amp = ex.shake_amp.max(0.055);
                    hit_fuel = true;
                    continue;
                }
                if matches!(item.kind, ItemKind::Tree | ItemKind::Banyan | ItemKind::Blossom | ItemKind::Palm) && speed >= 5.0 && dist < 1.8 {
                    knocked.push((t.tile.tile_id, idx, 8.0));
                    prop_queue.0.push((p + Vec3::Y * 3.4, 3.6, 3, Vec3::new(0.22, 0.08, 0.22), false, 6));
                    continue;
                }
                let (reach, min_spd, scale, color_idx, pole) = match item.kind {
                    ItemKind::TrashBin => (1.45, 3.0, Vec3::new(0.5, 0.9, 0.5), 0u8, false),
                    ItemKind::RoadWorks | ItemKind::CrashBarrel => (1.55, 3.0, Vec3::new(0.42, 0.78, 0.42), 1, false),
                    ItemKind::Bollard => (1.25, 3.0, Vec3::new(0.16, 0.85, 0.16), 1, false),
                    ItemKind::PostBox => (1.45, 4.5, Vec3::new(0.52, 1.25, 0.44), 2, false),
                    ItemKind::Bench => (1.55, 4.5, Vec3::new(1.6, 0.5, 0.55), 0, false),
                    ItemKind::FoodStall => (1.9, 5.5, Vec3::new(1.5, 1.4, 1.0), 2, false),
                    ItemKind::VendingMachine => (1.6, 7.5, Vec3::new(0.95, 1.85, 0.75), 3, false),
                    ItemKind::TransformerBox => (1.65, 8.0, Vec3::new(1.0, 1.35, 0.85), 3, true),
                    ItemKind::BusStop => (1.9, 8.5, Vec3::new(0.28, 2.6, 0.28), 3, false),
                    ItemKind::StreetLamp | ItemKind::UtilityPole => (1.55, 9.0, Vec3::new(0.24, 5.2, 0.24), 3, true),
                    _ => continue,
                };
                if speed < min_spd || dist >= reach {
                    continue;
                }
                knocked.push((t.tile.tile_id, idx, 18.0));
                let slot_idx = *cursor;
                *cursor = (*cursor + 1) % TOPPLED_PROPS;
                slots[slot_idx] = ToppledSlot {
                    pos: p + Vec3::Y * (scale.y * 0.5),
                    vel: fwd * (speed * 0.75) + Vec3::Y * if pole { 2.4 } else { 4.2 },
                    rot: Vec3::ZERO,
                    rot_vel: Vec3::new(if pole { 4.0 } else { 8.5 }, 2.5, 3.2),
                    scale,
                    ground_y: item.pos[2] + scale.y.min(scale.x) * 0.5,
                    active: true,
                    color_idx,
                };
                match item.kind {
                    ItemKind::FoodStall => prop_queue.0.push((p + Vec3::Y * 1.1, 5.5, 2, Vec3::new(0.32, 0.14, 0.24), false, 6)),
                    ItemKind::VendingMachine => prop_queue.0.push((p + Vec3::Y * 1.0, 6.8, 0, Vec3::new(0.08, 0.08, 0.22), true, 6)),
                    ItemKind::BusStop => {
                        prop_queue.0.push((p + Vec3::Y * 1.6, 6.2, 1, Vec3::new(0.18, 0.05, 0.18), false, 8));
                        hit_bus = true;
                    }
                    ItemKind::TransformerBox => {
                        prop_queue.0.push((p + Vec3::Y * 1.0, 8.5, 0, Vec3::new(0.1, 0.1, 0.28), true, 8));
                        hit_transformer = true;
                    }
                    _ => {}
                }
                if pole {
                    hit_pole = true;
                    // Electric arc flash burst.
                    let arc_idx = *cursor;
                    *cursor = (*cursor + 1) % TOPPLED_PROPS;
                    slots[arc_idx] = ToppledSlot {
                        pos: p + Vec3::Y * 1.1,
                        vel: Vec3::Y * 1.8,
                        rot: Vec3::ZERO,
                        rot_vel: Vec3::new(14.0, 14.0, 14.0),
                        scale: Vec3::splat(0.65),
                        ground_y: item.pos[2] + 0.3,
                        active: true,
                        color_idx: 4,
                    };
                }
            }
        }
        if hit_fuel {
            toast.message = "💥 撞毀加油機！油氣引燃爆炸！".to_string();
            toast.timer_s = 2.6;
        } else if hit_transformer {
            toast.message = "⚡ 撞毀變電箱！火花四濺！".to_string();
            toast.timer_s = 2.2;
        } else if hit_hydrant {
            toast.message = "💦 撞斷消防栓！水柱噴發！".to_string();
            toast.timer_s = 2.2;
        } else if hit_bus {
            toast.message = "💥 撞碎候車亭玻璃！".to_string();
            toast.timer_s = 2.0;
        } else if hit_pole {
            toast.message = "⚡ 撞斷路燈／電線桿！".to_string();
            toast.timer_s = 2.0;
        }
    }
    let gt = time.elapsed_secs();
    for (j, mut tf, mut vis) in &mut geyser_q {
        if geyser.active_s <= 0.0 {
            vis.set_if_neq(Visibility::Hidden);
            continue;
        }
        let u = (gt * 2.1 + j.0 as f32 / HYDRANT_JETS as f32).fract();
        let spread = (j.0 as f32 * 2.399).cos() * 1.1 * u;
        let spread_z = (j.0 as f32 * 2.399).sin() * 1.1 * u;
        let h = 6.2 * u * (1.35 - 0.5 * u);
        *tf = Transform::from_translation(geyser.pos + Vec3::new(spread, h, spread_z)).with_scale(Vec3::splat(0.75 + u * 1.4));
        vis.set_if_neq(Visibility::Visible);
    }
    for (tp, mut tf, mut vis, mut mat) in &mut props_q {
        let s = &mut slots[tp.0];
        if !s.active {
            vis.set_if_neq(Visibility::Hidden);
            continue;
        }
        s.pos += s.vel * dt;
        s.vel.y -= 12.0 * dt;
        s.rot += s.rot_vel * dt;
        if s.pos.y <= s.ground_y {
            s.pos.y = s.ground_y;
            if s.vel.y < -1.4 {
                s.vel.y = -s.vel.y * 0.3;
            } else {
                s.vel.y = 0.0;
            }
            s.vel.x *= (1.0 - 5.5 * dt).max(0.0);
            s.vel.z *= (1.0 - 5.5 * dt).max(0.0);
            s.rot_vel *= (1.0 - 4.5 * dt).max(0.0);
        }
        let target_mat = match s.color_idx {
            0 => &mats.bin,
            1 => &mats.cone,
            2 => &mats.post,
            4 => &mats.arc,
            _ => &mats.pole,
        };
        if mat.0 != *target_mat {
            mat.0 = target_mat.clone();
        }
        *tf = Transform::from_translation(s.pos)
            .with_rotation(Quat::from_euler(EulerRot::XYZ, s.rot.x, s.rot.y, s.rot.z))
            .with_scale(s.scale);
        vis.set_if_neq(Visibility::Visible);
    }
}

/// Automatically dispatches a flashing fire truck to burning AI vehicles and sprays water to extinguish them.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn dispatch_fire_response(
    time: Res<Time>,
    store: Res<WorldTileStore>,
    graph: Res<crate::vehicle_ctrl::LiveRoadGraph>,
    mut traffic: ResMut<crate::vehicle_ctrl::LiveTrafficSim>,
    mut actors: ResMut<Actors>,
    mut toast: ResMut<InteractionToast>,
    mut jets: Query<(&WaterJet, &mut Transform, &mut Visibility), Without<FireFoam>>,
    mut foam: Query<(&mut Transform, &mut Visibility), (With<FireFoam>, Without<WaterJet>)>,
    mut truck: Local<FireTruckState>,
) {
    let dt = time.delta_secs().min(0.05);
    let burning = traffic
        .0
        .vehicle_world_poses(&graph.0)
        .into_iter()
        .find(|v| v.burning);
    if let Some(target) = burning {
        let lp = store.to_local(target.position[0], target.position[1]);
        if !truck.active {
            truck.active = true;
            truck.pos = lp + Vec2::new(42.0, 12.0);
            truck.target = lp;
            truck.target_y = target.z;
            truck.spray_s = 0.0;
        } else {
            truck.target = lp;
            truck.target_y = target.z;
        }
    } else if truck.active && truck.spray_s <= 0.0 {
        truck.active = false;
    }

    if !truck.active {
        for (_, _, mut vis) in &mut jets {
            vis.set_if_neq(Visibility::Hidden);
        }
        for (_, mut vis) in &mut foam {
            vis.set_if_neq(Visibility::Hidden);
        }
        return;
    }
    let to_fire = truck.target - truck.pos;
    let dist = to_fire.length();
    if dist > 11.0 {
        let dir = to_fire / dist;
        truck.pos += dir * (11.0 * dt);
        truck.heading_rad = dir.x.atan2(-dir.y);
    } else {
        truck.spray_s += dt;
        let dir = to_fire.normalize_or(Vec2::X);
        truck.heading_rad = dir.x.atan2(-dir.y);
        if truck.spray_s >= 5.0 {
            let world_target = store.to_world(truck.target.x, truck.target.y);
            if traffic.0.extinguish_near(&graph.0, world_target, 16.0) > 0 {
                toast.message = "🚒 消防車已抵達並撲滅火勢！".to_string();
                toast.timer_s = 2.4;
            }
            truck.active = false;
            truck.spray_s = 0.0;
        }
    }
    let pose = Transform::from_xyz(truck.pos.x, truck.target_y, truck.pos.y).with_rotation(Quat::from_rotation_y(truck.heading_rad));
    actors.frame.push((vehicle_model(VehicleKind::Truck, 2), pose));
    if (time.elapsed_secs() * 5.0).fract() < 0.5 {
        actors.frame.push((HAZARD_LIGHTS, pose));
    }
    let spraying = dist <= 12.0;
    let t = time.elapsed_secs();
    for (j, mut tf, mut vis) in &mut jets {
        if !spraying {
            vis.set_if_neq(Visibility::Hidden);
            continue;
        }
        let u = (t * 2.2 + j.0 as f32 / WATER_JETS as f32).fract();
        let from = Vec3::new(truck.pos.x, truck.target_y + 2.4, truck.pos.y);
        let to = Vec3::new(truck.target.x, truck.target_y + 0.9, truck.target.y);
        let pos = from.lerp(to, u) + Vec3::Y * (4.0 * u * (1.0 - u) * 3.0);
        *tf = Transform::from_translation(pos).with_scale(Vec3::splat(0.75 + u * 0.9));
        vis.set_if_neq(Visibility::Visible);
    }
    for (mut tf, mut vis) in &mut foam {
        if !spraying {
            vis.set_if_neq(Visibility::Hidden);
            continue;
        }
        let radius = (1.2 + truck.spray_s * 0.85).min(5.2);
        *tf = Transform::from_translation(Vec3::new(truck.target.x, truck.target_y + 0.04, truck.target.y))
            .with_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2))
            .with_scale(Vec3::splat(radius));
        vis.set_if_neq(Visibility::Visible);
    }
}

/// Dispatches a flashing ambulance and two paramedics to downed pedestrians, then transports them away.
#[allow(clippy::too_many_arguments)]
fn dispatch_ambulance(
    time: Res<Time>,
    store: Res<WorldTileStore>,
    mut ambient: ResMut<Ambient>,
    mut actors: ResMut<Actors>,
    mut toast: ResMut<InteractionToast>,
    mut amb: Local<AmbulanceState>,
) {
    let dt = time.delta_secs().min(0.05);
    let victim = ambient
        .walkers()
        .iter()
        .find(|w| w.injured == 2 && w.fly_z <= 0.05)
        .map(|w| (w.pos, w.z));
    if let Some((vpos, vz)) = victim {
        let lp = store.to_local(vpos[0], vpos[1]);
        if !amb.active {
            amb.active = true;
            amb.pos = lp + Vec2::new(-38.0, 14.0);
            amb.target = lp;
            amb.target_y = vz;
            amb.treat_s = 0.0;
        } else {
            amb.target = lp;
            amb.target_y = vz;
        }
    } else {
        amb.active = false;
        amb.treat_s = 0.0;
        return;
    }
    let to_v = amb.target - amb.pos;
    let dist = to_v.length();
    if dist > 6.5 {
        let dir = to_v / dist;
        amb.pos += dir * (12.0 * dt);
        amb.heading_rad = dir.x.atan2(-dir.y);
    } else {
        amb.treat_s += dt;
        let dir = to_v.normalize_or(Vec2::X);
        amb.heading_rad = dir.x.atan2(-dir.y);
        for side in [-1.1f32, 1.1] {
            let pp = amb.target + Vec2::new(side, 0.7);
            let pyaw = (-side).atan2(-0.7);
            actors.frame.push((person_model(3, 0, false), Transform::from_xyz(pp.x, amb.target_y, pp.y).with_rotation(Quat::from_rotation_y(pyaw))));
        }
        if amb.treat_s >= 4.5 {
            let wpos = store.to_world(amb.target.x, amb.target.y);
            if ambient.rescue_near(wpos, 10.0) > 0 {
                toast.message = "🚑 救護車已將傷患送醫！".to_string();
                toast.timer_s = 2.4;
            }
            amb.active = false;
            amb.treat_s = 0.0;
            return;
        }
    }
    let pose = Transform::from_xyz(amb.pos.x, amb.target_y, amb.pos.y).with_rotation(Quat::from_rotation_y(amb.heading_rad));
    actors.frame.push((vehicle_model(VehicleKind::PrivateCar, 10), pose));
    if (time.elapsed_secs() * 5.0).fract() < 0.5 {
        actors.frame.push((HAZARD_LIGHTS, pose));
    }
}

/// Dispatches a flashing tow truck to haul away exploded wrecks and restore traffic flow.
#[allow(clippy::too_many_arguments)]
fn dispatch_tow_truck(
    time: Res<Time>,
    store: Res<WorldTileStore>,
    graph: Res<crate::vehicle_ctrl::LiveRoadGraph>,
    mut traffic: ResMut<crate::vehicle_ctrl::LiveTrafficSim>,
    mut actors: ResMut<Actors>,
    mut toast: ResMut<InteractionToast>,
    mut tow: Local<TowTruckState>,
) {
    let dt = time.delta_secs().min(0.05);
    let wreck = traffic
        .0
        .vehicle_world_poses(&graph.0)
        .into_iter()
        .find(|v| v.exploded && v.launch_off[2] <= 0.1);
    if let Some(w) = wreck {
        let lp = store.to_local(w.position[0], w.position[1]);
        if !tow.active {
            tow.active = true;
            tow.pos = lp + Vec2::new(48.0, -18.0);
            tow.target = lp;
            tow.target_y = w.z;
            tow.hook_s = 0.0;
        } else {
            tow.target = lp;
            tow.target_y = w.z;
        }
    } else {
        tow.active = false;
        return;
    }
    let to_w = tow.target - tow.pos;
    let dist = to_w.length();
    if dist > 8.5 {
        let dir = to_w / dist;
        tow.pos += dir * (9.5 * dt);
        tow.heading_rad = dir.x.atan2(-dir.y);
    } else {
        tow.hook_s += dt;
        if tow.hook_s >= 4.0 {
            let wpos = store.to_world(tow.target.x, tow.target.y);
            if traffic.0.clear_wreck_near(&graph.0, wpos, 12.0) > 0 {
                toast.message = "🚛 拖吊車已拖離事故殘骸".to_string();
                toast.timer_s = 2.2;
            }
            tow.active = false;
            tow.hook_s = 0.0;
            return;
        }
    }
    let pose = Transform::from_xyz(tow.pos.x, tow.target_y, tow.pos.y).with_rotation(Quat::from_rotation_y(tow.heading_rad));
    actors.frame.push((vehicle_model(VehicleKind::Truck, 1), pose));
    if (time.elapsed_secs() * 3.5).fract() < 0.5 {
        actors.frame.push((HAZARD_LIGHTS, pose));
    }
}

/// Renders morning tai-chi elders (05:30–08:30) and evening joggers (17:00–20:00) on nearby park tiles.
fn sync_park_life(
    time: Res<Time>,
    ctrl: Res<VehicleControlState>,
    store: Res<WorldTileStore>,
    mut actors: ResMut<Actors>,
    player: Query<&Transform, With<PlayerExplorer>>,
) {
    let h = (ctrl.world_time_s / 3600.0).rem_euclid(24.0) as f32;
    let tai_chi = (5.5..=8.5).contains(&h);
    let jog = (17.0..=20.0).contains(&h);
    if !tai_chi && !jog {
        return;
    }
    let Some(eye) = player.iter().next().map(|t| t.translation) else { return };
    if store.cover_at(eye.x, eye.z) != Cover::Park {
        return;
    }
    let t = time.elapsed_secs();
    for i in 0..6 {
        let ang = i as f32 / 6.0 * std::f32::consts::TAU;
        if tai_chi {
            let r = 8.0 + (i % 2) as f32 * 2.5;
            let px = eye.x + ang.cos() * r;
            let pz = eye.z + ang.sin() * r;
            let sway = (t * 0.9 + i as f32 * 0.4).sin() * 0.14;
            let yaw = (-ang - std::f32::consts::PI) + sway;
            let pose = Transform::from_xyz(px, store.sample_elevation(px, pz), pz).with_rotation(Quat::from_rotation_y(yaw));
            actors.frame.push((person_model(i, 0, false), pose));
        } else {
            let orbit = ang + t * 0.18;
            let r = 14.0 + (i % 3) as f32 * 2.2;
            let px = eye.x + orbit.cos() * r;
            let pz = eye.z + orbit.sin() * r;
            let yaw = -orbit;
            let stride = ((t * 5.0 + i as f32).fract() * 4.0) as usize;
            let pose = Transform::from_xyz(px, store.sample_elevation(px, pz), pz).with_rotation(Quat::from_rotation_y(yaw));
            actors.frame.push((person_model(i + 3, stride, false), pose));
        }
    }
}

/// Places orange police cordon cones around active fires/wrecks, crimson marks under downed pedestrians,
/// and triggers oil-slick fishtail slipping if the player drives over active oil puddles.
#[allow(clippy::type_complexity)]
fn update_scene_markers(
    store: Res<WorldTileStore>,
    ambient: Res<Ambient>,
    ctrl: Res<VehicleControlState>,
    mut toast: ResMut<InteractionToast>,
    mut player: Query<(&Transform, &mut PlayerExplorer)>,
    mut cones: Query<(&CordonCone, &mut Transform, &mut Visibility), (Without<CasualtyMark>, Without<PlayerExplorer>)>,
    mut marks: Query<(&CasualtyMark, &mut Transform, &mut Visibility), (Without<CordonCone>, Without<PlayerExplorer>)>,
) {
    if ctrl.active_vehicle.is_some() && ctrl.riding.is_none() {
        if let Some((ptf, mut ex)) = player.iter_mut().next() {
            if ex.current_speed_mps.abs() > 4.0 && ex.oil_slip_s <= 0.0 {
                let body = body_position(ptf, &ex);
                let hit_oil = ambient.vehicles().iter().any(|v| {
                    (v.burning || v.exploded) && {
                        let p = store.to_local(v.position[0], v.position[1]);
                        Vec2::new(p.x - body.x, p.y - body.z).length() < 3.2
                    }
                });
                if hit_oil {
                    ex.oil_slip_s = 1.6;
                    toast.message = "🛢 壓到油漬打滑！".to_string();
                    toast.timer_s = 1.6;
                }
            }
        }
    }
    let scene_center = ambient
        .vehicles()
        .iter()
        .find(|v| v.burning || v.exploded)
        .map(|v| {
            let p = store.to_local(v.position[0], v.position[1]);
            Vec3::new(p.x + v.launch_off[0], v.z, p.y - v.launch_off[1])
        })
        .or_else(|| {
            ambient.walkers().iter().find(|w| w.injured == 2 && w.fly_z <= 0.05).map(|w| {
                let p = store.to_local(w.pos[0], w.pos[1]);
                Vec3::new(p.x, store.sample_elevation(p.x, p.y), p.y)
            })
        });
    for (c, mut tf, mut vis) in &mut cones {
        let Some(center) = scene_center else {
            vis.set_if_neq(Visibility::Hidden);
            continue;
        };
        let ang = c.0 as f32 * std::f32::consts::FRAC_PI_2 + 0.4;
        *tf = Transform::from_translation(center + Vec3::new(ang.cos() * 4.2, 0.34, ang.sin() * 4.2));
        vis.set_if_neq(Visibility::Visible);
    }
    let downed: Vec<Vec3> = ambient
        .walkers()
        .iter()
        .filter(|w| w.injured == 2 && w.fly_z <= 0.05)
        .take(BLOOD_MARKS)
        .map(|w| {
            let p = store.to_local(w.pos[0], w.pos[1]);
            Vec3::new(p.x, store.sample_elevation(p.x, p.y) + 0.03, p.y)
        })
        .collect();
    for (m, mut tf, mut vis) in &mut marks {
        let Some(pos) = downed.get(m.0).copied() else {
            vis.set_if_neq(Visibility::Hidden);
            continue;
        };
        *tf = Transform::from_translation(pos).with_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2));
        vis.set_if_neq(Visibility::Visible);
    }
}

/// Renders up to 4 food-delivery scooters flashing hazard lights outside nearby restaurants & bubble-tea shops.
fn sync_delivery_scooters(
    time: Res<Time>,
    store: Res<WorldTileStore>,
    mut actors: ResMut<Actors>,
    player: Query<&Transform, With<PlayerExplorer>>,
    mut near: Local<Nearby<(Vec3, f32)>>,
    mut shifted: MessageReader<OriginShifted>,
) {
    let moved = shifted.read().count() > 0;
    let Some(eye) = player.iter().next().map(|t| t.translation) else { return };
    if near.due(time.delta_secs(), moved) {
        near.list.clear();
        for t in store.tiles_around(store.tile_of(eye.x, eye.z), 0) {
            let c = store.tile_corner(t.tile.tile_id);
            for (b, ex) in t.tile.buildings.iter().zip(&t.detail.buildings) {
                if !ex.shops.iter().any(|s| matches!(s.kind, tw_core::map_chunk::ShopKind::Restaurant | tw_core::map_chunk::ShopKind::BubbleTea)) {
                    continue;
                }
                let n = b.footprint.len();
                if n < 2 {
                    continue;
                }
                let (a, d) = (b.footprint[ex.front_edge % n], b.footprint[(ex.front_edge + 1) % n]);
                let (dx, dy) = ((d[0] - a[0]) as f32, (d[1] - a[1]) as f32);
                let len = dx.hypot(dy).max(1.0);
                let out = [dy / len, -dx / len];
                let px = c.x + ((a[0] + d[0]) as f32 * 0.5) + out[0] * 1.4;
                let pz = c.z - ((a[1] + d[1]) as f32 * 0.5) + out[1] * 1.4;
                if Vec2::new(px - eye.x, pz - eye.z).length() < 65.0 {
                    let yaw = (-dx / len).atan2(dy / len);
                    near.list.push((Vec3::new(px, store.sample_elevation(px, pz), pz), yaw));
                    if near.list.len() >= 4 {
                        break;
                    }
                }
            }
            if near.list.len() >= 4 {
                break;
            }
        }
    }
    let blink = (time.elapsed_secs() * 1.8).fract() < 0.5;
    for (idx, &(pos, yaw)) in near.list.iter().enumerate() {
        let pose = Transform::from_translation(pos).with_rotation(Quat::from_rotation_y(yaw));
        actors.frame.push((vehicle_model(VehicleKind::Scooter125cc, idx % 3), pose));
        if blink {
            actors.frame.push((HAZARD_LIGHTS, pose));
        }
    }
}

/// Alternates flashing amber beacons atop nearby tunnel clearance height-limit portals.
fn flash_tunnel_beacons(
    time: Res<Time>,
    store: Res<WorldTileStore>,
    player: Query<&Transform, With<PlayerExplorer>>,
    mut beacons: Query<(&TunnelBeacon, &mut Transform, &mut Visibility), Without<PlayerExplorer>>,
) {
    let Some(eye) = player.iter().next().map(|t| t.translation) else { return };
    let mut positions: Vec<Vec3> = Vec::new();
    for t in store.tiles_around(store.tile_of(eye.x, eye.z), 1) {
        let c = store.tile_corner(t.tile.tile_id);
        for i in &t.detail.items {
            if i.kind != ItemKind::HeightBar {
                continue;
            }
            let p = Vec3::new(c.x + i.pos[0], i.pos[2] + 4.72, c.z - i.pos[1]);
            if Vec2::new(p.x - eye.x, p.z - eye.z).length() < 160.0 {
                positions.push(p);
                let yaw = (-i.dir[0]).atan2(i.dir[1]);
                let turn = Quat::from_rotation_y(yaw);
                positions.push(p + turn * Vec3::new(0.0, 0.0, -6.35));
                if positions.len() >= TUNNEL_BEACONS {
                    break;
                }
            }
        }
        if positions.len() >= TUNNEL_BEACONS {
            break;
        }
    }
    let t = time.elapsed_secs();
    for (b, mut tf, mut vis) in &mut beacons {
        let Some(pos) = positions.get(b.0).copied() else {
            vis.set_if_neq(Visibility::Hidden);
            continue;
        };
        let on = ((t * 2.2 + (b.0 & 1) as f32 * 0.5).fract()) < 0.5;
        *tf = Transform::from_translation(pos);
        vis.set_if_neq(if on { Visibility::Visible } else { Visibility::Hidden });
    }
}

/// Stamps persistent reflective glass-shard patches on the asphalt after severe crashes.
fn stamp_glass_patches(
    store: Res<WorldTileStore>,
    mut impacts: MessageReader<PlayerImpact>,
    mut wall_impacts: MessageReader<WallImpact>,
    player: Query<(&Transform, &PlayerExplorer)>,
    mut patches: Query<(&GlassPatch, &mut Transform, &mut WorldAnchor, &mut Visibility), Without<PlayerExplorer>>,
    mut cursor: Local<usize>,
) {
    let Some((ptf, ex)) = player.iter().next() else { return };
    let mut spots: Vec<Vec3> = Vec::new();
    let body = body_position(ptf, ex);
    for ev in impacts.read() {
        if ev.speed_mps > 5.0 && ev.hit.kind != tw_core::collision::MoverKind::Pedestrian {
            spots.push(Vec3::new(body.x, ex.foot_y + 0.03, body.z));
        }
    }
    for ev in wall_impacts.read() {
        if ev.speed_mps > 5.0 {
            spots.push(Vec3::new(ev.pos.x, ex.foot_y + 0.03, ev.pos.z));
        }
    }
    if spots.is_empty() {
        return;
    }
    let mut updates: Vec<(usize, Vec3)> = Vec::new();
    for p in spots {
        updates.push((*cursor, p));
        *cursor = (*cursor + 1) % GLASS_PATCHES;
    }
    for (gp, mut tf, mut anchor, mut vis) in &mut patches {
        if let Some((_, p)) = updates.iter().find(|(idx, _)| *idx == gp.0) {
            let [e, n] = store.to_world(p.x, p.z);
            *anchor = WorldAnchor { east: e, north: n, y: p.y };
            *tf = Transform::from_translation(*p).with_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2) * Quat::from_rotation_z(gp.0 as f32 * 0.7));
            vis.set_if_neq(Visibility::Visible);
        }
    }
}

/// Applies suspension jolts when driving over speed bumps/potholes and checks red-light violations.
#[allow(clippy::too_many_arguments)]
fn check_road_bumps_and_red_lights(
    time: Res<Time>,
    ctrl: Res<VehicleControlState>,
    store: Res<WorldTileStore>,
    mut toast: ResMut<InteractionToast>,
    mut flash: ResMut<CamFlashState>,
    mut player: Query<(&Transform, &mut PlayerExplorer)>,
    mut bump_cd: Local<f32>,
    mut red_cd: Local<f32>,
) {
    let dt = time.delta_secs();
    *bump_cd = (*bump_cd - dt).max(0.0);
    *red_cd = (*red_cd - dt).max(0.0);
    let Some(kind) = ctrl.active_vehicle.filter(|_| ctrl.riding.is_none()) else { return };
    let Some((ptf, mut ex)) = player.iter_mut().next() else { return };
    let speed = ex.current_speed_mps.abs();
    if speed < 2.5 {
        return;
    }
    let body = body_position(ptf, &ex);
    if *bump_cd <= 0.0 {
        let hit_bump = store.tiles_around(store.tile_of(body.x, body.z), 0).any(|t| {
            let c = store.tile_corner(t.tile.tile_id);
            t.detail.items.iter().any(|i| {
                matches!(i.kind, ItemKind::SpeedBump | ItemKind::Pothole)
                    && Vec2::new(c.x + i.pos[0] - body.x, c.z - i.pos[1] - body.z).length() < 2.0
            })
        });
        if hit_bump {
            *bump_cd = 0.75;
            let spec = tw_core::motion::SuspensionSpec::of(kind);
            ex.sway.jolt(&spec, (speed / 12.0).clamp(0.45, 1.35));
        }
    }
    if *red_cd <= 0.0 && speed > 3.8 {
        let junction = store.tiles_around(store.tile_of(body.x, body.z), 0).find_map(|t| {
            let c = store.tile_corner(t.tile.tile_id);
            t.detail.junctions.iter().find_map(|j| {
                if !j.signal {
                    return None;
                }
                let p = Vec3::new(c.x + j.pos[0], j.z + 3.0, c.z - j.pos[1]);
                (Vec2::new(p.x - body.x, p.z - body.z).length() < 8.0).then_some(p)
            })
        });
        if let Some(pos) = junction {
            let group = tw_core::signals::offset_group(store.to_world(pos.x, pos.z));
            let state = tw_core::signals::heads(tw_core::world_tile::SIGNAL_CYCLE_S, group, ctrl.world_time_s);
            let axis = usize::from(ex.yaw_rad.sin().abs() > ex.yaw_rad.cos().abs());
            if state[axis].vehicles == tw_core::signals::Lamp::Red {
                *red_cd = 10.0;
                flash.pos = pos;
                flash.active_s = 0.22;
                let turning_right = ex.lean_roll_rad < -0.05;
                toast.message = if turning_right {
                    "⚠ 紅燈違規右轉！罰鍰 NT$600"
                } else {
                    "📸 闖紅燈照相！罰鍰 NT$2,700"
                }
                .to_string();
                toast.timer_s = 2.6;
            }
        }
    }
}

/// Floats Pingxi sky lanterns at night, bursts midnight fireworks, and drifts Yangmingshan geothermal steam.
#[allow(clippy::type_complexity)]
fn drift_festivals_and_steam(
    time: Res<Time>,
    ctrl: Res<VehicleControlState>,
    store: Res<WorldTileStore>,
    player: Query<&Transform, With<PlayerExplorer>>,
    mut lanterns: Query<(&SkyLantern, &mut Transform, &mut Visibility), (Without<PlayerExplorer>, Without<Firework>, Without<HotSpringSteam>)>,
    mut fireworks: Query<(&Firework, &mut Transform, &mut Visibility), (Without<PlayerExplorer>, Without<SkyLantern>, Without<HotSpringSteam>)>,
    mut steam: Query<(&HotSpringSteam, &mut Transform, &mut Visibility), (Without<PlayerExplorer>, Without<SkyLantern>, Without<Firework>)>,
) {
    let Some(eye) = player.iter().next().map(|t| t.translation) else { return };
    let t = time.elapsed_secs();
    let hour = (ctrl.world_time_s / 3600.0).rem_euclid(24.0) as f32;
    let [e, n] = store.to_world(eye.x, eye.z);
    let [lat, lon] = tw_core::world_region::world_region_to_latlon(e, n);
    let night = !(5.5..=19.0).contains(&hour);
    let near_pingxi = (24.98..25.07).contains(&lat) && (121.68..121.82).contains(&lon);
    let show_lanterns = night && (near_pingxi || hour >= 20.0);
    for (l, mut tf, mut vis) in &mut lanterns {
        if !show_lanterns {
            vis.set_if_neq(Visibility::Hidden);
            continue;
        }
        let u = (t * 0.06 + l.0 as f32 / SKY_LANTERNS as f32).fract();
        let ang = l.0 as f32 * 2.399 + t * 0.08;
        let r = 28.0 + (l.0 % 4) as f32 * 14.0;
        let pos = Vec3::new(eye.x + ang.cos() * r, eye.y + 8.0 + u * 65.0, eye.z + ang.sin() * r);
        *tf = Transform::from_translation(pos).with_rotation(Quat::from_rotation_y(t * 0.4 + l.0 as f32));
        vis.set_if_neq(Visibility::Visible);
    }
    let show_fw = !(1.0..=23.0).contains(&hour);
    for (f, mut tf, mut vis) in &mut fireworks {
        if !show_fw {
            vis.set_if_neq(Visibility::Hidden);
            continue;
        }
        let u = (t * 0.55 + (f.0 / 3) as f32 * 0.31).fract();
        let cluster = (f.0 / 4) as f32 * 2.1;
        let center = Vec3::new(eye.x + cluster.cos() * 85.0, eye.y + 52.0 + (f.0 / 4) as f32 * 10.0, eye.z + cluster.sin() * 85.0);
        let dir = Vec3::new((f.0 as f32 * 1.9).cos(), (f.0 as f32 * 2.7).sin().abs(), (f.0 as f32 * 1.3).sin()).normalize_or(Vec3::Y);
        *tf = Transform::from_translation(center + dir * u * 18.0).with_scale(Vec3::splat((1.0 - u) * 2.4 + 0.2));
        vis.set_if_neq(Visibility::Visible);
    }
    let near_yangming = (25.14..=25.22).contains(&lat) && (121.51..=121.60).contains(&lon);
    for (s, mut tf, mut vis) in &mut steam {
        if !near_yangming {
            vis.set_if_neq(Visibility::Hidden);
            continue;
        }
        let u = (t * 0.32 + s.0 as f32 / STEAM_PUFFS as f32).fract();
        let ox = (s.0 as f32 * 1.8).cos() * 18.0;
        let oz = (s.0 as f32 * 1.8).sin() * 18.0;
        *tf = Transform::from_translation(Vec3::new(eye.x + ox + u * 6.0, eye.y - 1.0 + u * 18.0, eye.z + oz))
            .with_scale(Vec3::splat(1.0 + u * 3.2));
        vis.set_if_neq(Visibility::Visible);
    }
}

/// Triggers a realistic 6-second Taiwan earthquake tremor on `F6` (P-wave -> S-wave rolling shake).
fn step_earthquake_event(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    ctrl: Res<VehicleControlState>,
    mut toast: ResMut<InteractionToast>,
    mut player: Query<&mut PlayerExplorer>,
    mut quake_s: Local<f32>,
) {
    if !ctrl.menu_open && keys.just_pressed(KeyCode::F6) && *quake_s <= 0.0 {
        *quake_s = 6.0;
        toast.message = "⚠ 地震！請保持冷靜、遠離玻璃與高處".to_string();
        toast.timer_s = 3.5;
    }
    if *quake_s <= 0.0 {
        return;
    }
    *quake_s = (*quake_s - time.delta_secs()).max(0.0);
    if let Some(mut ex) = player.iter_mut().next() {
        let phase = 6.0 - *quake_s;
        let amp = if phase < 1.5 { 0.015 } else if phase < 4.5 { 0.036 } else { 0.018 * (*quake_s / 1.5) };
        ex.shake_s = ex.shake_s.max(0.22);
        ex.shake_amp = ex.shake_amp.max(amp);
    }
}

/// Warns on wrong-way driving along one-way streets and renders peak-hour volunteer traffic wardens (義交).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn check_oneway_and_wardens(
    time: Res<Time>,
    ctrl: Res<VehicleControlState>,
    store: Res<WorldTileStore>,
    mut actors: ResMut<Actors>,
    mut toast: ResMut<InteractionToast>,
    player: Query<(&Transform, &PlayerExplorer)>,
    mut baton: Query<(&mut Transform, &mut Visibility), (With<WardenBaton>, Without<PlayerExplorer>)>,
    mut wrong_cd: Local<f32>,
) {
    let dt = time.delta_secs();
    *wrong_cd = (*wrong_cd - dt).max(0.0);
    let Some((ptf, ex)) = player.iter().next() else { return };
    let body = body_position(ptf, ex);
    if *wrong_cd <= 0.0 && ctrl.active_vehicle.is_some() && ctrl.riding.is_none() && ex.current_speed_mps > 2.5 {
        let fwd = Vec2::new(-ex.yaw_rad.sin(), ex.yaw_rad.cos());
        let wrong_way = store.tiles_around(store.tile_of(body.x, body.z), 0).any(|t| {
            let c = store.tile_corner(t.tile.tile_id);
            let lx = body.x - c.x;
            let ly = c.z - body.z;
            t.tile.roads.iter().zip(&t.detail.roads).any(|(r, er)| {
                if !r.oneway || er.structure != tw_core::world_tile::RoadStructure::Ground {
                    return false;
                }
                let reach = r.width_m * 0.5 + 1.0;
                er.profile.windows(2).any(|w| {
                    let (d, _) = tw_core::world_tile::point_segment([lx, ly], [w[0][0], w[0][1]], [w[1][0], w[1][1]]);
                    if d > reach {
                        return false;
                    }
                    let dir = Vec2::new(w[1][0] - w[0][0], w[1][1] - w[0][1]).normalize_or(Vec2::X);
                    dir.dot(fwd) < -0.58
                })
            })
        });
        if wrong_way {
            *wrong_cd = 6.0;
            toast.message = "⛔ 逆向行駛！此路段為單行道".to_string();
            toast.timer_s = 2.0;
        }
    }
    let h = (ctrl.world_time_s / 3600.0).rem_euclid(24.0) as f32;
    let peak = (7.5..=9.0).contains(&h) || (17.0..=19.5).contains(&h);
    let warden_pos = peak.then(|| {
        store.tiles_around(store.tile_of(body.x, body.z), 0).find_map(|t| {
            let c = store.tile_corner(t.tile.tile_id);
            t.detail.junctions.iter().find_map(|j| {
                if !j.signal {
                    return None;
                }
                let p = Vec3::new(c.x + j.pos[0] + 4.8, j.z, c.z - j.pos[1] - 4.8);
                (Vec2::new(p.x - body.x, p.z - body.z).length() < 55.0).then_some(p)
            })
        })
    }).flatten();
    if let Some(pos) = warden_pos {
        let wave = (time.elapsed_secs() * 4.5).sin() * 0.65;
        actors.frame.push((person_model(1, 0, false), Transform::from_translation(pos).with_rotation(Quat::from_rotation_y(-ex.yaw_rad))));
        for (mut tf, mut vis) in &mut baton {
            *tf = Transform::from_translation(pos + Vec3::new(0.28, 1.45, 0.0)).with_rotation(Quat::from_rotation_z(wave));
            vis.set_if_neq(Visibility::Visible);
        }
    } else {
        for (_, mut vis) in &mut baton {
            vis.set_if_neq(Visibility::Hidden);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_are_searched_again_after_a_while_or_a_shift() {
        let mut near = Nearby::<u8>::default();
        assert!(near.due(0.016, false) && !near.due(0.016, false) && near.due(0.016, true));
        assert!(!near.due(0.7, false) && near.due(0.1, false));
    }

    #[test]
    fn flags_follow_the_wind_except_on_mobile_devices() {
        let [calm, storm] = [WeatherState::Sunny, WeatherState::Typhoon].map(|w| flutter(w, PerformanceTier::WebGpu));
        assert!(calm.x > 0.0 && storm.x > calm.x && storm.y > calm.y);
        assert_eq!(flutter(WeatherState::Typhoon, PerformanceTier::Mobile), Vec4::ZERO);
    }

    #[test]
    fn old_tubes_are_on_most_of_the_time() {
        for code in 0..40 {
            let off = (0..4000).filter(|i| tube_is_off(*i as f32 * 0.02, code)).count();
            assert!(off > 40 && off < 1200, "{code}: {off}");
        }
    }

    #[test]
    fn temples_and_kitchens_smoke_and_benches_do_not() {
        assert!(plume(ItemKind::TempleCourt, 0).is_some() && plume(ItemKind::FoodStall, 2).is_some());
        assert!(plume(ItemKind::FoodStall, 3).is_none() && plume(ItemKind::Bench, 0).is_none());
    }
}
