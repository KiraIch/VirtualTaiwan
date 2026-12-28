//! Turns a [`WorldTile`] into a handful of merged meshes, one per shared material.
//!
//! Tile space: x = east, y = up, z = -north, origin at the south-west corner. Pure CPU work without
//! ECS access, so it runs on worker threads.

use std::sync::Arc;

use bevy::prelude::*;
use tw_core::contracts::{BuildingFootprint, RoadClass, TILE_SIZE_M};
use tw_core::map_chunk::{Cover, RailKind, ShopKind};
use tw_core::road_graph::point_in_polygon;
use tw_core::collision::{arcade_depth, is_storefront, openings, storefront_units, unit_codes, unit_is_shut, Opening};
use tw_core::road_surface::{junction_radius, plate_height, road_lift, section_point, sections, RoadSurface, Section, KERB_M, TUNNEL_COVER_M, TUNNEL_WALL_M};
use tw_core::street_layout::{ItemKind, SIDEWALK_M};
use tw_core::world_tile::{point_segment, FacadeStyle, RoadStructure, RoofStyle, TileBuilding, TileRoad, WorldTile, GROUND_RES};

use crate::external::ModelTable;
use crate::mesh_kit::{rgb, shade, triangulate, MeshBuf};
use crate::props;
use crate::{landscape, rail_detail, temple};
use crate::street_detail::{self, Unit};
use crate::textures::{FACADE_BAYS, FACADE_FLOORS};

const SIZE: f32 = TILE_SIZE_M as f32;
pub const FACADE_STYLES: [FacadeStyle; 6] = [
    FacadeStyle::Apartment,
    FacadeStyle::Tower,
    FacadeStyle::Glass,
    FacadeStyle::Office,
    FacadeStyle::Brick,
    FacadeStyle::Metal,
];

/// Level of detail of a streamed tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TileLod {
    Full,
    /// Textured facades and main road markings, no street furniture or signs.
    Reduced,
    /// Building volumes sharing one facade texture, main roads and scattered trees.
    Far,
}

#[derive(Default)]
pub struct TileGeometry {
    pub ground: MeshBuf,
    pub asphalt: MeshBuf,
    pub paving: MeshBuf,
    pub facade: [MeshBuf; 6],
    pub props: MeshBuf,
    /// Flat or tiny vertex-coloured details whose shadow nobody would miss.
    pub deco: MeshBuf,
    pub glow: MeshBuf,
    /// Lit shop fronts, which mostly go dark at night.
    pub shops: MeshBuf,
    /// Lettering, flags and grilles cut out of the shared texture of [`crate::decals`].
    pub decals: MeshBuf,
    pub water: MeshBuf,
    /// Lamps of the traffic lights, see [`crate::signal_lamps`].
    pub signals: MeshBuf,
    pub signs: Option<(Image, MeshBuf)>,
    /// Where kitchens blow out their fumes.
    pub vents: Vec<Vec3>,
    /// External models by asset, taken over instead of the procedural ones.
    pub models: Arc<ModelTable>,
}

pub fn v3(e: f32, n: f32, y: f32) -> Vec3 {
    Vec3::new(e, y, -n)
}

impl TileGeometry {
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn triangles(&self) -> usize {
        let one = [&self.ground, &self.asphalt, &self.paving, &self.props, &self.deco, &self.glow, &self.shops, &self.decals, &self.water, &self.signals];
        let signs = self.signs.iter().map(|s| &s.1);
        one.into_iter().chain(&self.facade).chain(signs).map(MeshBuf::triangles).sum()
    }
}

/// Linear ground tint per land-cover class.
pub fn cover_color(c: Cover, height: f32) -> [f32; 4] {
    match c {
        Cover::Open => rgb([134, 142, 92]),
        Cover::Water | Cover::Sea | Cover::Pond => rgb([96, 92, 74]),
        Cover::Forest if height > 3000.0 => rgb([112, 116, 84]),
        Cover::Forest => rgb([70, 94, 52]),
        Cover::Park => rgb([90, 110, 62]),
        Cover::Farmland => rgb([116, 130, 72]),
        Cover::Urban => rgb([146, 142, 134]),
        Cover::Industrial => rgb([150, 146, 138]),
        Cover::Beach => rgb([206, 190, 156]),
        Cover::Rock => rgb([134, 130, 124]),
    }
}

pub const BUILD_STEPS: usize = 5;

/// One of [`BUILD_STEPS`] parts of the work, so that single-threaded targets can pause in between.
pub fn build_step(t: &WorldTile, lod: TileLod, sign_px: u32, g: &mut TileGeometry, step: usize) {
    let full = lod == TileLod::Full;
    match step {
        0 => {
            ground(t, full, g);
            if full {
                landscape::paddies(t, g);
            }
        }
        1 => {
            roads(t, lod, g);
            if full {
                street_detail::road_marks(t, g);
                rail_detail::crossings(t, g);
                landscape::banks(t, g);
            }
        }
        2 => {
            rails(t, full, g);
            if lod != TileLod::Far {
                rail_detail::overhead_line(t, full, g);
            }
            items(t, lod, g);
            if full {
                street_detail::wires(t, g);
            }
        }
        3 => buildings(t, lod, g),
        _ if full => g.signs = crate::sign_atlas::build(&t.detail.signs, sign_px, |p| v3(p[0], p[1], p[2]), &mut g.deco),
        _ => {}
    }
}

#[cfg(test)]
fn build(t: &WorldTile, lod: TileLod) -> TileGeometry {
    let mut g = TileGeometry::default();
    for step in 0..BUILD_STEPS {
        build_step(t, lod, 256, &mut g, step);
    }
    g
}

/// The sea reaches this far from its map cells at most.
const BEACH_M: f32 = 26.0;

fn ground(t: &WorldTile, full: bool, g: &mut TileGeometry) {
    let gr = &t.detail.ground;
    let step = if full { 1 } else { 2 };
    let n = (GROUND_RES - 1) / step + 1;
    let d = SIZE / (n - 1) as f32;
    let at = |c: usize, r: usize| r * step * GROUND_RES + c * step;
    let has_cut = t.surface.has_cut();
    for r in 0..n {
        for c in 0..n {
            let (x, y) = (c as f32 * d, r as f32 * d);
            let h = gr.heights[at(c, r)];
            let dx = gr.height((x + d).min(SIZE), y) - gr.height((x - d).max(0.0), y);
            let dy = gr.height(x, (y + d).min(SIZE)) - gr.height(x, (y - d).max(0.0));
            let normal = Vec3::new(-dx, 2.0 * d, dy).normalize();
            // Average the neighbourhood so cover classes blend.
            let mut col = [0.0f32; 4];
            for (ox, oy) in [(0.0, 0.0), (d, 0.0), (-d, 0.0), (0.0, d), (0.0, -d)] {
                let k = cover_color(gr.cover_at((x + ox).clamp(0.0, SIZE), (y + oy).clamp(0.0, SIZE)), h);
                for i in 0..4 {
                    col[i] += k[i] * 0.2;
                }
            }
            // Steep faces show soil and rock.
            let steep = ((0.80 - normal.y) * 3.0).clamp(0.0, 0.7);
            let rock = rgb([124, 112, 94]);
            for i in 0..3 {
                col[i] += (rock[i] - col[i]) * steep;
            }
            // The terrain is opaque: alpha marks beaches for the shader.
            let sea = |r: f32| (0..8).any(|k| {
                let a = k as f32 * std::f32::consts::FRAC_PI_4;
                let (x, y) = ((x + a.cos() * r).clamp(0.0, SIZE), (y + a.sin() * r).clamp(0.0, SIZE));
                // Low coasts dip below the sea without a map cell that says so.
                gr.cover_at(x, y) == Cover::Sea || (gr.height(x, y) < -0.2 && gr.water_at(x, y).is_none())
            });
            if h < 6.0 && (sea(BEACH_M * 0.4) || sea(BEACH_M)) {
                col[3] = 0.0;
            }
            g.ground.vertex(v3(x, y, h), normal, [x / 12.0, y / 12.0], col);
        }
    }
    let id = |c: usize, r: usize| (r * n + c) as u32;
    for r in 0..n - 1 {
        for c in 0..n - 1 {
            if has_cut && cut_cell(&t.surface, [id(c, r), id(c + 1, r), id(c + 1, r + 1), id(c, r + 1)], [c, r], d as usize, &mut g.ground) {
                continue;
            }
            g.ground.tri(id(c, r), id(c + 1, r), id(c + 1, r + 1));
            g.ground.tri(id(c, r), id(c + 1, r + 1), id(c, r + 1));
        }
    }
    // Skirt hides hairline gaps towards neighbours of another detail level.
    let ring: Vec<u32> = (0..n - 1)
        .map(|c| id(c, 0))
        .chain((0..n - 1).map(|r| id(n - 1, r)))
        .chain((1..n).rev().map(|c| id(c, n - 1)))
        .chain((1..n).rev().map(|r| id(0, r)))
        .collect();
    let base = g.ground.pos.len() as u32;
    for &i in &ring {
        let i = i as usize;
        let (mut p, nr, uv, col) = (g.ground.pos[i], g.ground.nor[i], g.ground.uv[i], g.ground.col[i]);
        p[1] -= 3.0;
        g.ground.vertex(Vec3::from_array(p), Vec3::from_array(nr), uv, col);
    }
    for k in 0..ring.len() {
        let j = (k + 1) % ring.len();
        let (a, b, c, e) = (ring[k], ring[j], base + j as u32, base + k as u32);
        g.ground.idx.extend_from_slice(&[a, e, c, a, c, b]);
    }

    if gr.has_water {
        for r in 0..n - 1 {
            for c in 0..n - 1 {
                let q = [at(c, r), at(c + 1, r), at(c + 1, r + 1), at(c, r + 1)];
                let level = q.iter().map(|i| gr.water[*i]).filter(|w| w.is_finite()).fold(f32::NEG_INFINITY, f32::max);
                if !level.is_finite() || q.iter().all(|i| gr.heights[*i] > level) {
                    continue;
                }
                let i = g.water.pos.len() as u32;
                for (k, (cc, rr)) in [(c, r), (c + 1, r), (c + 1, r + 1), (c, r + 1)].into_iter().enumerate() {
                    let (x, y) = (cc as f32 * d, rr as f32 * d);
                    let w = gr.water[q[k]];
                    let w = if w.is_finite() { w } else { level };
                    // Runs below zero on land so that zero falls on the shoreline, where the shader draws foam.
                    let signed = ((w - gr.heights[q[k]]) / 2.0).clamp(-1.3, 1.0);
                    let depth = signed.max(0.0);
                    let (shallow, deep) = (rgb([112, 126, 102]), rgb([44, 78, 82]));
                    let mix = |a: f32, b: f32| a + (b - a) * depth;
                    g.water.vertex(
                        v3(x, y, w),
                        Vec3::Y,
                        [x / 32.0, y / 32.0],
                        [mix(shallow[0], deep[0]), mix(shallow[1], deep[1]), mix(shallow[2], deep[2]), 0.55 + 0.4 * signed],
                    );
                }
                g.water.idx.extend_from_slice(&[i, i + 1, i + 2, i, i + 2, i + 3]);
            }
        }
    }
}

