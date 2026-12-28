//! Procedural infill for built-up areas where OpenStreetMap has streets or land use but no buildings.
//!
//! Lots are laid out in rows along the streets of the tile and only where an occupancy grid says the
//! ground is free, so mapped buildings, roads, rails and water always win. Every generated building is
//! flagged `synthetic`.

use crate::contracts::{BuildingUsage, RoadClass, TileV1, TILE_SIZE_M};
use crate::map_chunk::Cover;
use crate::pcg_interior::SplitMix64;
use crate::road_graph::point_in_polygon;
use crate::world_tile::{push_building, NewBuilding, RoadStructure, TileDetail, TileSource};

const CELL_M: f32 = 4.0;
const CELLS: i32 = (TILE_SIZE_M as f32 / CELL_M) as i32;
/// Marks generated ids; real OSM ids are far below this bit.
pub const SYNTHETIC_ID_BIT: u64 = 1 << 62;
const MAX_LOTS: usize = 260;

/// Boolean raster of the tile telling where nothing may be built.
pub(crate) struct Occupancy(Vec<bool>);

impl Occupancy {
    pub(crate) fn of_tile(tile: &TileV1, detail: &TileDetail, road_margin: f32) -> Self {
        let mut grid = Self(vec![false; (CELLS * CELLS) as usize]);
        for (road, ex) in tile.roads.iter().zip(&detail.roads) {
            if ex.structure == RoadStructure::Tunnel {
                continue;
            }
            for w in ex.profile.windows(2) {
                grid.mark_line([w[0][0], w[0][1]], [w[1][0], w[1][1]], road.width_m * 0.5 + road_margin);
            }
        }
        for rail in &detail.rails {
            if rail.structure != RoadStructure::Tunnel {
                for w in rail.pts.windows(2) {
                    grid.mark_line([w[0][0], w[0][1]], [w[1][0], w[1][1]], 6.0);
                }
            }
        }
        for b in &tile.buildings {
            grid.mark_polygon(&b.footprint);
        }
        if detail.ground.has_water {
            for y in 0..CELLS {
                for x in 0..CELLS {
                    let (cx, cy) = ((x as f32 + 0.5) * CELL_M, (y as f32 + 0.5) * CELL_M);
                    if detail.ground.water_at(cx, cy).is_some() || detail.ground.height(cx, cy) < 0.3 {
                        grid.0[(y * CELLS + x) as usize] = true;
                    }
                }
            }
        }
        grid
    }

    fn cell(v: f32) -> i32 {
        (v / CELL_M).floor() as i32
    }

    fn mark_line(&mut self, a: [f32; 2], b: [f32; 2], half: f32) {
        let lo = |p: f32, q: f32| Self::cell(p.min(q) - half).max(0);
        let hi = |p: f32, q: f32| Self::cell(p.max(q) + half).min(CELLS - 1);
        for y in lo(a[1], b[1])..=hi(a[1], b[1]) {
            for x in lo(a[0], b[0])..=hi(a[0], b[0]) {
                let c = [(x as f32 + 0.5) * CELL_M, (y as f32 + 0.5) * CELL_M];
                if crate::world_tile::point_segment(c, a, b).0 <= half {
                    self.0[(y * CELLS + x) as usize] = true;
                }
            }
        }
    }

    pub(crate) fn mark_polygon(&mut self, poly: &[[f64; 2]]) {
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        for p in poly {
            for k in 0..2 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        for y in Self::cell(lo[1] as f32).max(0)..=Self::cell(hi[1] as f32).min(CELLS - 1) {
            for x in Self::cell(lo[0] as f32).max(0)..=Self::cell(hi[0] as f32).min(CELLS - 1) {
                let c = [
                    (f64::from(x) + 0.5) * f64::from(CELL_M),
                    (f64::from(y) + 0.5) * f64::from(CELL_M),
                ];
                if point_in_polygon(c, poly) {
                    self.0[(y * CELLS + x) as usize] = true;
                }
            }
        }
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            self.mark_line([a[0] as f32, a[1] as f32], [b[0] as f32, b[1] as f32], 1.5);
        }
    }

    pub(crate) fn is_free(&self, x: f32, y: f32) -> bool {
        let (cx, cy) = (Self::cell(x), Self::cell(y));
        (0..CELLS).contains(&cx) && (0..CELLS).contains(&cy) && !self.0[(cy * CELLS + cx) as usize]
    }
}

