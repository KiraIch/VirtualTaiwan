//! Overhead line of electric railways (電車線門型架) and the fixed parts of level crossings (平交道).

use bevy::prelude::*;
use tw_core::level_crossing::LevelCrossing;
use tw_core::map_chunk::RailKind;
use tw_core::road_surface::{sections, Section};
use tw_core::world_tile::{point_segment, RoadStructure, WorldTile};

use crate::cockpit::beam;
use crate::mesh_kit::{rgb, shade, MeshBuf};
use crate::tile_mesh::{v3, TileGeometry};

const MAST_STEP_M: f32 = 46.0;
/// Heights above the rails.
const CONTACT_M: f32 = 5.5;
const CARRIER_M: f32 = 6.7;
const BEAM_M: f32 = 7.3;
/// Tracks closer than this hang on one portal.
const PORTAL_REACH_M: f32 = 13.0;
/// How far the ballast sinks where a road runs over the tracks.
const SUNK_M: f32 = 0.27;

/// Track points with extra ones near level crossings, where the ballast has to disappear below the road.
pub fn refine(pts: &[[f32; 3]], crossings: &[LevelCrossing]) -> Vec<[f32; 3]> {
    if crossings.is_empty() {
        return pts.to_vec();
    }
    let mut out = Vec::with_capacity(pts.len());
    for w in pts.windows(2) {
        let near = crossings.iter().any(|c| point_segment(c.pos, [w[0][0], w[0][1]], [w[1][0], w[1][1]]).0 < 16.0);
        let len = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
        let n = if near { (len / 1.6).ceil().max(1.0) as usize } else { 1 };
        out.extend((0..n).map(|i| [0, 1, 2].map(|k| w[0][k] + (w[1][k] - w[0][k]) * i as f32 / n as f32)));
    }
    out.extend(pts.last());
    out
}

/// Height of the ballast relative to its normal one.
pub fn sunk(p: [f32; 3], crossings: &[LevelCrossing]) -> f32 {
    let over = crossings.iter().any(|c| {
        let d = [p[0] - c.pos[0], p[1] - c.pos[1]];
        let (u, v) = (d[0] * c.dir[0] + d[1] * c.dir[1], d[0] * c.dir[1] - d[1] * c.dir[0]);
        u.abs() < c.half_tracks + 1.0 && v.abs() < c.half_width + 1.2
    });
    if over { -SUNK_M } else { 0.0 }
}

fn point(sec: &[Section], s: f32) -> ([f32; 3], [f32; 2]) {
    let i = sec.partition_point(|q| q.s <= s).clamp(1, sec.len() - 1) - 1;
    let (a, b) = (&sec[i], &sec[i + 1]);
    let t = ((s - a.s) / (b.s - a.s).max(1e-4)).clamp(0.0, 1.0);
    ([0, 1, 2].map(|k| a.p[k] + (b.p[k] - a.p[k]) * t), a.n)
}

/// Thin wire without caps; three sides look round enough from the ground.
fn wire(m: &mut MeshBuf, a: Vec3, b: Vec3, r: f32, col: [f32; 4]) {
    let side = (b - a).cross(Vec3::Y).normalize_or(Vec3::X) * r;
    let ring = |p: Vec3| [p + side + Vec3::Y * r * 0.6, p - side + Vec3::Y * r * 0.6, p - Vec3::Y * r];
    let (p, q) = (ring(a), ring(b));
    for i in 0..3 {
        let j = (i + 1) % 3;
        m.quad([p[i], p[j], q[j], q[i]], col);
    }
}