/// Draws what a tunnel leaves of one terrain cell with the corners `ids` (counter-clockwise from the south-west).
/// Returns false when nothing is cut away. The pieces lie in the two triangles of the whole cell.
fn cut_cell(surface: &RoadSurface, ids: [u32; 4], at: [usize; 2], d: usize, m: &mut MeshBuf) -> bool {
    let cut = |i: usize, j: usize| surface.is_cut((at[0] * d + i) as f32 + 0.5, (at[1] * d + j) as f32 + 0.5);
    if !(0..d * d).any(|k| cut(k % d, k / d)) {
        return false;
    }
    let corner = ids.map(|i| (m.pos[i as usize], m.nor[i as usize], m.uv[i as usize], m.col[i as usize]));
    let mut put = |i: usize, j: usize| {
        let (u, v) = (i as f32 / d as f32, j as f32 / d as f32);
        // Barycentric weights in the south-east or north-west triangle.
        let w = if u >= v { [1.0 - u, u - v, v, 0.0] } else { [1.0 - v, 0.0, u, v - u] };
        fn mix<const N: usize>(w: [f32; 4], of: [[f32; N]; 4]) -> [f32; N] {
            std::array::from_fn(|k| (0..4).map(|c| w[c] * of[c][k]).sum())
        }
        m.vertex(Vec3::from_array(mix(w, corner.map(|c| c.0))), Vec3::from_array(mix(w, corner.map(|c| c.1))), mix(w, corner.map(|c| c.2)), mix(w, corner.map(|c| c.3)));
        (m.pos.len() - 1) as u32
    };
    let mut tris: Vec<[u32; 3]> = Vec::new();
    for j in 0..d {
        let mut i = 0;
        while i < d {
            if cut(i, j) {
                i += 1;
                continue;
            }
            // The square on the diagonal folds; to its left and right whole strips are flat.
            let end = if i == j { i + 1 } else { (i..if i < j { j } else { d }).find(|&k| cut(k, j)).unwrap_or(if i < j { j } else { d }) };
            let q = [put(i, j), put(end, j), put(end, j + 1), put(i, j + 1)];
            tris.extend([[q[0], q[1], q[2]], [q[0], q[2], q[3]]]);
            i = end;
        }
    }
    for t in tris {
        m.tri(t[0], t[1], t[2]);
    }
    true
}

/// One road with its cross sections.
pub struct RoadCtx<'a> {
    pub t: &'a WorldTile,
    pub ex: &'a TileRoad,
    pub sec: Vec<Section>,
    pub lift: f32,
}

impl RoadCtx<'_> {
    /// Surface point `off` meters left of the centerline.
    fn at(&self, i: usize, off: f32) -> Vec3 {
        let [x, y, z] = section_point(&self.t.detail.ground, self.ex.structure, &self.sec[i], off);
        v3(x, y, z + self.lift)
    }

    pub fn length(&self) -> f32 {
        self.sec.last().map_or(0.0, |s| s.s)
    }

    /// Surface point `s` meters along the road and `off` meters left of its centerline.
    pub fn point(&self, s: f32, off: f32) -> Vec3 {
        let i = self.sec.partition_point(|q| q.s <= s).clamp(1, self.sec.len() - 1) - 1;
        let (a, b) = (self.sec[i].s, self.sec[i + 1].s);
        self.at(i, off).lerp(self.at(i + 1, off), ((s - a) / (b - a).max(1e-4)).clamp(0.0, 1.0))
    }

    /// Arc length of the closest point of the centerline and the distance to its left.
    pub fn nearest(&self, p: [f32; 2]) -> (f32, f32) {
        let mut best = (f32::MAX, 0.0, 0.0);
        for w in self.sec.windows(2) {
            let (d, t) = point_segment(p, [w[0].p[0], w[0].p[1]], [w[1].p[0], w[1].p[1]]);
            if d < best.0 {
                let left = (p[0] - w[0].p[0]) * w[0].n[0] + (p[1] - w[0].p[1]) * w[0].n[1];
                best = (d, w[0].s + (w[1].s - w[0].s) * t, d.copysign(left));
            }
        }
        (best.1, best.2)
    }

    #[allow(clippy::too_many_arguments)]
    fn ribbon(&self, m: &mut MeshBuf, lo: f32, hi: f32, up: f32, uv: f32, col: [f32; 4], keep: impl Fn(usize) -> bool) {
        for i in 0..self.sec.len().saturating_sub(1) {
            if !keep(i) {
                continue;
            }
            let q = [self.at(i, lo), self.at(i, hi), self.at(i + 1, hi), self.at(i + 1, lo)].map(|p| p + Vec3::Y * up);
            // Left of travel is `hi`: this order faces up.
            let q = [q[0], q[3], q[2], q[1]];
            m.quad_uv(q, q.map(|p| [p.x / uv, -p.z / uv]), [col; 4]);
        }
    }

    /// Painted line, optionally dashed (`on`, `period`).
    fn paint(&self, m: &mut MeshBuf, off: f32, w: f32, col: [f32; 4], dash: Option<(f32, f32)>, keep: &impl Fn(usize) -> bool) {
        for i in 0..self.sec.len().saturating_sub(1) {
            if !keep(i) {
                continue;
            }
            let (a0, a1) = (self.at(i, off - w * 0.5), self.at(i, off + w * 0.5));
            let (b0, b1) = (self.at(i + 1, off - w * 0.5), self.at(i + 1, off + w * 0.5));
            let (s0, s1) = (self.sec[i].s, self.sec[i + 1].s);
            let mut piece = |f0: f32, f1: f32| {
                let l = |a: Vec3, b: Vec3, f: f32| a + (b - a) * f + Vec3::Y * 0.018;
                m.quad([l(a0, b0, f0), l(a0, b0, f1), l(a1, b1, f1), l(a1, b1, f0)], col);
            };
            match dash {
                None => piece(0.0, 1.0),
                Some((on, period)) => {
                    let mut k = (s0 / period).floor() * period;
                    while k < s1 {
                        let (u, v) = (k.max(s0), (k + on).min(s1));
                        if v > u + 0.05 {
                            piece((u - s0) / (s1 - s0), (v - s0) / (s1 - s0));
                        }
                        k += period;
                    }
                }
            }
        }
    }
}

