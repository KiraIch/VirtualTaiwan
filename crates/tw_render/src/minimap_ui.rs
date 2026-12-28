//! Corner map (`J` cycles zoom levels and off). The picture is drawn on a worker by [`tw_core::minimap`] and
//! only again after the player moved a good part of its margin; in between it just slides under the arrow.

use std::sync::Arc;

use bevy::prelude::*;
use bevy::tasks::{block_on, futures_lite::future, AsyncComputeTaskPool, Task};
use tw_core::minimap::{self, MapView, Marker};
use tw_core::world_tile::WorldTile;

use crate::camera_photo::{CameraViewMode, PhotoModeState};
use crate::cockpit;
use crate::frame_gate::next_frame;
use crate::vehicle_ctrl::VehicleControlState;
use crate::world_stream::{body_position, OriginSet, PlayerExplorer, WorldTileStore};

/// Meters per pixel of the zoom levels.
const ZOOM: [f64; 3] = [0.8, 1.8, 4.5];
/// Edge of the drawn picture and of its visible part.
const IMAGE_PX: usize = 300;
const SHOWN_PX: f32 = 200.0;
/// Pixels the player may move before the picture is drawn again.
const REDRAW_PX: f32 = 38.0;
const LABELS: usize = 5;
/// Leaves the line with the map credits free.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
const BOTTOM_PX: f32 = 30.0;

struct Picture {
    view: MapView,
    pixels: Vec<u8>,
    markers: Vec<Marker>,
}

#[derive(Resource)]
pub struct MiniMap {
    /// Index into [`ZOOM`]; `None` hides the map.
    pub zoom: Option<usize>,
    task: Option<Task<Picture>>,
    shown: Option<MapView>,
    revision: u64,
    age_s: f32,
}

pub struct MiniMapPlugin;

impl Plugin for MiniMapPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(MiniMap {
            zoom: Some(0),
            task: None,
            shown: None,
            revision: u64::MAX,
            age_s: 0.0,
        })
        .add_systems(Update, (update_map, clear_instruments).after(OriginSet));
        #[cfg(not(target_arch = "wasm32"))]
        app.add_systems(PostStartup, face::spawn);
    }
}

fn next_zoom(z: Option<usize>) -> Option<usize> {
    match z {
        None => Some(0),
        Some(i) if i + 1 < ZOOM.len() => Some(i + 1),
        Some(_) => None,
    }
}

/// The map must be drawn again: another zoom, the player left the middle, or new tiles arrived.
fn is_stale(shown: Option<&MapView>, zoom: f64, at: [f64; 2], new_tiles: bool, age_s: f32) -> bool {
    shown.is_none_or(|v| {
        let p = v.to_px(at);
        let half = v.px as f32 * 0.5;
        v.m_per_px != zoom || (p[0] - half).abs().max((p[1] - half).abs()) > REDRAW_PX || (new_tiles && age_s > 1.5)
    })
}

fn update_map(time: Res<Time>, keys: Res<ButtonInput<KeyCode>>, store: Res<WorldTileStore>, mut map: ResMut<MiniMap>, player: Single<(&Transform, &PlayerExplorer)>, mut face: face::Face) {
    let map = map.bypass_change_detection();
    if keys.just_pressed(KeyCode::KeyJ) {
        map.zoom = next_zoom(map.zoom);
        face.show(map.zoom.is_some());
    }
    let Some(zoom) = map.zoom else { return };
    let (tf, ex) = *player;
    let body = body_position(tf, ex);
    let at = store.to_world(body.x, body.z);
    map.age_s += time.delta_secs();
    if let Some(p) = map.task.as_mut().and_then(|t| block_on(future::poll_once(t))) {
        map.task = None;
        face.draw(&p.view, p.pixels, &p.markers);
        map.shown = Some(p.view);
    }
    if map.task.is_none() && is_stale(map.shown.as_ref(), ZOOM[zoom], at, map.revision != store.revision, map.age_s) {
        let view = MapView {
            center: at,
            m_per_px: ZOOM[zoom],
            px: IMAGE_PX,
        };
        let [lo, hi] = view.tiles();
        let tiles: Vec<Arc<WorldTile>> = (lo[1]..=hi[1]).flat_map(|y| (lo[0]..=hi[0]).map(move |x| [x, y])).filter_map(|t| store.world_tile(t).cloned()).collect();
        if !tiles.is_empty() {
            (map.revision, map.age_s) = (store.revision, 0.0);
            map.task = Some(AsyncComputeTaskPool::get().spawn(async move {
                next_frame().await;
                let pixels = minimap::render(&view, tiles.iter().map(|t| &**t));
                let markers = minimap::markers(&view, tiles.iter().map(|t| &**t));
                Picture { view, pixels, markers }
            }));
        }
    }
    if let Some(v) = &map.shown {
        let p = v.to_px(at);
        // Whole pixels keep the picture crisp and the layout untouched while standing still.
        face.place([(SHOWN_PX * 0.5 - p[0]).round(), (SHOWN_PX * 0.5 - p[1]).round()], ex.yaw_rad);
    }
}