pub fn overhead_line(t: &WorldTile, full: bool, g: &mut TileGeometry) {
    let (steel, copper, ceramic) = (rgb([138, 146, 148]), rgb([52, 44, 40]), rgb([112, 66, 48]));
    let lines: Vec<(bool, Vec<Section>)> = t
        .detail
        .rails
        .iter()
        .filter(|r| r.structure != RoadStructure::Tunnel && matches!(r.kind, RailKind::HighSpeed | RailKind::Mainline))
        .map(|r| (r.structure == RoadStructure::Bridge, sections(&r.pts)))
        .filter(|l| l.1.len() > 1)
        .collect();
    for (k, (raised, sec)) in lines.iter().enumerate() {
        let total = sec[sec.len() - 1].s;
        let step = total / (total / MAST_STEP_M).round().max(1.0);
        let mut s = step * 0.5;
        while s < total {
            let (p, n) = point(sec, s);
            s += step;
            // Every other track here, as its distance to the left.
            let mut offsets = vec![0.0f32];
            let mut leader = true;
            for (j, (_, other)) in lines.iter().enumerate().filter(|(j, _)| *j != k) {
                let hit = other
                    .windows(2)
                    .map(|w| {
                        let (d, f) = point_segment([p[0], p[1]], [w[0].p[0], w[0].p[1]], [w[1].p[0], w[1].p[1]]);
                        let q = [0, 1, 2].map(|i| w[0].p[i] + (w[1].p[i] - w[0].p[i]) * f);
                        (d, q)
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0));
                if let Some((d, q)) = hit.filter(|(d, q)| *d < PORTAL_REACH_M && (q[2] - p[2]).abs() < 1.6) {
                    // The first track of a group puts up the portal for all.
                    leader &= j > k;
                    offsets.push(d.copysign((q[0] - p[0]) * n[0] + (q[1] - p[1]) * n[1]));
                }
            }
            if !leader {
                continue;
            }
            let margin = if *raised { 2.35 } else { 2.9 };
            let (lo, hi) = offsets.iter().fold((0.0f32, 0.0f32), |(a, b), o| (a.min(*o), b.max(*o)));
            let at = |o: f32, y: f32| v3(p[0] + n[0] * o, p[1] + n[1] * o, p[2] + y);
            let (l, r) = (lo - margin, hi + margin);
            for o in [l, r] {
                g.props.column(at(o, -0.8), [0.32, 0.32], BEAM_M + 1.5, 5, 0.8, steel);
            }
            beam(&mut g.props, at(l, BEAM_M), at(r, BEAM_M), 0.22, 0.3, steel);
            if !full {
                continue;
            }
            beam(&mut g.props, at(l, BEAM_M - 0.8), at(l + 1.0, BEAM_M), 0.1, 0.1, steel);
            beam(&mut g.props, at(r, BEAM_M - 0.8), at(r - 1.0, BEAM_M), 0.1, 0.1, steel);
            for o in offsets {
                beam(&mut g.deco, at(o, CARRIER_M), at(o, BEAM_M), 0.09, 0.09, ceramic);
                beam(&mut g.deco, at(o, CONTACT_M + 0.1), at(o + 1.1, BEAM_M - 0.1), 0.05, 0.05, steel);
            }
        }
        if full {
            for w in sec.windows(2) {
                let y = |s: f32| {
                    let f = (s / step + 0.5).fract();
                    CARRIER_M - 0.8 * 4.0 * f * (1.0 - f)
                };
                let p = |q: &Section, y: f32| v3(q.p[0], q.p[1], q.p[2] + y);
                wire(&mut g.deco, p(&w[0], CONTACT_M), p(&w[1], CONTACT_M), 0.018, copper);
                wire(&mut g.deco, p(&w[0], y(w[0].s)), p(&w[1], y(w[1].s)), 0.018, copper);
                let mid = p(&w[0], 0.0).lerp(p(&w[1], 0.0), 0.5);
                wire(&mut g.deco, mid + Vec3::Y * CONTACT_M, mid + Vec3::new(0.01, y((w[0].s + w[1].s) * 0.5), 0.01), 0.01, copper);
            }
        }
    }
}

/// Where the warning post of a crossing stands for drivers who come along `dir * side`: position and direction
/// of travel.
pub fn post(c: &LevelCrossing, side: f32) -> ([f32; 2], [f32; 2]) {
    let d = c.dir.map(|v| v * side);
    let right = [d[1], -d[0]];
    let (u, v) = (-c.half_tracks - 2.4, c.half_width + 0.9);
    ([0, 1].map(|k| c.pos[k] + d[k] * u + right[k] * v), d)
}