fn roads(t: &WorldTile, lod: TileLod, g: &mut TileGeometry) {
    let (full, far) = (lod == TileLod::Full, lod == TileLod::Far);
    let white = rgb([232, 232, 226]);
    let yellow = rgb([240, 184, 40]);
    let concrete = rgb([172, 170, 164]);
    let radius: Vec<([f32; 2], f32)> = t
        .detail
        .junctions
        .iter()
        .filter(|j| j.arms.len() >= 3)
        .map(|j| (j.pos, j.arms.iter().map(|a| a.half_width).fold(0.0, f32::max)))
        .collect();
    let near_junction = |x: f32, y: f32, extra: f32| radius.iter().any(|(p, r)| (p[0] - x).powi(2) + (p[1] - y).powi(2) < (r + extra).powi(2));

    for (ri, (road, ex)) in t.tile.roads.iter().zip(&t.detail.roads).enumerate() {
        let half = road.width_m * 0.5;
        let main = matches!(road.road_class, RoadClass::Motorway | RoadClass::Arterial | RoadClass::Secondary);
        if far && !main {
            continue;
        }
        let c = RoadCtx {
            t,
            ex,
            sec: sections(&ex.profile),
            lift: road_lift(road.road_class, ri),
        };
        if c.sec.len() < 2 {
            continue;
        }
        let tint = match road.road_class {
            RoadClass::Footway => [1.9, 1.75, 1.55, 1.0],
            RoadClass::Cycleway => [1.6, 0.9, 0.8, 1.0],
            RoadClass::Service => [1.12, 1.1, 1.06, 1.0],
            _ => [1.0, 1.0, 1.0, 1.0],
        };
        c.ribbon(&mut g.asphalt, -half, half, 0.0, 8.0, tint, |_| true);
        match ex.structure {
            RoadStructure::Bridge => bridge(&c, half, full, concrete, g),
            RoadStructure::Tunnel => tunnel(&c, half, concrete, g),
            RoadStructure::Ground => {}
        }
        if far || (!full && !main) || matches!(road.road_class, RoadClass::Footway | RoadClass::Cycleway | RoadClass::Service) {
            continue;
        }

        // Markings stop short of junctions.
        let clear = |extra: f32| {
            let v: Vec<bool> = c
                .sec
                .iter()
                .map(|s| ex.structure == RoadStructure::Ground && near_junction(s.p[0], s.p[1], extra))
                .collect();
            move |i: usize| !v[i] && !v[i + 1]
        };
        let keep = clear(4.5);
        let (f, b) = (road.lanes_forward as i32, road.lanes_backward as i32);
        let motorway = road.road_class == RoadClass::Motorway;
        if road.width_m >= 5.5 || motorway {
            let m = &mut g.deco;
            if road.oneway || b == 0 {
                let margin = if motorway && !ex.is_link { 1.2 } else { 0.3 };
                let lane = (road.width_m - margin * 2.0) / f.max(1) as f32;
                for k in 1..f {
                    c.paint(m, -half + margin + lane * k as f32, 0.12, white, Some((4.0, 10.0)), &keep);
                }
                c.paint(m, half - margin, 0.14, if motorway { yellow } else { white }, None, &keep);
                c.paint(m, -half + margin, 0.14, white, None, &keep);
            } else {
                if f + b >= 4 {
                    c.paint(m, 0.12, 0.1, yellow, None, &keep);
                    c.paint(m, -0.12, 0.1, yellow, None, &keep);
                } else {
                    c.paint(m, 0.0, 0.12, yellow, Some((4.0, 10.0)), &keep);
                }
                for (n, side) in [(f, -1.0f32), (b, 1.0)] {
                    let lane = (half - 0.4) / n.max(1) as f32;
                    for k in 1..n {
                        c.paint(m, side * lane * k as f32, 0.11, white, Some((4.0, 10.0)), &keep);
                    }
                }
                if road.width_m > 8.0 {
                    // No-parking kerb line: the Taiwanese red line.
                    let red = rgb([204, 52, 40]);
                    c.paint(m, half - 0.12, 0.1, red, None, &keep);
                    c.paint(m, -half + 0.12, 0.1, red, None, &keep);
                } else if full {
                    // Yellow line: short stops only.
                    c.paint(m, half - 0.12, 0.1, yellow, None, &keep);
                }
            }
        }

        {
            for (walk, side) in t.surface.sidewalks[ri].iter().zip([-1.0f32, 1.0]) {
                if walk.is_empty() {
                    continue;
                }
                let on = |i: usize| walk[i] && walk[i + 1];
                let (a, b) = (half + 0.02, half + SIDEWALK_M);
                let (lo, hi) = if side > 0.0 { (a, b) } else { (-b, -a) };
                c.ribbon(&mut g.paving, lo, hi, KERB_M, 2.4, [1.0; 4], on);
                for i in 0..c.sec.len() - 1 {
                    if full && on(i) {
                        for (off, face) in [(a, -side), (b, side)] {
                            let (p, q) = (c.at(i, side * off), c.at(i + 1, side * off));
                            let (u, v) = (p + Vec3::Y * KERB_M, q + Vec3::Y * KERB_M);
                            let d = Vec3::Y * 0.2;
                            let quad = if face > 0.0 { [q - d, p - d, u, v] } else { [p - d, q - d, v, u] };
                            g.deco.quad(quad, concrete);
                        }
                    }
                }
            }
        }
    }

    // Junction plates and pedestrian crossings.
    for j in &t.detail.junctions {
        let r = junction_radius(j);
        if far && r < 4.0 {
            continue;
        }
        let z = |x: f32, y: f32| plate_height(&t.detail.ground, j, x, y);
        let mid = v3(j.pos[0], j.pos[1], z(j.pos[0], j.pos[1]));
        let seg = 12;
        for k in 0..seg {
            let p = |k: usize| {
                let a = k as f32 / seg as f32 * std::f32::consts::TAU;
                let (x, y) = (j.pos[0] + a.cos() * r * 1.04, j.pos[1] + a.sin() * r * 1.04);
                v3(x, y, z(x, y))
            };
            let q = [mid, p(k), p(k + 1), mid];
            g.asphalt.quad_uv(q, q.map(|p| [p.x / 8.0, -p.z / 8.0]), [[1.0; 4]; 4]);
        }
        if far || !j.signal {
            continue;
        }
        for a in &j.arms {
            let n = [-a.dir[1], a.dir[0]];
            let at = |u: f32, v: f32| {
                let (x, y) = (j.pos[0] + a.dir[0] * u + n[0] * v, j.pos[1] + a.dir[1] * u + n[1] * v);
                v3(x, y, z(x, y) + 0.02)
            };
            let start = r + 1.2;
            let count = (a.half_width * 2.0 / 0.9) as i32;
            for k in 0..count {
                let v = -a.half_width + 0.45 + k as f32 * 0.9;
                g.deco.quad([at(start, v - 0.22), at(start + 3.0, v - 0.22), at(start + 3.0, v + 0.22), at(start, v + 0.22)], white);
            }
            // Stop line and scooter waiting box on the approaching half.
            let (l0, l1) = (0.15, a.half_width - 0.2);
            g.deco.quad([at(start + 4.0, l0), at(start + 4.3, l0), at(start + 4.3, l1), at(start + 4.0, l1)], white);
            if a.half_width > 5.0 {
                {
                    let (u, w) = (start + 7.4, 0.15);
                    g.deco.quad([at(u, l0), at(u + w, l0), at(u + w, l1), at(u, l1)], white);
                }
            }
        }
    }
}

