//! Full-screen map (`I`) from one street up to the whole island, with a destination to choose and arrows on the
//! road that lead there.

use std::sync::Arc;

use bevy::input::mouse::AccumulatedMouseScroll;
use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use bevy::tasks::{block_on, futures_lite::future, AsyncComputeTaskPool, Task};
use tw_core::contracts::TILE_SIZE_M;
use tw_core::map_chunk::RailKind;
use tw_core::minimap::{self, MapView, Marker, MarkerKind};
use tw_core::navigation::{plan, Route};
use tw_core::rail_network::TrainCar;
use tw_core::traffic_ai::VehicleKind;
use tw_core::world_region::{latlon_to_world_region, DISTRICT_HUBS, REGION_WORLD_X_M, REGION_WORLD_Y_M};
use tw_core::world_tile::WorldTile;

use crate::frame_gate::next_frame;
use crate::mesh_kit::MeshBuf;
use crate::vehicle_ctrl::{Ambient, LiveRoadGraph, LiveTransitSim, VehicleControlState};
use crate::world_stream::{body_position, OriginSet, PlayerExplorer, TravelRequest, WorldAnchor, WorldTileStore};

/// Meters per pixel.
const ZOOM: [f64; 8] = [0.8, 2.0, 5.0, 14.0, 40.0, 110.0, 300.0, 640.0];
/// Edge of the picture; it is shown at [`SHARE`] of the shorter side of the window.
pub const MAP_PX: usize = 640;
const SHARE: f32 = 0.86;
/// Beyond this zoom the detailed tiles are specks and only cost time.
const TILES_UP_TO: f64 = 14.0;
const LABELS: usize = 16;
const ROUTE: [u8; 3] = [32, 110, 235];

/// Chosen destination and the way there.
#[derive(Debug, Default, Resource)]
pub struct Navigator {
    pub to: Option<[f64; 2]>,
    route: Option<Route>,
    age_s: f32,
}

impl Navigator {
    pub fn go_to(&mut self, to: Option<[f64; 2]>) {
        *self = Self { to, route: None, age_s: f32::MAX };
    }

    /// World position roughly 25 m ahead along the active route (or destination if routing hasn't arrived).
    pub fn target_point(&self, at: [f64; 2]) -> Option<[f64; 2]> {
        let to = self.to?;
        let progress = self.route.as_ref().and_then(|r| r.progress(at));
        Some(match (&self.route, progress) {
            (Some(r), Some(p)) => along(&r.points, p.next, p.at, 25.0).last().copied().map_or(to, |q| q.0),
            _ => to,
        })
    }

