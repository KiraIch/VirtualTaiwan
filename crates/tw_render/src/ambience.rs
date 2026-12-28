//! Small movement in the air around the player: birds, falling leaves, scraps of paper, splashes of rain and the
//! dust of things that fall down.

use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use tw_core::birds::{BirdKind, Flock};
use tw_core::contracts::WeatherState;
use tw_core::road_surface::on_carriageway;
use tw_debug::DebugOverlayState;

use crate::actors::{bird_model, Actors};
use crate::mesh_kit::{rgb, MeshBuf};
use crate::physics_bridge::Landed;
use crate::sky::Atmosphere;
use crate::street_life::PuffAssets;
use crate::tier_config::{PerformanceTier, TierConfig};
use crate::vehicle_ctrl::{sync_actors, VehicleControlState};
use crate::weather::{rain_strength, Shelter, Surroundings};
use crate::world_stream::{body_position, OriginSet, PlayerExplorer, SharedVisualPalette, WorldTileStore};

/// Flocks farther away than this are forgotten.
const FLOCK_RANGE_M: f64 = 190.0;
/// Edge of the square of leaves and splashes that is repeated around the player, and its height.
const LEAF_CELL: Vec2 = Vec2::new(26.0, 9.0);
const SPLASH_CELL_M: f32 = 14.0;
const SPLASH_PHASES: usize = 3;
/// Life of a splash.
const SPLASH_S: f32 = 0.16;

#[derive(Resource, Default)]
struct Wildlife {
    flocks: Vec<Flock>,
    /// Trees nearby drop leaves.
    trees: bool,
    /// Shops nearby leave litter.
    shops: bool,
    age_s: f32,
}

/// One of the copies around the player: column, row and layer.
#[derive(Component)]
struct Leaves([f32; 3]);
/// Scraps of paper on one of the squares around the player.
#[derive(Component)]
struct Scraps([f32; 2]);

/// Puff `.1` of the dust cloud `.0`.
#[derive(Component)]
struct Dust(usize, usize);

const CLOUDS: usize = 3;
const DUST_PUFFS: usize = 6;
const DUST_S: f32 = 0.9;

#[derive(Component)]
struct Splash([f32; 2], usize);

pub struct AmbiencePlugin;

impl Plugin for AmbiencePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Wildlife>()
            .add_systems(PostStartup, spawn)
            .add_systems(Update, (look_for_wildlife, fly.after(sync_actors), drop_leaves, blow_scraps, splash, raise_dust).chain().after(OriginSet));
    }
}