fn bridge(c: &RoadCtx, half: f32, full: bool, col: [f32; 4], g: &mut TileGeometry) {
    let w = half + 0.35;
    let mut since = 20.0;
    for i in 0..c.sec.len() - 1 {
        for side in [-1.0f32, 1.0] {
            let (a, b) = (c.at(i, side * w), c.at(i + 1, side * w));
            let (a2, b2) = (c.at(i, side * (w - 0.25)), c.at(i + 1, side * (w - 0.25)));
            let (up, down) = (Vec3::Y * 0.95, Vec3::Y * 1.3);
            let outer = if side > 0.0 { [b - down, a - down, a + up, b + up] } else { [a - down, b - down, b + up, a + up] };
            g.props.quad(outer, col);
            if full {
                let inner = if side > 0.0 { [a2, b2, b2 + up, a2 + up] } else { [b2, a2, a2 + up, b2 + up] };
                g.deco.quad(inner, shade(col, 0.9));
                let top = if side > 0.0 { [a2 + up, b2 + up, b + up, a + up] } else { [b2 + up, a2 + up, a + up, b + up] };
                g.deco.quad(top, col);
            }
        }
        let d = Vec3::Y * 1.3;
        g.props.quad([c.at(i, w) - d, c.at(i + 1, w) - d, c.at(i + 1, -w) - d, c.at(i, -w) - d], shade(col, 0.55));
        // Piers.
        since += c.sec[i + 1].s - c.sec[i].s;
        let s = &c.sec[i + 1];
        let base = c.t.detail.ground.height(s.p[0].clamp(0.0, SIZE), s.p[1].clamp(0.0, SIZE));
        if since >= 30.0 && s.p[2] - base > 3.2 && (2.0..SIZE - 2.0).contains(&s.p[0]) && (2.0..SIZE - 2.0).contains(&s.p[1]) {
            let blocked = c.t.tile.roads.iter().zip(&c.t.detail.roads).any(|(r, e)| {
                e.structure == RoadStructure::Ground
                    && r.road_class != RoadClass::Footway
                    && e.profile.windows(2).any(|q| point_segment([s.p[0], s.p[1]], [q[0][0], q[0][1]], [q[1][0], q[1][1]]).0 < 1.6)
            });
            if !blocked {
                since = 0.0;
                let yaw = s.n[0].atan2(-s.n[1]) + std::f32::consts::FRAC_PI_2;
                let at = v3(s.p[0], s.p[1], base - 1.0);
                let h = s.p[2] - 2.6 - base + 1.0;
                g.props.block(at, Vec3::new((half * 0.55).clamp(1.2, 4.0), h, 1.8), yaw, 1.0, col);
                g.props.block(at + Vec3::Y * h, Vec3::new(half * 1.7, 1.4, 2.2), yaw, 1.0, col);
            }
        }
    }
}

fn tunnel(c: &RoadCtx, half: f32, col: [f32; 4], g: &mut TileGeometry) {
    let w = half + TUNNEL_WALL_M;
    let gr = &c.t.detail.ground;
    let top = |i: usize| {
        let s = &c.sec[i];
        let cover = gr.height(s.p[0].clamp(0.0, SIZE), s.p[1].clamp(0.0, SIZE)) - s.p[2];
        // Retaining walls reach the surface until the roof fits underneath.
        (cover.clamp(0.3, 5.4), cover > TUNNEL_COVER_M)
    };
    for i in 0..c.sec.len() - 1 {
        let ((h0, r0), (h1, r1)) = (top(i), top(i + 1));
        for side in [-1.0f32, 1.0] {
            let (a, b) = (c.at(i, side * w), c.at(i + 1, side * w));
            let (u, v) = (a + Vec3::Y * h0, b + Vec3::Y * h1);
            g.props.quad(if side > 0.0 { [a, b, v, u] } else { [b, a, u, v] }, shade(col, 0.85));
            if r0 && r1 && i % 2 == 0 {
                let k = Vec3::Y * 4.4;
                let (a, b) = (c.at(i, side * (w - 0.08)) + k, c.at(i + 1, side * (w - 0.08)) + k);
                let m = a + (b - a) * 0.4;
                let t = Vec3::Y * 0.2;
                g.glow.quad(if side > 0.0 { [a, m, m + t, a + t] } else { [m, a, a + t, m + t] }, [1.0, 0.86, 0.6, 1.0]);
            }
        }
        if r0 && r1 {
            let k = Vec3::Y * 5.4;
            g.props.quad([c.at(i, w) + k, c.at(i + 1, w) + k, c.at(i + 1, -w) + k, c.at(i, -w) + k], shade(col, 0.6));
        }
        // Concrete tunnel portal arch header where roof coverage begins/ends so mouths connect cleanly.
        let portal_here = (r0 != r1) || (i == 0 && r0) || (i + 1 == c.sec.len() - 1 && r1);
        if portal_here {
            let idx = if !r0 && r1 { i + 1 } else { i };
            let dir = if r1 && !r0 { -1.0f32 } else { 1.0 };
            let p_l = c.at(idx, -w - 0.5);
            let p_r = c.at(idx, w + 0.5);
            let mid = (p_l + p_r) * 0.5;
            let span = (p_r - p_l).length();
            let yaw = (p_r.x - p_l.x).atan2(-(p_r.z - p_l.z));
            let face_col = shade(col, 0.92);
            // Portal header lintel.
            g.props.block(mid + Vec3::Y * 4.9, Vec3::new(span + 0.6, 1.8, 1.4), yaw, 1.0, face_col);
            // Side pilasters flanking the mouth.
            for p in [p_l, p_r] {
                g.props.block(p - Vec3::Y * 0.8, Vec3::new(1.1, 6.2, 1.5), yaw, 1.0, face_col);
            }
            // Dark recessed throat band facing outward for crisp portal contrast.
            let fwd = Vec3::new(-(p_r.z - p_l.z), 0.0, p_r.x - p_l.x).normalize_or(Vec3::Z) * (dir * 0.72);
            g.props.block(mid + Vec3::Y * 4.45 + fwd, Vec3::new(span - 0.4, 0.45, 0.16), yaw, 1.0, rgb([28, 30, 34]));
        }
    }
}

fn rails(t: &WorldTile, full: bool, g: &mut TileGeometry) {
    let (ballast, steel, sleeper, deck) = (rgb([112, 104, 96]), rgb([132, 126, 120]), rgb([150, 146, 138]), rgb([178, 176, 170]));
    for r in &t.detail.rails {
        if r.structure == RoadStructure::Tunnel {
            continue;
        }
        let level = r.structure == RoadStructure::Ground && matches!(r.kind, RailKind::Mainline | RailKind::Narrow);
        let crossings = if level { &t.detail.crossings[..] } else { &[] };
        let sec = sections(&rail_detail::refine(&r.pts, crossings));
        let sunk: Vec<f32> = sec.iter().map(|s| rail_detail::sunk(s.p, crossings)).collect();
        let gauge = if matches!(r.kind, RailKind::HighSpeed | RailKind::Metro | RailKind::LightRail) { 0.76 } else { 0.56 };
        let at = |i: usize, off: f32, up: f32| {
            let s: &Section = &sec[i];
            v3(s.p[0] + s.n[0] * off, s.p[1] + s.n[1] * off, s.p[2] + up + sunk[i])
        };
        let elevated = r.structure == RoadStructure::Bridge;
        let mut since = 24.0;
        for i in 0..sec.len().saturating_sub(1) {
            let w = if elevated { 2.6 } else { 1.9 };
            let up = if elevated { 0.02 } else { 0.18 };
            g.props.quad([at(i, -w, up), at(i + 1, -w, up), at(i + 1, w, up), at(i, w, up)], if elevated { deck } else { ballast });
            for side in [-1.0f32, 1.0] {
                let (a, b) = (at(i, side * w, up), at(i + 1, side * w, up));
                let d = Vec3::Y * if elevated { 1.9 } else { 0.6 };
                let wall = if elevated { Vec3::Y * 1.1 } else { Vec3::ZERO };
                g.props.quad(if side > 0.0 { [b - d, a - d, a + wall, b + wall] } else { [a - d, b - d, b + wall, a + wall] }, if elevated { deck } else { ballast });
                if elevated {
                    g.props.quad(if side > 0.0 { [a, b, b + wall, a + wall] } else { [b, a, a + wall, b + wall] }, shade(deck, 0.8));
                }
            }
            if elevated {
                let d = 1.9;
                g.props.quad([at(i, w, -d), at(i + 1, w, -d), at(i + 1, -w, -d), at(i, -w, -d)], shade(deck, 0.55));
                since += sec[i + 1].s - sec[i].s;
                let s = &sec[i + 1];
                let base = t.detail.ground.height(s.p[0].clamp(0.0, SIZE), s.p[1].clamp(0.0, SIZE));
                if since >= 30.0 && s.p[2] - base > 3.0 && (1.5..SIZE - 1.5).contains(&s.p[0]) && (1.5..SIZE - 1.5).contains(&s.p[1]) {
                    since = 0.0;
                    g.props.column(v3(s.p[0], s.p[1], base - 1.0), [2.0, 2.0], s.p[2] - 1.7 - base + 1.0, 8, 1.0, deck);
                }
            }
            if full {
                for side in [-1.0f32, 1.0] {
                    let o = side * gauge;
                    g.deco.quad([at(i, o - 0.05, up + 0.17), at(i + 1, o - 0.05, up + 0.17), at(i + 1, o + 0.05, up + 0.17), at(i, o + 0.05, up + 0.17)], steel);
                }
                let (a, b) = (sec[i].s, sec[i + 1].s);
                let mut k = (a / 1.4).ceil() * 1.4;
                while k < b {
                    let f = (k - a) / (b - a);
                    let h = 0.12 / (b - a);
                    let l = |o: f32, f: f32| at(i, o, up + 0.05).lerp(at(i + 1, o, up + 0.05), f);
                    g.deco.quad([l(-1.25, f - h), l(-1.25, f + h), l(1.25, f + h), l(1.25, f - h)], sleeper);
                    k += 1.4;
                }
            }
        }
    }
}