    /// One line for the status panel.
    pub fn describe(&self, at: [f64; 2], yaw_rad: f32) -> Option<String> {
        let to = self.to?;
        let progress = self.route.as_ref().and_then(|r| r.progress(at));
        let left = progress.map_or_else(|| (to[0] - at[0]).hypot(to[1] - at[1]), |p| p.left_m + p.off_m);
        // Towards a point a little ahead on the way.
        let aim = match (&self.route, progress) {
            (Some(r), Some(p)) => along(&r.points, p.next, p.at, 25.0).last().copied().map_or(to, |q| q.0),
            _ => to,
        };
        let turn = (yaw_rad + ((aim[0] - at[0]).atan2(aim[1] - at[1])) as f32 + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        let side = match turn.to_degrees() {
            d if d.abs() < 25.0 => "直行",
            d if d.abs() > 135.0 => "迴轉",
            d if d > 0.0 => "向右",
            _ => "向左",
        };
        let far = if left >= 1_000.0 { format!("{:.1} 公里", left / 1_000.0) } else { format!("{left:.0} 公尺") };
        let note = if self.route.as_ref().is_some_and(|r| !r.reaches()) { "（遠處路網載入前為估計值）" } else { "" };
        Some(format!("導航：{side}，剩餘 {far}{note}"))
    }
}

/// Points every [`STEP_M`] meters behind `from` on the route: `(place, direction)`.
fn along(points: &[[f64; 2]], next: usize, from: [f64; 2], reach_m: f64) -> Vec<([f64; 2], [f64; 2])> {
    const STEP_M: f64 = 5.0;
    let mut out = Vec::new();
    let (mut a, mut walked, mut due) = (from, 0.0, STEP_M);
    for &b in points.iter().skip(next) {
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        if len < 1e-6 {
            continue;
        }
        let d = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
        while due <= walked + len && due <= reach_m {
            let k = due - walked;
            out.push(([a[0] + d[0] * k, a[1] + d[1] * k], d));
            due += STEP_M;
        }
        walked += len;
        a = b;
        if walked > reach_m {
            break;
        }
    }
    out
}

struct Sheet {
    view: MapView,
    pixels: Vec<u8>,
    markers: Vec<Marker>,
}

#[derive(Resource)]
struct BigMap {
    open: bool,
    zoom: usize,
    center: [f64; 2],
    task: Option<Task<Sheet>>,
    sheet: Option<Sheet>,
    revision: u64,
    age_s: f32,
    /// Moving things are painted again after this time.
    paint_in_s: f32,
    /// Layer visibility toggles: `[transit, landmarks, district_hubs, nav_route]`.
    layers: [bool; 4],
}

#[derive(Component)]
struct Arrows;

pub struct BigMapPlugin;

impl Plugin for BigMapPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Navigator>()
            .insert_resource(BigMap {
                open: false,
                zoom: 1,
                center: [0.0; 2],
                task: None,
                sheet: None,
                revision: 0,
                age_s: 0.0,
                paint_in_s: 0.0,
                layers: [true; 4],
            })
            .add_systems(Startup, spawn_arrows)
            .add_systems(Update, (operate, follow_route, draw_arrows).chain().after(OriginSet));
        #[cfg(not(target_arch = "wasm32"))]
        app.add_systems(PostStartup, face::spawn);
    }
}

/// Position on the picture (`0..1` each way) of a point given in shares of the window.
fn on_picture(cursor: Vec2, window: Vec2) -> Option<Vec2> {
    let side = window.min_element() * SHARE;
    let p = (cursor - (window - side) * 0.5) / side;
    (p.min_element() >= 0.0 && p.max_element() <= 1.0).then_some(p)
}

