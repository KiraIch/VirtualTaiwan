//! Software-drawn neighbourhood map: land, water, buildings, roads and rails as an RGBA image, north up.

use crate::contracts::{RoadClass, TILE_SIZE_M};
use crate::landmarks;
use crate::map_chunk::{Cover, MapChunk, MapOverview};
use crate::street_layout::{ItemKind, SignKind};
use crate::world_tile::{RoadStructure, WorldTile, GROUND_RES};

type Rgb = [u8; 3];
const LAND: Rgb = [226, 224, 214];
const GREEN: Rgb = [190, 212, 168];
const WATER: Rgb = [138, 180, 208];
const BUILDING: Rgb = [196, 188, 176];
const BUILDING_EDGE: Rgb = [164, 154, 142];
const RAIL: Rgb = [96, 96, 108];

/// Square map section.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapView {
    /// World meters at the middle of the image.
    pub center: [f64; 2],
    pub m_per_px: f64,
    /// Edge length of the image.
    pub px: usize,
}

impl MapView {
    /// Image position of a world point, `[right, down]`.
    pub fn to_px(&self, p: [f64; 2]) -> [f32; 2] {
        let half = self.px as f64 * 0.5;
        [((p[0] - self.center[0]) / self.m_per_px + half) as f32, (half - (p[1] - self.center[1]) / self.m_per_px) as f32]
    }

    /// World point under an image position.
    pub fn to_world(&self, p: [f32; 2]) -> [f64; 2] {
        let half = self.px as f64 * 0.5;
        [self.center[0] + (f64::from(p[0]) - half) * self.m_per_px, self.center[1] + (half - f64::from(p[1])) * self.m_per_px]
    }