fn spawn(mut commands: Commands, palette: Res<SharedVisualPalette>, puffs: Option<Res<PuffAssets>>, mut meshes: ResMut<Assets<Mesh>>, mut materials: ResMut<Assets<StandardMaterial>>) {
    let frac = |i: usize, k: f32| (i as f32 * k).fract();
    let mut m = MeshBuf::default();
    for i in 0..26 {
        let c = Vec3::new(frac(i, 0.754_877_7) * LEAF_CELL.x, frac(i, 0.569_840_3) * LEAF_CELL.y, frac(i, 0.618_034) * LEAF_CELL.x);
        let turn = Quat::from_euler(EulerRot::YXZ, frac(i, 0.41) * 6.3, frac(i, 0.73) * 2.0 - 1.0, frac(i, 0.29) * 1.6 - 0.8);
        let (a, b) = (turn * Vec3::X * 0.045, turn * Vec3::Z * 0.028);
        let col = [rgb([150, 122, 52]), rgb([112, 128, 58]), rgb([140, 84, 44]), rgb([176, 158, 84])][i % 4];
        // Visible from both sides.
        m.quad([c - a, c + b, c + a, c - b], col);
        m.quad([c - a, c - b, c + a, c + b], col);
    }
    let leaf = meshes.add(m.build());
    for k in 0..8 {
        let bit = |n: u32| (k >> n & 1) as f32;
        commands.spawn((Mesh3d(leaf.clone()), MeshMaterial3d(palette.props_mat.clone()), Transform::default(), Visibility::Hidden, NotShadowCaster, Leaves([bit(0), bit(1), bit(2)])));
    }

    let paper = meshes.add(scraps().build());
    for k in 0..4 {
        commands.spawn((Mesh3d(paper.clone()), MeshMaterial3d(palette.props_mat.clone()), Transform::default(), Visibility::Hidden, NotShadowCaster, Scraps([(k & 1) as f32, (k >> 1) as f32])));
    }
    if let Some(puffs) = puffs {
        for k in 0..CLOUDS * DUST_PUFFS {
            commands.spawn((Mesh3d(puffs.dust(0.0).clone()), MeshMaterial3d(puffs.material.clone()), Transform::default(), Visibility::Hidden, NotShadowCaster, Dust(k / DUST_PUFFS, k % DUST_PUFFS)));
        }
    }
    let mut m = MeshBuf::default();
    for i in 0..70 {
        let c = Vec3::new(frac(i, 0.754_877_7) * SPLASH_CELL_M, 0.0, frac(i, 0.569_840_3) * SPLASH_CELL_M);
        let (r, h) = (0.025 + 0.03 * frac(i, 0.37), 0.05 + 0.06 * frac(i, 0.83));
        // A crown that opens upwards.
        for side in [Vec3::X, Vec3::Z] {
            m.quad([c - side * r * 0.4, c + side * r * 0.4, c + side * r + Vec3::Y * h, c - side * r + Vec3::Y * h], [0.72, 0.80, 0.90, 0.34]);
        }
    }
    let drops = meshes.add(m.build());
    let mat = materials.add(StandardMaterial { alpha_mode: AlphaMode::Blend, unlit: true, cull_mode: None, ..default() });
    for k in 0..4 * SPLASH_PHASES {
        commands.spawn((
            Mesh3d(drops.clone()),
            MeshMaterial3d(mat.clone()),
            Transform::default(),
            Visibility::Hidden,
            NotShadowCaster,
            Splash([(k & 1) as f32, (k >> 1 & 1) as f32], k >> 2),
        ));
    }
}

/// Paper, receipts and a plastic bag. The vertex shader shakes what has an alpha below 1.
fn scraps() -> MeshBuf {
    let frac = |i: usize, k: f32| (i as f32 * k).fract();
    let mut m = MeshBuf::default();
    for i in 0..9 {
        let c = Vec3::new(frac(i, 0.754_877_7) * LEAF_CELL.x, 0.03 + 0.05 * frac(i, 0.37), frac(i, 0.569_840_3) * LEAF_CELL.x);
        let turn = Quat::from_euler(EulerRot::YXZ, frac(i, 0.41) * 6.3, frac(i, 0.73) * 1.2 - 0.6, frac(i, 0.29) - 0.5);
        let [w, l] = [[0.05, 0.075], [0.03, 0.09], [0.10, 0.12]][i % 3];
        let (a, b) = (turn * Vec3::X * w, turn * Vec3::Z * l);
        let col = [rgb([232, 230, 222]), rgb([214, 208, 188]), rgb([222, 90, 84]), rgb([236, 236, 240])][i % 4];
        let col = [col[0], col[1], col[2], 0.86];
        m.quad([c - a - b, c - a + b, c + a + b, c + a - b], col);
        m.quad([c - a - b, c + a - b, c + a + b, c - a + b], col);
    }
    m
}

/// A spot on the pavement where pigeons would sit.
fn square_near(store: &WorldTileStore, at: Vec3, yaw: f32) -> Option<[f64; 2]> {
    (0..10).find_map(|i| {
        let (a, r) = (yaw + (i as f32 * 2.4), 15.0 + i as f32 * 2.0);
        let p = Vec2::new(at.x - a.sin() * r, at.z - a.cos() * r);
        let tid = store.tile_of(p.x, p.y);
        let w = store.world_tile(tid)?;
        let c = store.tile_corner(tid);
        let (x, y) = (p.x - c.x, c.z - p.y);
        let free = !on_carriageway(&w.tile.roads, &w.detail.roads, None, x, y, 3.5) && store.building_at(p.x, p.y).is_none() && store.water_level(p.x, p.y).is_none();
        free.then(|| store.to_world(p.x, p.y))
    })
}