/// Facade texture shared by all far buildings; it still lights up at night.
const FAR_FACADE: usize = 1;

fn buildings(t: &WorldTile, lod: TileLod, g: &mut TileGeometry) {
    let full = lod == TileLod::Full;
    const WALLS: [[f32; 3]; 8] = [
        [0.80, 0.76, 0.68],
        [0.74, 0.66, 0.56],
        [0.82, 0.81, 0.78],
        [0.66, 0.68, 0.68],
        [0.78, 0.62, 0.54],
        [0.70, 0.72, 0.64],
        [0.86, 0.80, 0.70],
        [0.60, 0.62, 0.66],
    ];
    for (b, ex) in t.tile.buildings.iter().zip(&t.detail.buildings) {
        let n = b.footprint.len();
        let fp: Vec<[f32; 2]> = b.footprint.iter().map(|p| [p[0] as f32, p[1] as f32]).collect();
        let seed = b.seed;
        let (mut tint, style) = (WALLS[(seed % 8) as usize], ex.style);
        match style {
            FacadeStyle::Brick => tint = [[0.62, 0.34, 0.25], [0.68, 0.42, 0.32], [0.58, 0.38, 0.30]][(seed % 3) as usize],
            FacadeStyle::Metal => tint = [[0.60, 0.68, 0.72], [0.34, 0.50, 0.62], [0.44, 0.60, 0.48], [0.78, 0.76, 0.70]][(seed % 4) as usize],
            FacadeStyle::Glass => tint = [[1.0, 1.0, 1.0], [0.86, 1.0, 1.02], [1.0, 0.94, 0.84]][(seed % 3) as usize],
            _ => {}
        }
        let tint = [tint[0], tint[1], tint[2], 1.0];
        let dark = shade(tint, 0.62);
        let si = FACADE_STYLES.iter().position(|s| *s == style).unwrap_or(0);
        // Walls continue below the lowest corner on sloping ground.
        let (y0, top) = (ex.base_z, ex.base_z + ex.height_m);
        let fh = b.floor_height_m;
        // Whole turns look the same; the facade shader tells buildings apart by them.
        let u0 = (seed >> 8 & 3) as f32 / FACADE_BAYS + (seed >> 16 & 63) as f32;
        let v0 = (seed >> 11 & 3) as f32 / FACADE_FLOORS;
        let bay_m = if style == FacadeStyle::Glass { 3.6 } else { 3.3 };
        let doors = if full { openings(b, ex) } else { Vec::new() };
        if lod == TileLod::Far {
            let tint = if style == FacadeStyle::Glass { [0.60, 0.70, 0.78, 1.0] } else { tint };
            let v1 = v0 + b.floors as f32 / FACADE_FLOORS;
            for i in 0..n {
                let (a, c) = (fp[i], fp[(i + 1) % n]);
                let len = (c[0] - a[0]).hypot(c[1] - a[1]);
                if len < 0.5 {
                    continue;
                }
                let u1 = u0 + (len / bay_m).round().max(1.0) / FACADE_BAYS;
                g.facade[FAR_FACADE].quad_uv(
                    [v3(a[0], a[1], y0), v3(c[0], c[1], y0), v3(c[0], c[1], top), v3(a[0], a[1], top)],
                    [[u0, -v0], [u1, -v0], [u1, -v1], [u0, -v1]],
                    [tint; 4],
                );
            }
            let flat = if ex.roof == RoofStyle::Gable { RoofStyle::Gable } else { RoofStyle::Flat };
            roof(1, flat, &fp, top, seed, false, tint, g);
            continue;
        }
        for i in 0..n {
            let (a, c) = (fp[i], fp[(i + 1) % n]);
            let (dx, dy) = (c[0] - a[0], c[1] - a[1]);
            let len = (dx * dx + dy * dy).sqrt();
            if len < 0.05 {
                continue;
            }
            let (along, out) = ([dx / len, dy / len], [dy / len, -dx / len]);
            let p = |u: f32, o: f32, y: f32| v3(a[0] + along[0] * u + out[0] * o, a[1] + along[1] * u + out[1] * o, y);
            let u1 = u0 + (len / bay_m).round().max(if len > 2.0 { 1.0 } else { 0.25 }) / FACADE_BAYS;
            let shopfront = (full || i == ex.front_edge) && is_storefront(b, ex, i, len);
            let mut wall = |lo: f32, hi: f32, f0: f32, f1: f32, c0: [f32; 4], c1: [f32; 4]| {
                g.facade[si].quad_uv(
                    [p(0.0, 0.0, lo), p(len, 0.0, lo), p(len, 0.0, hi), p(0.0, 0.0, hi)],
                    [[u0, -(v0 + f0)], [u1, -(v0 + f0)], [u1, -(v0 + f1)], [u0, -(v0 + f1)]],
                    [c0, c0, c1, c1],
                );
            };
            let floors = b.floors as f32;
            // Storey 1 is darker towards the pavement (contact shadow).
            if b.floors > 1 {
                wall(y0 + fh, top, 1.0 / FACADE_FLOORS, floors / FACADE_FLOORS, tint, tint);
            }
            if !shopfront {
                wall(y0, y0 + fh, 0.0, 1.0 / FACADE_FLOORS, dark, tint);
                if y0 > t.detail.ground.heights.iter().copied().fold(f32::MAX, f32::min) - 0.1 {
                    g.props.quad([p(0.0, 0.02, y0 - 4.0), p(len, 0.02, y0 - 4.0), p(len, 0.02, y0 + 0.25), p(0.0, 0.02, y0 + 0.25)], shade(dark, 0.8));
                }
            } else {
                storefront(g, b, ex, i, len, tint, &p, full);
            }
            for d in doors.iter().filter(|d| d.edge == i && d.plain) {
                house_door(g, d, y0, tint, &p);
            }
            // Parapet.
            if ex.roof != RoofStyle::Gable {
                let (h, w) = (if full { 0.9 } else { 0.5 }, 0.22);
                g.props.quad([p(0.0, 0.0, top), p(len, 0.0, top), p(len, 0.0, top + h), p(0.0, 0.0, top + h)], shade(tint, 0.92));
                if full {
                    g.deco.quad([p(len, -w, top), p(0.0, -w, top), p(0.0, -w, top + h), p(len, -w, top + h)], shade(tint, 0.7));
                    g.deco.quad([p(0.0, 0.0, top + h), p(len, 0.0, top + h), p(len, -w, top + h), p(0.0, -w, top + h)], tint);
                }
            }
            // Window air conditioners and awnings give old walk-ups their depth.
            if full && style == FacadeStyle::Apartment && len > 5.0 && b.floors <= 7 {
                let mut k = seed.rotate_left(i as u32 * 7) | 1;
                for f in 1..b.floors.min(7) {
                    k = k.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(11);
                    let u = 1.0 + (k >> 40 & 255) as f32 / 255.0 * (len - 2.4);
                    let y = y0 + fh * f as f32;
                    let yaw = out[0].atan2(-out[1]);
                    match k >> 50 & 3 {
                        0 => {
                            g.deco.block(p(u, 0.32, y + 0.7), Vec3::new(0.82, 0.6, 0.56), yaw, 1.0, rgb([206, 206, 200]));
                            // Covered copper pipes run down the wall.
                            g.deco.quad([p(u + 0.44, 0.03, y + 0.15), p(u + 0.52, 0.03, y + 0.15), p(u + 0.52, 0.03, y + 0.9), p(u + 0.44, 0.03, y + 0.9)], rgb([224, 220, 208]));
                        }
                        1 => {
                            // Sheet awning over a window.
                            let col = [rgb([72, 118, 96]), rgb([150, 158, 160]), rgb([160, 74, 60])][(k >> 54) as usize % 3];
                            let (q0, q1) = (u, (u + 2.2).min(len));
                            g.deco.quad([p(q0, 0.75, y + 2.35), p(q1, 0.75, y + 2.35), p(q1, 0.0, y + 2.75), p(q0, 0.0, y + 2.75)], col);
                            g.deco.quad([p(q1, 0.75, y + 2.35), p(q0, 0.75, y + 2.35), p(q0, 0.0, y + 2.75), p(q1, 0.0, y + 2.75)], shade(col, 0.6));
                        }
                        2 => {
                            // The windows of the texture sit in the left two thirds of their bay.
                            let bays = (len / bay_m).round().max(1.0);
                            let (w, bay) = (len / bays, (k >> 54) % bays as u64);
                            let mid = (bay as f32 + 0.42) * w;
                            street_detail::window_cage(g, [mid - w * 0.33, mid + w * 0.33], [y + fh * 0.22, y + fh * 0.84], k >> 60 & 1 == 0, &p);
                        }
                        _ => {}
                    }
                }
                if seed >> (i % 16) & 1 == 0 {
                    // Rain and waste water pipes.
                    for (x, r) in [(len - 0.3, 0.1), (len - 0.52, 0.06)] {
                        g.deco.quad([p(x, 0.09, y0), p(x + r, 0.09, y0), p(x + r, 0.09, top), p(x, 0.09, top)], rgb([150, 152, 148]));
                        g.deco.quad([p(x, 0.0, y0), p(x, 0.09, y0), p(x, 0.09, top), p(x, 0.0, top)], rgb([112, 114, 110]));
                    }
                }
            }
        }
        roof(b.floors, ex.roof, &fp, top, seed, full, tint, g);
    }
    if full {
        for (k, ex) in t.detail.buildings.iter().enumerate() {
            if ex.shops.iter().any(|s| s.kind == ShopKind::Fuel) {
                street_detail::petrol_station(t, k, g);
            }
            if ex.shops.iter().any(|s| s.kind == ShopKind::Temple) {
                temple::front(t, k, g);
            }
        }
    }
}