/// Distance of the map from the lower edge. In a narrow window it would cover the instruments, which end at
/// about 0.22 window heights beside the middle and 0.28 above the lower edge: there it moves above them.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn bottom_px(window: Vec2, cockpit: bool) -> f32 {
    const RIGHT: f32 = 12.0;
    let left = window.x - RIGHT - SHOWN_PX - 4.0;
    if cockpit && left < window.x * 0.5 + window.y * 0.22 + 16.0 {
        (window.y * 0.28).max(BOTTOM_PX)
    } else {
        BOTTOM_PX
    }
}

fn clear_instruments(ctrl: Res<VehicleControlState>, view: Res<CameraViewMode>, photo: Res<PhotoModeState>, windows: Query<&Window>, mut last: Local<Option<(bool, Vec2)>>, mut face: face::Face) {
    let Some(size) = windows.iter().next().map(Window::size) else { return };
    let now = (cockpit::is_shown(&ctrl, *view, &photo), size);
    if last.replace(now) != Some(now) {
        face.make_room(now.0, now.1);
    }
}

/// Names to print: those with room around them.
fn labels<'a>(view: &MapView, markers: &'a [Marker]) -> Vec<(&'a Marker, [f32; 2])> {
    let mut out: Vec<(&Marker, [f32; 2])> = Vec::new();
    for m in markers {
        let p = view.to_px(m.pos);
        let free = out.iter().all(|(_, q)| (p[0] - q[0]).abs() > 84.0 || (p[1] - q[1]).abs() > 17.0);
        if free && out.len() < LABELS {
            out.push((m, p));
        }
    }
    out
}

#[cfg(not(target_arch = "wasm32"))]
mod face {
    use bevy::asset::RenderAssetUsages;
    use bevy::ecs::system::SystemParam;
    use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
    use tw_core::minimap::MarkerKind;
    use tw_debug::hud::UiFont;

    use super::*;

    #[derive(Component)]
    pub struct Frame;
    #[derive(Component)]
    pub struct Sheet;
    #[derive(Component)]
    pub struct Arrow;
    #[derive(Component)]
    pub struct Label;

    fn picture(px: usize, data: Vec<u8>) -> Image {
        let size = Extent3d {
            width: px as u32,
            height: px as u32,
            depth_or_array_layers: 1,
        };
        Image::new(size, TextureDimension::D2, data, TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::RENDER_WORLD)
    }

    /// Player arrow pointing north.
    fn arrow() -> Image {
        const N: usize = 44;
        let mut d = vec![0u8; N * N * 4];
        for y in 0..N {
            for x in 0..N {
                let (u, v) = ((x as f32 + 0.5) / N as f32 * 2.0 - 1.0, 1.0 - (y as f32 + 0.5) / N as f32 * 2.0);
                // Kite with a notch at the rear.
                let inside = |k: f32| u.abs() < (0.92 * k - v) * 0.42 && v > -0.75 * k + (0.62 - u.abs()) * 0.5 - (1.0 - k) * 0.4;
                let c = if inside(0.78) { [226, 52, 44, 255] } else if inside(1.0) { [255, 255, 255, 255] } else { [0, 0, 0, 0] };
                d[(y * N + x) * 4..][..4].copy_from_slice(&c);
            }
        }
        picture(N, d)
    }