/// Oriented rectangle, counter-clockwise, front edge (index 0) towards the street.
fn lot_corners(front: [f32; 2], along: [f32; 2], away: [f32; 2], w: f32, d: f32) -> [[f32; 2]; 4] {
    let at = |u: f32, v: f32| {
        [
            front[0] + along[0] * u + away[0] * v,
            front[1] + along[1] * u + away[1] * v,
        ]
    };
    let (h, quad) = (w * 0.5, along[0] * away[1] - along[1] * away[0]);
    if quad > 0.0 {
        [at(-h, 0.0), at(h, 0.0), at(h, d), at(-h, d)]
    } else {
        [at(h, 0.0), at(-h, 0.0), at(-h, d), at(h, d)]
    }
}

pub(crate) fn fill_lots(tile: &mut TileV1, detail: &mut TileDetail, origin: [f64; 2]) {
    if detail.source == TileSource::Fallback || !detail.ground.cover.iter().any(|c| c.is_built_up() || *c == Cover::Farmland) {
        return;
    }
    let mut grid = Occupancy::of_tile(tile, detail, 2.6);
    let real: Vec<[f32; 2]> = tile
        .buildings
        .iter()
        .map(|b| {
            let n = b.footprint.len() as f64;
            let s = b.footprint.iter().fold([0.0; 2], |a, p| [a[0] + p[0], a[1] + p[1]]);
            [(s[0] / n) as f32, (s[1] / n) as f32]
        })
        .collect();
    let mut rng = SplitMix64::new(
        ((tile.tile_id[0] as u64) << 32 ^ tile.tile_id[1] as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15),
    );
    // Regional tiles have no back streets, so rows continue into the block.
    let rows = if detail.source == TileSource::Region { 6 } else { 2 };
    struct Frontage {
        a: [f32; 2],
        dir: [f32; 2],
        len: f32,
        half: f32,
        class: RoadClass,
    }
    let mut frontages: Vec<Frontage> = Vec::new();
    for (road, ex) in tile.roads.iter().zip(&detail.roads) {
        if ex.structure != RoadStructure::Ground || ex.is_link || road.road_class == RoadClass::Motorway {
            continue;
        }
        for w in road.centerline.windows(2) {
            let (dx, dy) = ((w[1][0] - w[0][0]) as f32, (w[1][1] - w[0][1]) as f32);
            let len = (dx * dx + dy * dy).sqrt();
            if len > 6.0 {
                frontages.push(Frontage {
                    a: [w[0][0] as f32, w[0][1] as f32],
                    dir: [dx / len, dy / len],
                    len,
                    half: road.width_m * 0.5,
                    class: road.road_class,
                });
            }
        }
    }

    let mut placed: Vec<NewBuilding> = Vec::new();
    for row in 0..rows {
        for f in &frontages {
            for side in [-1.0f32, 1.0] {
                let away = [-f.dir[1] * side, f.dir[0] * side];
                let mut s = rng.next_f32() * 4.0;
                while s < f.len && placed.len() < MAX_LOTS {
                    let main = matches!(f.class, RoadClass::Arterial | RoadClass::Secondary);
                    let w = if main { 7.0 + rng.next_f32() * 14.0 } else { 5.0 + rng.next_f32() * 9.0 };
                    let d = 11.0 + rng.next_f32() * 7.0;
                    let set_back = f.half + if main { 5.2 } else { 3.0 } + row as f32 * 21.0;
                    let mid = s + w * 0.5;
                    s += w + if rng.next_f32() < 0.12 { 5.0 } else { 0.25 };
                    let front = [
                        f.a[0] + f.dir[0] * mid + away[0] * set_back,
                        f.a[1] + f.dir[1] * mid + away[1] * set_back,
                    ];
                    let center = [front[0] + away[0] * d * 0.5, front[1] + away[1] * d * 0.5];
                    if !(1.0..255.0).contains(&center[0]) || !(1.0..255.0).contains(&center[1]) {
                        continue;
                    }
                    let keep = match detail.ground.cover_at(center[0], center[1]) {
                        Cover::Urban => 0.93,
                        Cover::Industrial => 0.5,
                        Cover::Farmland if row == 0 => 0.05,
                        Cover::Open if row == 0 => 0.1,
                        _ => 0.0,
                    };
                    if rng.next_f32() >= keep {
                        continue;
                    }
                    // Where mappers have drawn the block, gaps are real gaps.
                    if real.iter().any(|r| (r[0] - center[0]).powi(2) + (r[1] - center[1]).powi(2) < 34.0 * 34.0) {
                        continue;
                    }
                    let corners = lot_corners(front, f.dir, away, w, d);
                    let free = (0..=3).all(|i| {
                        (0..=3).all(|j| {
                            let (u, v) = (i as f32 / 3.0, j as f32 / 3.0);
                            let p = |k: usize| {
                                (corners[0][k] * (1.0 - u) + corners[1][k] * u) * (1.0 - v)
                                    + (corners[3][k] * (1.0 - u) + corners[2][k] * u) * v
                            };
                            grid.is_free(p(0), p(1))
                        })
                    });
                    if !free {
                        continue;
                    }
                    let g = &detail.ground;
                    let hs = corners.map(|c| g.height(c[0], c[1]));
                    let (lo, hi) = hs.iter().fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(*v), h.max(*v)));
                    if hi - lo > 5.0 {
                        continue;
                    }
                    let industrial = g.cover_at(center[0], center[1]) == Cover::Industrial;
                    let rural = matches!(g.cover_at(center[0], center[1]), Cover::Farmland | Cover::Open);
                    let floors = if industrial || rural {
                        1 + rng.gen_range_usize(3)
                    } else if main && row == 0 {
                        match rng.next_f32() {
                            r if r < 0.72 => 3 + rng.gen_range_usize(4),
                            r if r < 0.94 => 7 + rng.gen_range_usize(6),
                            _ => 13 + rng.gen_range_usize(8),
                        }
                    } else {
                        2 + rng.gen_range_usize(4)
                    } as u32;
                    let usage = if main && row == 0 && rng.next_f32() < 0.4 {
                        BuildingUsage::Commercial
                    } else {
                        BuildingUsage::Residential
                    };
                    let footprint: Vec<[f64; 2]> = corners.iter().map(|c| [f64::from(c[0]), f64::from(c[1])]).collect();
                    grid.mark_polygon(&footprint);
                    placed.push(NewBuilding {
                        osm_id: SYNTHETIC_ID_BIT | (rng.next_u64() >> 3),
                        name: None,
                        footprint,
                        floors,
                        usage,
                        shops: Vec::new(),
                        synthetic: true,
                    });
                }
            }
        }
    }
    for b in placed {
        push_building(tile, detail, origin, b);
    }
}