#[allow(clippy::too_many_arguments)]
fn look_for_wildlife(time: Res<Time>, tier: Res<TierConfig>, store: Res<WorldTileStore>, around: Res<Surroundings>, atmo: Res<Atmosphere>, ctrl: Res<VehicleControlState>, debug: Res<DebugOverlayState>, player: Query<(&Transform, &PlayerExplorer)>, mut wild: ResMut<Wildlife>) {
    wild.age_s += time.delta_secs();
    if wild.age_s < 2.0 {
        return;
    }
    wild.age_s = 0.0;
    let Some((tf, ex)) = player.iter().next() else { return };
    let at = body_position(tf, ex);
    let here = store.to_world(at.x, at.z);
    let outside = tier.tier != PerformanceTier::Mobile && atmo.night < 0.5 && debug.weather_override.unwrap_or(ctrl.weather) == WeatherState::Sunny;
    wild.flocks.retain(|f| outside && (f.home[0] - here[0]).hypot(f.home[1] - here[1]) < FLOCK_RANGE_M);
    wild.trees = outside
        && store.tiles_around(store.tile_of(at.x, at.z), 1).any(|t| {
            let c = store.tile_corner(t.tile.tile_id);
            t.detail.items.iter().any(|i| i.kind.is_leafy() && Vec2::new(c.x + i.pos[0] - at.x, c.z - i.pos[1] - at.z).length() < 22.0)
        });
    // Wet paper sticks to the ground.
    wild.shops = tier.tier != PerformanceTier::Mobile
        && debug.weather_override.unwrap_or(ctrl.weather) == WeatherState::Sunny
        && store.tiles_around(store.tile_of(at.x, at.z), 1).any(|t| {
            let c = store.tile_corner(t.tile.tile_id);
            t.detail.signs.iter().any(|s| Vec2::new(c.x + s.pos[0] - at.x, c.z - s.pos[1] - at.z).length() < 24.0)
        });
    if !outside || !wild.flocks.is_empty() {
        return;
    }
    let river = (0..12).find_map(|i| {
        let (a, r) = (i as f32 * 0.524, if i % 2 == 0 { 60.0 } else { 110.0 });
        let p = Vec2::new(at.x + a.cos() * r, at.z + a.sin() * r);
        store.water_level(p.x, p.y).map(|_| store.to_world(p.x, p.y))
    });
    let seed = here[0].to_bits() ^ here[1].to_bits().rotate_left(17);
    let ahead = store.to_world(at.x - ex.yaw_rad.sin() * 45.0, at.z - ex.yaw_rad.cos() * 45.0);
    if around.sea_m.is_some_and(|d| d < 300.0) {
        wild.flocks.push(Flock::new(BirdKind::Gull, ahead, seed));
    } else if let Some(home) = river {
        wild.flocks.push(Flock::new(BirdKind::Egret, home, seed));
    } else if let Some(home) = square_near(&store, at, ex.yaw_rad) {
        wild.flocks.push(Flock::new(BirdKind::Pigeon, home, seed));
    }
}

fn fly(time: Res<Time>, store: Res<WorldTileStore>, ctrl: Res<VehicleControlState>, player: Query<(&Transform, &PlayerExplorer)>, mut wild: ResMut<Wildlife>, mut actors: ResMut<Actors>) {
    let Some((tf, ex)) = player.iter().next() else { return };
    let at = body_position(tf, ex);
    // Out of reach of somebody who hovers above.
    let viewer = if ex.floor_offset_m < 6.0 { store.to_world(at.x, at.z) } else { [f64::MAX; 2] };
    let dt = f64::from(time.delta_secs().min(0.1) * ctrl.time_scale.min(1.0));
    for f in &mut wild.flocks {
        f.step(dt, viewer);
        for b in f.poses() {
            let p = store.to_local(b.pos[0], b.pos[1]);
            let ground = store.water_level(p.x, p.y).unwrap_or(f32::MIN).max(store.sample_elevation(p.x, p.y));
            let yaw = (-b.dir[0]).atan2(b.dir[1]) as f32;
            actors.frame.push((bird_model(f.kind, b.wing), Transform::from_xyz(p.x, ground + b.height_m, p.y).with_rotation(Quat::from_euler(EulerRot::YXZ, yaw, 0.0, b.bank))));
        }
    }
}