#[allow(clippy::too_many_arguments)]
fn operate(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    (mouse, wheel, windows): (Res<ButtonInput<MouseButton>>, Res<AccumulatedMouseScroll>, Query<&Window>),
    store: Res<WorldTileStore>,
    (ambient, transit): (Res<Ambient>, Res<LiveTransitSim>),
    mut map: ResMut<BigMap>,
    mut nav: ResMut<Navigator>,
    mut ctrl: ResMut<VehicleControlState>,
    mut travel: ResMut<TravelRequest>,
    player: Query<(&Transform, &PlayerExplorer)>,
    mut face: face::Face,
) {
    let Some((tf, ex)) = player.iter().next() else { return };
    let map = map.bypass_change_detection();
    let body = body_position(tf, ex);
    let here = store.to_world(body.x, body.z);
    if !map.open {
        if !keys.just_pressed(KeyCode::KeyI) || ctrl.menu_open {
            return;
        }
        (map.open, map.center, map.sheet, map.revision) = (true, here, None, u64::MAX);
        ctrl.menu_open = true;
        face.show(true);
    } else if keys.any_just_pressed([KeyCode::KeyI, KeyCode::Escape]) {
        (map.open, map.task, map.sheet) = (false, None, None);
        ctrl.menu_open = false;
        face.show(false);
        return;
    }
    for (idx, key) in [KeyCode::Digit1, KeyCode::Digit2, KeyCode::Digit3, KeyCode::Digit4].into_iter().enumerate() {
        if keys.just_pressed(key) {
            map.layers[idx] = !map.layers[idx];
            map.paint_in_s = 0.0;
        }
    }
    let dt = time.delta_secs();
    let m_per_px = ZOOM[map.zoom];
    let before = (map.center, map.zoom);
    let held = |a: KeyCode, b: KeyCode| f64::from(u8::from(keys.pressed(a) || keys.pressed(b)));
    let step = f64::from(dt.min(0.1)) * 420.0 * m_per_px;
    map.center[0] += step * (held(KeyCode::ArrowRight, KeyCode::KeyD) - held(KeyCode::ArrowLeft, KeyCode::KeyA));
    map.center[1] += step * (held(KeyCode::ArrowUp, KeyCode::KeyW) - held(KeyCode::ArrowDown, KeyCode::KeyS));
    map.center = [map.center[0].clamp(0.0, REGION_WORLD_X_M), map.center[1].clamp(0.0, REGION_WORLD_Y_M)];
    let view = MapView { center: map.center, m_per_px, px: MAP_PX };
    let under = windows.iter().next().and_then(|w| on_picture(w.cursor_position()?, w.size())).map(|p| view.to_world((p * MAP_PX as f32).to_array()));
    let closer = keys.any_just_pressed([KeyCode::KeyE, KeyCode::PageUp]) || wheel.delta.y > 0.0;
    let wider = keys.any_just_pressed([KeyCode::KeyQ, KeyCode::PageDown]) || wheel.delta.y < 0.0;
    // One notch of a wheel, not every event of a touchpad.
    if (closer || wider) && map.sheet.as_ref().is_some_and(|s| s.view.m_per_px == m_per_px) {
        map.zoom = if closer { map.zoom.saturating_sub(1) } else { (map.zoom + 1).min(ZOOM.len() - 1) };
        if let (Some(p), true) = (under, wheel.delta.y != 0.0) {
            // The point under the pointer stays where it is.
            let k = ZOOM[map.zoom] / m_per_px;
            map.center = [0, 1].map(|i| p[i] + (map.center[i] - p[i]) * k);
        }
    }
    let mut chosen = keys.just_pressed(KeyCode::Enter).then_some(map.center);
    if mouse.just_pressed(MouseButton::Left) {
        chosen = under.or(chosen);
    }
    if let Some(p) = chosen {
        nav.go_to(Some(p));
        map.paint_in_s = 0.0;
    } else if keys.any_just_pressed([KeyCode::Backspace, KeyCode::Delete]) {
        nav.go_to(None);
        map.paint_in_s = 0.0;
    } else if keys.just_pressed(KeyCode::KeyG) {
        travel.0 = Some((nav.to.unwrap_or(map.center), 0.0));
        ctrl.active_vehicle = None;
        (map.open, map.task, map.sheet) = (false, None, None);
        ctrl.menu_open = false;
        face.show(false);
        return;
    }

    if let Some(s) = map.task.as_mut().and_then(|t| block_on(future::poll_once(t))) {
        (map.task, map.sheet, map.paint_in_s) = (None, Some(s), 0.0);
    }
    let view = MapView { center: map.center, m_per_px: ZOOM[map.zoom], px: MAP_PX };
    map.age_s += dt;
    let moved = map.sheet.as_ref().is_none_or(|s| s.view != view);
    if map.task.is_none() && (moved || (map.revision != store.revision && map.age_s > 2.0)) {
        (map.revision, map.age_s) = (store.revision, 0.0);
        let [lo, hi] = view.tiles();
        let tiles: Vec<Arc<WorldTile>> = if view.m_per_px <= TILES_UP_TO {
            (lo[1]..=hi[1]).flat_map(|y| (lo[0]..=hi[0]).map(move |x| [x, y])).filter_map(|t| store.world_tile(t).cloned()).collect()
        } else {
            Vec::new()
        };
        let (overview, chunks) = (store.overview.clone(), store.region_chunks());
        map.task = Some(AsyncComputeTaskPool::get().spawn(async move {
            next_frame().await;
            let mut pixels = minimap::overview(&view, overview.as_deref(), chunks.iter().map(|c| &**c));
            next_frame().await;
            minimap::lay_over(&mut pixels, &minimap::render(&view, tiles.iter().map(|t| &**t)));
            let mut markers = minimap::markers(&view, tiles.iter().map(|t| &**t));
            if view.m_per_px > 5.0 {
                markers.extend(DISTRICT_HUBS.iter().map(|h| Marker { kind: MarkerKind::Place, name: h.name.to_string(), pos: latlon_to_world_region(h.lat, h.lon) }));
                // Towns first: on a small scale the landmarks would hide them.
                markers.sort_by_key(|m| m.kind != MarkerKind::Place);
            }
            Sheet { view, pixels, markers }
        }));
    }

    map.paint_in_s -= dt;
    // While the map moves, the old sheet would jump: it only slides once the new one is there.
    if map.paint_in_s <= 0.0 || before != (map.center, map.zoom) {
        if let Some(s) = &map.sheet {
            map.paint_in_s = 0.5;
            let img = if map.layers[0] {
                paint_transport(&s.view, s.pixels.clone(), &ambient, &transit, ctrl.world_time_s)
            } else {
                s.pixels.clone()
            };
            let mut img = img;
            if map.layers[3] {
                if let Some(r) = &nav.route {
                    img = minimap::stroke(&s.view, img, &r.points, 4.0, ROUTE);
                }
                if let Some(to) = nav.to {
                    if let (Some(end), true) = (nav.route.as_ref().map_or(Some(here), |r| r.points.last().copied()), nav.route.as_ref().is_none_or(|r| !r.reaches())) {
                        img = minimap::stroke(&s.view, img, &[end, to], 1.5, ROUTE);
                    }
                    img = minimap::dot(&s.view, img, to, 6.0, [214, 40, 40]);
                }
            }
            let nose = [here[0] - f64::from(ex.yaw_rad.sin()) * s.view.m_per_px * 13.0, here[1] + f64::from(ex.yaw_rad.cos()) * s.view.m_per_px * 13.0];
            img = minimap::stroke(&s.view, img, &[here, nose], 3.0, [226, 52, 44]);
            img = minimap::dot(&s.view, img, here, 4.5, [226, 52, 44]);
            let shown_markers: Vec<Marker> = s
                .markers
                .iter()
                .filter(|m| match m.kind {
                    MarkerKind::Station => map.layers[0],
                    MarkerKind::Landmark => map.layers[1],
                    MarkerKind::Place => map.layers[2],
                })
                .cloned()
                .collect();
            face.draw(&s.view, img, &names(&s.view, &shown_markers));
        }
    }
}