/// Ground floor of a shop house, recessed behind pillars when it has an arcade (騎樓).
#[allow(clippy::too_many_arguments)]
fn storefront(g: &mut TileGeometry, b: &BuildingFootprint, ex: &TileBuilding, edge: usize, len: f32, tint: [f32; 4], p: &impl Fn(f32, f32, f32) -> Vec3, full: bool) {
    let arcade = (b.has_arcade && edge == ex.front_edge).then(|| arcade_depth(b));
    let y0 = ex.base_z;
    let (back, fh, enterable) = (-arcade.unwrap_or(0.0), b.floor_height_m, b.enterable);
    let units = storefront_units(len);
    let w = len / units as f32;
    let m = &mut g.props;
    if arcade.is_some() {
        m.quad([p(0.0, 0.0, y0 + fh), p(0.0, back, y0 + fh), p(len, back, y0 + fh), p(len, 0.0, y0 + fh)], shade(tint, 0.5));
        m.quad([p(0.0, 0.0, y0 + 0.12), p(len, 0.0, y0 + 0.12), p(len, back, y0 + 0.12), p(0.0, back, y0 + 0.12)], rgb([150, 136, 124]));
        m.quad([p(0.0, 0.0, y0 - 1.0), p(len, 0.0, y0 - 1.0), p(len, 0.0, y0 + 0.12), p(0.0, 0.0, y0 + 0.12)], rgb([140, 134, 126]));
        m.quad([p(0.0, 0.0, y0 + fh - 0.5), p(len, 0.0, y0 + fh - 0.5), p(len, 0.0, y0 + fh), p(0.0, 0.0, y0 + fh)], tint);
        for s in 0..2 {
            let u = s as f32 * len;
            let q = [p(u, back, y0), p(u, 0.0, y0), p(u, 0.0, y0 + fh), p(u, back, y0 + fh)];
            m.quad(q, shade(tint, 0.7));
            m.quad([q[1], q[0], q[3], q[2]], shade(tint, 0.7));
        }
        for k in 0..=units {
            let u = (k as f32 * w).clamp(0.3, len - 0.3);
            let (a, b) = (u - 0.28, u + 0.28);
            m.quad([p(a, 0.0, y0), p(b, 0.0, y0), p(b, 0.0, y0 + fh), p(a, 0.0, y0 + fh)], shade(tint, 0.86));
            if full {
                m.quad([p(b, 0.0, y0), p(b, -0.56, y0), p(b, -0.56, y0 + fh), p(b, 0.0, y0 + fh)], shade(tint, 0.68));
                m.quad([p(a, -0.56, y0), p(a, 0.0, y0), p(a, 0.0, y0 + fh), p(a, -0.56, y0 + fh)], shade(tint, 0.68));
            }
        }
    }
    if full && arcade.is_some() && ex.style == FacadeStyle::Brick {
        street_detail::brick_arches(m, len, units, y0, fh, tint, p);
    }
    // Signs hang on the front edge in the same order, see `street_layout::shop_signs`.
    let signs = ex.shops.len().min((len / 3.5) as usize).clamp(1, 6);
    for (i, k) in unit_codes(b, edge).take(units).enumerate() {
        if full {
            let u = Unit {
                kind: ex.shops[(i * signs / units).min(ex.shops.len() - 1)].kind,
                code: k,
                a: i as f32 * w,
                b: (i + 1) as f32 * w,
                depth: -back,
                storey: fh,
                y0,
                shut: unit_is_shut(k),
                front: edge == ex.front_edge,
            };
            street_detail::shop_front(g, &u, p);
        }
        let m = &mut g.props;
        let (a, b) = (i as f32 * w, (i + 1) as f32 * w);
        let face = |x0: f32, x1: f32, lo: f32, hi: f32, o: f32| [p(x0, back + o, y0 + lo), p(x1, back + o, y0 + lo), p(x1, back + o, y0 + hi), p(x0, back + o, y0 + hi)];
        m.quad(face(a, b, -1.0, fh, 0.0), shade(tint, 0.6));
        match unit_is_shut(k) {
            true => {
                // Roller shutter.
                m.quad(face(a + 0.2, b - 0.2, 0.1, fh - 0.7, 0.03), rgb([150, 154, 156]));
                if full {
                    for r in 0..6 {
                        let y = 0.3 + r as f32 * 0.4;
                        g.deco.quad(face(a + 0.2, b - 0.2, y, y + 0.05, 0.05), rgb([108, 112, 116]));
                    }
                }
            }
            false => {
                // Lit shop window with a door.
                let warm = [[0.85, 0.78, 0.62, 1.0], [0.72, 0.82, 0.90, 1.0], [0.90, 0.70, 0.48, 1.0]][(k >> 52) as usize % 3];
                g.shops.quad(face(a + 0.25, b - 0.25, 0.35, fh - 0.75, 0.04), shade(warm, 0.42));
                if full {
                    let bar = rgb([54, 58, 62]);
                    for x in [a + 0.22, (a + b) * 0.5 - 0.6, (a + b) * 0.5 + 0.5, b - 0.28] {
                        g.deco.quad(face(x, x + 0.08, 0.05, fh - 0.7, 0.07), bar);
                    }
                    g.deco.quad(face(a + 0.2, b - 0.2, 0.05, 0.38, 0.06), shade(bar, 1.6));
                    if enterable {
                        // The door stands open.
                        let mid = (a + b) * 0.5;
                        g.deco.quad(face(mid - 0.52, mid + 0.5, 0.05, 2.25, 0.065), rgb([38, 34, 32]));
                        g.deco.quad(face(mid - 0.52, mid + 0.5, 0.05, 0.12, 0.07), rgb([120, 112, 100]));
                    }
                    // Shelves and counters behind the glass.
                    for r in 0..2 {
                        let y = 0.7 + r as f32 * 0.7;
                        let c = [[0.45, 0.16, 0.12, 1.0], [0.14, 0.30, 0.20, 1.0], [0.40, 0.32, 0.12, 1.0], [0.16, 0.20, 0.36, 1.0]][(k >> (54 + r)) as usize % 4];
                        g.deco.quad(face(a + 0.4, (a + b) * 0.5 - 0.7, y, y + 0.42, 0.05), c);
                    }
                }
            }
        }
    }
}

