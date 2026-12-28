//! River banks: cycle paths beside the water and flood walls (堤防) between the river park and the town.

use crate::contracts::TileV1;
use crate::map_chunk::Cover;
use crate::road_graph::point_in_polygon;
use crate::world_tile::{point_segment, GroundGrid, RoadStructure, TileRoad, GROUND_RES};

const STEP: f32 = crate::contracts::TILE_SIZE_M as f32 / (GROUND_RES - 1) as f32;
/// Distance of the cycle path and of the wall from the water.
const PATH_M: f32 = 15.0;
const WALL_M: f32 = 46.0;
/// Smaller waters are ditches and fountains.
const MIN_WATER_POINTS: usize = 24;
pub const PATH_HALF_M: f32 = 1.5;
pub const LEVEE_HEIGHT_M: f32 = 2.4;

/// Piece of a line along the bank; the unit vectors point away from the water.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Strip {
    pub a: [f32; 3],
    pub b: [f32; 3],
    pub out_a: [f32; 2],
    pub out_b: [f32; 2],
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Waterside {
    pub paths: Vec<Strip>,
    pub levees: Vec<Strip>,
}

impl Waterside {
    pub(crate) fn of_tile(tile: &TileV1, roads: &[TileRoad], ground: &GroundGrid) -> Self {
        let mut out = Self::default();
        let river: Vec<[f32; 2]> = (0..GROUND_RES * GROUND_RES)
            .filter(|i| ground.has_water && ground.cover[*i] == Cover::Water && ground.water[*i].is_finite())
            .map(|i| [(i % GROUND_RES) as f32 * STEP, (i / GROUND_RES) as f32 * STEP])
            .collect();
        if river.len() < MIN_WATER_POINTS {
            return out;
        }
        let field: Vec<f32> = (0..GROUND_RES * GROUND_RES)
            .map(|i| {
                let p = [(i % GROUND_RES) as f32 * STEP, (i / GROUND_RES) as f32 * STEP];
                river.iter().map(|w| (w[0] - p[0]).powi(2) + (w[1] - p[1]).powi(2)).fold(f32::MAX, f32::min).sqrt()
            })
            .collect();
        let free = |p: [f32; 2], margin: f32| {
            !tile.roads.iter().zip(roads).any(|(r, e)| {
                e.structure == RoadStructure::Ground
                    && e.profile.windows(2).any(|w| point_segment(p, [w[0][0], w[0][1]], [w[1][0], w[1][1]]).0 < r.width_m * 0.5 + margin)
            }) && !tile.buildings.iter().any(|b| point_in_polygon([f64::from(p[0]), f64::from(p[1])], &b.footprint))
        };
        let green = |c: Cover| matches!(c, Cover::Park | Cover::Open);
        for s in contour(&field, PATH_M, ground) {
            let mid = [(s.a[0] + s.b[0]) * 0.5, (s.a[1] + s.b[1]) * 0.5];
            if green(ground.cover_at(mid[0], mid[1])) && (s.a[2] - s.b[2]).abs() < 1.0 && s.a[2].min(s.b[2]) > 0.4 && free(mid, 2.0) {
                out.paths.push(s);
            }
        }
        for s in contour(&field, WALL_M, ground) {
            let mid = [(s.a[0] + s.b[0]) * 0.5, (s.a[1] + s.b[1]) * 0.5];
            let beside = |d: f32| ground.cover_at((mid[0] + s.out_a[0] * d).clamp(0.0, 255.9), (mid[1] + s.out_a[1] * d).clamp(0.0, 255.9));
            if green(beside(-12.0)) && beside(20.0).is_built_up() && free(mid, 1.2) {
                out.levees.push(s);
            }
        }
        out
    }
}

/// Line of equal distance from the water, cut into one straight piece per grid cell.
fn contour(field: &[f32], level: f32, ground: &GroundGrid) -> Vec<Strip> {
    let at = |c: usize, r: usize| field[r * GROUND_RES + c];
    let slope = |c: usize, r: usize| {
        let (c0, c1, r0, r1) = (c.saturating_sub(1), (c + 1).min(GROUND_RES - 1), r.saturating_sub(1), (r + 1).min(GROUND_RES - 1));
        [(at(c1, r) - at(c0, r)) / (c1 - c0) as f32, (at(c, r1) - at(c, r0)) / (r1 - r0) as f32]
    };
    let mut out = Vec::new();
    for r in 0..GROUND_RES - 1 {
        for c in 0..GROUND_RES - 1 {
            let corners = [(c, r), (c + 1, r), (c + 1, r + 1), (c, r + 1)];
            let mut cut = Vec::with_capacity(4);
            for k in 0..4 {
                let (p, q) = (corners[k], corners[(k + 1) % 4]);
                let (u, v) = (at(p.0, p.1), at(q.0, q.1));
                if (u < level) == (v < level) {
                    continue;
                }
                let t = (level - u) / (v - u);
                let mix = |a: f32, b: f32| a + (b - a) * t;
                let (x, y) = (mix(p.0 as f32, q.0 as f32) * STEP, mix(p.1 as f32, q.1 as f32) * STEP);
                let (g, h) = (slope(p.0, p.1), slope(q.0, q.1));
                let n = [mix(g[0], h[0]), mix(g[1], h[1])];
                let len = n[0].hypot(n[1]).max(1e-4);
                cut.push(([x, y, ground.height(x, y)], [n[0] / len, n[1] / len]));
            }
            if let [a, b] = cut[..] {
                out.push(Strip { a: a.0, b: b.0, out_a: a.1, out_b: b.1 });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contours_follow_a_straight_bank_without_gaps() {
        // Water in the west: the distance grows with x.
        let field: Vec<f32> = (0..GROUND_RES * GROUND_RES).map(|i| (i % GROUND_RES) as f32 * STEP).collect();
        let n = GROUND_RES * GROUND_RES;
        let ground = GroundGrid { heights: vec![2.0; n], water: vec![f32::NEG_INFINITY; n], cover: vec![Cover::Park; n], has_water: true };
        let line = contour(&field, 15.0, &ground);
        assert_eq!(line.len(), GROUND_RES - 1);
        for s in &line {
            assert!((s.a[0] - 15.0).abs() < 1e-3 && (s.b[0] - 15.0).abs() < 1e-3);
            assert!(s.out_a[0] > 0.99 && s.out_b[0] > 0.99);
        }
    }
}