#[cfg(test)]
mod tests {
    use crate::map_chunk::{tests::sample_city_chunk, ChunkLevel, MapChunk};
    use crate::road_graph::point_in_polygon;
    use crate::world_tile::{build_world_tile, point_segment, RoadStructure};

    #[test]
    fn infill_never_overlaps_roads_and_is_marked() {
        let mut raw = sample_city_chunk();
        raw.buildings.clear();
        let chunk = MapChunk::decode(&raw);
        let t = build_world_tile([41, 80], None, Some(&chunk));
        assert!(t.tile.buildings.len() >= 8, "{} lots", t.tile.buildings.len());
        assert!(t.detail.buildings.iter().all(|b| b.synthetic));
        assert!(t.tile.buildings.iter().all(|b| b.osm_id & super::SYNTHETIC_ID_BIT != 0));
        for b in &t.tile.buildings {
            for (road, ex) in t.tile.roads.iter().zip(&t.detail.roads) {
                if ex.structure != RoadStructure::Ground {
                    continue;
                }
                for w in road.centerline.windows(2) {
                    for p in &b.footprint {
                        let d = point_segment(
                            [p[0] as f32, p[1] as f32],
                            [w[0][0] as f32, w[0][1] as f32],
                            [w[1][0] as f32, w[1][1] as f32],
                        )
                        .0;
                        assert!(d > road.width_m * 0.5, "corner on the carriageway");
                    }
                    assert!(!point_in_polygon(w[0], &b.footprint));
                }
            }
        }
    }

    #[test]
    fn mapped_blocks_are_left_alone() {
        let chunk = MapChunk::decode(&sample_city_chunk());
        assert_eq!(chunk.level, ChunkLevel::City);
        let t = build_world_tile([40, 80], None, Some(&chunk));
        let real = t.tile.buildings.iter().position(|b| b.osm_id == 77).unwrap();
        assert!(!t.detail.buildings[real].synthetic);
        let c = |i: usize| {
            let f = &t.tile.buildings[i].footprint;
            let n = f.len() as f64;
            [f.iter().map(|p| p[0]).sum::<f64>() / n, f.iter().map(|p| p[1]).sum::<f64>() / n]
        };
        for i in 0..t.tile.buildings.len() {
            if i != real {
                let (a, b) = (c(i), c(real));
                assert!((a[0] - b[0]).hypot(a[1] - b[1]) > 30.0);
            }
        }
    }
}