/// Rubber deck between the rails, yellow hatching in front of them, warning posts and gate machines.
pub fn crossings(t: &WorldTile, g: &mut TileGeometry) {
    let (yellow, black, rubber) = (rgb([236, 184, 28]), rgb([28, 28, 30]), rgb([62, 62, 64]));
    for c in &t.detail.crossings {
        let right = [c.dir[1], -c.dir[0]];
        let at = |u: f32, v: f32, up: f32| {
            let q = [c.pos[0] + c.dir[0] * u + right[0] * v, c.pos[1] + c.dir[1] * u + right[1] * v];
            v3(q[0], q[1], t.surface_height(q[0], q[1], Some(c.z)) + up)
        };
        // Seen from above: forward, then to the left.
        let flat = |m: &mut MeshBuf, u: [f32; 2], v: [f32; 2], shift: f32, up: f32, col: [f32; 4]| m.quad([at(u[0], v[1], up), at(u[0] + shift, v[1], up).lerp(at(u[1], v[1], up), 1.0), at(u[1] + shift, v[0], up), at(u[0] + shift, v[0], up)], col);
        let (h, w) = (c.half_tracks - 0.5, c.half_width);
        let panels = (h * 2.0 / 1.2).ceil() as i32;
        for i in 0..panels {
            let u = |i: i32| -h + 2.0 * h * i as f32 / panels as f32;
            flat(&mut g.deco, [u(i), u(i + 1)], [-w, w], 0.0, 0.045, if i % 2 == 0 { rubber } else { shade(rubber, 0.8) });
        }
        for side in [-1.0f32, 1.0] {
            let (a, b) = (side * (h + 0.4), side * (h + 2.6));
            let (lo, hi) = (a.min(b), a.max(b));
            for v in [-w + 0.1, w - 0.25] {
                flat(&mut g.deco, [lo, hi], [v, v + 0.15], 0.0, 0.05, yellow);
            }
            for u in [lo, hi - 0.15] {
                flat(&mut g.deco, [u, u + 0.15], [-w + 0.1, w - 0.1], 0.0, 0.05, yellow);
            }
            let mut v = -w + 0.3;
            while v + 1.3 < w {
                // Diagonal bar.
                let q = [at(lo, v, 0.05), at(lo, v - 0.18, 0.05), at(hi, v + 0.92, 0.05), at(hi, v + 1.1, 0.05)];
                let up = (q[1] - q[0]).cross(q[3] - q[0]).y > 0.0;
                g.deco.quad(if up { q } else { [q[3], q[2], q[1], q[0]] }, yellow);
                v += 1.0;
            }
        }
        for side in [-1.0f32, 1.0] {
            let (p, d) = post(c, side);
            let foot = v3(p[0], p[1], t.detail.ground.height(p[0], p[1]));
            // Faces the driver: the model looks along -z.
            let yaw = d[0].atan2(-d[1]);
            let mut m = MeshBuf::default();
            for i in 0..8 {
                m.column(Vec3::Y * (i as f32 * 0.42), [0.14, 0.14], 0.42, 6, 1.0, if i % 2 == 0 { yellow } else { black });
            }
            for s in [-1.0f32, 1.0] {
                beam(&mut m, Vec3::new(-0.55 * s, 2.75, -0.1), Vec3::new(0.55 * s, 3.55, -0.1), 0.04, 0.2, yellow);
                beam(&mut m, Vec3::new(-0.2 * s, 3.0, -0.13), Vec3::new(0.2 * s, 3.3, -0.13), 0.02, 0.1, black);
                m.block(Vec3::new(s * 0.34, 2.02, -0.08), Vec3::new(0.46, 0.46, 0.1), 0.0, 1.0, black);
                m.block(Vec3::new(s * 0.34, 2.13, -0.15), Vec3::new(0.24, 0.24, 0.04), 0.0, 1.0, rgb([96, 20, 18]));
            }
            m.block(Vec3::new(0.0, 0.0, 0.42), Vec3::new(0.5, 1.15, 0.5), 0.0, 0.95, rgb([206, 206, 200]));
            m.block(Vec3::new(0.0, 1.55, -0.09), Vec3::new(0.62, 0.34, 0.04), 0.0, 1.0, rgb([232, 232, 226]));
            // Yellow level-crossing emergency push-button box (緊急按鈕箱) with red button.
            m.block(Vec3::new(0.0, 1.02, -0.14), Vec3::new(0.28, 0.34, 0.14), 0.0, 1.0, yellow);
            m.block(Vec3::new(0.0, 1.08, -0.22), Vec3::new(0.11, 0.11, 0.04), 0.0, 1.0, rgb([210, 32, 28]));
            g.props.append(&m, foot, yaw, 1.0, [1.0; 3]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crossing() -> LevelCrossing {
        LevelCrossing { pos: [50.0, 50.0], z: 0.0, dir: [1.0, 0.0], half_width: 3.0, half_tracks: 2.4 }
    }

    #[test]
    fn ballast_sinks_only_below_the_road() {
        let c = [crossing()];
        let pts = refine(&[[50.0, 0.0, 1.0], [50.0, 100.0, 1.0]], &c);
        assert!(pts.len() > 20 && pts.first() == Some(&[50.0, 0.0, 1.0]) && pts.last() == Some(&[50.0, 100.0, 1.0]));
        assert!(sunk([50.0, 51.0, 1.0], &c) < -0.2);
        assert!(sunk([50.0, 60.0, 1.0], &c) == 0.0);
    }

    #[test]
    fn warning_posts_stand_to_the_right_before_the_tracks() {
        let (east, _) = post(&crossing(), 1.0);
        let (west, d) = post(&crossing(), -1.0);
        // Eastbound drivers have the south on their right.
        assert!(east[0] < 47.0 && east[1] < 47.0);
        assert!(west[0] > 53.0 && west[1] > 53.0 && d == [-1.0, 0.0]);
    }
}
