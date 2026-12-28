//! Small moving things that belong to places: gates and lamps of level crossings, incense smoke, steam over
//! food stalls, and old signs whose tubes flicker.

use std::collections::HashMap;

use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use tw_core::contracts::WeatherState;
use tw_core::level_crossing::is_closed;
use tw_core::street_layout::{ItemKind, SignKind};
use tw_debug::DebugOverlayState;

use crate::actors::{Actors, GATE_ARM, GATE_LAMPS};
use crate::mesh_kit::MeshBuf;
use crate::rail_detail::post;
use crate::shaders::DecalMaterial;
use crate::sign_atlas::age_code;
use crate::tier_config::{PerformanceTier, TierConfig};
use crate::vehicle_ctrl::{sync_actors, Ambient, VehicleControlState};
use crate::world_stream::{OriginShifted, PlayerExplorer, SharedVisualPalette, StreamedTiles, WorldTileStore};

const GATE_RANGE_M: f32 = 380.0;
const GATE_S: f32 = 5.0;
const SMOKE_RANGE_M: f32 = 45.0;
const EMITTERS: usize = 8;
const PUFFS: usize = 5;
/// Steps in which a puff fades.
const FADES: usize = 5;
const FLICKER_RANGE_M: f32 = 60.0;
const FLICKERING: usize = 6;
/// Seconds between two searches for the nearest sources.
const SEARCH_S: f32 = 0.75;

pub struct StreetLifePlugin;

impl Plugin for StreetLifePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn).add_systems(Update, (move_gates, drift_smoke, flicker_signs, blow_flags).after(sync_actors));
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