/// Corner of the copy of a repeated square that is one of the four closest to `p`. The squares are fixed to the
/// ground, so nothing slides along with the player.
fn cell(p: f32, size: f32, k: f32) -> f32 {
    ((p / size - 0.5).floor() + k) * size
}

fn drop_leaves(time: Res<Time>, wild: Res<Wildlife>, around: Res<Surroundings>, player: Query<(&Transform, &PlayerExplorer), Without<Leaves>>, mut leaves: Query<(&mut Transform, &mut Visibility, &Leaves)>) {
    let Some((tf, ex)) = player.iter().next() else { return };
    let show = wild.trees && around.shelter == Shelter::None && ex.floor_offset_m < 12.0;
    let t = time.elapsed_secs();
    let whole = LEAF_CELL.y * 2.0;
    for (mut at, mut vis, Leaves([i, j, layer])) in &mut leaves {
        vis.set_if_neq(if show { Visibility::Inherited } else { Visibility::Hidden });
        if show {
            // Both layers fall one after the other and sway in the wind.
            let y = (layer * LEAF_CELL.y - t * 0.85).rem_euclid(whole) - LEAF_CELL.y;
            let sway = Vec3::new((t * 0.9 + layer * 2.0).sin() * 0.5, 0.0, (t * 0.7 + layer).cos() * 0.4);
            at.translation = Vec3::new(cell(tf.translation.x, LEAF_CELL.x, *i), ex.foot_y + y, cell(tf.translation.z, LEAF_CELL.x, *j)) + sway;
        }
    }
}

/// Way of the paper after `t` seconds: gusts push it on, in between it lies still.
fn drift(t: f32) -> f32 {
    let gust = t * 0.35;
    (gust - gust.sin()) * 1.1
}

fn blow_scraps(time: Res<Time>, wild: Res<Wildlife>, around: Res<Surroundings>, player: Query<(&Transform, &PlayerExplorer), Without<Scraps>>, mut scraps: Query<(&mut Transform, &mut Visibility, &Scraps)>) {
    let Some((tf, ex)) = player.iter().next() else { return };
    let show = wild.shops && around.shelter == Shelter::None && ex.floor_offset_m < 12.0;
    let t = time.elapsed_secs();
    let way = Vec2::new(0.85, 0.45) * drift(t);
    // It lifts off while it moves.
    let lift = 0.09 * (1.0 - (t * 0.35).cos());
    for (mut at, mut vis, Scraps([i, j])) in &mut scraps {
        vis.set_if_neq(if show { Visibility::Inherited } else { Visibility::Hidden });
        if show {
            let hop = lift * (0.6 + 0.4 * (t * 1.3 + i * 2.0 + j).sin());
            at.translation = Vec3::new(cell(tf.translation.x - way.x, LEAF_CELL.x, *i) + way.x, ex.foot_y + hop, cell(tf.translation.z - way.y, LEAF_CELL.x, *j) + way.y);
        }
    }
}

/// Place, start and force of a cloud.
type Cloud = Option<(Vec3, f32, f32)>;

type DustQuery<'w, 's> = Query<'w, 's, (&'static mut Transform, &'static mut Visibility, &'static mut Mesh3d, &'static Dust)>;

