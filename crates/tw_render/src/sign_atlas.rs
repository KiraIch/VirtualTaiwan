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
        SignKind::StreetName => ([8, 120, 76], WHITE),
        SignKind::Gantry => ([8, 114, 72], WHITE),
        SignKind::Plate => ([30, 56, 92], WHITE),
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
        out.push((r.as_str(), x + w * 0.06, y + h * 0.34, w * 0.16, h * 0.30, false));
        x0 = x + w * 0.26;
        w0 = w * 0.70;
    }
    match (s.kind, &s.en) {
        (SignKind::Gantry, Some(en)) => {
            out.push((&s.zh, x0, y + h * 0.07, w0, h * 0.45, false));
            out.push((en, x0, y + h * 0.54, w0, h * 0.20, false));
        }
        (SignKind::Gantry, None) => {
            out.push((&s.zh, x0, y + h * 0.08, w0, h * 0.64, false));
            if s.route.is_some() {
                out.push(("500m", x + w * 0.78, y + h * 0.77, w * 0.18, h * 0.18, false));
            }
        }
        (_, Some(en)) => {
            out.push((&s.zh, x0, y + h * 0.08, w0, h * 0.56, false));
            out.push((en, x0, y + h * 0.68, w0, h * 0.25, false));
        }
        (_, None) => out.push((&s.zh, x0, y + h * 0.12, w0, h * 0.76, false)),
    }
    out
}

