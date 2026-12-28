//! Rasterizes the readable signs of a tile into one texture atlas.
//!
//! No CJK font ships with the project. Native builds read an installed system font; web builds let the browser draw the text on a canvas.

use bevy::prelude::*;
use tw_core::map_chunk::ShopKind;
use tw_core::street_layout::{SignKind, SignText};

use crate::mesh_kit::{rgb, MeshBuf};
use crate::textures::image_with_mips;

struct Cell {
    sign: usize,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

/// Board and text colors.
fn colors(s: &SignText) -> ([u8; 3], [u8; 3]) {
    const WHITE: [u8; 3] = [250, 250, 246];
    match s.kind {
        SignKind::StreetName => ([12, 104, 72], WHITE),
        SignKind::Gantry => ([10, 96, 66], WHITE),
        SignKind::Plate => ([44, 52, 62], WHITE),
        SignKind::ShopFascia | SignKind::ShopVertical => match s.shop.unwrap_or(ShopKind::Other) {
            ShopKind::Convenience => ([236, 240, 236], [20, 120, 70]),
            ShopKind::BubbleTea => ([244, 226, 190], [120, 62, 30]),
            ShopKind::Restaurant => ([184, 28, 24], [255, 232, 130]),
            ShopKind::Cafe => ([58, 42, 32], [240, 224, 196]),
            ShopKind::Breakfast => ([250, 206, 60], [150, 30, 20]),
            ShopKind::Bakery => ([238, 214, 170], [110, 60, 24]),
            ShopKind::Supermarket => ([22, 116, 60], WHITE),
            ShopKind::Pharmacy => ([245, 246, 244], [10, 128, 92]),
            ShopKind::Clinic => ([244, 246, 248], [24, 84, 160]),
            ShopKind::Bank => ([16, 70, 120], WHITE),
            ShopKind::Clothes => ([36, 34, 38], [244, 210, 216]),
            ShopKind::Electronics => ([20, 80, 170], [255, 240, 90]),
            ShopKind::Optician => ([32, 60, 130], WHITE),
            ShopKind::HairSalon => ([120, 40, 110], WHITE),
            ShopKind::ScooterRepair => ([240, 190, 20], [30, 30, 34]),
            ShopKind::Hardware => ([236, 120, 26], WHITE),
            ShopKind::Books => ([238, 236, 226], [40, 50, 120]),
            ShopKind::BetelNut => ([24, 150, 70], [255, 236, 80]),
            ShopKind::Hotel => ([90, 30, 40], [250, 220, 150]),
            ShopKind::School => ([250, 246, 232], [190, 40, 40]),
            ShopKind::Temple => ([150, 24, 20], [250, 206, 80]),
            ShopKind::Fuel => ([240, 240, 240], [200, 40, 30]),
            ShopKind::Post => ([12, 110, 70], WHITE),
            ShopKind::Other => ([232, 232, 226], [40, 44, 56]),
        },
    }
}

/// Text placements: `(text, x, baseline-free top, width, height, vertical)`.
type Line<'a> = (&'a str, f32, f32, f32, f32, bool);

fn layout<'a>(s: &'a SignText, c: &Cell) -> Vec<Line<'a>> {
    let (x, y, w, h) = (c.x as f32, c.y as f32, c.w as f32, c.h as f32);
    if s.kind == SignKind::ShopVertical {
        return vec![(&s.zh, x + w * 0.1, y + h * 0.03, w * 0.8, h * 0.94, true)];
    }
    let (mut x0, mut w0) = (x + w * 0.04, w * 0.92);
    let mut out = Vec::new();
    if let (Some(r), SignKind::Gantry) = (&s.route, s.kind) {
        out.push((r.as_str(), x + w * 0.05, y + h * 0.36, w * 0.17, h * 0.28, false));
        x0 = x + w * 0.26;
        w0 = w * 0.70;
    }
    match &s.en {
        Some(en) => {
            out.push((&s.zh, x0, y + h * 0.08, w0, h * 0.56, false));
            out.push((en, x0, y + h * 0.68, w0, h * 0.25, false));
        }
        None => out.push((&s.zh, x0, y + h * 0.12, w0, h * 0.76, false)),
    }
    out
}

/// Stable number of a sign; multiples of seven are old ones that sag and flicker.
pub fn age_code(s: &SignText) -> u32 {
    s.zh.bytes().fold(s.pos[0].to_bits(), |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)))
}