fn raise_dust(time: Res<Time>, puffs: Option<Res<PuffAssets>>, mut landed: MessageReader<Landed>, player: Query<&Transform, (With<PlayerExplorer>, Without<Dust>)>, mut clouds: Local<([Cloud; CLOUDS], usize)>, mut dust: DustQuery) {
    let now = time.elapsed_secs();
    let (clouds, next) = &mut *clouds;
    for l in landed.read() {
        clouds[*next % CLOUDS] = Some((l.at, now, l.force));
        *next += 1;
    }
    if clouds.iter().all(Option::is_none) {
        return;
    }
    let (Some(puffs), Some(eye)) = (puffs, player.iter().next()) else { return };
    for (mut at, mut vis, mut mesh, Dust(c, k)) in &mut dust {
        let Some((p, age, force)) = clouds[*c].map(|(p, from, force)| (p, (now - from) / DUST_S, force)).filter(|x| x.1 < 1.0) else {
            vis.set_if_neq(Visibility::Hidden);
            continue;
        };
        let a = (*k as f32 + 0.3 * *c as f32) / DUST_PUFFS as f32 * std::f32::consts::TAU;
        // Quick at first, then it hangs in the air.
        let out = 1.0 - (1.0 - age) * (1.0 - age);
        let reach = (0.12 + 0.34 * out) * (0.5 + 0.5 * force);
        *at = Transform::from_translation(p + Vec3::new(a.cos() * reach, 0.05 + 0.13 * out * force, a.sin() * reach)).with_rotation(eye.rotation).with_scale(Vec3::splat((0.10 + 0.26 * out) * (0.6 + 0.4 * force)));
        if mesh.0 != *puffs.dust(age) {
            mesh.0 = puffs.dust(age).clone();
        }
        vis.set_if_neq(Visibility::Visible);
    }
    for c in clouds.iter_mut() {
        if c.is_some_and(|c| now - c.1 > 2.0 * DUST_S) {
            *c = None;
        }
    }
}

fn splash(time: Res<Time>, tier: Res<TierConfig>, around: Res<Surroundings>, ctrl: Res<VehicleControlState>, debug: Res<DebugOverlayState>, player: Query<(&Transform, &PlayerExplorer), Without<Splash>>, mut drops: Query<(&mut Transform, &mut Visibility, &Splash)>) {
    let Some((tf, ex)) = player.iter().next() else { return };
    let rain = rain_strength(debug.weather_override.unwrap_or(ctrl.weather));
    let show = rain > 0.0 && tier.tier != PerformanceTier::Mobile && around.shelter == Shelter::None && ex.floor_offset_m < 4.0;
    for (mut at, mut vis, Splash([i, j], phase)) in &mut drops {
        let clock = time.elapsed_secs() / SPLASH_S + *phase as f32 / SPLASH_PHASES as f32;
        // Light rain leaves out every other round.
        let round = clock.floor();
        let shown = show && (rain > 0.6 || (round as u32 + *phase as u32).is_multiple_of(2));
        vis.set_if_neq(if shown { Visibility::Inherited } else { Visibility::Hidden });
        if shown {
            let life = clock.fract();
            // Every round hits other places.
            let jump = Vec2::new((round * 0.754_877_7).fract(), (round * 0.569_840_3).fract()) * SPLASH_CELL_M;
            at.translation = Vec3::new(cell(tf.translation.x - jump.x, SPLASH_CELL_M, *i) + jump.x, ex.foot_y + 0.02, cell(tf.translation.z - jump.y, SPLASH_CELL_M, *j) + jump.y);
            at.scale = Vec3::new(0.65, 0.6 * (life * std::f32::consts::PI).sin().max(0.01), 0.65);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paper_never_blows_back_and_rests_between_gusts() {
        let v: Vec<f32> = (0..400).map(|i| drift((i + 1) as f32 * 0.1) - drift(i as f32 * 0.1)).collect();
        assert!(v.iter().all(|d| *d > -1e-4) && v.iter().any(|d| *d < 1e-3) && v.iter().any(|d| *d > 0.06));
        assert!(scraps().col.iter().all(|c| c[3] < 1.0));
    }

    #[test]
    fn repeated_squares_cover_the_surroundings_of_the_player() {
        for p in [-31.0f32, -0.1, 0.0, 6.9, 7.1, 400.3] {
            let (a, b) = (cell(p, 14.0, 0.0), cell(p, 14.0, 1.0));
            assert!(a <= p - 7.0 + 1e-3 && b + 14.0 >= p + 7.0 - 1e-3 && (b - a - 14.0).abs() < 1e-3, "{p}: {a} {b}");
        }
    }
}
