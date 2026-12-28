//! One small texture shared by every tile: road lettering, flags, notices and window grilles.
//!
//! Lettering is white on a transparent ground and takes its color from the vertices.

use bevy::prelude::*;

use crate::mesh_kit::MeshBuf;
use crate::sign_atlas::text;
use crate::textures::image_with_mips;

const W: u32 = 1024;
const H: u32 = 512;

/// Pixel rectangle `x, y, w, h` in the atlas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell(u32, u32, u32, u32);

pub const NO_SCOOTERS: Cell = Cell(2, 2, 96, 380);
pub const SLOW_LANE: Cell = Cell(102, 2, 96, 380);
pub const BUS_STOP: Cell = Cell(202, 2, 96, 380);
pub const SLOW: Cell = Cell(302, 2, 128, 128);
pub const STOP: Cell = Cell(434, 2, 128, 128);
pub const SCOOTER_BOX: Cell = Cell(566, 2, 192, 96);
pub const DANGER: Cell = Cell(762, 2, 128, 56);
pub const FLAGS: [Cell; 6] = [
    Cell(302, 134, 64, 192),
    Cell(370, 134, 64, 192),
    Cell(438, 134, 64, 192),
    Cell(506, 134, 64, 192),
    Cell(574, 134, 64, 192),
    Cell(642, 134, 64, 192),
];
pub const BOARDS: [Cell; 2] = [Cell(710, 134, 112, 160), Cell(826, 134, 112, 160)];
pub const NOTICES: [Cell; 2] = [Cell(942, 134, 64, 96), Cell(942, 234, 64, 96)];
pub const GRILLES: [Cell; 2] = [Cell(302, 332, 208, 172), Cell(514, 332, 208, 172)];

const WHITE: [u8; 3] = [255, 255, 255];