/// Builds the atlas image and the lit sign faces. Returns `None` when there is nothing to draw.
pub fn build(signs: &[SignText], size: u32, to_local: impl Fn([f32; 3]) -> Vec3, boards: &mut MeshBuf) -> Option<(Image, MeshBuf)> {
    // Shelf packing, tallest first. Resolution follows the physical size of the sign.
    let mut cells: Vec<Cell> = signs
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let px = match s.kind {
                SignKind::StreetName => 120.0,
                SignKind::Gantry => 46.0,
                SignKind::Plate => 64.0,
                _ => 46.0,
            } * size as f32
                / 1024.0;
            Cell {
                sign: i,
                x: 0,
                y: 0,
                w: ((s.size[0] * px) as u32).clamp(16, 340),
                h: ((s.size[1] * px) as u32).clamp(12, 260),
            }
        })
        .collect();
    cells.sort_by_key(|c| (std::cmp::Reverse(c.h), c.sign));
    let (mut x, mut y, mut shelf) = (2u32, 2u32, 0u32);
    cells.retain_mut(|c| {
        if x + c.w + 2 > size {
            x = 2;
            y += shelf + 2;
            shelf = 0;
        }
        if y + c.h + 2 > size {
            return false;
        }
        (c.x, c.y) = (x, y);
        x += c.w + 2;
        shelf = shelf.max(c.h);
        true
    });
    if cells.is_empty() {
        return None;
    }
    let height = (y + shelf + 2).next_power_of_two().min(size);
    let mut px = vec![0u8; (size * height * 4) as usize];
    for c in &cells {
        let (bg, fg) = colors(&signs[c.sign]);
        for yy in c.y..c.y + c.h {
            for xx in c.x..c.x + c.w {
                let i = ((yy * size + xx) * 4) as usize;
                let edge = signs[c.sign].kind != SignKind::ShopFascia
                    && (yy < c.y + 2 || yy >= c.y + c.h - 2 || xx < c.x + 2 || xx >= c.x + c.w - 2);
                let k = if edge { fg } else { bg };
                px[i..i + 4].copy_from_slice(&[k[0], k[1], k[2], 255]);
            }
        }
    }
    let jobs: Vec<(Line, [u8; 3])> = cells
        .iter()
        .flat_map(|c| {
            let fg = colors(&signs[c.sign]).1;
            layout(&signs[c.sign], c).into_iter().map(move |l| (l, fg))
        })
        .collect();
    text::draw(&mut px, size, height, &jobs);

    let mut faces = MeshBuf::default();
    let board = rgb([92, 96, 98]);
    for c in &cells {
        let s = &signs[c.sign];
        let p = to_local(s.pos);
        let n = Vec3::new(s.dir[0], 0.0, -s.dir[1]);
        let right = Vec3::Y.cross(n);
        // Some old projecting signs have sagged a little on their brackets.
        let code = age_code(s);
        let sag = if s.kind == SignKind::ShopVertical && code.is_multiple_of(7) { 0.035 } else { 0.0 };
        let (hw, hh) = ((right + Vec3::Y * sag) * s.size[0] * 0.5, (Vec3::Y - right * sag) * s.size[1] * 0.5);
        let (u0, u1) = (c.x as f32 / size as f32, (c.x + c.w) as f32 / size as f32);
        let (v0, v1) = (c.y as f32 / height as f32, (c.y + c.h) as f32 / height as f32);
        let uv = [[u0, v1], [u1, v1], [u1, v0], [u0, v0]];
        let two_sided = matches!(s.kind, SignKind::ShopVertical | SignKind::StreetName);
        let t = match s.kind {
            SignKind::ShopVertical => 0.12,
            SignKind::Gantry => 0.1,
            _ => 0.03,
        };
        for f in if two_sided { &[1.0f32, -1.0][..] } else { &[1.0][..] } {
            let o = p + n * t * *f;
            let r = hw * *f;
            let i = faces.pos.len() as u32;
            for (q, uv) in [o - r - hh, o + r - hh, o + r + hh, o - r + hh].into_iter().zip(uv) {
                faces.vertex(q, n * *f, uv, [1.0; 4]);
            }
            faces.idx.extend_from_slice(&[i, i + 1, i + 2, i, i + 2, i + 3]);
        }
        let yaw = n.x.atan2(n.z);
        match s.kind {
            SignKind::StreetName => boards.block(Vec3::new(p.x, p.y - 3.4, p.z), Vec3::new(0.08, 3.7, 0.08), 0.0, 1.0, board),
            SignKind::Gantry => {
                boards.block(p - hh - n * 0.04, Vec3::new(s.size[0] * 1.02, s.size[1] * 1.02, 0.12), yaw, 1.0, board);
                let reach = right * (s.size[0] * 0.5 + 1.2);
                for f in [-1.0f32, 1.0] {
                    let q = p + reach * f - n * 0.3;
                    boards.block(Vec3::new(q.x, p.y - 6.7, q.z), Vec3::new(0.3, 8.0, 0.3), yaw, 1.0, board);
                }
                boards.block(p - n * 0.3 + Vec3::Y * 0.4, Vec3::new(s.size[0] + 2.8, 0.3, 0.3), yaw, 1.0, board);
            }
            SignKind::Plate => {}
            SignKind::ShopVertical => {
                boards.block(p - hh, Vec3::new(s.size[0] * 1.02, s.size[1] * 1.02, t * 1.9), yaw, 1.0, board);
                // Angle-iron brackets reach back to the wall, 0.75 m from the middle of the sign.
                let wall = -Vec3::new(s.dir[1], 0.0, s.dir[0]);
                for y in [s.size[1] * 0.5 + 0.03, -s.size[1] * 0.5 - 0.05] {
                    let (a, b) = (p + wall * 0.74 + Vec3::Y * y, p - wall * 0.42 + Vec3::Y * y);
                    let (d, w) = (Vec3::Y * 0.05, n * 0.03);
                    boards.quad([a + w, b + w, b + w + d, a + w + d], board);
                    boards.quad([b - w, a - w, a - w + d, b - w + d], board);
                }
                // Stay from the outer end up to the wall.
                let (a, b) = (p + wall * 0.74 + Vec3::Y * (s.size[1] * 0.5 + 0.6), p - wall * 0.36 + Vec3::Y * (s.size[1] * 0.5 + 0.06));
                let (d, w) = (Vec3::Y * 0.035, n * 0.02);
                boards.quad([a + w, b + w, b + w + d, a + w + d], board);
                boards.quad([b - w, a - w, a - w + d, b - w + d], board);
            }
            _ => boards.block(p - hh - n * if two_sided { 0.0 } else { 0.06 }, Vec3::new(s.size[0] * 1.02, s.size[1] * 1.02, if two_sided { t * 1.9 } else { 0.1 }), yaw, 1.0, board),
        }
    }
    Some((image_with_mips(px, size, height, true, false), faces))
}

