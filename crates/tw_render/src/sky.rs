//! Sky dome, sun, moon, stars, clouds, fog, ambient light, shadows and night lighting.

use bevy::anti_alias::fxaa::Fxaa;
use bevy::camera::Hdr;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::light::{CascadeShadowConfigBuilder, DirectionalLightShadowMap, GlobalAmbientLight, NotShadowCaster, NotShadowReceiver};
use bevy::core_pipeline::prepass::{DepthPrepass, NormalPrepass};
use bevy::pbr::{DistanceFog, FogFalloff, ScreenSpaceAmbientOcclusion};
use bevy::post_process::bloom::Bloom;
use bevy::prelude::*;
use tw_core::contracts::WeatherState;
use tw_core::street_layout::ItemKind;
use tw_core::world_tile::FacadeStyle;
use tw_debug::DebugOverlayState;

use crate::mesh_kit::MeshBuf;
use crate::shaders::{AsphaltMaterial, FacadeMaterial, GroundMaterial, PropsMaterial, SkyMaterial, WaterMaterial};
use crate::textures;
use crate::tier_config::{PerformanceTier, TierConfig};
use crate::vehicle_ctrl::VehicleControlState;
use crate::weather::{rain_strength, Storm, StreetWater};
use crate::world_stream::{OriginSet, PlayerExplorer, SharedVisualPalette, SignFace, WorldTileStore};

const DOME_RADIUS: f32 = 90_000.0;
const CLOUD_HEIGHT: f32 = 2_600.0;

/// Lighting state shared with other systems.
#[derive(Debug, Resource)]
pub struct Atmosphere {
    pub sun_dir: Vec3,
    /// 1 at night; drives windows, signs and lamps.
    pub night: f32,
}

/// Light without lightning.
#[derive(Debug, Default, Resource)]
struct Daylight {
    sky: SkyMaterial,
    fog: LinearRgba,
    ambient: f32,
    flashing: bool,
}

#[derive(Component)]
struct Dome;
#[derive(Component)]
struct Stars;
#[derive(Component)]
struct Clouds;
/// `true` for the sun, `false` for the moon.
#[derive(Component)]
struct Disc(bool);
#[derive(Component)]
struct StreetLight;

#[derive(Resource)]
struct SkyAssets {
    dome_mat: Handle<SkyMaterial>,
    star_mat: Handle<StandardMaterial>,
    cloud_mat: Handle<StandardMaterial>,
    sun_mat: Handle<StandardMaterial>,
}

pub struct SkyPlugin;

impl Plugin for SkyPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(Atmosphere {
            sun_dir: Vec3::Y,
            night: 0.0,
        })
        .insert_resource(ClearColor(Color::BLACK))
        .add_systems(PostStartup, spawn_sky)
        .init_resource::<Daylight>()
        .add_systems(Update, (apply_tier, update_sky, wet_roads, drift_mist, flash_lightning, follow_player, place_street_lights).chain().after(OriginSet));
    }
}