/// Entrance of a building without shop windows: an open doorway with a frame, a step and a canopy.
fn house_door(g: &mut TileGeometry, d: &Opening, y0: f32, tint: [f32; 4], p: &impl Fn(f32, f32, f32) -> Vec3) {
    let face = |x0: f32, x1: f32, lo: f32, hi: f32, o: f32| [p(x0, o - d.depth, y0 + lo), p(x1, o - d.depth, y0 + lo), p(x1, o - d.depth, y0 + hi), p(x0, o - d.depth, y0 + hi)];
    let (a, b) = (d.from, d.to);
    let steel = rgb([122, 126, 130]);
    g.deco.quad(face(a, b, 0.0, 2.3, 0.05), rgb([34, 31, 30]));
    for (x0, x1, lo, hi) in [(a - 0.12, a, 0.0, 2.42), (b, b + 0.12, 0.0, 2.42), (a, b, 2.3, 2.42)] {
        g.deco.quad(face(x0, x1, lo, hi, 0.08), steel);
    }
    let q = |x: f32, o: f32, y: f32| p(x, o - d.depth, y0 + y);
    let canopy = shade(tint, 0.6);
    g.deco.quad([q(a - 0.4, 0.95, 2.6), q(b + 0.4, 0.95, 2.6), q(b + 0.4, 0.0, 2.75), q(a - 0.4, 0.0, 2.75)], canopy);
    g.deco.quad([q(b + 0.4, 0.95, 2.58), q(a - 0.4, 0.95, 2.58), q(a - 0.4, 0.0, 2.58), q(b + 0.4, 0.0, 2.58)], shade(canopy, 0.6));
    g.deco.quad([q(a - 0.4, 0.95, 2.45), q(b + 0.4, 0.95, 2.45), q(b + 0.4, 0.95, 2.6), q(a - 0.4, 0.95, 2.6)], canopy);
    g.glow.quad(face(a + 0.3, b - 0.3, 2.46, 2.54, 0.06), [0.8, 0.7, 0.5, 1.0]);
}

#[allow(clippy::too_many_arguments)]
fn roof(floors: u32, style: RoofStyle, fp: &[[f32; 2]], top: f32, seed: u64, full: bool, tint: [f32; 4], g: &mut TileGeometry) {
    let m = &mut g.props;
    if style == RoofStyle::Gable && fp.len() == 4 {
        let e = |i: usize, y: f32| v3(fp[i % 4][0], fp[i % 4][1], y);
        let l0 = e(0, 0.0).distance(e(1, 0.0));
        let l1 = e(1, 0.0).distance(e(2, 0.0));
        let s = if l0 >= l1 { 0 } else { 1 };
        let h = l0.min(l1) * 0.32;
        let (r0, r1) = ((e(s + 3, top) + e(s, top)) * 0.5 + Vec3::Y * h, (e(s + 1, top) + e(s + 2, top)) * 0.5 + Vec3::Y * h);
        let c = [rgb([150, 74, 52]), rgb([92, 96, 100]), rgb([70, 108, 128]), rgb([128, 60, 48])][(seed >> 5) as usize % 4];
        m.quad([e(s, top), e(s + 1, top), r1, r0], c);
        m.quad([e(s + 2, top), e(s + 3, top), r0, r1], c);
        m.flat_tri(e(s + 1, top), e(s + 2, top), r1, shade(tint, 0.9));
        m.flat_tri(e(s + 3, top), e(s, top), r0, shade(tint, 0.9));
        return;
    }
    let deck = [rgb([138, 136, 130]), rgb([98, 128, 108]), rgb([150, 142, 130])][(seed >> 6) as usize % 3];
    let base = m.pos.len() as u32;
    for q in fp {
        m.vertex(v3(q[0], q[1], top), Vec3::Y, [q[0], q[1]], deck);
    }
    for tri in triangulate(fp) {
        m.tri(base + tri[0] as u32, base + tri[1] as u32, base + tri[2] as u32);
    }
    // Longest edge gives the building's axis.
    let n = fp.len();
    let (mut best, mut yaw) = (0.0, 0.0f32);
    let mut c = [0.0f32; 2];
    for i in 0..n {
        let (a, b) = (fp[i], fp[(i + 1) % n]);
        let l = (b[0] - a[0]).hypot(b[1] - a[1]);
        if l > best {
            (best, yaw) = (l, (b[1] - a[1]).atan2(b[0] - a[0]));
        }
        c[0] += a[0] / n as f32;
        c[1] += a[1] / n as f32;
    }
    let poly: Vec<[f64; 2]> = fp.iter().map(|p| [f64::from(p[0]), f64::from(p[1])]).collect();
    let (ca, sa) = (yaw.cos(), yaw.sin());
    let spot = |u: f32, v: f32| [c[0] + ca * u - sa * v, c[1] + sa * u + ca * v];
    let fits = |u: f32, v: f32, hw: f32, hd: f32| {
        [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].iter().all(|(a, b)| {
            let q = spot(u + a * hw, v + b * hd);
            point_in_polygon([f64::from(q[0]), f64::from(q[1])], &poly)
        })
    };
    let r = |k: u32| (seed.rotate_right(k * 9) & 255) as f32 / 255.0;
    if style == RoofStyle::MetalAddition {
        // 鐵皮加蓋: corrugated rooftop addition with a shallow gable.
        for s in [0.42, 0.33, 0.24] {
            let (hw, hd) = (best * s, best * s * 0.62);
            if fits(0.0, 0.0, hw, hd) {
                let col = [rgb([88, 128, 154]), rgb([86, 132, 104]), rgb([156, 72, 60]), rgb([174, 178, 178])][(seed >> 13) as usize % 4];
                let at = |u: f32, v: f32, y: f32| {
                    let q = spot(u, v);
                    v3(q[0], q[1], top + y)
                };
                let (h, ridge) = (2.6, 3.4);
                let q = [at(-hw, -hd, 0.0), at(hw, -hd, 0.0), at(hw, hd, 0.0), at(-hw, hd, 0.0)];
                let e = q.map(|p| p + Vec3::Y * h);
                let wall = shade(rgb([196, 198, 194]), 0.85);
                for i in 0..4 {
                    m.quad([q[i], q[(i + 1) % 4], e[(i + 1) % 4], e[i]], wall);
                }
                let (r0, r1) = (at(-hw, 0.0, ridge), at(hw, 0.0, ridge));
                m.quad([e[0], e[1], r1, r0], col);
                m.quad([e[2], e[3], r0, r1], col);
                m.flat_tri(e[1], e[2], r1, wall);
                m.flat_tri(e[3], e[0], r0, wall);
                break;
            }
        }
    }
    if !full && floors < 8 {
        return;
    }
    if floors >= 4 && best > 9.0 {
        // Stair and lift head.
        let (u, v) = ((r(1) - 0.5) * best * 0.5, (r(2) - 0.5) * 3.0);
        if fits(u, v, 2.0, 2.6) {
            let q = spot(u, v);
            m.block(v3(q[0], q[1], top), Vec3::new(3.8, 3.0, 5.0), yaw, 1.0, shade(tint, 0.88));
        }
    }
    if !full {
        return;
    }
    // Stainless water tanks on legs.
    for k in 0..if floors > 9 { 3 } else { 1 + (seed >> 20 & 1) as u32 } {
        let (u, v) = ((r(3 + k) - 0.5) * best * 0.8, (r(6 + k) - 0.5) * best * 0.5);
        if fits(u, v, 1.0, 1.0) {
            let q = spot(u, v);
            let p = v3(q[0], q[1], top);
            m.block(p, Vec3::new(1.5, 0.9, 1.5), yaw, 0.9, rgb([120, 118, 112]));
            m.column(p + Vec3::Y * 0.9, [1.45, 1.45], 1.7, 10, 1.0, rgb([196, 202, 206]));
            m.dome(p + Vec3::Y * 2.6, Vec3::new(1.45, 0.35, 1.45), 0.0, 10, rgb([206, 210, 214]));
        }
    }
    for k in 0..3 {
        let (u, v) = ((r(10 + k) - 0.5) * best * 0.85, (r(13 + k) - 0.5) * best * 0.6);
        if fits(u, v, 0.6, 0.6) {
            let q = spot(u, v);
            g.deco.block(v3(q[0], q[1], top), Vec3::new(0.95, 0.85, 0.4), yaw, 1.0, rgb([208, 208, 202]));
        }
    }
}