/// Buses, metro, trains and high-speed trains where they are at this moment.
fn paint_transport(view: &MapView, mut img: Vec<u8>, ambient: &Ambient, transit: &LiveTransitSim, time_s: f64) -> Vec<u8> {
    let r = MAP_PX as f64 * 0.5 * view.m_per_px;
    let inside = |p: [f64; 2]| (p[0] - view.center[0]).abs() < r && (p[1] - view.center[1]).abs() < r;
    if view.m_per_px <= TILES_UP_TO {
        let street = ambient.vehicles().iter().filter(|v| v.kind == VehicleKind::CityBus).map(|v| v.position);
        for p in transit.0.buses.iter().map(|b| b.position).chain(street).filter(|p| inside(*p)) {
            img = minimap::dot(view, img, p, 2.8, [24, 130, 90]);
        }
    }
    let mut cars: Vec<TrainCar> = Vec::new();
    if let Some(rail) = ambient.rail() {
        rail.cars_near(view.center[0], view.center[1], r * 1.42, time_s, &mut cars);
    }
    for c in cars.iter().filter(|c| c.car == 0) {
        let (radius, color) = match c.kind {
            RailKind::HighSpeed => (3.4, [240, 120, 20]),
            RailKind::Metro => (2.8, [30, 100, 200]),
            _ => (2.8, [90, 60, 160]),
        };
        // The dense metro would cover the cities on a map of the whole island.
        if view.m_per_px < 60.0 || c.kind == RailKind::HighSpeed {
            img = minimap::dot(view, img, [c.pos[0], c.pos[1]], radius, color);
        }
    }
    img
}

/// Names with room around them, `(text, position)`.
fn names(view: &MapView, markers: &[Marker]) -> Vec<(String, [f32; 2])> {
    let mut out: Vec<(String, [f32; 2])> = Vec::new();
    for m in markers {
        let p = view.to_px(m.pos);
        let edge = MAP_PX as f32 - 90.0;
        let free = p[0] > 6.0 && p[0] < edge && (12.0..MAP_PX as f32 - 12.0).contains(&p[1]) && out.iter().all(|(_, q)| (p[0] - q[0]).abs() > 104.0 || (p[1] - q[1]).abs() > 22.0);
        if free && out.len() < LABELS {
            let sign = match m.kind {
                MarkerKind::Landmark => "★",
                MarkerKind::Station => "◆",
                MarkerKind::Place => "●",
            };
            out.push((format!("{sign}{}", m.name), p));
        }
    }
    out
}

