//! Makes the roadways that meet at a joint share one surface.
//!
//! The map gives every road its own heights: the terrain under its centerline, or solved deck heights. A drawn road
//! is level across its width, so where a side street climbs away from a wide avenue the two surfaces differ by the
//! slope times half the avenue's width, which is a step in front of the wheels. The narrower road therefore follows
//! the wider one until it has left its carriageway. Streets do so wherever they overlap; bridges and tunnels, which
//! may pass over or under a road, only around the joints they share with it.
//!
//! Heights depend only on the position and the map data around it, never on how the data is cut into tiles.

use std::collections::HashMap;

use crate::map_chunk::MapRoad;
use crate::world_tile::point_segment;

/// The narrower road returns to its own height within this distance from the edge of the wider one.
const EASE_M: f32 = 10.0;
/// Joints work up to this distance; farther ones may be missing from the data of a tile.
const JOINT_NEAR_M: f32 = 20.0;
const JOINT_REACH_M: f32 = 36.0;
/// Roads farther apart in height than this pass each other on different levels.
const SAME_LEVEL_M: f32 = 1.5;
const OTHER_LEVEL_M: f32 = 3.0;
/// A road follows a wider one, which follows a wider one, and so on.
const MAX_DEPTH: u32 = 3;

pub(crate) fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Roads that meet at a vertex.
type Joint = ([f32; 2], Vec<usize>);

/// Where the roads of a chunk meet and run, in a grid of [`CELL_M`] cells.
#[derive(Debug, Clone, Default)]
pub(crate) struct Joints {
    cells: HashMap<[i32; 2], Vec<Joint>>,
    /// Road and segment of everything that can matter in a cell, by road.
    segments: HashMap<[i32; 2], Vec<(usize, usize)>>,
}

/// At least [`JOINT_REACH_M`], so the cells around a point hold every joint that matters there.
const CELL_M: f32 = 40.0;

fn cell_of(p: [f32; 2]) -> [i32; 2] {
    p.map(|v| (v / CELL_M).floor() as i32)
}

impl Joints {
    /// The order of `roads` is the order of the map data, which is the same in every chunk.
    pub fn find(roads: &[MapRoad]) -> Self {
        let mut at: HashMap<[i32; 2], Vec<usize>> = HashMap::new();
        for (i, r) in roads.iter().enumerate() {
            for p in &r.pts {
                // Vertices are whole decimeters.
                let on = at.entry(p.map(|v| (v * 10.0).round() as i32)).or_default();
                if on.last() != Some(&i) {
                    on.push(i);
                }
            }
        }
        let mut joints: Vec<_> = at.into_iter().filter(|(_, on)| on.len() > 1).collect();
        // Hash order is random; keep the sums below deterministic.
        joints.sort_unstable();
        let mut out = Self::default();
        for (k, on) in joints {
            let p = k.map(|v| v as f32 * 0.1);
            out.cells.entry(cell_of(p)).or_default().push((p, on));
        }
        for (i, r) in roads.iter().enumerate() {
            let reach = r.width_m * 0.5 + EASE_M;
            for (k, w) in r.pts.windows(2).enumerate() {
                let lo = cell_of([0, 1].map(|a| w[0][a].min(w[1][a]) - reach));
                let hi = cell_of([0, 1].map(|a| w[0][a].max(w[1][a]) + reach));
                // A long diagonal passes far from most cells of its bounds.
                let far = reach + CELL_M * 0.75;
                for y in lo[1]..=hi[1] {
                    for x in lo[0]..=hi[0] {
                        let mid = [x, y].map(|v| (v as f32 + 0.5) * CELL_M);
                        if point_segment(mid, w[0], w[1]).0 <= far {
                            out.segments.entry([x, y]).or_default().push((i, k));
                        }
                    }
                }
            }
        }
        out
    }

    fn near(&self, p: [f32; 2]) -> impl Iterator<Item = &Joint> {
        let c = cell_of(p);
        (-1..=1).flat_map(move |y| (-1..=1).map(move |x| [c[0] + x, c[1] + y])).filter_map(|c| self.cells.get(&c)).flatten()
    }
}

/// Finished road heights of a chunk, in its coordinates.
pub(crate) struct Leveller<'a, F: Fn(f32, f32) -> f32> {
    pub roads: &'a [MapRoad],
    pub joints: &'a Joints,
    pub base: F,
}