    /// Tiles (inclusive) the image touches.
    pub fn tiles(&self) -> [[i32; 2]; 2] {
        let r = self.px as f64 * 0.5 * self.m_per_px;
        let t = |v: f64| (v / TILE_SIZE_M).floor() as i32;
        [[t(self.center[0] - r), t(self.center[1] - r)], [t(self.center[0] + r), t(self.center[1] + r)]]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkerKind {
    Landmark,
    Station,
    Place,
}

/// Named place worth showing on the map.
#[derive(Debug, Clone, PartialEq)]
pub struct Marker {
    pub kind: MarkerKind,
    pub name: String,
    pub pos: [f64; 2],
}

struct Canvas {
    px: usize,
    data: Vec<u8>,
}

impl Canvas {
    fn put(&mut self, x: i32, y: i32, c: Rgb) {
        let n = self.px as i32;
        if (0..n).contains(&x) && (0..n).contains(&y) {
            let i = (y * n + x) as usize * 4;
            self.data[i..i + 3].copy_from_slice(&c);
        }
    }

    fn polygon(&mut self, p: &[[f32; 2]], c: Rgb) {
        let (lo, hi) = p.iter().fold((f32::MAX, f32::MIN), |a, q| (a.0.min(q[1]), a.1.max(q[1])));
        let mut xs: Vec<f32> = Vec::with_capacity(8);
        for y in (lo.floor().max(0.0) as i32)..=(hi.ceil().min(self.px as f32 - 1.0) as i32) {
            let fy = y as f32 + 0.5;
            xs.clear();
            for i in 0..p.len() {
                let (a, b) = (p[i], p[(i + 1) % p.len()]);
                if (a[1] > fy) != (b[1] > fy) {
                    xs.push(a[0] + (b[0] - a[0]) * (fy - a[1]) / (b[1] - a[1]));
                }
            }
            xs.sort_by(f32::total_cmp);
            for s in xs.as_chunks::<2>().0 {
                for x in (s[0].round().max(0.0) as i32)..(s[1].round().min(self.px as f32) as i32) {
                    self.put(x, y, c);
                }
            }
        }
    }

    /// Line with round ends, `w` pixels wide.
    fn line(&mut self, a: [f32; 2], b: [f32; 2], w: f32, c: Rgb) {
        let r = (w * 0.5).max(0.5);
        let n = self.px as f32 - 1.0;
        let range = |k: usize| ((a[k].min(b[k]) - r).floor().max(0.0) as i32, (a[k].max(b[k]) + r).ceil().min(n) as i32);
        let ((x0, x1), (y0, y1)) = (range(0), range(1));
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len2 = (dx * dx + dy * dy).max(1e-6);
        for y in y0..=y1 {
            for x in x0..=x1 {
                let (px, py) = (x as f32 + 0.5 - a[0], y as f32 + 0.5 - a[1]);
                let t = ((px * dx + py * dy) / len2).clamp(0.0, 1.0);
                if (px - dx * t).powi(2) + (py - dy * t).powi(2) <= r * r {
                    self.put(x, y, c);
                }
            }
        }
    }
}

fn corner(t: &WorldTile) -> [f64; 2] {
    t.tile.tile_id.map(|v| f64::from(v) * TILE_SIZE_M)
}

/// Draws the loaded tiles; areas without a tile stay transparent.
pub fn render<'a>(view: &MapView, tiles: impl Iterator<Item = &'a WorldTile> + Clone) -> Vec<u8> {
    let mut c = Canvas { px: view.px, data: vec![0; view.px * view.px * 4] };
    let step = TILE_SIZE_M / (GROUND_RES - 1) as f64;
    for t in tiles.clone() {
        let o = corner(t);
        let g = &t.detail.ground;
        let [x0, y1] = view.to_px(o);
        let [x1, y0] = view.to_px([o[0] + TILE_SIZE_M, o[1] + TILE_SIZE_M]);
        let span = |a: f32, b: f32| (a.round().max(0.0) as usize)..(b.round().clamp(0.0, view.px as f32) as usize);
        for y in span(y0, y1) {
            for x in span(x0, x1) {
                // Land cover is much coarser than a pixel: every second one repeats its neighbour.
                if x & 1 == 1 && x > 0 && c.data[(y * view.px + x) * 4 - 1] == 255 {
                    let i = (y * view.px + x) * 4;
                    c.data.copy_within(i - 4..i, i);
                    continue;
                }
                let (lx, ly) = ((x as f32 + 0.5 - x0) * view.m_per_px as f32, (y1 - y as f32 - 0.5) * view.m_per_px as f32);
                let cover = g.cover_at(lx, ly);
                let wet = cover.is_wet() || (g.has_water && g.water_at(lx, ly).is_some());
                let col = match cover {
                    _ if wet => WATER,
                    Cover::Forest | Cover::Park | Cover::Farmland => GREEN,
                    _ => LAND,
                };
                let i = (y * view.px + x) * 4;
                c.data[i..i + 3].copy_from_slice(&col);
                c.data[i + 3] = 255;
            }
        }
        // Light relief makes hills readable.
        if g.heights.iter().copied().fold(f32::MIN, f32::max) - g.heights.iter().copied().fold(f32::MAX, f32::min) > 12.0 {
            for y in span(y0, y1) {
                for x in span(x0, x1) {
                    let (lx, ly) = ((x as f32 + 0.5 - x0) * view.m_per_px as f32, (y1 - y as f32 - 0.5) * view.m_per_px as f32);
                    let d = step as f32;
                    let k = 1.0 + ((g.height(lx + d, ly - d) - g.height(lx - d, ly + d)) * 0.012).clamp(-0.22, 0.1);
                    let i = (y * view.px + x) * 4;
                    for v in &mut c.data[i..i + 3] {
                        *v = (f32::from(*v) * k).clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
    }
    let local = |o: [f64; 2], x: f64, y: f64| view.to_px([o[0] + x, o[1] + y]);
    if view.m_per_px < 3.0 {
        for t in tiles.clone() {
            let o = corner(t);
            for b in &t.tile.buildings {
                let p: Vec<[f32; 2]> = b.footprint.iter().map(|q| local(o, q[0], q[1])).collect();
                c.polygon(&p, BUILDING);
                if view.m_per_px < 1.2 {
                    for i in 0..p.len() {
                        c.line(p[i], p[(i + 1) % p.len()], 1.0, BUILDING_EDGE);
                    }
                }
            }
        }
    }
    // Minor roads first, casings below fills.
    let rank = |k: RoadClass| match k {
        RoadClass::Motorway => 4,
        RoadClass::Arterial => 3,
        RoadClass::Secondary => 2,
        RoadClass::Residential => 1,
        _ => 0,
    };
    let fill: [Rgb; 5] = [[236, 232, 224], [255, 255, 255], [255, 238, 170], [252, 206, 116], [238, 146, 96]];
    let edge: [Rgb; 5] = [[206, 200, 190], [190, 186, 178], [214, 178, 92], [204, 146, 62], [178, 88, 52]];
    for (level, (fill, edge)) in fill.into_iter().zip(edge).enumerate() {
        if view.m_per_px > 3.0 && level == 0 {
            continue;
        }
        for (casing, col) in [(1.4, edge), (0.0, fill)] {
            for t in tiles.clone() {
                let o = corner(t);
                for (r, e) in t.tile.roads.iter().zip(&t.detail.roads) {
                    if rank(r.road_class) != level || e.structure == RoadStructure::Tunnel {
                        continue;
                    }
                    let w = (r.width_m / view.m_per_px as f32).max(1.0 + level as f32 * 0.5) + casing;
                    for s in r.centerline.windows(2) {
                        c.line(local(o, s[0][0], s[0][1]), local(o, s[1][0], s[1][1]), w, col);
                    }
                }
            }
        }
    }
    for t in tiles {
        let o = corner(t);
        for r in t.detail.rails.iter().filter(|r| r.structure != RoadStructure::Tunnel) {
            for s in r.pts.windows(2) {
                c.line(local(o, f64::from(s[0][0]), f64::from(s[0][1])), local(o, f64::from(s[1][0]), f64::from(s[1][1])), 1.6, RAIL);
            }
        }
    }
    c.data
}

/// The whole island from the coarse terrain model, with county borders and the main roads of the loaded regions.
pub fn overview<'a>(view: &MapView, map: Option<&MapOverview>, chunks: impl Iterator<Item = &'a MapChunk> + Clone) -> Vec<u8> {
    let n = view.px;
    let mut c = Canvas { px: n, data: vec![255; n * n * 4] };
    // Neighbouring pixels share a sample: the model is much coarser than the picture.
    const CELL: usize = 2;
    let cells = n.div_ceil(CELL);
    let at = |x: usize, y: usize| view.to_world([(x * CELL) as f32 + 1.0, (y * CELL) as f32 + 1.0]);
    let mut above: Vec<Option<&str>> = vec![None; cells];
    let mut north = vec![0.0f32; cells];
    for y in 0..cells {
        let mut left = None;
        for x in 0..cells {
            let [e, no] = at(x, y);
            let h = map.map_or(0.0, |m| m.height(e, no));
            let county = map.and_then(|m| m.county(e, no));
            let col = if county.is_none() && h <= 0.5 {
                WATER
            } else {
                // Lowland, hills, mountains; lit from the north-west.
                let k = (h / 1_800.0).clamp(0.0, 1.0).sqrt();
                let lit = 1.0 + ((h - north[x]) / (view.m_per_px as f32 * 2.0).max(60.0) * 1.2).clamp(-0.22, 0.16);
                let mix = |a: u8, b: u8| ((f32::from(a) + (f32::from(b) - f32::from(a)) * k) * lit).clamp(0.0, 255.0) as u8;
                [mix(232, 150), mix(232, 168), mix(214, 128)]
            };
            let border = county.is_some() && ((y > 0 && above[x].is_some() && above[x] != county) || (left.is_some() && left != county));
            let col = if border { [150, 128, 150] } else { col };
            for dy in 0..CELL {
                for dx in 0..CELL {
                    c.put((x * CELL + dx) as i32, (y * CELL + dy) as i32, col);
                }
            }
            (north[x], above[x], left) = (h, county, county);
        }
    }
    let shown = |k: RoadClass| match k {
        RoadClass::Motorway => Some(([238, 146, 96], 2.6)),
        RoadClass::Arterial if view.m_per_px < 90.0 => Some(([250, 196, 100], 1.8)),
        RoadClass::Secondary if view.m_per_px < 22.0 => Some(([255, 240, 190], 1.4)),
        _ => None,
    };
    for ch in chunks {
        let o = ch.origin_m();
        for r in ch.roads.iter().filter(|r| !r.is_tunnel()) {
            let Some((col, w)) = shown(r.class) else { continue };
            for s in r.pts.windows(2) {
                let p = |q: [f32; 2]| view.to_px([o[0] + f64::from(q[0]), o[1] + f64::from(q[1])]);
                c.line(p(s[0]), p(s[1]), w, col);
            }
        }
    }
    c.data
}

/// Copies the pixels of `top` that are drawn.
pub fn lay_over(base: &mut [u8], top: &[u8]) {
    for (b, t) in base.as_chunks_mut::<4>().0.iter_mut().zip(top.as_chunks::<4>().0) {
        if t[3] == 255 {
            *b = *t;
        }
    }
}

/// Polyline through world points over a finished picture.
pub fn stroke(view: &MapView, data: Vec<u8>, pts: &[[f64; 2]], width_px: f32, color: [u8; 3]) -> Vec<u8> {
    let mut c = Canvas { px: view.px, data };
    for s in pts.windows(2) {
        c.line(view.to_px(s[0]), view.to_px(s[1]), width_px, color);
    }
    c.data
}

/// Round mark with a white rim at a world point.
pub fn dot(view: &MapView, data: Vec<u8>, at: [f64; 2], radius_px: f32, color: [u8; 3]) -> Vec<u8> {
    let mut c = Canvas { px: view.px, data };
    let p = view.to_px(at);
    c.line(p, p, radius_px * 2.0 + 2.5, [255, 255, 255]);
    c.line(p, p, radius_px * 2.0, color);
    c.data
}

/// Landmarks, stations and attractions inside the view, closest to its center first.
pub fn markers<'a>(view: &MapView, tiles: impl Iterator<Item = &'a WorldTile>) -> Vec<Marker> {
    let r = view.px as f64 * 0.5 * view.m_per_px;
    let mut out: Vec<Marker> = landmarks::all()
        .iter()
        .map(|l| Marker {
            kind: MarkerKind::Landmark,
            name: l.name.to_string(),
            pos: l.pos,
        })
        .collect();
    for t in tiles {
        let o = corner(t);
        let exits: Vec<[f32; 3]> = t.detail.items.iter().filter(|i| i.kind == ItemKind::MetroExit).map(|i| i.pos).collect();
        for s in t.detail.signs.iter().filter(|s| s.kind == SignKind::Plate) {
            let near_exit = exits.iter().any(|e| (e[0] - s.pos[0]).hypot(e[1] - s.pos[1]) < 60.0);
            out.push(Marker {
                kind: if near_exit || s.zh.ends_with('站') { MarkerKind::Station } else { MarkerKind::Place },
                name: s.zh.clone(),
                pos: [o[0] + f64::from(s.pos[0]), o[1] + f64::from(s.pos[1])],
            });
        }
    }
    let d = |m: &Marker| (m.pos[0] - view.center[0]).hypot(m.pos[1] - view.center[1]);
    out.retain(|m| (m.pos[0] - view.center[0]).abs() < r && (m.pos[1] - view.center[1]).abs() < r);
    let order = |k: MarkerKind| u8::from(k == MarkerKind::Place);
    out.sort_by(|a, b| order(a.kind).cmp(&order(b.kind)).then(d(a).total_cmp(&d(b))));
    let mut seen = std::collections::HashSet::new();
    out.retain(|m| seen.insert(m.name.clone()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_chunk::{tests::sample_city_chunk, MapChunk};
    use crate::world_tile::build_world_tile;

    #[test]
    fn the_map_shows_water_roads_and_buildings_where_they_are() {
        let chunk = MapChunk::decode(&sample_city_chunk());
        let tiles = [build_world_tile([40, 80], None, Some(&chunk)), build_world_tile([40, 81], None, Some(&chunk))];
        let origin = [40.0 * TILE_SIZE_M, 80.0 * TILE_SIZE_M];
        let view = MapView { center: [origin[0] + 128.0, origin[1] + 160.0], m_per_px: 1.0, px: 240 };
        let img = render(&view, tiles.iter());
        assert_eq!(img.len(), 240 * 240 * 4);
        let at = |x: f64, y: f64| {
            let p = view.to_px([origin[0] + x, origin[1] + y]);
            let i = (p[1] as usize * 240 + p[0] as usize) * 4;
            [img[i], img[i + 1], img[i + 2]]
        };
        assert_eq!(at(180.0, 128.0), [252, 206, 116], "avenue");
        assert_eq!(at(146.0, 149.0), BUILDING, "restaurant");
        assert_eq!(at(20.0, 240.0), WATER, "river");
        // North is up.
        assert!(view.to_px([origin[0] + 128.0, origin[1] + 250.0])[1] < 120.0);
        assert_eq!(view.tiles(), [[40, 80], [40, 81]]);
    }

    #[test]
    fn overlays_hit_the_same_place_as_the_view() {
        let view = MapView { center: [5_000.0, 9_000.0], m_per_px: 2.0, px: 100 };
        let p = [5_040.0, 8_960.0];
        let q = view.to_px(p);
        assert_eq!(q, [70.0, 70.0]);
        assert_eq!(view.to_world(q), p);
        let base = overview(&view, None, std::iter::empty());
        let at = |d: &[u8], x: usize, y: usize| [d[(y * 100 + x) * 4], d[(y * 100 + x) * 4 + 1], d[(y * 100 + x) * 4 + 2]];
        assert_eq!(at(&base, 70, 70), WATER);
        let img = dot(&view, base.clone(), p, 3.0, [200, 0, 0]);
        assert_eq!((at(&img, 70, 70), at(&img, 60, 70)), ([200, 0, 0], WATER));
        let img = stroke(&view, img, &[[4_950.0, 9_000.0], [5_050.0, 9_000.0]], 3.0, [0, 0, 200]);
        assert_eq!(at(&img, 50, 50), [0, 0, 200]);
        let mut under = base;
        let mut top = vec![0; under.len()];
        top[..4].copy_from_slice(&[1, 2, 3, 255]);
        lay_over(&mut under, &top);
        assert_eq!((at(&under, 0, 0), at(&under, 1, 0)), ([1, 2, 3], WATER));
    }

    #[test]
    fn landmarks_in_view_become_markers() {
        let l = &landmarks::all()[0];
        let view = MapView { center: [l.pos[0] + 50.0, l.pos[1]], m_per_px: 1.0, px: 200 };
        let m = markers(&view, std::iter::empty());
        assert_eq!(m[0].name, l.name);
        assert!(m.iter().all(|k| view.to_px(k.pos).iter().all(|v| (0.0..200.0).contains(v))));
    }
}