/// `(cell, text, vertical, letters, ground)`; without a ground color the cell stays transparent.
type Print = (Cell, &'static str, bool, [u8; 3], Option<[u8; 3]>);

const PRINTS: [Print; 17] = [
    (NO_SCOOTERS, "禁行機車", true, WHITE, None),
    (SLOW_LANE, "機慢車道", true, WHITE, None),
    (BUS_STOP, "公車停靠", true, WHITE, None),
    (SLOW, "慢", false, WHITE, None),
    (STOP, "停", false, WHITE, None),
    (SCOOTER_BOX, "機車", false, WHITE, None),
    (DANGER, "危險", false, [30, 28, 24], Some([240, 190, 30])),
    (FLAGS[0], "牛肉麵", true, [255, 236, 120], Some([188, 28, 24])),
    (FLAGS[1], "手搖飲", true, [255, 255, 250], Some([40, 132, 96])),
    (FLAGS[2], "現炒", true, [190, 26, 22], Some([250, 212, 60])),
    (FLAGS[3], "冰品", true, [30, 84, 170], Some([236, 246, 252])),
    (FLAGS[4], "早餐", true, [255, 250, 230], Some([226, 110, 30])),
    (FLAGS[5], "特價", true, [255, 240, 90], Some([200, 24, 60])),
    (BOARDS[0], "營業中", true, [250, 236, 190], Some([44, 62, 50])),
    (BOARDS[1], "今日特餐", true, [255, 214, 120], Some([54, 42, 36])),
    (NOTICES[0], "招租", true, [250, 230, 90], Some([200, 30, 26])),
    (NOTICES[1], "售", true, [190, 24, 20], Some([250, 246, 236])),
];

/// Fills `[x, y, width, height]` of a cell.
fn fill(px: &mut [u8], c: Cell, [x, y, w, h]: [u32; 4], col: [u8; 3], alpha: u8) {
    for yy in c.1 + y..(c.1 + y + h).min(c.1 + c.3) {
        for xx in c.0 + x..(c.0 + x + w).min(c.0 + c.2) {
            let i = ((yy * W + xx) * 4) as usize;
            px[i..i + 4].copy_from_slice(&[col[0], col[1], col[2], alpha]);
        }
    }
}

/// Stainless steel bars in front of a window (鐵窗), with flower pots on their floor.
fn grille(px: &mut [u8], c: Cell, plants: bool) {
    const BAR: [u8; 3] = [196, 200, 202];
    fill(px, c, [0, 0, c.2, c.3], BAR, 0);
    if plants {
        for (k, green) in [[62, 104, 50], [84, 128, 58], [50, 88, 48], [96, 136, 70], [66, 110, 60]].into_iter().enumerate() {
            let (x, r) = (12 + k as u32 * 38, 15 + (k as u32 * 7) % 9);
            for yy in 0..2 * r {
                for xx in 0..2 * r {
                    let (dx, dy) = (xx as f32 - r as f32, yy as f32 - r as f32);
                    // Ragged outline.
                    let edge = r as f32 * (0.78 + 0.22 * (dy.atan2(dx) * 7.0 + k as f32).sin());
                    if dx.hypot(dy) < edge {
                        let shade = 0.7 + 0.5 * (1.0 - yy as f32 / (2 * r) as f32);
                        fill(px, c, [x + xx, c.3 - 20 - 2 * r + yy, 1, 1], green.map(|g| (g as f32 * shade).min(255.0) as u8), 255);
                    }
                }
            }
            fill(px, c, [x + r - 9, c.3 - 24, 18, 16], [150, 82, 56], 255);
        }
    }
    for k in 0..13 {
        fill(px, c, [k * 17, 0, 4, c.3], BAR, 255);
    }
    for y in [0, 54, 112, c.3 - 8] {
        fill(px, c, [0, y, c.2, 6], [176, 180, 184], 255);
    }
}

pub fn atlas() -> Image {
    let mut px = vec![0u8; (W * H * 4) as usize];
    for p in px.as_chunks_mut::<4>().0 {
        p[3] = 255;
    }
    let mut jobs = Vec::new();
    for (c, words, vertical, ink, ground) in &PRINTS {
        if let Some(g) = ground {
            fill(&mut px, *c, [0, 0, c.2, c.3], *g, 255);
        }
        let pad = if ground.is_some() { 0.08 } else { 0.01 };
        let (x, y, w, h) = (c.0 as f32, c.1 as f32, c.2 as f32, c.3 as f32);
        jobs.push(((*words, x + w * pad, y + h * pad, w * (1.0 - 2.0 * pad), h * (1.0 - 2.0 * pad), *vertical), *ink));
    }
    text::draw(&mut px, W, H, &jobs);
    // Everything outside the cells and the ground of plain lettering becomes transparent.
    let solid: Vec<Cell> = PRINTS.iter().filter(|p| p.4.is_some()).map(|p| p.0).collect();
    for y in 0..H {
        for x in 0..W {
            if !solid.iter().any(|c| (c.0..c.0 + c.2).contains(&x) && (c.1..c.1 + c.3).contains(&y)) {
                let i = ((y * W + x) * 4) as usize;
                let ink = px[i].max(px[i + 1]).max(px[i + 2]);
                px[i..i + 4].copy_from_slice(&[255, 255, 255, ink]);
            }
        }
    }
    grille(&mut px, GRILLES[0], true);
    grille(&mut px, GRILLES[1], false);
    image_with_mips(px, W, H, true, false)
}

/// Texture coordinates `[left, top, right, bottom]`.
fn uv(c: Cell) -> [f32; 4] {
    let (w, h) = (W as f32, H as f32);
    [c.0 as f32 / w, c.1 as f32 / h, (c.0 + c.2) as f32 / w, (c.1 + c.3) as f32 / h]
}

/// Quad `bottom left, bottom right, top right, top left` showing the part of a cell between two heights
/// (0 = bottom, 1 = top).
pub fn stick(m: &mut MeshBuf, cell: Cell, q: [Vec3; 4], lo: f32, hi: f32, col: [f32; 4]) {
    let [u0, v0, u1, v1] = uv(cell);
    let v = |t: f32| v1 + (v0 - v1) * t;
    let n = (q[1] - q[0]).cross(q[3] - q[0]).normalize_or(Vec3::Y);
    let i = m.pos.len() as u32;
    for (p, t) in q.into_iter().zip([[u0, v(lo)], [u1, v(lo)], [u1, v(hi)], [u0, v(hi)]]) {
        m.vertex(p, n, t, col);
    }
    m.idx.extend_from_slice(&[i, i + 1, i + 2, i, i + 2, i + 3]);
}

/// Cloth in the picture `cell`, hanging on a pole along the left edge of `q` as it is seen, or with `mirrored`
/// along the right one. It is divided so that `decals_vertex.wesl` can ripple it.
pub fn flag(m: &mut MeshBuf, cell: Cell, q: [Vec3; 4], mirrored: bool) {
    const COLUMNS: u32 = 5;
    let [u0, v0, u1, v1] = uv(cell);
    let n = (q[1] - q[0]).cross(q[3] - q[0]).normalize_or(Vec3::Y);
    let i = m.pos.len() as u32;
    for k in 0..=COLUMNS {
        let s = k as f32 / COLUMNS as f32;
        let loose = if mirrored { 1.0 - s } else { s };
        for (p, v) in [(q[0].lerp(q[1], s), v1), (q[3].lerp(q[2], s), v0)] {
            m.vertex(p, n, [u0 + (u1 - u0) * s, v], [1.0, 1.0, 1.0, 2.0 + loose]);
        }
    }
    for k in 0..COLUMNS {
        let a = i + 2 * k;
        m.idx.extend_from_slice(&[a, a + 2, a + 3, a, a + 3, a + 1]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_fit_the_atlas_without_overlap() {
        let mut cells: Vec<Cell> = PRINTS.iter().map(|p| p.0).collect();
        cells.extend(GRILLES);
        for (i, a) in cells.iter().enumerate() {
            assert!(a.0 + a.2 <= W && a.1 + a.3 <= H, "{a:?}");
            for b in &cells[i + 1..] {
                assert!(a.0 + a.2 <= b.0 || b.0 + b.2 <= a.0 || a.1 + a.3 <= b.1 || b.1 + b.3 <= a.1, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn both_sides_of_a_flag_hang_on_the_same_pole() {
        let q = [Vec3::new(0.5, 0.0, 0.0), Vec3::ZERO, Vec3::Y, Vec3::new(0.5, 1.0, 0.0)];
        let mut m = MeshBuf::default();
        flag(&mut m, FLAGS[0], q, true);
        flag(&mut m, FLAGS[0], [q[1], q[0], q[3], q[2]], false);
        for (p, c) in m.pos.iter().zip(&m.col) {
            assert!((c[3] - 2.0 - p[0] * 2.0).abs() < 1e-5, "{p:?} {c:?}");
        }
        assert!(m.nor[0][2] * m.nor[m.nor.len() - 1][2] < 0.0);
        let area: f32 = m.idx.chunks(3).map(|t| {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| Vec3::from_array(m.pos[i as usize]));
            let n = (b - a).cross(c - a);
            assert!(n.dot(Vec3::from_array(m.nor[t[0] as usize])) > 0.0);
            n.length() * 0.5
        }).sum();
        assert!((area - 1.0).abs() < 1e-4, "{area}");
    }

    #[test]
    fn lettering_is_cut_out_and_flags_are_solid() {
        let img = atlas();
        let data = img.data.unwrap();
        let alpha = |x: u32, y: u32| data[((y * W + x) * 4 + 3) as usize];
        // The atlas background and the gaps of a grille are clear, flags and bars are not.
        assert_eq!(alpha(1000, 500), 0);
        assert_eq!(alpha(FLAGS[0].0 + 1, FLAGS[0].1 + 1), 255);
        assert_eq!(alpha(GRILLES[1].0 + 1, GRILLES[1].1 + 30), 255);
        assert_eq!(alpha(GRILLES[1].0 + 10, GRILLES[1].1 + 30), 0);
    }
}