impl<F: Fn(f32, f32) -> f32> Leveller<'_, F> {
    /// Height of road `line` at a point of its centerline where the map data says `own`.
    pub fn height(&self, line: usize, p: [f32; 2], own: f32) -> f32 {
        self.at(line, p, own, 0)
    }

    fn wider(&self, a: usize, b: usize) -> bool {
        let (ha, hb) = (self.roads[a].width_m, self.roads[b].width_m);
        ha > hb || (ha == hb && a < b)
    }

    fn at(&self, line: usize, p: [f32; 2], own: f32, depth: u32) -> f32 {
        if depth > MAX_DEPTH {
            return own;
        }
        let Some(segments) = self.joints.segments.get(&cell_of(p)) else { return own };
        let (mut sum, mut total) = (0.0f32, 1.0f32);
        for run in segments.chunk_by(|a, b| a.0 == b.0) {
            let r = run[0].0;
            if r == line || !self.wider(r, line) {
                continue;
            }
            let (d, q, z) = self.closest(run, p);
            let edge = 1.0 - smoothstep(0.0, EASE_M, d - self.roads[r].width_m * 0.5);
            if edge <= 0.0 {
                continue;
            }
            let near = if self.roads[r].z.is_none() && self.roads[line].z.is_none() { 1.0 } else { self.near_joint(r, p) };
            if near <= 0.0 {
                continue;
            }
            let delta = self.at(r, q, z, depth + 1) - own;
            let w = near * edge * (1.0 - smoothstep(SAME_LEVEL_M, OTHER_LEVEL_M, delta.abs()));
            // Full weight outvotes everything else, so all roads of a joint agree on its height.
            let u = w / (1.0 - w + 1e-3);
            sum += u * delta;
            total += u;
        }
        own + sum / total
    }

    /// How close `p` is to a joint of road `r`: 1 around it, 0 out of reach.
    fn near_joint(&self, r: usize, p: [f32; 2]) -> f32 {
        let d = self.joints.near(p).filter(|(_, on)| on.contains(&r)).map(|(j, _)| (j[0] - p[0]).hypot(j[1] - p[1])).fold(f32::MAX, f32::min);
        1.0 - smoothstep(JOINT_NEAR_M, JOINT_REACH_M, d)
    }

    /// Distance, position and own height of the closest point on some segments of a road.
    fn closest(&self, run: &[(usize, usize)], p: [f32; 2]) -> (f32, [f32; 2], f32) {
        let l = &self.roads[run[0].0];
        let (mut best, mut seg) = ((f32::MAX, 0.0f32), 0);
        for &(_, i) in run {
            let hit = point_segment(p, l.pts[i], l.pts[i + 1]);
            if hit.0 < best.0 {
                (best, seg) = (hit, i);
            }
        }
        let (a, b) = (l.pts[seg], l.pts[seg + 1]);
        let q = [0, 1].map(|k| a[k] + (b[k] - a[k]) * best.1);
        let z = match &l.z {
            Some(z) => z[seg] + (z[seg + 1] - z[seg]) * best.1,
            None => (self.base)(q[0], q[1]),
        };
        (best.0, q, z)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::RoadClass;

    /// Terrain rising 15 % to the north.
    fn slope(_x: f32, y: f32) -> f32 {
        y * 0.15
    }

    fn road(pts: &[[f32; 2]], z: Option<Vec<f32>>, width_m: f32) -> MapRoad {
        MapRoad { class: RoadClass::Residential, name: None, route: None, lanes: [1, 1], width_m, speed_kph: 50.0, flags: 0, pts: pts.to_vec(), z }
    }

    #[test]
    fn side_street_leaves_the_avenue_without_a_step() {
        let avenue = road(&[[0.0, 100.0], [100.0, 100.0], [200.0, 100.0]], None, 20.0);
        let street = road(&[[100.0, 100.0], [100.0, 180.0]], None, 6.0);
        let roads = [street, avenue];
        let l = Leveller { roads: &roads, joints: &Joints::find(&roads), base: slope };
        let z = |y: f32| l.height(0, [100.0, y], slope(100.0, y));
        // Level with the avenue up to its kerb, back on the terrain further on, and never steep in between.
        assert!((z(100.0) - 15.0).abs() < 0.01);
        assert!((z(109.5) - 15.0).abs() < 0.05, "{}", z(109.5));
        assert!((z(125.0) - slope(0.0, 125.0)).abs() < 0.05);
        for i in 0..80 {
            let y = 100.0 + i as f32;
            assert!((z(y + 1.0) - z(y)).abs() < 0.5, "{y}");
        }
        // The avenue does not move.
        assert_eq!(l.height(1, [100.0, 100.0], 15.0), 15.0);
    }

    #[test]
    fn roads_of_a_joint_agree_and_other_levels_are_left_alone() {
        let roads = [
            road(&[[0.0, 100.0], [100.0, 100.0]], Some(vec![20.0, 15.2]), 12.0),
            road(&[[100.0, 100.0], [200.0, 100.0]], None, 12.0),
            road(&[[100.0, 100.0], [100.0, 30.0]], None, 6.0),
            road(&[[60.0, 40.0], [60.0, 160.0]], None, 6.0),
        ];
        let l = Leveller { roads: &roads, joints: &Joints::find(&roads), base: slope };
        let at_joint = [0, 1, 2].map(|i| l.height(i, [100.0, 100.0], if i == 0 { 15.2 } else { 15.0 }));
        assert!(at_joint.iter().all(|z| (z - at_joint[0]).abs() < 0.01), "{at_joint:?}");
        // The street passing under the deck close to its end stays on the ground.
        let under = slope(60.0, 100.0);
        assert!((l.height(3, [60.0, 100.0], under - 3.0) - (under - 3.0)).abs() < 0.01);
    }
}
