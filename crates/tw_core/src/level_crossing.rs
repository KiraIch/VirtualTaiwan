//! Places where a street crosses a railway at grade (平交道), and when their gates are down.

use crate::contracts::{RoadClass, TileV1};
use crate::map_chunk::RailKind;
use crate::rail_network::{service, TrainCar};
use crate::world_tile::{RoadStructure, TileRail, TileRoad};

/// The bells start this long before the train arrives.
const NOTICE_S: f64 = 13.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LevelCrossing {
    pub pos: [f32; 2],
    pub z: f32,
    /// Unit direction of the road.
    pub dir: [f32; 2],
    pub half_width: f32,
    /// Half the length of road the tracks take up.
    pub half_tracks: f32,
}

/// Parallel tracks count as one crossing.
pub(crate) fn find(tile: &TileV1, roads: &[TileRoad], rails: &[TileRail]) -> Vec<LevelCrossing> {
    let mut out = Vec::new();
    let tracks: Vec<&TileRail> = rails.iter().filter(|r| r.structure == RoadStructure::Ground && matches!(r.kind, RailKind::Mainline | RailKind::Narrow)).collect();
    if tracks.is_empty() {
        return out;
    }
    for (road, ex) in tile.roads.iter().zip(roads) {
        if ex.structure != RoadStructure::Ground || road.road_class == RoadClass::Motorway || road.width_m < 2.5 {
            continue;
        }
        // Position, direction of the road, and the clearance one track needs at its angle.
        let mut hits: Vec<([f32; 3], [f32; 2], f32)> = Vec::new();
        for w in ex.profile.windows(2) {
            let d = [w[1][0] - w[0][0], w[1][1] - w[0][1]];
            let len = d[0].hypot(d[1]);
            if len < 0.1 {
                continue;
            }
            for q in tracks.iter().flat_map(|r| r.pts.windows(2)) {
                let e = [q[1][0] - q[0][0], q[1][1] - q[0][1]];
                let cross = d[0] * e[1] - d[1] * e[0];
                let sin = cross.abs() / (len * e[0].hypot(e[1])).max(1e-4);
                if sin < 0.3 {
                    continue;
                }
                let o = [q[0][0] - w[0][0], q[0][1] - w[0][1]];
                let (t, u) = ((o[0] * e[1] - o[1] * e[0]) / cross, (o[0] * d[1] - o[1] * d[0]) / cross);
                let (z, rail_z) = (w[0][2] + (w[1][2] - w[0][2]) * t, q[0][2] + (q[1][2] - q[0][2]) * u);
                if (0.0..1.0).contains(&t) && (0.0..1.0).contains(&u) && (z - rail_z).abs() < 2.5 {
                    hits.push(([w[0][0] + d[0] * t, w[0][1] + d[1] * t, rail_z], [d[0] / len, d[1] / len], 2.2 / sin));
                }
            }
        }
        while let Some(first) = hits.pop() {
            let dir = first.1;
            let along = |p: &[f32; 3]| (p[0] - first.0[0]) * dir[0] + (p[1] - first.0[1]) * dir[1];
            let (mut lo, mut hi) = (-first.2, first.2);
            hits.retain(|h| {
                let near = (h.0[0] - first.0[0]).hypot(h.0[1] - first.0[1]) < 24.0;
                if near {
                    let s = along(&h.0);
                    (lo, hi) = (lo.min(s - h.2), hi.max(s + h.2));
                }
                !near
            });
            let mid = (lo + hi) * 0.5;
            out.push(LevelCrossing {
                pos: [first.0[0] + dir[0] * mid, first.0[1] + dir[1] * mid],
                z: first.0[2],
                dir,
                half_width: road.width_m * 0.5,
                half_tracks: (hi - lo) * 0.5,
            });
        }
    }
    out
}

/// A train passes the point within the next seconds, or stands on it.
pub fn is_closed(cars: &[TrainCar], at: [f64; 2]) -> bool {
    cars.iter().filter(|c| matches!(c.kind, RailKind::Mainline | RailKind::Narrow)).any(|c| {
        let (speed, _, _, len) = service(c.kind);
        let d = [at[0] - c.pos[0], at[1] - c.pos[1]];
        let ahead = d[0] * c.dir[0] + d[1] * c.dir[1];
        let aside = (d[0] * c.dir[1] - d[1] * c.dir[0]).abs();
        // Tracks bend, so a distant train may lie off the straight line.
        ahead > -len * 0.5 - 4.0 && ahead < speed * NOTICE_S && aside < 14.0 + 0.12 * ahead.max(0.0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_chunk::tests::sample_city_chunk;
    use crate::map_chunk::MapChunk;
    use crate::world_tile::build_world_tile;

    fn car(x: f64) -> TrainCar {
        TrainCar { line: 0, train: 0, car: 0, cars: 1, kind: RailKind::Mainline, pos: [x, 0.0, 0.0], dir: [1.0, 0.0, 0.0] }
    }

    #[test]
    fn gates_close_before_the_train_and_open_behind_it() {
        assert!(!is_closed(&[car(-400.0)], [0.0, 0.0]));
        assert!(is_closed(&[car(-250.0)], [0.0, 0.0]));
        assert!(is_closed(&[car(5.0)], [0.0, 0.0]));
        assert!(!is_closed(&[car(20.0)], [0.0, 0.0]));
        assert!(!is_closed(&[car(-50.0)], [0.0, 60.0]));
    }

    #[test]
    fn double_tracks_make_one_crossing_per_street() {
        let mut t = build_world_tile([40, 80], None, Some(&MapChunk::decode(&sample_city_chunk())));
        let i = t.detail.roads.iter().position(|r| r.structure == RoadStructure::Ground).expect("street");
        t.tile.roads = vec![t.tile.roads[i].clone()];
        t.detail.roads = vec![t.detail.roads[i].clone()];
        let p = &t.detail.roads[0].profile;
        let (a, b) = (p[0], p[1]);
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        let d = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
        let rail = |s: f32| {
            let m = [a[0] + d[0] * s, a[1] + d[1] * s];
            TileRail { kind: RailKind::Mainline, name: None, structure: RoadStructure::Ground, pts: vec![[m[0] - d[1] * 30.0, m[1] + d[0] * 30.0, a[2]], [m[0] + d[1] * 30.0, m[1] - d[0] * 30.0, a[2]]] }
        };
        let found = find(&t.tile, &t.detail.roads, &[rail(len * 0.5), rail(len * 0.5 + 0.8)]);
        assert_eq!(found.len(), 1);
        assert!((found[0].half_tracks - 2.6).abs() < 0.1, "{:?}", found[0]);
        let bridge = TileRail { structure: RoadStructure::Bridge, ..rail(len * 0.5) };
        assert!(find(&t.tile, &t.detail.roads, &[bridge]).is_empty());
    }
}