/// Unit vector towards the sun at a local solar hour, for 24.5° N in late spring.
pub fn sun_direction(hour: f32) -> Vec3 {
    let (lat, dec) = (24.5f32.to_radians(), 14f32.to_radians());
    let h = ((hour - 12.0) * 15.0).to_radians();
    let east = -dec.cos() * h.sin();
    let north = dec.sin() * lat.cos() - dec.cos() * h.cos() * lat.sin();
    let up = lat.sin() * dec.sin() + lat.cos() * dec.cos() * h.cos();
    Vec3::new(east, up, -north).normalize()
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

/// `(zenith, horizon, glow)` in linear light.
fn sky_colors(sun_up: f32, overcast: f32) -> ([f32; 3], [f32; 3], [f32; 3]) {
    let day = smooth(-0.10, 0.30, sun_up);
    let dusk = smooth(-0.16, 0.02, sun_up) * (1.0 - smooth(0.05, 0.38, sun_up));
    let mut zenith = mix([0.004, 0.007, 0.020], [0.075, 0.215, 0.56], day);
    let mut horizon = mix([0.016, 0.022, 0.042], [0.50, 0.68, 0.86], day);
    zenith = mix(zenith, [0.10, 0.11, 0.26], dusk * 0.6);
    horizon = mix(horizon, [0.78, 0.42, 0.26], dusk * 0.62);
    let grey = 0.02 + 0.42 * day;
    zenith = mix(zenith, [grey * 0.62, grey * 0.67, grey * 0.74], overcast);
    horizon = mix(horizon, [grey, grey * 1.04, grey * 1.08], overcast);
    let glow = [1.3, 0.52, 0.18].map(|c| c * dusk * (1.0 - overcast));
    (zenith, horizon, glow)
}

/// Ambient light from the six directions of a cube map: hue of the sky at this hour, brightness as by day (the
/// intensity of the light follows the sun). Walls towards a low sun get its glow.
fn sky_light(zenith: [f32; 3], horizon: [f32; 3], glow: [f32; 3], sun: Vec3) -> [[f32; 3]; 6] {
    let luma = |c: [f32; 3]| c[0] * 0.21 + c[1] * 0.72 + c[2] * 0.07;
    let tone = |c: [f32; 3], day: [f32; 3], share: f32| {
        let k = luma(day) / luma(c).max(1e-5);
        let c = mix(day, c.map(|v| v * k), share);
        // Stays within 0..1 without a change of hue.
        let top = c[0].max(c[1]).max(c[2]).max(1.0);
        c.map(|v| v / top)
    };
    let side = |d: Vec3| {
        let k = d.dot(sun.with_y(0.0).normalize_or_zero()).max(0.0).powi(2) * 0.55;
        tone([0, 1, 2].map(|i| horizon[i] + glow[i] * k), [0.72, 0.80, 0.90], 0.75)
    };
    [
        side(Vec3::X),
        side(Vec3::NEG_X),
        tone(zenith, [0.56, 0.71, 0.95], 0.7),
        tone(horizon, [0.20, 0.19, 0.17], 0.35),
        side(Vec3::Z),
        side(Vec3::NEG_Z),
    ]
}

/// Haze that turns distant hills blue in clear air and swallows all colors alike in the rain.
fn air(visibility: f32, overcast: f32) -> FogFalloff {
    let k = FogFalloff::koschmieder(visibility, FogFalloff::REVISED_KOSCHMIEDER_CONTRAST_THRESHOLD);
    let tint = |c: [f32; 3]| Vec3::from_array(mix(c, [1.0; 3], overcast)) * k;
    FogFalloff::Atmospheric { extinction: tint([0.82, 1.0, 1.22]), inscattering: tint([0.72, 1.0, 1.45]) }
}

fn dome_mesh() -> MeshBuf {
    let mut m = MeshBuf::default();
    let (rows, seg) = (14usize, 36usize);
    for r in 0..=rows {
        // Denser rows near the horizon; the shader colors every pixel by its direction.
        let el = -0.12 + 1.69 * (r as f32 / rows as f32).powf(1.7);
        for s in 0..=seg {
            let az = s as f32 / seg as f32 * std::f32::consts::TAU;
            let d = Vec3::new(az.cos() * el.cos(), el.sin(), az.sin() * el.cos());
            m.vertex(d * DOME_RADIUS, -d, [0.0; 2], [0.0, 0.0, 0.0, 1.0]);
        }
    }
    for r in 0..rows {
        for s in 0..seg {
            let i = (r * (seg + 1) + s) as u32;
            let j = i + seg as u32 + 1;
            m.idx.extend_from_slice(&[i, i + 1, j + 1, i, j + 1, j]);
        }
    }
    m
}

fn star_mesh() -> MeshBuf {
    let mut m = MeshBuf::default();
    let mut seed = 0x5EED_u64;
    let mut rnd = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 40) as f32 / (1u64 << 24) as f32
    };
    for _ in 0..900 {
        let (az, up) = (rnd() * std::f32::consts::TAU, rnd().sqrt().max(0.05));
        let flat = (1.0 - up * up).sqrt();
        let d = Vec3::new(az.cos() * flat, up, az.sin() * flat);
        let t = d.any_orthonormal_vector();
        let b = d.cross(t);
        let r = DOME_RADIUS * (0.0004 + 0.0007 * rnd().powi(4));
        let k = 0.35 + 1.4 * rnd().powi(3);
        let c = d * DOME_RADIUS * 0.97;
        m.quad([c - t * r - b * r, c + t * r - b * r, c + t * r + b * r, c - t * r + b * r], [k, k, k * 1.1, 1.0]);
    }
    m
}