fn draw_gantry_graphics(px: &mut [u8], stride: u32, s: &SignText, c: &Cell) {
    let put = |px: &mut [u8], xx: u32, yy: u32, col: [u8; 3]| {
        if xx >= c.x && xx < c.x + c.w && yy >= c.y && yy < c.y + c.h {
            let i = ((yy * stride + xx) * 4) as usize;
            px[i..i + 4].copy_from_slice(&[col[0], col[1], col[2], 255]);
        }
    };
    const WHITE: [u8; 3] = [250, 250, 246];
    // Route shield badge on the left side when a route code is present.
    if let Some(route) = &s.route {
        let sx0 = c.x + (c.w as f32 * 0.04) as u32;
        let sx1 = c.x + (c.w as f32 * 0.24) as u32;
        let sy0 = c.y + (c.h as f32 * 0.24) as u32;
        let sy1 = c.y + (c.h as f32 * 0.74) as u32;
        let sw = sx1.saturating_sub(sx0).max(1);
        let sh = sy1.saturating_sub(sy0).max(1);
        let is_freeway = route.starts_with('國');
        if is_freeway {
            // Iconic Taiwan 5-petal plum blossom (梅花) freeway shield.
            let cx = (sx0 + sx1) as f32 * 0.5;
            let cy = (sy0 + sy1) as f32 * 0.5;
            let base_r = sw.min(sh) as f32 * 0.39;
            for yy in sy0..sy1 {
                for xx in sx0..sx1 {
                    let dx = xx as f32 - cx;
                    let dy = yy as f32 - cy;
                    let d = dx.hypot(dy);
                    let ang = dy.atan2(dx) + std::f32::consts::FRAC_PI_2;
                    let petal_r = base_r * (1.0 + 0.22 * (5.0 * ang).cos().abs());
                    if d <= petal_r {
                        let border = d >= petal_r - 2.0;
                        put(px, xx, yy, if border { WHITE } else { [10, 96, 56] });
                    }
                }
            }
            // Small red-bordered speed-limit circle in the upper-right corner of freeway gantries.
            let scx = c.x + (c.w as f32 * 0.90) as u32;
            let scy = c.y + (c.h as f32 * 0.22) as u32;
            let sr = (c.h as f32 * 0.14).max(4.0);
            for yy in scy.saturating_sub(sr as u32 + 1)..=(scy + sr as u32 + 1) {
                for xx in scx.saturating_sub(sr as u32 + 1)..=(scx + sr as u32 + 1) {
                    let d = (xx as f32 - scx as f32).hypot(yy as f32 - scy as f32);
                    if d <= sr {
                        put(px, xx, yy, if d >= sr - 2.0 { [214, 38, 36] } else { WHITE });
                    }
                }
            }
        } else {
            // Red expressway shield (e.g. 台64 / 台74 / 台88), blue provincial shield (台1–台9), or white county square.
            let digits: String = route.chars().filter(|ch| ch.is_ascii_digit()).collect();
            let is_prov = route.starts_with('台');
            let is_express = is_prov && digits.len() >= 2 && matches!(digits.chars().next(), Some('6' | '7' | '8'));
            let (fill, border_col) = if is_express {
                ([196, 36, 34], WHITE)
            } else if is_prov {
                ([24, 92, 178], WHITE)
            } else {
                ([242, 244, 240], [32, 34, 38])
            };
            for yy in sy0..sy1 {
                let dy = (yy - sy0).min(sy1 - 1 - yy);
                for xx in sx0..sx1 {
                    let dx = (xx - sx0).min(sx1 - 1 - xx);
                    let on_border = dx < 2 || dy < 2;
                    put(px, xx, yy, if on_border { border_col } else { fill });
                }
            }
        }
    }
    // Multi-lane guidance arrows (`↖ ↑ ↗` on wide gantries, single `↑` on narrower signs).
    let ay0 = c.y + (c.h as f32 * 0.78) as u32;
    let ay1 = c.y + (c.h as f32 * 0.94) as u32;
    let ah = ay1.saturating_sub(ay0).max(4);
    let head_h = (ah * 3 / 5).max(3);
    let shaft_hw = (ah / 6).max(1);
    let lanes: Vec<(u32, i32)> = if s.size[0] >= 10.0 {
        let base_cx = if s.route.is_some() { c.x + (c.w as f32 * 0.56) as u32 } else { c.x + c.w / 2 };
        let off = (c.w as f32 * 0.16) as u32;
        vec![(base_cx.saturating_sub(off), -1), (base_cx, 0), (base_cx.saturating_add(off), 1)]
    } else if s.size[0] >= 8.0 {
        let base_cx = if s.route.is_some() { c.x + (c.w as f32 * 0.54) as u32 } else { c.x + c.w / 2 };
        let off = (c.w as f32 * 0.14) as u32;
        vec![(base_cx.saturating_sub(off), 0), (base_cx.saturating_add(off), 1)]
    } else {
        let base_cx = if s.route.is_some() { c.x + (c.w as f32 * 0.61) as u32 } else { c.x + c.w / 2 };
        vec![(base_cx, 0)]
    };
    for (cx, slant) in lanes {
        for yy in ay0..ay1 {
            let rel = yy - ay0;
            let shift = slant * ((head_h as i32 - rel as i32).max(0) / 2);
            let row_cx = (cx as i32 + shift).max(0) as u32;
            let hw = if rel < head_h {
                ((rel + 1) * ah / (head_h * 2) + 1).max(1)
            } else {
                shaft_hw
            };
            for xx in row_cx.saturating_sub(hw)..=row_cx.saturating_add(hw) {
                put(px, xx, yy, WHITE);
            }
        }
    }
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
                SignKind::StreetName => 150.0,
                SignKind::Gantry => 58.0,
                SignKind::Plate => 76.0,
                _ => 46.0,
            } * size as f32
                / 1024.0;
            Cell {
                sign: i,
                x: 0,
                y: 0,
                w: ((s.size[0] * px) as u32).clamp(24, 420),
                h: ((s.size[1] * px) as u32).clamp(16, 300),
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
        let s = &signs[c.sign];
        let (bg, fg) = colors(s);
        let border = match s.kind {
            SignKind::Gantry | SignKind::StreetName | SignKind::Plate => 3,
            SignKind::ShopVertical => 2,
            SignKind::ShopFascia => 0,
        };
        for yy in c.y..c.y + c.h {
            for xx in c.x..c.x + c.w {
                let i = ((yy * size + xx) * 4) as usize;
                let edge = border > 0
                    && (yy < c.y + border || yy >= c.y + c.h - border || xx < c.x + border || xx >= c.x + c.w - border);
                let k = if edge { fg } else { bg };
                px[i..i + 4].copy_from_slice(&[k[0], k[1], k[2], 255]);
            }
        }
        if s.kind == SignKind::Gantry {
            draw_gantry_graphics(&mut px, size, s, c);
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
