//! Quadtree level-of-detail selection for the distant terrain.
//!
//! Level 0 nodes are one 256 m tile; each level doubles the edge. The caller passes the rectangle of
//! fully detailed tiles already on screen, which the selection leaves out exactly.

use crate::contracts::TILE_SIZE_M;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TerrainNode {
    pub level: u8,
    /// Position in units of the node's own size.
    pub x: i32,
    pub y: i32,
}

impl TerrainNode {
    pub fn tiles(self) -> i32 {
        1 << self.level
    }

    pub fn size_m(self) -> f64 {
        f64::from(self.tiles()) * TILE_SIZE_M
    }

    /// `[west, south, east, north]` in tiles, exclusive upper bounds.
    pub fn tile_rect(self) -> [i32; 4] {
        let s = self.tiles();
        [self.x * s, self.y * s, (self.x + 1) * s, (self.y + 1) * s]
    }
}

#[derive(Debug, Clone, Copy)]
pub struct LodParams {
    /// Coarsest level used for the root nodes.
    pub max_level: u8,
    /// A node splits while the viewer is closer than `split * node size`.
    pub split: f64,
    /// Nodes entirely beyond this distance are dropped.
    pub max_distance_m: f64,
}

/// Nodes covering everything within `max_distance_m` except the tiles in `hole`
/// (`[west, south, east, north]`, exclusive upper bounds).
pub fn select_nodes(viewer: [f64; 2], hole: [i32; 4], p: LodParams) -> Vec<TerrainNode> {
    let root = f64::from(1u32 << p.max_level) * TILE_SIZE_M;
    let lo = |v: f64| ((v - p.max_distance_m) / root).floor() as i32;
    let hi = |v: f64| ((v + p.max_distance_m) / root).floor() as i32;
    let mut out = Vec::new();
    for y in lo(viewer[1])..=hi(viewer[1]) {
        for x in lo(viewer[0])..=hi(viewer[0]) {
            visit(TerrainNode { level: p.max_level, x, y }, viewer, hole, p, &mut out);
        }
    }
    out
}

fn visit(n: TerrainNode, viewer: [f64; 2], hole: [i32; 4], p: LodParams, out: &mut Vec<TerrainNode>) {
    let r = n.tile_rect();
    let size = n.size_m();
    let axis = |lo: f64, v: f64| (lo - v).max(v - lo - size).max(0.0);
    let dist = axis(f64::from(r[0]) * TILE_SIZE_M, viewer[0]).hypot(axis(f64::from(r[1]) * TILE_SIZE_M, viewer[1]));
    if dist > p.max_distance_m {
        return;
    }
    let overlaps = r[0] < hole[2] && r[2] > hole[0] && r[1] < hole[3] && r[3] > hole[1];
    let inside = r[0] >= hole[0] && r[2] <= hole[2] && r[1] >= hole[1] && r[3] <= hole[3];
    if inside {
        return;
    }
    if n.level > 0 && (overlaps || dist < p.split * size) {
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let child = TerrainNode {
                level: n.level - 1,
                x: n.x * 2 + dx,
                y: n.y * 2 + dy,
            };
            visit(child, viewer, hole, p, out);
        }
        return;
    }
    out.push(n);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn nodes_tile_the_plane_without_gaps_or_overlap() {
        let viewer = [100.3 * TILE_SIZE_M, 77.8 * TILE_SIZE_M];
        let hole = [98, 75, 103, 80];
        let p = LodParams {
            max_level: 5,
            split: 1.4,
            max_distance_m: 9_000.0,
        };
        let nodes = select_nodes(viewer, hole, p);
        let mut seen = HashSet::new();
        for n in &nodes {
            let r = n.tile_rect();
            for y in r[1]..r[3] {
                for x in r[0]..r[2] {
                    assert!(seen.insert((x, y)), "tile {x},{y} covered twice");
                }
            }
        }
        for y in 45..110 {
            for x in 68..133 {
                let c = [(f64::from(x) + 0.5) * TILE_SIZE_M, (f64::from(y) + 0.5) * TILE_SIZE_M];
                if (c[0] - viewer[0]).hypot(c[1] - viewer[1]) > p.max_distance_m {
                    continue;
                }
                let in_hole = (hole[0]..hole[2]).contains(&x) && (hole[1]..hole[3]).contains(&y);
                assert_ne!(seen.contains(&(x, y)), in_hole, "tile {x},{y}");
            }
        }
    }

    #[test]
    fn node_count_stays_small_for_a_long_view() {
        let p = LodParams {
            max_level: 7,
            split: 1.2,
            max_distance_m: 60_000.0,
        };
        let nodes = select_nodes([140_000.0, 350_000.0], [540, 1360, 553, 1373], p);
        assert!(nodes.len() < 260, "{} nodes", nodes.len());
    }
}