    pub fn spawn(mut commands: Commands, mut images: ResMut<Assets<Image>>, font: Option<Res<UiFont>>) {
        let font = |size: f32| {
            let mut f = TextFont::from_font_size(size);
            if let Some(h) = &font {
                f.font = h.0.clone().into();
            }
            f
        };
        let abs = |left: f32, top: f32, size: f32| Node {
            position_type: PositionType::Absolute,
            left: Val::Px(left),
            top: Val::Px(top),
            width: Val::Px(size),
            height: Val::Px(size),
            ..default()
        };
        let blank = images.add(picture(IMAGE_PX, vec![0; IMAGE_PX * IMAGE_PX * 4]));
        let arrow = images.add(arrow());
        commands
            .spawn((
                Frame,
                Node {
                    position_type: PositionType::Absolute,
                    right: Val::Px(12.0),
                    bottom: Val::Px(BOTTOM_PX),
                    width: Val::Px(SHOWN_PX + 4.0),
                    height: Val::Px(SHOWN_PX + 4.0),
                    border: UiRect::all(Val::Px(2.0)),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BorderColor::all(Color::srgba(0.95, 0.96, 0.98, 0.85)),
                BackgroundColor(Color::srgba(0.60, 0.64, 0.66, 0.85)),
            ))
            .with_children(|p| {
                p.spawn((Sheet, ImageNode::new(blank), abs(0.0, 0.0, IMAGE_PX as f32))).with_children(|p| {
                    for _ in 0..LABELS {
                        p.spawn((Label, Text::new(""), font(11.0), TextColor(Color::srgb(0.10, 0.12, 0.20)), BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.72)), abs(0.0, 0.0, 0.0), Visibility::Hidden));
                    }
                });
                p.spawn((Arrow, ImageNode::new(arrow), abs(SHOWN_PX * 0.5 - 11.0, SHOWN_PX * 0.5 - 11.0, 22.0), UiTransform::default()));
                p.spawn((
                    Text::new("北"),
                    font(12.0),
                    TextColor(Color::srgb(0.75, 0.12, 0.10)),
                    BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.72)),
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(SHOWN_PX * 0.5 - 6.0),
                        top: Val::Px(2.0),
                        ..default()
                    },
                ));
            });
    }

    type FrameQuery<'w, 's> = Query<'w, 's, (&'static mut Visibility, &'static mut Node), (With<Frame>, Without<Label>, Without<Sheet>)>;
    type SheetQuery<'w, 's> = Query<'w, 's, (&'static ImageNode, &'static mut Node), (With<Sheet>, Without<Label>)>;
    type LabelQuery<'w, 's> = Query<'w, 's, (&'static mut Text, &'static mut Node, &'static mut Visibility), (With<Label>, Without<Frame>)>;

    #[derive(SystemParam)]
    pub struct Face<'w, 's> {
        images: ResMut<'w, Assets<Image>>,
        frame: FrameQuery<'w, 's>,
        sheet: SheetQuery<'w, 's>,
        arrow: Query<'w, 's, &'static mut UiTransform, With<Arrow>>,
        labels: LabelQuery<'w, 's>,
    }

    impl Face<'_, '_> {
        pub fn show(&mut self, on: bool) {
            for (mut v, _) in &mut self.frame {
                *v = if on { Visibility::Inherited } else { Visibility::Hidden };
            }
        }

        pub fn make_room(&mut self, cockpit: bool, window: Vec2) {
            for (_, mut node) in &mut self.frame {
                node.bottom = Val::Px(bottom_px(window, cockpit));
            }
        }

        pub fn draw(&mut self, view: &MapView, pixels: Vec<u8>, markers: &[Marker]) {
            for (node, _) in &self.sheet {
                // Replacing the asset keeps its handle, so nothing else has to be prepared again.
                let _ = self.images.insert(node.image.id(), picture(view.px, pixels.clone()));
            }
            let names = labels(view, markers);
            for (i, (mut text, mut node, mut vis)) in self.labels.iter_mut().enumerate() {
                let Some((m, p)) = names.get(i) else {
                    vis.set_if_neq(Visibility::Hidden);
                    continue;
                };
                let sign = match m.kind {
                    MarkerKind::Landmark => "★",
                    MarkerKind::Station => "◆",
                    MarkerKind::Place => "●",
                };
                text.0 = format!("{sign}{}", m.name);
                (node.left, node.top) = (Val::Px(p[0] - 6.0), Val::Px(p[1] - 8.0));
                (node.width, node.height) = (Val::Auto, Val::Auto);
                vis.set_if_neq(Visibility::Inherited);
            }
        }

        pub fn place(&mut self, offset: [f32; 2], yaw: f32) {
            for (_, mut node) in &mut self.sheet {
                let (left, top) = (Val::Px(offset[0]), Val::Px(offset[1]));
                if node.left != left || node.top != top {
                    (node.left, node.top) = (left, top);
                }
            }
            for mut tf in &mut self.arrow {
                // Screen rotation is clockwise, yaw counter-clockwise.
                let want = Rot2::radians(-yaw);
                if tf.rotation.angle_to(want).abs() > 0.01 {
                    tf.rotation = want;
                }
            }
        }
    }
}

/// The page draws the map on a 2D canvas; the browser supplies the fonts.
#[cfg(target_arch = "wasm32")]
mod face {
    use bevy::ecs::system::SystemParam;
    use tw_core::minimap::MarkerKind;
    use wasm_bindgen::{Clamped, JsCast};
    use web_sys::{CanvasRenderingContext2d, Document, HtmlCanvasElement, ImageData};

    use super::*;