fn spawn_sky(
    mut commands: Commands,
    tier: Res<TierConfig>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut skies: ResMut<Assets<SkyMaterial>>,
    mut images: ResMut<Assets<Image>>,
    cams: Query<Entity, With<PlayerExplorer>>,
) {
    let unlit = |color: Color, alpha: AlphaMode| StandardMaterial {
        base_color: color,
        unlit: true,
        fog_enabled: false,
        cull_mode: None,
        alpha_mode: alpha,
        ..default()
    };
    let dome_mat = skies.add(SkyMaterial::default());
    let star_mat = materials.add(unlit(Color::NONE, AlphaMode::Add));
    let sun_mat = materials.add(unlit(Color::linear_rgb(14.0, 12.0, 9.0), AlphaMode::Opaque));
    let moon_mat = materials.add(unlit(Color::linear_rgb(1.5, 1.6, 1.8), AlphaMode::Opaque));
    let cloud_mat = materials.add(StandardMaterial {
        base_color_texture: Some(images.add(textures::clouds(tier.facade_px.min(256)))),
        ..unlit(Color::WHITE, AlphaMode::Blend)
    });
    let quiet = || (NotShadowCaster, NotShadowReceiver);
    commands.spawn((Mesh3d(meshes.add(dome_mesh().build_plain())), MeshMaterial3d(dome_mat.clone()), Transform::default(), quiet(), Dome));
    commands.spawn((Mesh3d(meshes.add(star_mesh().build())), MeshMaterial3d(star_mat.clone()), Transform::default(), quiet(), Stars));
    let disc = meshes.add(Circle::new(1.0).mesh().resolution(32));
    for sun in [true, false] {
        commands.spawn((
            Mesh3d(disc.clone()),
            MeshMaterial3d(if sun { sun_mat.clone() } else { moon_mat.clone() }),
            Transform::default(),
            quiet(),
            Disc(sun),
        ));
    }
    // Clouds fade out with distance through vertex alpha.
    let mut m = MeshBuf::default();
    let rings = [0.0f32, 4_000.0, 10_000.0, 20_000.0, 34_000.0];
    let alpha = [1.0f32, 1.0, 0.8, 0.35, 0.0];
    for (r, &a) in rings.iter().zip(&alpha) {
        for s in 0..=32 {
            let az = s as f32 / 32.0 * std::f32::consts::TAU;
            let p = Vec3::new(az.cos() * r, -r * r / 1.6e6, az.sin() * r);
            m.vertex(p, Vec3::NEG_Y, [p.x / 9_000.0, p.z / 9_000.0], [1.0, 1.0, 1.0, a]);
        }
    }
    for r in 0..rings.len() as u32 - 1 {
        for s in 0..32u32 {
            let (i, j) = (r * 33 + s, (r + 1) * 33 + s);
            m.idx.extend_from_slice(&[i, j, j + 1, i, j + 1, i + 1]);
        }
    }
    commands.spawn((Mesh3d(meshes.add(m.build())), MeshMaterial3d(cloud_mat.clone()), Transform::default(), quiet(), Clouds));
    commands.spawn((
        DirectionalLight {
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::default(),
    ));
    let env = EnvironmentMapLight::hemispherical_gradient(
        &mut images,
        Color::linear_rgb(0.56, 0.71, 0.95),
        Color::linear_rgb(0.72, 0.80, 0.90),
        Color::linear_rgb(0.20, 0.19, 0.17),
    );
    for e in &cams {
        commands.entity(e).insert((
            Hdr,
            Tonemapping::AcesFitted,
            DistanceFog::default(),
            env.clone(),
            bevy::render::view::ColorGrading::default(),
        ));
    }
    commands.insert_resource(SkyAssets {
        dome_mat,
        star_mat,
        cloud_mat,
        sun_mat,
    });
}

/// Applies the quality tier to shadows, bloom, anti-aliasing and light pools.
fn apply_tier(
    mut commands: Commands,
    tier: Res<TierConfig>,
    mut shadow_map: ResMut<DirectionalLightShadowMap>,
    cams: Query<Entity, With<PlayerExplorer>>,
    mut suns: Query<(Entity, &mut DirectionalLight)>,
    lamps: Query<Entity, With<StreetLight>>,
) {
    if !tier.is_changed() {
        return;
    }
    if shadow_map.size != tier.shadow_map_size {
        shadow_map.size = tier.shadow_map_size;
    }
    for (e, mut sun) in &mut suns {
        sun.shadow_maps_enabled = tier.shadow_cascades > 0;
        commands.entity(e).insert(
            CascadeShadowConfigBuilder {
                num_cascades: tier.shadow_cascades.max(1),
                minimum_distance: 0.2,
                maximum_distance: tier.shadow_distance_m,
                first_cascade_far_bound: (tier.shadow_distance_m * 0.06).max(12.0),
                overlap_proportion: 0.2,
            }
            .build(),
        );
    }
    for e in &cams {
        let mut cam = commands.entity(e);
        if tier.bloom {
            cam.insert(Bloom {
                intensity: 0.09,
                ..Bloom::NATURAL
            });
        } else {
            cam.remove::<Bloom>();
        }
        if tier.ssao {
            cam.insert(ScreenSpaceAmbientOcclusion::default());
        } else {
            cam.remove::<(ScreenSpaceAmbientOcclusion, DepthPrepass, NormalPrepass)>();
        }
        if tier.msaa && !tier.ssao {
            cam.insert(Msaa::Sample4).remove::<Fxaa>();
        } else if tier.fxaa || tier.msaa {
            cam.insert((Msaa::Off, Fxaa::default()));
        } else {
            cam.insert(Msaa::Off).remove::<Fxaa>();
        }
    }
    let have = lamps.iter().count();
    for e in lamps.iter().skip(tier.street_lights) {
        commands.entity(e).despawn();
    }
    for _ in have..tier.street_lights {
        commands.spawn((
            PointLight {
                color: Color::srgb(1.0, 0.78, 0.50),
                intensity: 0.0,
                range: 34.0,
                shadow_maps_enabled: false,
                ..default()
            },
            Transform::from_xyz(0.0, -500.0, 0.0),
            StreetLight,
        ));
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn update_sky(
    ctrl: Res<VehicleControlState>,
    debug: Res<DebugOverlayState>,
    tier: Res<TierConfig>,
    assets: Res<SkyAssets>,
    mut atmo: ResMut<Atmosphere>,
    mut palette: ResMut<SharedVisualPalette>,
    mut skies: ResMut<Assets<SkyMaterial>>,
    (mut materials, mut facades, mut images): (ResMut<Assets<StandardMaterial>>, ResMut<Assets<FacadeMaterial>>, ResMut<Assets<Image>>),
    (mut clear, mut daylight): (ResMut<ClearColor>, ResMut<Daylight>),
    mut ambient: ResMut<GlobalAmbientLight>,
    mut last: Local<Option<(Vec3, WeatherState, (PerformanceTier, f32))>>,
    mut cam: Query<(&mut DistanceFog, &mut EnvironmentMapLight)>,
    mut suns: Query<(&mut DirectionalLight, &mut Transform)>,
    signs: Query<&MeshMaterial3d<StandardMaterial>, With<SignFace>>,
) {
    let weather = debug.weather_override.unwrap_or(ctrl.weather);
    let dir = sun_direction((ctrl.world_time_s / 3600.0) as f32);
    // About 0.3° per update; keeps shadow edges from crawling and avoids per-frame uploads.
    if last.is_some_and(|(d, w, t)| d.dot(dir) > 0.999_986 && w == weather && t == (tier.tier, tier.view_distance_m)) {
        return;
    }
    *last = Some((dir, weather, (tier.tier, tier.view_distance_m)));
    let (overcast, light, visibility) = match weather {
        WeatherState::Sunny => (0.0, 1.0, 1.0),
        WeatherState::PlumRain => (0.8, 0.30, 0.22),
        WeatherState::AfternoonThunderstorm => (0.9, 0.18, 0.14),
        WeatherState::Typhoon => (1.0, 0.10, 0.06),
    };
    let day = smooth(-0.08, 0.22, dir.y);
    let night = 1.0 - smooth(-0.06, 0.12, dir.y - overcast * 0.05);
    let (zenith, horizon, glow) = sky_colors(dir.y, overcast);

    if let Some(mut m) = skies.get_mut(&assets.dome_mat) {
        let color = |c: [f32; 3]| Vec3::from_array(c).extend(1.0);
        daylight.sky = SkyMaterial {
            zenith: color(zenith),
            horizon: color(horizon),
            glow: color(glow),
            sun: dir.extend(0.35 * day * (1.0 - overcast)),
        };
        *m = daylight.sky.clone();
    }
    let h = LinearRgba::rgb(horizon[0] + glow[0] * 0.12, horizon[1] + glow[1] * 0.12, horizon[2] + glow[2] * 0.12);
    *atmo = Atmosphere {
        sun_dir: dir,
        night,
    };
    clear.0 = h.into();

    let light_map = images.add(textures::light_cube(sky_light(zenith, horizon, glow, dir)));
    for (mut fog, mut env) in &mut cam {
        env.diffuse_map = light_map.clone();
        env.specular_map = light_map.clone();
        fog.color = h.into();
        fog.directional_light_color = Color::linear_rgba(1.0, 0.75, 0.45, 0.35 * day * (1.0 - overcast));
        fog.directional_light_exponent = 24.0;
        fog.falloff = air(tier.view_distance_m * visibility, overcast);
        env.intensity = 150.0 + (780.0 - 330.0 * overcast) * day;
    }
    ambient.color = Color::linear_rgb(0.72, 0.82, 1.0);
    ambient.brightness = 60.0 + 90.0 * day;
    (daylight.fog, daylight.ambient) = (h, ambient.brightness);

    // Moonlight reuses the same light with a mirrored, high direction.
    let moon = Vec3::new(-dir.x, 0.75, 0.35).normalize();
    let sunny = dir.y > -0.04;
    for (mut l, mut tf) in &mut suns {
        let (d, lux, color) = if sunny {
            let warm = smooth(0.42, 0.02, dir.y);
            let c = mix([1.0, 0.965, 0.90], [1.0, 0.52, 0.24], warm);
            (Vec3::new(dir.x, dir.y.max(0.07), dir.z), 9_500.0 * smooth(-0.04, 0.30, dir.y).max(0.02) * light, c)
        } else {
            (moon, 620.0 * (1.0 - overcast * 0.8), [0.62, 0.74, 1.0])
        };
        l.illuminance = lux;
        l.color = Color::linear_rgb(color[0], color[1], color[2]);
        *tf = Transform::default().looking_to(-d, Vec3::Y);
    }

    if let Some(mut m) = materials.get_mut(&assets.star_mat) {
        m.base_color = Color::linear_rgba(1.0, 1.0, 1.0, 1.0).with_alpha((night - overcast).clamp(0.0, 1.0));
        let k = (night - overcast).clamp(0.0, 1.0);
        m.base_color = Color::linear_rgba(k, k, k, 1.0);
    }
    if let Some(mut m) = materials.get_mut(&assets.sun_mat) {
        let warm = smooth(0.35, 0.0, dir.y);
        let k = 14.0 * (1.0 - overcast * 0.97);
        m.base_color = Color::linear_rgb(k, k * (0.9 - 0.45 * warm), k * (0.72 - 0.58 * warm));
    }
    if let Some(mut m) = materials.get_mut(&assets.cloud_mat) {
        let lit = mix([0.95, 0.96, 0.98], [1.0, 0.55, 0.36], smooth(0.35, 0.02, dir.y) * day);
        let k = (0.025 + day * 0.95) * (1.0 - overcast * 0.55);
        m.base_color = Color::linear_rgba(lit[0] * k, lit[1] * k, lit[2] * k, 0.75 + overcast * 0.25);
    }

    palette.sign_glow = 0.04 + 1.1 * night * tw_core::crowd::shop_lights_at(ctrl.world_time_s);
    for (i, h) in palette.facade_mats.iter().enumerate() {
        if let Some(mut m) = facades.get_mut(h) {
            let k = night * if i == 2 { 1.3 } else { 1.7 };
            m.base.emissive = LinearRgba::rgb(k, k * 0.92, k * 0.80);
            // Offices empty after work, homes go dark around midnight.
            let office = matches!(crate::tile_mesh::FACADE_STYLES[i], FacadeStyle::Glass | FacadeStyle::Office);
            m.extension.on.x = tw_core::crowd::windows_lit_at(ctrl.world_time_s, office);
            m.extension.on.y = f32::from(u8::from(tier.interior_mapping));
        }
    }
    if let Some(mut m) = materials.get_mut(&palette.glow_mat) {
        let k = 0.9 + 4.2 * night;
        m.base_color = Color::linear_rgb(k, k, k);
    }
    if let Some(mut m) = materials.get_mut(&palette.shop_mat) {
        // Closed shops keep a night light; by day the panes look the same as before.
        let open = tw_core::crowd::shop_lights_at(ctrl.world_time_s);
        let k = 0.9 * (1.0 - night * (1.0 - open)) + 3.0 * night * open;
        m.base_color = Color::linear_rgb(k, k, k);
    }
    for s in &signs {
        if let Some(mut m) = materials.get_mut(&s.0) {
            m.emissive = LinearRgba::gray(palette.sign_glow);
        }
    }
}

/// Streets shine in the rain and dry slowly afterwards.
fn wet_roads(
    water: Res<StreetWater>,
    ctrl: Res<VehicleControlState>,
    debug: Res<DebugOverlayState>,
    palette: Res<SharedVisualPalette>,
    mut roads: ResMut<Assets<AsphaltMaterial>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut shown: Local<Option<[f32; 3]>>,
) {
    let (film, puddles) = (water.0.film, water.0.puddles);
    let now = [film, puddles, rain_strength(debug.weather_override.unwrap_or(ctrl.weather))];
    // Steps nobody sees keep the materials from being uploaded in every frame.
    let same = |s: [f32; 3]| (0..3).all(|i| (s[i] - now[i]).abs() < 0.015 && (s[i] == 0.0) == (now[i] == 0.0));
    if shown.is_some_and(same) {
        return;
    }
    *shown = Some(now);
    if let Some(mut road) = roads.get_mut(&palette.asphalt_mat) {
        road.extension.water = Vec4::new(puddles, now[2], 0.0, 0.0);
        let m = &mut road.base;
        // The roughness texture is multiplied by this factor.
        m.perceptual_roughness = 1.0 - 0.66 * film;
        m.reflectance = 0.3 + 0.45 * film;
        let k = 1.0 - 0.35 * film;
        m.base_color = Color::linear_rgb(k, k, k);
    }
    if let Some(mut m) = materials.get_mut(&palette.paving_mat) {
        m.perceptual_roughness = 1.0 - 0.5 * film;
    }
}

/// Density of the thickest mist per meter, and the height over which it thins out.
const MIST_DENSITY: f32 = 0.0019;
const MIST_HEIGHT_M: f32 = 24.0;

/// Mist gathers on the lowest ground around the player.
#[allow(clippy::too_many_arguments)]
fn drift_mist(
    time: Res<Time>,
    mut age: Local<f32>,
    mut shown: Local<Vec4>,
    store: Res<WorldTileStore>,
    water: Res<StreetWater>,
    ctrl: Res<VehicleControlState>,
    debug: Res<DebugOverlayState>,
    palette: Res<SharedVisualPalette>,
    player: Query<&Transform, With<PlayerExplorer>>,
    mut facades: ResMut<Assets<FacadeMaterial>>,
    mut roads: ResMut<Assets<AsphaltMaterial>>,
    mut waters: ResMut<Assets<WaterMaterial>>,
    mut props: ResMut<Assets<PropsMaterial>>,
    mut grounds: ResMut<Assets<GroundMaterial>>,
) {
    *age += time.delta_secs();
    if *age < 0.5 {
        return;
    }
    *age = 0.0;
    let Some(p) = player.iter().next().map(|t| t.translation) else { return };
    let density = MIST_DENSITY * tw_core::climate::valley_mist_at(ctrl.world_time_s, debug.weather_override.unwrap_or(ctrl.weather), water.0);
    let density = if density < 1e-5 { 0.0 } else { density };
    if density == 0.0 && shown.x == 0.0 {
        return;
    }
    let [e, n] = store.to_world(p.x, p.z);
    let low = (0..8)
        .map(|i| {
            let a = f64::from(i) * std::f64::consts::FRAC_PI_4;
            let r = if i % 2 == 0 { 350.0 } else { 900.0 };
            store.base_height(e + a.cos() * r, n + a.sin() * r)
        })
        .fold(store.base_height(e, n), f32::min)
        .max(0.0);
    // The bottom follows the ground slowly, except after a journey.
    let bottom = if shown.x == 0.0 || (low - shown.y).abs() > 120.0 { low } else { shown.y + (low - shown.y).clamp(-3.0, 3.0) };
    if (density - shown.x).abs() < 0.02 * MIST_DENSITY && (bottom - shown.y).abs() < 0.5 && (density == 0.0) == (shown.x == 0.0) {
        return;
    }
    let mist = Vec4::new(density, bottom, MIST_HEIGHT_M, 0.0);
    *shown = mist;
    for h in &palette.facade_mats {
        if let Some(mut m) = facades.get_mut(h) {
            m.extension.mist = mist;
        }
    }
    if let Some(mut m) = roads.get_mut(&palette.asphalt_mat) {
        m.extension.mist = mist;
    }
    if let Some(mut m) = waters.get_mut(&palette.water_mat) {
        m.extension.mist = mist;
    }
    if let Some(mut m) = props.get_mut(&palette.props_mat) {
        m.extension.mist = mist;
    }
    if let Some(mut m) = grounds.get_mut(&palette.ground_mat) {
        m.extension.mist = mist;
    }
}

/// Lightning brightens sky, haze and shadows for a moment. Nothing is written between two strikes.
fn flash_lightning(storm: Res<Storm>, mut daylight: ResMut<Daylight>, assets: Res<SkyAssets>, mut skies: ResMut<Assets<SkyMaterial>>, mut ambient: ResMut<GlobalAmbientLight>, mut fogs: Query<&mut DistanceFog>) {
    let k = storm.flash;
    if k <= 0.0 && !daylight.flashing {
        return;
    }
    daylight.flashing = k > 0.0;
    ambient.brightness = daylight.ambient + 900.0 * k;
    let white = Vec4::new(0.42, 0.46, 0.62, 0.0) * k;
    if let Some(mut m) = skies.get_mut(&assets.dome_mat) {
        *m = SkyMaterial { zenith: daylight.sky.zenith + white, horizon: daylight.sky.horizon + white * 0.8, ..daylight.sky.clone() };
    }
    for mut fog in &mut fogs {
        let h = daylight.fog;
        fog.color = LinearRgba::rgb(h.red + white.x * 0.6, h.green + white.y * 0.6, h.blue + white.z * 0.6).into();
    }
}

type SkyBody<'w, 's> = Query<
    'w,
    's,
    (&'static mut Transform, Option<&'static Disc>, Has<Clouds>),
    (Without<PlayerExplorer>, Or<(With<Dome>, With<Stars>, With<Clouds>, With<Disc>)>),
>;

/// The cloud sheet drifts as a mesh; its texture offset only changes when it is centered again.
const CLOUD_RECENTER_M: f64 = 150.0;
const CLOUD_DRIFT_MPS: f64 = 9.0;

#[allow(clippy::too_many_arguments)]
fn follow_player(
    time: Res<Time>,
    atmo: Res<Atmosphere>,
    store: Res<WorldTileStore>,
    player: Query<&Transform, With<PlayerExplorer>>,
    mut bodies: SkyBody,
    assets: Res<SkyAssets>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    // World position and time at which the cloud sheet was last centered on the player.
    mut sheet: Local<Option<([f64; 2], f64)>>,
) {
    let Some(p) = player.iter().next().map(|t| t.translation) else { return };
    let [e, n] = store.to_world(p.x, p.z);
    let now = time.elapsed_secs_f64();
    let cloud_east = |(at, since): ([f64; 2], f64)| at[0] - (now - since) * CLOUD_DRIFT_MPS;
    if sheet.is_none_or(|s| (cloud_east(s) - e).hypot(s.0[1] - n) > CLOUD_RECENTER_M) {
        *sheet = Some(([e, n], now));
        if let Some(mut m) = materials.get_mut(&assets.cloud_mat) {
            let uv = Vec2::new((((e + now * CLOUD_DRIFT_MPS) / 9_000.0).rem_euclid(1.0)) as f32, ((-n / 9_000.0).rem_euclid(1.0)) as f32);
            m.uv_transform = bevy::math::Affine2::from_translation(uv);
        }
    }
    let cloud_at = sheet.map_or(Vec2::new(p.x, p.z), |s| store.to_local(cloud_east(s), s.0[1]));
    for (mut tf, disc, clouds) in &mut bodies {
        if clouds {
            tf.translation = Vec3::new(cloud_at.x, CLOUD_HEIGHT.max(p.y + 900.0), cloud_at.y);
        } else if let Some(Disc(sun)) = disc {
            let d = if *sun { atmo.sun_dir } else { Vec3::new(-atmo.sun_dir.x, -atmo.sun_dir.y * 0.8, 0.35).normalize() };
            let r = DOME_RADIUS * 0.94;
            *tf = Transform::from_translation(p + d * r)
                .looking_at(p, Vec3::Y)
                .with_scale(Vec3::splat(r * if *sun { 0.010 } else { 0.0085 }));
        } else {
            tf.translation = p;
        }
    }
}

/// Real lights only near the player; the lamps themselves glow through the shared material.
fn place_street_lights(
    time: Res<Time>,
    mut timer: Local<f32>,
    atmo: Res<Atmosphere>,
    store: Res<WorldTileStore>,
    player: Query<&Transform, (With<PlayerExplorer>, Without<StreetLight>)>,
    mut lamps: Query<(&mut PointLight, &mut Transform), With<StreetLight>>,
) {
    *timer -= time.delta_secs();
    if *timer > 0.0 || lamps.is_empty() {
        return;
    }
    *timer = 0.5;
    let Some(p) = player.iter().next().map(|t| t.translation) else { return };
    let mut spots: Vec<(f32, Vec3, f32)> = Vec::new();
    if atmo.night > 0.05 {
        for t in store.tiles_around(store.tile_of(p.x, p.z), 1) {
            let c = store.tile_corner(t.tile.tile_id);
            for i in t.detail.items.iter().filter(|i| matches!(i.kind, ItemKind::StreetLamp | ItemKind::HighwayLamp)) {
                let q = c + Vec3::new(i.pos[0] + i.dir[0] * 1.6, i.pos[2] + 7.2, -(i.pos[1] + i.dir[1] * 1.6));
                let d = q.distance_squared(p);
                if d < 90.0 * 90.0 {
                    spots.push((d, q, 900_000.0));
                }
            }
            // The bulbs of a night market light the lane between the stalls.
            for i in t.detail.items.iter().filter(|i| i.kind == ItemKind::FoodStall && i.variant.is_multiple_of(3)) {
                let q = c + Vec3::new(i.pos[0] + i.dir[0] * 1.5, i.pos[2] + 2.7, -(i.pos[1] + i.dir[1] * 1.5));
                let d = q.distance_squared(p);
                if d < 45.0 * 45.0 {
                    spots.push((d, q, 170_000.0));
                }
            }
        }
        spots.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    let mut it = spots.into_iter();
    for (mut l, mut tf) in &mut lamps {
        if let Some((_, q, lumens)) = it.next() {
            tf.translation = q;
            l.intensity = lumens * atmo.night;
        } else {
            l.intensity = 0.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sun_rises_in_the_east_and_sets_in_the_west() {
        assert!(sun_direction(7.0).x > 0.8);
        assert!(sun_direction(17.0).x < -0.8);
        assert!(sun_direction(12.0).y > 0.95);
        assert!(sun_direction(0.0).y < -0.5);
        assert!(sun_direction(6.0).y.abs() < 0.2);
    }

    #[test]
    fn ambient_light_follows_the_sun() {
        let at = |hour: f32| {
            let sun = sun_direction(hour);
            let (z, h, g) = sky_colors(sun.y, 0.0);
            sky_light(z, h, g, sun)
        };
        let warmth = |c: [f32; 3]| c[0] / c[2];
        let (noon, evening, night) = (at(12.0), at(18.2), at(23.0));
        // The west (-x) glows in the evening, more than the east and more than at noon.
        assert!(warmth(evening[1]) > 1.3 * warmth(noon[1]) && warmth(evening[1]) > warmth(evening[0]));
        // The night is blue again once the glow is gone.
        assert!(warmth(night[2]) < 0.6 && warmth(night[2]) < warmth(evening[2]));
        for c in [noon, evening, night].iter().flatten().flatten() {
            assert!((0.0..=1.0).contains(c));
        }
    }

    #[test]
    fn sky_gets_darker_after_sunset() {
        let sum = |c: [f32; 3]| c.iter().sum::<f32>();
        assert!(sum(sky_colors(0.9, 0.0).1) > 20.0 * sum(sky_colors(-0.5, 0.0).1));
        assert!(sky_colors(0.02, 0.0).2[0] > 0.5);
    }
}
