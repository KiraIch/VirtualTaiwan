//! Fields and river banks: paddies with their bunds (田埂), cycle paths and flood walls.

use bevy::prelude::*;
use tw_core::contracts::TILE_SIZE_M;
use tw_core::map_chunk::Cover;
use tw_core::road_graph::point_in_polygon;
use tw_core::road_surface::on_carriageway;
use tw_core::waterside::{LEVEE_HEIGHT_M, PATH_HALF_M};
use tw_core::world_tile::{point_segment, WorldTile};

use crate::mesh_kit::{rgb, shade, MeshBuf};
use crate::tile_mesh::{v3, TileGeometry};

const SIZE: f32 = TILE_SIZE_M as f32;
const PLOT_M: f32 = 32.0;
/// Plots with less relief than this are levelled fields.
const LEVEL_M: f32 = 0.5;

/// Upward-facing quad from two points on each side.
fn upward(m: &mut MeshBuf, q: [Vec3; 4], col: [f32; 4]) {
    let up = (q[1] - q[0]).cross(q[3] - q[0]).y >= 0.0;
    m.quad(if up { q } else { [q[3], q[2], q[1], q[0]] }, col);
}

pub fn banks(t: &WorldTile, g: &mut TileGeometry) {
    let (red, white, concrete) = (rgb([150, 82, 64]), rgb([226, 226, 220]), rgb([168, 166, 158]));
    let ground = &t.detail.ground;
    for (i, s) in t.detail.waterside.paths.iter().enumerate() {
        let at = |b: bool, o: f32, up: f32| {
            let (p, n) = if b { (s.b, s.out_b) } else { (s.a, s.out_a) };
            let q = [p[0] + n[0] * o, p[1] + n[1] * o];
            v3(q[0], q[1], ground.height(q[0].clamp(0.0, SIZE), q[1].clamp(0.0, SIZE)).max(p[2] - 0.1) + up)
        };
        let mut strip = |o: f32, w: f32, up: f32, col: [f32; 4]| upward(&mut g.deco, [at(false, o - w, up), at(true, o - w, up), at(true, o + w, up), at(false, o + w, up)], col);
        strip(0.0, PATH_HALF_M, 0.08, red);
        for o in [-PATH_HALF_M + 0.12, PATH_HALF_M - 0.12] {
            strip(o, 0.05, 0.095, white);
        }
        if i % 2 == 0 {
            strip(0.0, 0.05, 0.095, white);
        }
    }
    for s in &t.detail.waterside.levees {
        let at = |b: bool, o: f32, y: f32| {
            let (p, n) = if b { (s.b, s.out_b) } else { (s.a, s.out_a) };
            v3(p[0] + n[0] * o, p[1] + n[1] * o, p[2] + y)
        };
        let h = LEVEE_HEIGHT_M;
        let mut both = |q: [Vec3; 4], col: [f32; 4]| {
            g.props.quad(q, col);
            g.props.quad([q[3], q[2], q[1], q[0]], col);
        };
        // The wall leans towards the river; a painted stripe marks the side of the park.
        both([at(false, -0.5, -0.8), at(true, -0.5, -0.8), at(true, -0.2, h), at(false, -0.2, h)], concrete);
        both([at(false, -0.44, h * 0.3), at(true, -0.44, h * 0.3), at(true, -0.38, h * 0.52), at(false, -0.38, h * 0.52)], rgb([92, 140, 150]));
        both([at(false, 0.25, -0.8), at(true, 0.25, -0.8), at(true, 0.2, h), at(false, 0.2, h)], shade(concrete, 0.92));
        upward(&mut g.props, [at(false, -0.28, h), at(true, -0.28, h), at(true, 0.28, h), at(false, 0.28, h)], shade(concrete, 1.1));
    }
}