    #[derive(SystemParam)]
    pub struct Face<'s> {
        last: Local<'s, ([f32; 2], f32)>,
    }

    fn doc() -> Option<Document> {
        web_sys::window()?.document()
    }

    fn style(id: &str, value: &str) {
        if let Some(e) = doc().and_then(|d| d.get_element_by_id(id)) {
            let _ = e.set_attribute("style", value);
        }
    }

    impl Face<'_> {
        pub fn show(&mut self, on: bool) {
            if let Some(e) = doc().and_then(|d| d.get_element_by_id("minimap")) {
                let _ = e.toggle_attribute_with_force("hidden", !on);
            }
        }

        /// The style sheet compares the window size like [`bottom_px`].
        pub fn make_room(&mut self, cockpit: bool, _: Vec2) {
            if let Some(e) = doc().and_then(|d| d.get_element_by_id("minimap")) {
                let _ = e.set_attribute("class", if cockpit { "cockpit" } else { "" });
            }
        }

        pub fn draw(&mut self, view: &MapView, pixels: Vec<u8>, markers: &[Marker]) {
            let ctx = doc()
                .and_then(|d| d.get_element_by_id("minimap-canvas"))
                .and_then(|e| e.dyn_into::<HtmlCanvasElement>().ok())
                .and_then(|c| c.get_context("2d").ok().flatten())
                .and_then(|c| c.dyn_into::<CanvasRenderingContext2d>().ok());
            let Some(ctx) = ctx else { return };
            let px = view.px as u32;
            let Ok(image) = ImageData::new_with_u8_clamped_array_and_sh(Clamped(&pixels), px, px) else { return };
            let _ = ctx.put_image_data(&image, 0.0, 0.0);
            ctx.set_font("11px 'PingFang TC','Noto Sans TC','Microsoft JhengHei',sans-serif");
            ctx.set_line_width(3.0);
            ctx.set_stroke_style_str("rgba(255,255,255,.9)");
            for (m, p) in labels(view, markers) {
                let (sign, color) = match m.kind {
                    MarkerKind::Landmark => ("★", "#a4231a"),
                    MarkerKind::Station => ("◆", "#1b4f9c"),
                    MarkerKind::Place => ("●", "#3c4a34"),
                };
                let text = format!("{sign}{}", m.name);
                let (x, y) = (f64::from(p[0]) - 5.0, f64::from(p[1]) + 4.0);
                ctx.set_fill_style_str(color);
                let _ = ctx.stroke_text(&text, x, y);
                let _ = ctx.fill_text(&text, x, y);
            }
            self.show(true);
        }

        pub fn place(&mut self, offset: [f32; 2], yaw: f32) {
            if self.last.0 == offset && (self.last.1 - yaw).abs() < 0.01 {
                return;
            }
            *self.last = (offset, yaw);
            style("minimap-canvas", &format!("transform:translate({}px,{}px)", offset[0], offset[1]));
            style("minimap-arrow", &format!("transform:rotate({:.3}rad)", -yaw));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_map_is_only_redrawn_after_a_real_move() {
        let v = MapView { center: [1000.0, 2000.0], m_per_px: 0.8, px: IMAGE_PX };
        assert!(is_stale(None, 0.8, v.center, false, 0.0));
        assert!(!is_stale(Some(&v), 0.8, [1010.0, 1990.0], false, 99.0));
        assert!(is_stale(Some(&v), 0.8, [1035.0, 2000.0], false, 0.0));
        assert!(is_stale(Some(&v), 1.8, v.center, false, 0.0));
        assert!(!is_stale(Some(&v), 0.8, v.center, true, 0.5) && is_stale(Some(&v), 0.8, v.center, true, 2.0));
        // The picture still covers the visible part when it is redrawn.
        assert!(SHOWN_PX * 0.5 + REDRAW_PX < IMAGE_PX as f32 * 0.5);
    }

    #[test]
    fn the_map_leaves_the_instruments_of_a_narrow_window_free() {
        assert_eq!(bottom_px(Vec2::new(1280.0, 720.0), true), BOTTOM_PX);
        assert_eq!(bottom_px(Vec2::new(700.0, 720.0), false), BOTTOM_PX);
        let raised = bottom_px(Vec2::new(700.0, 720.0), true);
        assert!(raised > 720.0 * 0.27 && raised + SHOWN_PX < 720.0);
    }

    #[test]
    fn the_key_cycles_through_all_levels_and_off() {
        let mut z = Some(0);
        let mut seen = vec![z];
        while seen.len() < 5 {
            z = next_zoom(z);
            seen.push(z);
        }
        assert_eq!(seen, [Some(0), Some(1), Some(2), None, Some(0)]);
    }
}