/// Manifest asset that stands for a street item. Traffic lights are not among them, because their lamps have to
/// stay where the signal program lights them, and docking stations are rows of many parts.
fn asset_of(kind: ItemKind) -> Option<&'static str> {
    Some(match kind {
        ItemKind::StreetLamp => "tw_street_lamp",
        ItemKind::BusStop => "tw_bus_shelter",
        ItemKind::MetroExit => "tw_mrt_entrance",
        ItemKind::TransformerBox => "tw_utility_box",
        ItemKind::TrashBin => "tw_trash_bin",
        ItemKind::Tree => "tw_street_tree",
        ItemKind::Scooter => "tw_scooter_125cc",
        _ => return None,
    })
}

fn items(t: &WorldTile, lod: TileLod, g: &mut TileGeometry) {
    let (full, far) = (lod == TileLod::Full, lod == TileLod::Far);
    use std::collections::HashMap;
    let mut cache: HashMap<(ItemKind, u8), props::Model> = HashMap::new();
    let models = g.models.clone();
    for (k, i) in t.detail.items.iter().enumerate() {
        let plant = i.kind.is_plant();
        let far_ok = plant || matches!(i.kind, ItemKind::StreetLamp | ItemKind::HighwayLamp);
        if (!full && (!far_ok || i.kind == ItemKind::Shrub || (plant && k % 3 == 2))) || (far && (!plant || k % 3 == 1)) {
            continue;
        }
        // Masts look alike; their variant is a time offset.
        let variant = if plant { i.variant % 4 } else if i.kind == ItemKind::TrafficSignal { 0 } else { i.variant };
        let replacement = asset_of(i.kind).and_then(|id| models.get(id));
        let model = cache.entry((i.kind, variant)).or_insert_with(|| {
            let mut model = if plant {
                props::Model {
                    body: props::tree(i.kind, variant, !full),
                    ..default()
                }
            } else {
                props::street_item(i.kind, variant)
            };
            if let Some(m) = replacement.filter(|_| full) {
                model = m.clone();
            }
            model.body.ground_occlusion(0.7, 0.62);
            model
        });
        // Model -z looks along `dir`.
        let yaw = (-i.dir[0]).atan2(i.dir[1]);
        let at = v3(i.pos[0], i.pos[1], i.pos[2]);
        let r = f32::from(i.variant) / 255.0;
        let scale = if plant { 0.75 + 0.55 * r } else { 1.0 };
        let tint = if plant { [0.9 + 0.2 * r, 0.92 + 0.12 * (1.0 - r), 0.9] } else { [1.0; 3] };
        let small = matches!(
            i.kind,
            ItemKind::Shrub | ItemKind::BikeDock | ItemKind::VendingMachine | ItemKind::Hydrant | ItemKind::TransformerBox | ItemKind::TrashBin | ItemKind::ConvexMirror | ItemKind::PostBox | ItemKind::RoadWorks | ItemKind::Bollard | ItemKind::TreePit
                | ItemKind::Bench | ItemKind::FoodStall | ItemKind::TempleCourt | ItemKind::Tetrapods | ItemKind::Boat | ItemKind::Court | ItemKind::KmPost | ItemKind::CrashBarrel
                | ItemKind::EmergencyBox | ItemKind::SpeedCam | ItemKind::SteelPlate | ItemKind::BatterySwap
                | ItemKind::EmergencyBay | ItemKind::ParkingMeter | ItemKind::SpeedBump | ItemKind::Pothole
        );
        let target = if small { &mut g.deco } else { &mut g.props };
        target.append(&model.body, at, yaw, scale, tint);
        g.glow.append(&model.glow, at, yaw, scale, [1.0; 3]);
        if i.kind == ItemKind::TransformerBox && replacement.is_none() {
            // Warning plate on the side towards the street.
            let turn = Quat::from_rotation_y(yaw);
            let q = [(0.62, 0.72), (0.1, 0.72), (0.1, 0.95), (0.62, 0.95)].map(|(x, y)| at + turn * Vec3::new(x, y, -0.415));
            crate::decals::stick(&mut g.decals, crate::decals::DANGER, q, 0.0, 1.0, [1.0; 4]);
        }
        if full && i.kind == ItemKind::TrafficSignal {
            // The mast faces along `dir`; lamps look the same way at oncoming drivers.
            let axis = tw_core::signals::axis_of(i.dir.map(f64::from));
            g.signals.append(&crate::signal_lamps::mast(i.variant, axis), at, yaw, 1.0, [1.0; 3]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tw_core::street_layout::StreetItem;
    use tw_core::world_region::{latlon_to_world_region, tile_at};
    use tw_core::world_tile::build_world_tile;

    fn city_tile() -> WorldTile {
        let [e, n] = latlon_to_world_region(25.0330, 121.5628);
        build_world_tile(tile_at(e, n), None, None)
    }

    #[test]
    fn a_tile_merges_into_few_meshes_within_budget() {
        let t = city_tile();
        let full = build(&t, TileLod::Full);
        let low = build(&t, TileLod::Reduced);
        let far = build(&t, TileLod::Far);
        let tris = |g: &TileGeometry| {
            [&g.ground, &g.asphalt, &g.paving, &g.props, &g.deco, &g.glow, &g.shops, &g.decals, &g.water]
                .into_iter()
                .chain(&g.facade)
                .map(MeshBuf::triangles)
                .sum::<usize>()
        };
        assert!(tris(&full) > 5_000 && tris(&full) < 220_000, "{}", tris(&full));
        assert!(tris(&low) * 2 < tris(&full), "{} vs {}", tris(&low), tris(&full));
        assert!(tris(&far) < tris(&low), "{} vs {}", tris(&far), tris(&low));
        assert!(low.decals.is_empty() && far.decals.is_empty());
        assert!(!full.decals.is_empty());
        assert!(far.deco.is_empty() && far.glow.is_empty() && far.paving.is_empty());
        assert_eq!(far.facade.iter().filter(|m| !m.is_empty()).count(), 1);
    }

    #[test]
    fn external_models_take_the_place_of_street_items() {
        let raw = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/manifest.json")).unwrap();
        let manifest = tw_core::contracts::AssetManifestV1::from_json_str(&raw).unwrap();
        for k in [ItemKind::StreetLamp, ItemKind::BusStop, ItemKind::MetroExit, ItemKind::TransformerBox, ItemKind::TrashBin, ItemKind::Tree, ItemKind::Scooter] {
            assert!(manifest.get(asset_of(k).unwrap()).is_some(), "{k:?}");
        }
        let mut t = city_tile();
        let lamps = 3;
        t.detail.items.retain(|i| i.kind != ItemKind::StreetLamp);
        for k in 0..lamps {
            t.detail.items.push(StreetItem { kind: ItemKind::StreetLamp, pos: [60.0 * k as f32, 90.0, 0.0], dir: [0.0, 1.0], variant: 0 });
        }
        let mut lamp = props::Model::default();
        lamp.body.block(Vec3::ZERO, Vec3::ONE, 0.0, 1.0, [0.123, 0.0, 0.0, 1.0]);
        for (lod, copies) in [(TileLod::Full, lamps), (TileLod::Reduced, 0)] {
            let mut g = TileGeometry { models: Arc::new([("tw_street_lamp".to_string(), lamp.clone())].into()), ..default() };
            (0..BUILD_STEPS).for_each(|s| build_step(&t, lod, 256, &mut g, s));
            // Seen on the top faces, which no occlusion darkens.
            let tops = g.props.col.iter().filter(|c| c[0] == 0.123).count();
            assert!(tops >= copies * 4 && (copies > 0 || tops == 0), "{tops} for {copies}");
        }
    }

    #[test]
    fn roads_and_ground_face_upwards() {
        let g = build(&city_tile(), TileLod::Full);
        for m in [&g.asphalt, &g.paving] {
            assert!(!m.is_empty());
            assert!(m.nor.iter().all(|n| n[1] > 0.5));
        }
        assert!(g.ground.nor.iter().all(|n| n[1] > 0.0));
    }

    #[test]
    fn attribute_streams_have_equal_length() {
        let g = build(&city_tile(), TileLod::Full);
        for m in [&g.ground, &g.asphalt, &g.props, &g.deco, &g.glow, &g.decals].into_iter().chain(&g.facade) {
            let n = m.pos.len();
            assert!(m.nor.len() == n && m.uv.len() == n && m.col.len() == n);
            assert!(m.idx.iter().all(|i| (*i as usize) < n));
            assert!(m.pos.iter().flatten().all(|v| v.is_finite()));
        }
        assert!(g.facade.iter().filter(|m| !m.is_empty()).all(|m| m.tan.len() == m.pos.len()));
    }
}