/// Rice in all its stages: flooded plots that mirror the sky, green rows, and stubble.
pub fn paddies(t: &WorldTile, g: &mut TileGeometry) {
    let gr = &t.detail.ground;
    if !gr.cover.contains(&Cover::Farmland) {
        return;
    }
    let (earth, grass) = (rgb([112, 98, 66]), rgb([104, 124, 62]));
    let n = (SIZE / PLOT_M) as i32;
    for r in 0..n {
        for c in 0..n {
            let (x0, y0) = (c as f32 * PLOT_M, r as f32 * PLOT_M);
            let spots: Vec<[f32; 2]> = (0..25).map(|i| [x0 + (i % 5) as f32 * PLOT_M * 0.25, y0 + (i / 5) as f32 * PLOT_M * 0.25]).collect();
            let field = spots.iter().all(|p| {
                gr.cover_at(p[0].min(SIZE - 0.1), p[1].min(SIZE - 0.1)) == Cover::Farmland
                    && gr.water_at(p[0], p[1]).is_none()
                    && !on_carriageway(&t.tile.roads, &t.detail.roads, None, p[0], p[1], 4.0)
                    && !t.detail.rails.iter().any(|l| l.pts.windows(2).any(|w| point_segment(*p, [w[0][0], w[0][1]], [w[1][0], w[1][1]]).0 < 7.0))
                    && !t.tile.buildings.iter().any(|b| point_in_polygon([f64::from(p[0]), f64::from(p[1])], &b.footprint))
            });
            if !field {
                continue;
            }
            let (lo, hi) = spots.iter().map(|p| gr.height(p[0], p[1])).fold((f32::MAX, f32::MIN), |(a, b), h| (a.min(h), b.max(h)));
            let level = hi - lo < LEVEL_M;
            // Bunds along the west and south side; neighbours add the other two.
            for south in [false, true] {
                for k in 0..4 {
                    let p = |k: i32| {
                        let s = k as f32 * PLOT_M * 0.25;
                        let q = if south { [x0 + s, y0] } else { [x0, y0 + s] };
                        v3(q[0], q[1], if level { hi } else { gr.height(q[0], q[1]) })
                    };
                    let (a, b) = (p(k), p(k + 1));
                    let side = if south { Vec3::Z } else { Vec3::X } * 0.55;
                    let up = Vec3::Y * 0.34;
                    upward(&mut g.deco, [a - side - Vec3::Y * 0.4, b - side - Vec3::Y * 0.4, b + up, a + up], grass);
                    upward(&mut g.deco, [a + up, b + up, b + side - Vec3::Y * 0.4, a + side - Vec3::Y * 0.4], earth);
                }
            }
            if !level {
                continue;
            }
            let code = ((t.tile.tile_id[0] * 31 + c * 7) ^ (t.tile.tile_id[1] * 17 + r * 13)).rem_euclid(5);
            let (m, l) = (0.35, PLOT_M - 0.35);
            let at = |x: f32, y: f32, up: f32| v3(x0 + x, y0 + y, hi + up);
            let plate = [at(m, m, 0.05), at(l, m, 0.05), at(l, l, 0.05), at(m, l, 0.05)];
            match code {
                0 | 1 => {
                    let i = g.water.pos.len() as u32;
                    for p in plate {
                        // Shallow, but far enough from zero for the shader not to draw foam.
                        g.water.vertex(p, Vec3::Y, [p.x / 32.0, -p.z / 32.0], [0.16, 0.18, 0.12, 0.74]);
                    }
                    g.water.idx.extend_from_slice(&[i, i + 1, i + 2, i, i + 2, i + 3]);
                }
                4 => g.deco.quad(plate, rgb([186, 164, 92])),
                _ => g.deco.quad(plate, rgb([74, 108, 40])),
            }
            // Rows of plants: seedlings in the water, knee-high rice, or stubble.
            let (h, col) = [(0.16, [112, 156, 60]), (0.0, [0, 0, 0]), (0.5, [96, 142, 48]), (0.62, [150, 158, 58]), (0.0, [0, 0, 0])][code as usize];
            if h > 0.0 {
                let mut y = 1.4;
                while y < PLOT_M - 1.0 {
                    let (a, b) = (at(0.8, y, 0.04), at(PLOT_M - 0.8, y, 0.04));
                    let (root, mut tip) = (shade(rgb(col), 0.7), rgb(col));
                    // Tips bend in the wind, see `motion.wesl`.
                    tip[3] = 1.0 - h * 0.35;
                    for q in [[a, b], [b, a]] {
                        let i = g.deco.pos.len() as u32;
                        for (p, up, k) in [(q[0], 0.0, root), (q[1], 0.0, root), (q[1], h, tip), (q[0], h, tip)] {
                            g.deco.vertex(p + Vec3::Y * up, Vec3::Y, [p.x, p.z], k);
                        }
                        g.deco.idx.extend_from_slice(&[i, i + 1, i + 2, i, i + 2, i + 3]);
                    }
                    y += 2.5;
                }
            }
        }
    }
}
