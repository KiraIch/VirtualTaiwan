//! Composition lines and film grain above the picture of the photo mode.

use bevy::prelude::*;

use crate::camera_photo::PhotoModeState;

pub struct PhotoOverlayPlugin;

impl Plugin for PhotoOverlayPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PostUpdate, face::sync);
        #[cfg(not(target_arch = "wasm32"))]
        app.add_systems(PostStartup, face::spawn);
    }
}

/// Film shows about this many different frames per second.
const GRAIN_HZ: f32 = 14.0;
const GRAIN_PX: usize = 512;

/// Neutral noise with a bell-shaped spread.
fn grain(seed: u32) -> Vec<u8> {
    let mut s = seed | 1;
    let mut next = || {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        s >> 24
    };
    (0..GRAIN_PX * GRAIN_PX).flat_map(|_| [((next() + next() + next()) / 3) as u8; 3].into_iter().chain([255])).collect()
}

#[cfg(not(target_arch = "wasm32"))]
mod face {
    use bevy::asset::RenderAssetUsages;
    use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};

    use super::*;

    /// Index of the line; two vertical ones, then two horizontal ones.
    #[derive(Component)]
    pub struct Line(usize);
    #[derive(Component)]
    pub struct Grain;

    pub fn spawn(mut commands: Commands, mut images: ResMut<Assets<Image>>) {
        let full = || Node { position_type: PositionType::Absolute, width: Val::Percent(100.0), height: Val::Percent(100.0), ..default() };
        // Without blend modes the noise darkens or brightens through its transparency.
        let mut data = grain(0x5EED);
        for p in data.as_chunks_mut::<4>().0 {
            let d = f32::from(p[0]) - 127.0;
            let v = if d > 0.0 { 255 } else { 0 };
            *p = [v, v, v, (d.abs() * 0.34) as u8];
        }
        let size = Extent3d { width: GRAIN_PX as u32, height: GRAIN_PX as u32, depth_or_array_layers: 1 };
        let noise = images.add(Image::new(size, TextureDimension::D2, data, TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::RENDER_WORLD));
        commands.spawn((Grain, full(), ImageNode { image: noise, image_mode: NodeImageMode::Tiled { tile_x: true, tile_y: true, stretch_value: 1.0 }, ..default() }, GlobalZIndex(-2), Visibility::Hidden));
        for i in 0..4 {
            let mut n = full();
            if i < 2 {
                n.width = Val::Px(1.0);
            } else {
                n.height = Val::Px(1.0);
            }
            commands.spawn((Line(i), n, BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.5)), GlobalZIndex(-1), Visibility::Hidden));
        }
    }

    pub fn sync(time: Res<Time<Real>>, photo: Res<PhotoModeState>, mut lines: Query<(&Line, &mut Node, &mut Visibility), Without<Grain>>, mut grain: Query<(&mut ImageNode, &mut Visibility), With<Grain>>) {
        for (mut img, mut vis) in &mut grain {
            let on = photo.active && photo.grain;
            vis.set_if_neq(if on { Visibility::Visible } else { Visibility::Hidden });
            if on {
                // Mirrored in turn, one picture looks like four.
                let k = (time.elapsed_secs() * GRAIN_HZ) as u32;
                (img.flip_x, img.flip_y) = (k & 1 == 1, k & 2 == 2);
            }
        }
        if !photo.is_changed() {
            return;
        }
        let at = photo.guide.lines().filter(|_| photo.active);
        for (l, mut node, mut vis) in &mut lines {
            vis.set_if_neq(if at.is_some() { Visibility::Visible } else { Visibility::Hidden });
            let Some(at) = at else { continue };
            if l.0 < 2 {
                node.left = Val::Percent(at[l.0] * 100.0);
            } else {
                node.top = Val::Percent(at[l.0 - 2] * 100.0);
            }
        }
    }
}

/// The page draws lines and noise above the canvas.
#[cfg(target_arch = "wasm32")]
mod face {
    use wasm_bindgen::{Clamped, JsCast};
    use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, ImageData};

    use super::*;

    pub fn sync(time: Res<Time<Real>>, photo: Res<PhotoModeState>, mut drawn: Local<bool>, mut turn: Local<u32>) {
        let Some(doc) = web_sys::window().and_then(|w| w.document()) else { return };
        let on = photo.active && photo.grain;
        if on {
            let canvas = || doc.get_element_by_id("grain");
            if !std::mem::replace(&mut *drawn, true) {
                let ctx = canvas()
                    .and_then(|e| e.dyn_into::<HtmlCanvasElement>().ok())
                    .and_then(|c| c.get_context("2d").ok().flatten())
                    .and_then(|c| c.dyn_into::<CanvasRenderingContext2d>().ok());
                let px = GRAIN_PX as u32;
                if let (Some(ctx), Ok(img)) = (ctx, ImageData::new_with_u8_clamped_array_and_sh(Clamped(&grain(0x5EED)), px, px)) {
                    let _ = ctx.put_image_data(&img, 0.0, 0.0);
                }
            }
            let k = (time.elapsed_secs() * GRAIN_HZ) as u32;
            if std::mem::replace(&mut *turn, k) != k {
                if let Some(e) = canvas() {
                    let sign = |b: u32| if k & b == b { -1 } else { 1 };
                    let _ = e.set_attribute("style", &format!("transform:scale({},{})", sign(1), sign(2)));
                }
            }
        }
        if !photo.is_changed() {
            return;
        }
        let Some(e) = doc.get_element_by_id("photo-overlay") else { return };
        let _ = e.toggle_attribute_with_force("data-grain", on);
        let at = photo.guide.lines().filter(|_| photo.active);
        let _ = e.toggle_attribute_with_force("data-guide", at.is_some());
        if let Some(at) = at {
            let children = e.children();
            for i in 0..4u32 {
                let share = at[i as usize % 2] * 100.0;
                let style = if i < 2 { format!("left:{share:.2}%;top:0;width:1px;height:100%") } else { format!("top:{share:.2}%;left:0;height:1px;width:100%") };
                if let Some(l) = children.item(i) {
                    let _ = l.set_attribute("style", &style);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grain_is_neutral() {
        let g = grain(7);
        assert_eq!(g.len(), GRAIN_PX * GRAIN_PX * 4);
        let mean = g.iter().step_by(4).map(|v| f64::from(*v)).sum::<f64>() / (GRAIN_PX * GRAIN_PX) as f64;
        assert!((mean - 127.0).abs() < 2.0, "{mean}");
    }
}