#[cfg(not(target_arch = "wasm32"))]
pub mod text {
    use super::Line;
    use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
    use std::sync::OnceLock;

    fn font() -> Option<&'static FontVec> {
        static FONT: OnceLock<Option<FontVec>> = OnceLock::new();
        FONT.get_or_init(|| tw_debug::hud::system_font_bytes().and_then(|b| FontVec::try_from_vec_and_index(b, 0).ok())).as_ref()
    }

    pub fn draw(px: &mut [u8], width: u32, height: u32, jobs: &[(Line, [u8; 3])]) {
        let Some(font) = font() else { return };
        for ((text, x, y, w, h, vertical), color) in jobs {
            let n = text.chars().count().max(1) as f32;
            let mut plot = |ch: char, scale: PxScale, gx: f32, gy: f32| {
                let glyph = font.glyph_id(ch).with_scale_and_position(scale, ab_glyph::point(gx, gy));
                if let Some(o) = font.outline_glyph(glyph) {
                    let b = o.px_bounds();
                    o.draw(|dx, dy, a| {
                        let (ix, iy) = (b.min.x as i32 + dx as i32, b.min.y as i32 + dy as i32);
                        if ix >= 0 && iy >= 0 && (ix as u32) < width && (iy as u32) < height {
                            let i = ((iy as u32 * width + ix as u32) * 4) as usize;
                            for c in 0..3 {
                                px[i + c] = (f32::from(px[i + c]) * (1.0 - a) + f32::from(color[c]) * a) as u8;
                            }
                        }
                    });
                }
            };
            if *vertical {
                let step = (h / n).min(*w * 1.15);
                let s = PxScale::from(step.min(*w) * 0.98);
                let f = font.as_scaled(s);
                let top = y + (h - step * n) * 0.5;
                for (k, ch) in text.chars().enumerate() {
                    let adv = f.h_advance(font.glyph_id(ch));
                    plot(ch, s, x + (w - adv) * 0.5, top + step * k as f32 + (step + f.ascent() + f.descent()) * 0.5);
                }
            } else {
                let unit: f32 = {
                    let f = font.as_scaled(PxScale::from(100.0));
                    text.chars().map(|c| f.h_advance(font.glyph_id(c))).sum::<f32>() / 100.0
                };
                let size = h.min(w / unit.max(0.01));
                let s = PxScale::from(size);
                let f = font.as_scaled(s);
                let mut gx = x + (w - unit * size) * 0.5;
                let base = y + (h + f.ascent() + f.descent()) * 0.5;
                for ch in text.chars() {
                    plot(ch, s, gx, base);
                    gx += f.h_advance(font.glyph_id(ch));
                }
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub mod text {
    use super::Line;
    use wasm_bindgen::JsCast;

    /// Let the browser rasterize with whatever CJK font the visitor has.
    pub fn draw(px: &mut [u8], width: u32, height: u32, jobs: &[(Line, [u8; 3])]) {
        let Some(ctx) = context(width, height) else { return };
        let Ok(img) = web_sys::ImageData::new_with_u8_clamped_array_and_sh(wasm_bindgen::Clamped(px), width, height) else {
            return;
        };
        if ctx.put_image_data(&img, 0.0, 0.0).is_err() {
            return;
        }
        ctx.set_text_align("center");
        ctx.set_text_baseline("middle");
        for ((text, x, y, w, h, vertical), c) in jobs {
            let (x, y, w, h) = (f64::from(*x), f64::from(*y), f64::from(*w), f64::from(*h));
            ctx.set_fill_style_str(&format!("rgb({},{},{})", c[0], c[1], c[2]));
            let n = text.chars().count().max(1) as f64;
            if *vertical {
                let step = (h / n).min(w * 1.15);
                ctx.set_font(&format!("bold {:.0}px sans-serif", step.min(w) * 0.95));
                let top = y + (h - step * n) * 0.5;
                for (k, ch) in text.chars().enumerate() {
                    let _ = ctx.fill_text(&ch.to_string(), x + w * 0.5, top + step * (k as f64 + 0.5));
                }
            } else {
                ctx.set_font(&format!("bold {:.0}px sans-serif", h * 0.92));
                let _ = ctx.fill_text_with_max_width(text, x + w * 0.5, y + h * 0.52, w);
            }
        }
        if let Ok(out) = ctx.get_image_data(0.0, 0.0, f64::from(width), f64::from(height)) {
            px.copy_from_slice(&out.data().0);
        }
    }

    fn context(width: u32, height: u32) -> Option<web_sys::CanvasRenderingContext2d> {
        let canvas = web_sys::window()?.document()?.create_element("canvas").ok()?;
        let canvas: web_sys::HtmlCanvasElement = canvas.dyn_into().ok()?;
        canvas.set_width(width);
        canvas.set_height(height);
        // The letters are read back at once: without this hint they would take the detour over the graphics card,
        // and the page waits for it.
        let hints = js_sys::Object::new();
        js_sys::Reflect::set(&hints, &"willReadFrequently".into(), &true.into()).ok()?;
        canvas.get_context_with_context_options("2d", &hints).ok()??.dyn_into().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signs(n: usize) -> Vec<SignText> {
        let one = SignText {
            kind: SignKind::ShopFascia,
            zh: "小吃店".into(),
            en: None,
            route: None,
            shop: Some(ShopKind::Restaurant),
            pos: [0.0; 3],
            dir: [0.0, 1.0],
            size: [4.0, 1.0],
        };
        vec![one; n]
    }

    #[test]
    fn the_atlas_is_only_as_tall_as_its_signs() {
        let height = |n: usize| build(&signs(n), 1024, Vec3::from_array, &mut MeshBuf::default()).unwrap().0.height();
        assert_eq!(height(1), 64);
        // Five signs of 184 x 46 texels fit side by side.
        assert_eq!(height(5), 64);
        assert_eq!(height(30), 512);
        assert_eq!(height(500), 1024);
        assert!(build(&[], 1024, Vec3::from_array, &mut MeshBuf::default()).is_none());
    }

    #[test]
    fn faces_stay_inside_the_atlas() {
        let (_, faces) = build(&signs(30), 1024, Vec3::from_array, &mut MeshBuf::default()).unwrap();
        assert!(faces.uv.iter().flatten().all(|v| (0.0..=1.0).contains(v)));
    }
}