/// Plans again when the network changed or the player left the way.
fn follow_route(time: Res<Time>, store: Res<WorldTileStore>, graph: Res<LiveRoadGraph>, ctrl: Res<VehicleControlState>, mut nav: ResMut<Navigator>, player: Query<(&Transform, &PlayerExplorer)>) {
    let Some(to) = nav.to else { return };
    let Some((tf, ex)) = player.iter().next() else { return };
    let nav = nav.bypass_change_detection();
    nav.age_s += time.delta_secs();
    if nav.age_s < 1.0 {
        return;
    }
    let body = body_position(tf, ex);
    let at = store.to_world(body.x, body.z);
    if (to[0] - at[0]).hypot(to[1] - at[1]) < 18.0 {
        info!("Destination reached");
        nav.go_to(None);
        return;
    }
    let astray = nav.route.as_ref().and_then(|r| r.progress(at)).is_none_or(|p| p.off_m > 35.0);
    // A route that ends at the edge of the loaded map grows with it.
    let grows = nav.route.as_ref().is_some_and(|r| !r.reaches()) && nav.age_s > 6.0;
    if nav.age_s == f32::MAX || (astray && nav.age_s > 2.0) || grows || graph.is_changed() {
        nav.age_s = 0.0;
        let near = f64::from(ex.floor_offset_m) < TILE_SIZE_M;
        nav.route = near.then(|| plan(&graph.0, at, to, ctrl.active_vehicle.is_some())).flatten();
    }
}

fn spawn_arrows(mut commands: Commands, mut materials: ResMut<Assets<StandardMaterial>>, mut meshes: ResMut<Assets<Mesh>>) {
    let mat = materials.add(StandardMaterial { base_color: Color::linear_rgb(0.06, 0.75, 1.6), unlit: true, cull_mode: None, ..default() });
    let mut m = MeshBuf::default();
    m.quad([Vec3::ZERO; 4], [1.0; 4]);
    commands.spawn((Mesh3d(meshes.add(m.build_plain())), MeshMaterial3d(mat), Transform::default(), Visibility::Hidden, NotShadowCaster, WorldAnchor { east: 0.0, north: 0.0, y: 0.0 }, Arrows));
}

/// Chevrons above the road, renewed twice per second.
fn draw_arrows(
    time: Res<Time>,
    mut age_s: Local<f32>,
    nav: Res<Navigator>,
    store: Res<WorldTileStore>,
    mut meshes: ResMut<Assets<Mesh>>,
    player: Query<(&Transform, &PlayerExplorer), Without<Arrows>>,
    mut arrows: Single<(&Mesh3d, &mut Transform, &mut Visibility, &mut WorldAnchor), With<Arrows>>,
) {
    let (mesh, at, vis, anchor) = &mut *arrows;
    *age_s += time.delta_secs();
    let way = nav.route.as_ref().zip(player.iter().next());
    let Some((route, (tf, ex))) = way else {
        vis.set_if_neq(Visibility::Hidden);
        return;
    };
    if *age_s < 0.5 {
        return;
    }
    *age_s = 0.0;
    let body = body_position(tf, ex);
    let here = store.to_world(body.x, body.z);
    let Some(p) = route.progress(here) else { return };
    let base = ex.foot_y;
    let mut m = MeshBuf::default();
    let mut hint = base;
    for (q, d) in along(&route.points, p.next, p.at, 180.0) {
        let l = store.to_local(q[0], q[1]);
        let y = store.surface(l.x, l.y, Some(hint));
        hint = y;
        let c = Vec3::new(l.x - body.x, y - base + 0.3, l.y - body.z);
        let (f, s) = (Vec3::new(d[0] as f32, 0.0, -d[1] as f32), Vec3::new(d[1] as f32, 0.0, d[0] as f32));
        for side in [s, -s] {
            m.quad([c + f * 1.0, c + f * 0.3, c - f * 0.7 + side * 0.95, c + side * 0.95], [1.0; 4]);
        }
    }
    if m.is_empty() {
        vis.set_if_neq(Visibility::Hidden);
        return;
    }
    if meshes.insert(mesh.0.id(), m.build_plain()).is_err() {
        return;
    }
    (anchor.east, anchor.north, anchor.y) = (here[0], here[1], base);
    **at = Transform::from_xyz(body.x, base, body.z);
    vis.set_if_neq(Visibility::Inherited);
}

const HELP: &str = "WASD／方向鍵移動地圖，滾輪或 Q/E 縮放，點擊或 Enter（畫面中心）設定目的地，G 直接前往，1-4 切換圖層（大眾運輸／地標／區域／導航），Backspace 取消導航，I 關閉";

#[cfg(not(target_arch = "wasm32"))]
mod face {
    use bevy::asset::RenderAssetUsages;
    use bevy::ecs::system::SystemParam;
    use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
    use tw_debug::hud::UiFont;

    use super::*;

    #[derive(Component)]
    pub struct Root;
    #[derive(Component)]
    pub struct Picture;
    #[derive(Component)]
    pub struct Label;

    fn image(data: Vec<u8>) -> Image {
        let size = Extent3d { width: MAP_PX as u32, height: MAP_PX as u32, depth_or_array_layers: 1 };
        Image::new(size, TextureDimension::D2, data, TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::RENDER_WORLD)
    }

    pub fn spawn(mut commands: Commands, mut images: ResMut<Assets<Image>>, font: Option<Res<UiFont>>) {
        let font = |size: f32| {
            let mut f = TextFont::from_font_size(size);
            if let Some(h) = &font {
                f.font = h.0.clone().into();
            }
            f
        };
        let side = Val::VMin(SHARE * 100.0);
        commands
            .spawn((
                Root,
                Node { position_type: PositionType::Absolute, width: Val::Percent(100.0), height: Val::Percent(100.0), align_items: AlignItems::Center, justify_content: JustifyContent::Center, ..default() },
                BackgroundColor(Color::srgba(0.03, 0.05, 0.08, 0.6)),
                GlobalZIndex(5),
                Visibility::Hidden,
            ))
            .with_children(|p| {
                p.spawn((Picture, ImageNode::new(images.add(image(vec![0; MAP_PX * MAP_PX * 4]))), Node { width: side, height: side, ..default() })).with_children(|p| {
                    let abs = || Node { position_type: PositionType::Absolute, ..default() };
                    for _ in 0..LABELS {
                        p.spawn((Label, Text::new(""), font(13.0), TextColor(Color::srgb(0.1, 0.12, 0.2)), BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.72)), abs(), Visibility::Hidden));
                    }
                    p.spawn((Text::new("＋"), font(18.0), TextColor(Color::srgb(0.1, 0.1, 0.1)), Node { left: Val::Percent(48.6), top: Val::Percent(48.2), ..abs() }));
                    p.spawn((Text::new(HELP), font(12.0), TextColor(Color::WHITE), BackgroundColor(Color::srgba(0.03, 0.05, 0.08, 0.75)), Node { left: Val::Px(0.0), bottom: Val::Px(0.0), ..abs() }));
                });
            });
    }

    #[derive(SystemParam)]
    pub struct Face<'w, 's> {
        images: ResMut<'w, Assets<Image>>,
        root: Query<'w, 's, &'static mut Visibility, (With<Root>, Without<Label>)>,
        picture: Query<'w, 's, &'static ImageNode, With<Picture>>,
        #[allow(clippy::type_complexity)]
        labels: Query<'w, 's, (&'static mut Text, &'static mut Node, &'static mut Visibility), (With<Label>, Without<Root>)>,
    }

    impl Face<'_, '_> {
        pub fn show(&mut self, on: bool) {
            for mut v in &mut self.root {
                *v = if on { Visibility::Visible } else { Visibility::Hidden };
            }
        }

        pub fn draw(&mut self, _: &MapView, pixels: Vec<u8>, names: &[(String, [f32; 2])]) {
            if let Some(node) = self.picture.iter().next() {
                let _ = self.images.insert(node.image.id(), image(pixels));
            }
            for (i, (mut text, mut node, mut vis)) in self.labels.iter_mut().enumerate() {
                let Some((name, p)) = names.get(i) else {
                    vis.set_if_neq(Visibility::Hidden);
                    continue;
                };
                if text.0 != *name {
                    text.0.clone_from(name);
                }
                let share = |v: f32| Val::Percent(v / MAP_PX as f32 * 100.0);
                (node.left, node.top) = (share(p[0] - 6.0), share(p[1] - 8.0));
                vis.set_if_neq(Visibility::Inherited);
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod face {
    use bevy::ecs::system::SystemParam;
    use wasm_bindgen::{Clamped, JsCast};
    use web_sys::{CanvasRenderingContext2d, Element, HtmlCanvasElement, ImageData};

    use super::*;

    #[derive(SystemParam)]
    pub struct Face<'s> {
        named: Local<'s, bool>,
    }

    fn element(id: &str) -> Option<Element> {
        web_sys::window()?.document()?.get_element_by_id(id)
    }

    impl Face<'_> {
        pub fn show(&mut self, on: bool) {
            if !std::mem::replace(&mut *self.named, true) {
                if let Some(e) = element("bigmap-help") {
                    e.set_text_content(Some(HELP));
                }
            }
            if let Some(e) = element("bigmap") {
                let _ = e.toggle_attribute_with_force("hidden", !on);
            }
        }

        pub fn draw(&mut self, view: &MapView, pixels: Vec<u8>, names: &[(String, [f32; 2])]) {
            let ctx = element("bigmap-canvas")
                .and_then(|e| e.dyn_into::<HtmlCanvasElement>().ok())
                .and_then(|c| c.get_context("2d").ok().flatten())
                .and_then(|c| c.dyn_into::<CanvasRenderingContext2d>().ok());
            let Some(ctx) = ctx else { return };
            let px = view.px as u32;
            let Ok(image) = ImageData::new_with_u8_clamped_array_and_sh(Clamped(&pixels), px, px) else { return };
            let _ = ctx.put_image_data(&image, 0.0, 0.0);
            ctx.set_font("13px 'PingFang TC','Noto Sans TC','Microsoft JhengHei',sans-serif");
            ctx.set_line_width(3.5);
            ctx.set_stroke_style_str("rgba(255,255,255,.92)");
            ctx.set_fill_style_str("#1c2230");
            for (name, p) in names {
                let (x, y) = (f64::from(p[0]) - 6.0, f64::from(p[1]) + 5.0);
                let _ = ctx.stroke_text(name, x, y);
                let _ = ctx.fill_text(name, x, y);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicks_hit_the_picture_in_any_window() {
        let w = Vec2::new(1000.0, 500.0);
        assert_eq!(on_picture(w * 0.5, w), Some(Vec2::splat(0.5)));
        assert!(on_picture(Vec2::new(100.0, 250.0), w).is_none());
        let corner = on_picture(Vec2::new(500.0 - 215.0 + 1.0, 250.0 - 215.0 + 1.0), w).unwrap();
        assert!(corner.max_element() < 0.01);
    }

    #[test]
    fn arrows_follow_the_corner() {
        let pts = [[0.0, 0.0], [20.0, 0.0], [20.0, 40.0]];
        let a = along(&pts, 1, [8.0, 0.0], 30.0);
        assert_eq!(a.len(), 6);
        assert_eq!(a[0], ([13.0, 0.0], [1.0, 0.0]));
        assert_eq!(a[5], ([20.0, 18.0], [0.0, 1.0]));
    }

    #[test]
    fn the_status_line_says_where_to_turn() {
        let mut nav = Navigator::default();
        assert!(nav.describe([0.0; 2], 0.0).is_none());
        nav.go_to(Some([500.0, 0.0]));
        // Facing north, the destination lies in the east.
        assert!(nav.describe([0.0; 2], 0.0).unwrap().contains("向右，剩餘 500 公尺"));
        nav.route = Some(Route { points: vec![[0.0, 0.0], [0.0, 100.0], [500.0, 100.0]], beyond_m: 900.0 });
        let text = nav.describe([0.0; 2], 0.0).unwrap();
        assert!(text.contains("直行，剩餘 1.5 公里") && text.contains("估計"), "{text}");
    }
}
