//! Lightweight 2.5D collision: wall segments and posts per tile in a uniform grid, plus moving boxes.
//!
//! Shapes live in tile coordinates (`[east, north]`) with a height range; a query only looks at the grid
//! cells around the moving body, so its cost does not depend on the size of the city.

use crate::contracts::{BuildingFootprint, TileV1, TILE_SIZE_M};
use crate::landmarks::{self, PartShape};
use crate::road_surface::{bucket, sections};
use crate::street_layout::{ItemKind, StreetItem, COURT_M};
use crate::waterside::LEVEE_HEIGHT_M;
use crate::world_tile::{point_segment, RoadStructure, TileBuilding, TileDetail};

/// Buildings may reach this far over the border of the tile they belong to.
pub const TILE_OVERHANG_M: f32 = 48.0;
const CELL_M: f32 = 12.0;
const CELLS: usize = ((TILE_SIZE_M as f32 + 2.0 * TILE_OVERHANG_M) / CELL_M) as usize + 1;
/// Shop units along a storefront.
const UNIT_M: f32 = 4.6;
const PILLAR_HALF_M: f32 = 0.28;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wall {
    pub a: [f32; 2],
    pub b: [f32; 2],
    pub lo: f32,
    pub hi: f32,
    /// A doorway or arcade front: open for people, closed for vehicles.
    pub door: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Post {
    pub p: [f32; 2],
    pub r: f32,
    pub lo: f32,
    pub hi: f32,
}

/// Something people can walk through, on footprint edge `edge` between `from` and `to` meters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Opening {
    pub edge: usize,
    pub from: f32,
    pub to: f32,
    /// Distance of the door behind the footprint edge.
    pub depth: f32,
    /// Not part of a shop window; the renderer draws a separate door.
    pub plain: bool,
}

/// A shop row covers this footprint edge; the renderer and the collision walls agree on it.
pub fn is_storefront(b: &BuildingFootprint, ex: &TileBuilding, edge: usize, len: f32) -> bool {
    !ex.shops.is_empty() && len > 3.0 && b.floors > 1 && (edge == ex.front_edge || ex.street_edges >> edge.min(31) & 1 == 1)
}

/// Number of shop units along an edge.
pub fn storefront_units(len: f32) -> usize {
    (len / UNIT_M).round().max(1.0) as usize
}

/// Random bits describing each unit of the storefront on `edge`.
pub fn unit_codes(b: &BuildingFootprint, edge: usize) -> impl Iterator<Item = u64> {
    let mut k = b.seed.wrapping_add(edge as u64) | 1;
    std::iter::repeat_with(move || {
        k = k.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(7);
        k
    })
}

/// The unit is closed behind a roller shutter.
pub fn unit_is_shut(code: u64) -> bool {
    code >> 45 & 7 < 2
}

pub fn arcade_depth(b: &BuildingFootprint) -> f32 {
    b.arcade_depth_m.max(2.5)
}

fn edge_of(fp: &[[f64; 2]], i: usize) -> ([f32; 2], [f32; 2], f32) {
    let p = |k: usize| [fp[k % fp.len()][0] as f32, fp[k % fp.len()][1] as f32];
    let (a, b) = (p(i), p(i + 1));
    (a, b, (b[0] - a[0]).hypot(b[1] - a[1]))
}

/// Doors of an enterable building; at least one where the street front has room.
pub fn openings(b: &BuildingFootprint, ex: &TileBuilding) -> Vec<Opening> {
    let mut out = Vec::new();
    if !b.enterable {
        return out;
    }
    for i in 0..b.footprint.len() {
        let (.., len) = edge_of(&b.footprint, i);
        if !is_storefront(b, ex, i, len) {
            continue;
        }
        let n = storefront_units(len);
        let w = len / n as f32;
        let depth = if b.has_arcade && i == ex.front_edge { arcade_depth(b) } else { 0.0 };
        for (k, code) in unit_codes(b, i).take(n).enumerate() {
            if !unit_is_shut(code) {
                let mid = (k as f32 + 0.5) * w;
                out.push(Opening {
                    edge: i,
                    from: mid - 0.52,
                    to: mid + 0.5,
                    depth,
                    plain: false,
                });
            }
        }
    }
    if out.is_empty() {
        let (.., len) = edge_of(&b.footprint, ex.front_edge);
        let half = (len * 0.5 - 0.2).min(0.8);
        if half > 0.4 {
            let arcade = b.has_arcade && is_storefront(b, ex, ex.front_edge, len);
            out.push(Opening {
                edge: ex.front_edge,
                from: len * 0.5 - half,
                to: len * 0.5 + half,
                depth: if arcade { arcade_depth(b) } else { 0.0 },
                plain: true,
            });
        }
    }
    out
}

/// Solid shapes of one tile.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TileColliders {
    pub walls: Vec<Wall>,
    pub posts: Vec<Post>,
    wall_grid: (Vec<u32>, Vec<u32>),
    post_grid: (Vec<u32>, Vec<u32>),
}

fn cell_of(v: f32) -> usize {
    (((v + TILE_OVERHANG_M) / CELL_M).floor() as i32).clamp(0, CELLS as i32 - 1) as usize
}

impl TileColliders {
    pub fn build(tile: &TileV1, detail: &TileDetail) -> Self {
        let mut out = Self::default();
        // Carriageway segments: a wall across one would close the street.
        let lanes: Vec<Lane> = tile
            .roads
            .iter()
            .zip(&detail.roads)
            .flat_map(|(r, e)| {
                let clear = (r.width_m * 0.25).max(1.3).min(r.width_m * 0.5);
                let ground = e.structure == RoadStructure::Ground;
                e.profile.windows(2).map(move |w| Lane { a: w[0], b: w[1], clear, ground })
            })
            .collect();
        for (b, ex) in tile.buildings.iter().zip(&detail.buildings) {
            out.building(b, ex, &lanes);
        }
        for i in &detail.items {
            out.item(i);
        }
        for s in &detail.waterside.levees {
            let z = [s.a[2], s.b[2]];
            out.wall(Wall { a: [s.a[0], s.a[1]], b: [s.b[0], s.b[1]], lo: z[0].min(z[1]) - 1.0, hi: z[0].max(z[1]) + LEVEE_HEIGHT_M, door: false }, &lanes);
        }
        for (k, (r, e)) in tile.roads.iter().zip(&detail.roads).enumerate() {
            if e.structure != RoadStructure::Ground {
                out.parapets(tile, detail, k, r.width_m * 0.5, e.structure == RoadStructure::Tunnel);
            }
        }
        let corner = tile.tile_id.map(|t| f64::from(t) * TILE_SIZE_M);
        for l in landmarks::all().iter().filter(|l| l.tile() == tile.tile_id) {
            out.landmark(l, [(l.pos[0] - corner[0]) as f32, (l.pos[1] - corner[1]) as f32], detail, &lanes);
        }
        let of_wall = |w: &Wall| [w.a[0].min(w.b[0]), w.a[1].min(w.b[1]), w.a[0].max(w.b[0]), w.a[1].max(w.b[1])];
        out.wall_grid = bucket(out.walls.iter().map(of_wall), CELLS, cell_of);
        out.post_grid = bucket(out.posts.iter().map(|p| [p.p[0] - p.r, p.p[1] - p.r, p.p[0] + p.r, p.p[1] + p.r]), CELLS, cell_of);
        out
    }

    /// Adds a wall without the pieces standing on a carriageway (including tunnels/underpasses whose vertical clearance overlaps).
    fn wall(&mut self, w: Wall, lanes: &[Lane]) {
        let (dx, dy) = (w.b[0] - w.a[0], w.b[1] - w.a[1]);
        let len = dx.hypot(dy);
        if len < 0.05 {
            return;
        }
        let near: Vec<&Lane> = lanes
            .iter()
            .filter(|l| {
                let lmin = l.a[2].min(l.b[2]);
                let lmax = l.a[2].max(l.b[2]);
                let z_overlaps = l.ground || (w.lo < lmax + 3.2 && w.hi > lmin - 0.5);
                z_overlaps
                    && l.a[0].min(l.b[0]) - l.clear < w.a[0].max(w.b[0])
                    && l.a[0].max(l.b[0]) + l.clear > w.a[0].min(w.b[0])
                    && l.a[1].min(l.b[1]) - l.clear < w.a[1].max(w.b[1])
                    && l.a[1].max(l.b[1]) + l.clear > w.a[1].min(w.b[1])
            })
            .collect();
        if near.is_empty() {
            self.walls.push(w);
            return;
        }
        let n = (len / 0.8).ceil().max(1.0) as usize;
        let at = |i: usize| [w.a[0] + dx * i as f32 / n as f32, w.a[1] + dy * i as f32 / n as f32];
        let mut from = None;
        for i in 0..=n {
            let open = i == n || {
                let (p, q) = (at(i), at(i + 1));
                let mid = [(p[0] + q[0]) * 0.5, (p[1] + q[1]) * 0.5];
                near.iter().any(|l| {
                    let (d, t) = point_segment(mid, [l.a[0], l.a[1]], [l.b[0], l.b[1]]);
                    if d >= l.clear {
                        return false;
                    }
                    if l.ground {
                        return true;
                    }
                    let lz = l.a[2] + (l.b[2] - l.a[2]) * t;
                    w.lo < lz + 3.2 && w.hi > lz - 0.5
                })
            };
            match (open, from) {
                (false, None) => from = Some(i),
                (true, Some(s)) => {
                    self.walls.push(Wall { a: at(s), b: at(i), ..w });
                    from = None;
                }
                _ => {}
            }
        }
    }

    fn building(&mut self, b: &BuildingFootprint, ex: &TileBuilding, lanes: &[Lane]) {
        let (lo, hi) = (ex.base_z - 2.0, ex.base_z + ex.height_m);
        let doors = openings(b, ex);
        for i in 0..b.footprint.len() {
            let (a, c, len) = edge_of(&b.footprint, i);
            if len < 0.05 {
                continue;
            }
            let along = [(c[0] - a[0]) / len, (c[1] - a[1]) / len];
            let at = |u: f32, inwards: f32| [a[0] + along[0] * u - along[1] * inwards, a[1] + along[1] * u + along[0] * inwards];
            let arcade = b.has_arcade && i == ex.front_edge && is_storefront(b, ex, i, len);
            let depth = if arcade { arcade_depth(b) } else { 0.0 };
            if arcade {
                // Open towards the street between the pillars; the shops are set back.
                self.wall(Wall { a: at(0.0, 0.0), b: at(len, 0.0), lo, hi, door: true }, lanes);
                let units = storefront_units(len);
                for k in 0..=units {
                    let u = (k as f32 * len / units as f32).clamp(0.3, len - 0.3);
                    self.posts.push(Post { p: at(u, PILLAR_HALF_M), r: PILLAR_HALF_M, lo, hi });
                }
                // Upper floors start above head height.
                self.wall(Wall { a: at(0.0, 0.0), b: at(len, 0.0), lo: ex.base_z + b.floor_height_m, hi, door: false }, lanes);
            }
            let hi = if arcade { ex.base_z + b.floor_height_m } else { hi };
            let mut from = 0.0;
            for d in doors.iter().filter(|d| d.edge == i) {
                self.wall(Wall { a: at(from, depth), b: at(d.from, depth), lo, hi, door: false }, lanes);
                self.wall(Wall { a: at(d.from, depth), b: at(d.to, depth), lo, hi: ex.base_z + 2.6, door: true }, lanes);
                self.wall(Wall { a: at(d.from, depth), b: at(d.to, depth), lo: ex.base_z + 2.6, hi, door: false }, lanes);
                from = d.to;
            }
            self.wall(Wall { a: at(from, depth), b: at(len, depth), lo, hi, door: false }, lanes);
        }
    }

    fn item(&mut self, i: &StreetItem) {
        let (r, h) = match i.kind {
            ItemKind::StreetLamp | ItemKind::BusStop | ItemKind::ConvexMirror | ItemKind::TrafficSignal => (0.12, 5.0),
            ItemKind::HighwayLamp | ItemKind::UtilityPole | ItemKind::Hydrant => (0.18, 5.0),
            ItemKind::Tree | ItemKind::Palm | ItemKind::Conifer | ItemKind::Blossom => (0.22, 4.0),
            ItemKind::Banyan | ItemKind::Bamboo => (0.45, 4.0),
            ItemKind::BetelPalm | ItemKind::Court => (0.14, 4.0),
            ItemKind::FoodStall | ItemKind::TempleCourt => (0.6, 2.2),
            ItemKind::Tetrapods | ItemKind::Boat => (1.3, 1.6),
            ItemKind::Bench => (0.3, 0.8),
            ItemKind::TrashBin | ItemKind::BikeDock | ItemKind::CrashBarrel => (0.3, 1.1),
            ItemKind::PostBox | ItemKind::RoadWorks => (0.5, 1.4),
            ItemKind::Scooter => (0.35, 1.1),
            ItemKind::VendingMachine | ItemKind::TransformerBox => (0.5, 1.8),
            ItemKind::ParkedCar => (0.85, 1.4),
            // People step around bollards; overhead highway portals/km posts stay outside carriageways.
            ItemKind::Shrub | ItemKind::MetroExit | ItemKind::Bollard | ItemKind::TreePit
            | ItemKind::EtagGantry | ItemKind::CmsBoard | ItemKind::KmPost | ItemKind::HeightBar
            | ItemKind::TunnelLamp | ItemKind::EmergencyBox | ItemKind::RampMeter | ItemKind::SpeedCam | ItemKind::SteelPlate
            | ItemKind::FuelPump | ItemKind::BatterySwap | ItemKind::EmergencyBay | ItemKind::ParkingMeter
            | ItemKind::SpeedBump | ItemKind::Pothole => return,
        };
        let (lo, hi) = (i.pos[2] - 1.0, i.pos[2] + h);
        let offsets: &[f32] = match i.kind {
            ItemKind::ParkedCar => &[-1.35, 0.0, 1.35],
            // The posts of both baskets.
            ItemKind::Court => &[-COURT_M[0] - 0.6, COURT_M[0] + 0.6],
            _ => &[0.0],
        };
        for o in offsets {
            self.posts.push(Post {
                p: [i.pos[0] + i.dir[0] * o, i.pos[1] + i.dir[1] * o],
                r,
                lo,
                hi,
            });
        }
    }

    /// Bridge railings and tunnel walls, subdivided at 0.8 m and carved out wherever another roadway crosses.
    fn parapets(&mut self, tile: &TileV1, detail: &TileDetail, road: usize, half: f32, tunnel: bool) {
        let sec = sections(&detail.roads[road].profile);
        let off = half + if tunnel { 0.8 } else { 0.1 };
        for w in sec.windows(2) {
            for side in [-off, off] {
                let p = |s: &crate::road_surface::Section| [s.p[0] + s.n[0] * side, s.p[1] + s.n[1] * side];
                let (a, b) = (p(&w[0]), p(&w[1]));
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let len = dx.hypot(dy);
                if len < 0.05 {
                    continue;
                }
                let (z0, z1) = (w[0].p[2], w[1].p[2]);
                let n = (len / 0.8).ceil().max(1.0) as usize;
                let at = |i: usize| [a[0] + dx * i as f32 / n as f32, a[1] + dy * i as f32 / n as f32];
                let z_at = |i: usize| z0 + (z1 - z0) * i as f32 / n as f32;
                let mut from = None;
                for i in 0..=n {
                    let open = i == n || {
                        let (pa, pb) = (at(i), at(i + 1));
                        let mid = [(pa[0] + pb[0]) * 0.5, (pa[1] + pb[1]) * 0.5];
                        let mz = (z_at(i) + z_at(i + 1)) * 0.5;
                        tile.roads.iter().zip(&detail.roads).enumerate().any(|(k, (r, e))| {
                            k != road
                                && e.profile.windows(2).any(|q| {
                                    let (d, t) = point_segment(mid, [q[0][0], q[0][1]], [q[1][0], q[1][1]]);
                                    if d >= r.width_m * 0.5 + 0.6 {
                                        return false;
                                    }
                                    let other_z = q[0][2] + (q[1][2] - q[0][2]) * t;
                                    (other_z - mz).abs() < 3.5
                                })
                        })
                    };
                    match (open, from) {
                        (false, None) => from = Some(i),
                        (true, Some(s)) => {
                            let (za, zb) = (z_at(s), z_at(i));
                            let (lo, hi) = if tunnel {
                                (za.min(zb) - 0.5, za.max(zb) + 5.0)
                            } else {
                                (za.min(zb) - 0.9, za.max(zb) + 0.95)
                            };
                            self.walls.push(Wall { a: at(s), b: at(i), lo, hi, door: false });
                            from = None;
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    fn landmark(&mut self, l: &landmarks::Landmark, at: [f32; 2], detail: &TileDetail, lanes: &[Lane]) {
        let base = detail.ground.height(at[0], at[1]).max(0.2);
        let turn = |p: [f32; 2], deg: f32| {
            let (s, c) = deg.to_radians().sin_cos();
            [p[0] * c + p[1] * s, p[1] * c - p[0] * s]
        };
        for part in &l.parts {
            // Steps and plinths are low; upper storeys hang above everybody.
            if part.at[1] > 2.0 || part.at[1] + part.size[1] < 1.4 {
                continue;
            }
            let (hx, hz) = (part.size[0] * 0.5, part.size[2] * 0.5);
            let ring: Vec<[f32; 2]> = match part.shape {
                PartShape::Block { .. } => vec![[-hx, hz], [hx, hz], [hx, -hz], [-hx, -hz]],
                PartShape::Column { sides, .. } => (0..sides.clamp(3, 12))
                    .map(|k| {
                        let a = (f32::from(k) + 0.5) / f32::from(sides.clamp(3, 12)) * std::f32::consts::TAU;
                        [a.sin() * hx, a.cos() * hz]
                    })
                    .collect(),
                PartShape::Dome | PartShape::Roof { .. } | PartShape::Ring | PartShape::Beam { .. } => continue,
            };
            // Model space is x right, z to the front; the front faces `heading_deg`.
            let world: Vec<[f32; 2]> = ring
                .into_iter()
                .map(|p| {
                    let q = turn(p, part.yaw_deg);
                    let q = turn([q[0] + part.at[0], q[1] + part.at[2]], 180.0 - l.heading_deg);
                    [at[0] + q[0], at[1] - q[1]]
                })
                .collect();
            for k in 0..world.len() {
                self.wall(
                    Wall {
                        a: world[k],
                        b: world[(k + 1) % world.len()],
                        lo: base - 1.0,
                        hi: base + part.at[1] + part.size[1],
                        door: false,
                    },
                    lanes,
                );
            }
        }
    }

    fn cells(p: [f32; 2], r: f32) -> impl Iterator<Item = usize> {
        let (x0, x1, y0, y1) = (cell_of(p[0] - r), cell_of(p[0] + r), cell_of(p[1] - r), cell_of(p[1] + r));
        (y0..=y1).flat_map(move |y| (x0..=x1).map(move |x| y * CELLS + x))
    }

    /// Displacement that frees a circle from the shape it is deepest in.
    pub fn push_out(&self, p: [f32; 2], r: f32, foot: f32, vehicle: bool) -> Option<[f32; 2]> {
        let mut best: Option<(f32, [f32; 2])> = None;
        let mut hit = |q: [f32; 2], reach: f32| {
            let (dx, dy) = (p[0] - q[0], p[1] - q[1]);
            let d = dx.hypot(dy);
            let depth = reach - d;
            if depth > 1e-4 && best.is_none_or(|b| depth > b.0) {
                let n = if d > 1e-4 { [dx / d, dy / d] } else { [1.0, 0.0] };
                best = Some((depth, [n[0] * depth, n[1] * depth]));
            }
        };
        let tall = |lo: f32, hi: f32| lo < foot + 1.6 && hi > foot + 0.3;
        if self.wall_grid.0.is_empty() {
            return None;
        }
        for c in Self::cells(p, r) {
            for i in &self.wall_grid.1[self.wall_grid.0[c] as usize..self.wall_grid.0[c + 1] as usize] {
                let w = &self.walls[*i as usize];
                if (w.door && !vehicle) || !tall(w.lo, w.hi) {
                    continue;
                }
                let (_, t) = point_segment(p, w.a, w.b);
                hit([w.a[0] + (w.b[0] - w.a[0]) * t, w.a[1] + (w.b[1] - w.a[1]) * t], r);
            }
            for i in &self.post_grid.1[self.post_grid.0[c] as usize..self.post_grid.0[c + 1] as usize] {
                let o = &self.posts[*i as usize];
                if tall(o.lo, o.hi) {
                    hit(o.p, r + o.r);
                }
            }
        }
        best.map(|b| b.1)
    }
}

struct Lane {
    a: [f32; 3],
    b: [f32; 3],
    /// Distance from the centerline kept free of walls.
    clear: f32,
    ground: bool,
}

/// Category of a dynamic obstacle so collisions can react differently to people and vehicles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MoverKind {
    #[default]
    Vehicle,
    Pedestrian,
    Train,
}

/// Moving obstacle: an oriented box, or a circle when both half extents are equal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mover {
    pub p: [f32; 2],
    pub dir: [f32; 2],
    /// Half length along `dir` and half width.
    pub half: [f32; 2],
    pub z: f32,
    pub kind: MoverKind,
    pub id: usize,
}

impl Mover {
    fn push_out(&self, p: [f32; 2], r: f32, foot: f32) -> Option<[f32; 2]> {
        if (self.z - foot).abs() > 1.8 {
            return None;
        }
        let d = [p[0] - self.p[0], p[1] - self.p[1]];
        let (hl, hw) = (self.half[0], self.half[1]);
        if hl == hw {
            let l = d[0].hypot(d[1]);
            return (l < hl + r).then(|| if l > 1e-4 { [d[0] / l * (hl + r - l), d[1] / l * (hl + r - l)] } else { [hl + r, 0.0] });
        }
        let (u, v) = (d[0] * self.dir[0] + d[1] * self.dir[1], d[1] * self.dir[0] - d[0] * self.dir[1]);
        let (cu, cv) = (u.clamp(-hl, hl), v.clamp(-hw, hw));
        let (du, dv) = (u - cu, v - cv);
        let l = du.hypot(dv);
        let (mu, mv) = if l > 1e-4 {
            if l >= r {
                return None;
            }
            (du / l * (r - l), dv / l * (r - l))
        } else if hl - u.abs() < hw - v.abs() {
            // Inside the box: leave through the closest side.
            ((hl + r - u.abs()) * u.signum(), 0.0)
        } else {
            (0.0, (hw + r - v.abs()) * v.signum())
        };
        Some([mu * self.dir[0] - mv * self.dir[1], mu * self.dir[1] + mv * self.dir[0]])
    }
}

/// Outline of a moving body: equal circles strung along its heading.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Body {
    pub radius: f32,
    /// Centers of the circles ahead of the position, meters.
    pub spine: &'static [f32],
    pub vehicle: bool,
}

pub const PEDESTRIAN: Body = Body { radius: 0.3, spine: &[0.0], vehicle: false };
pub const TWO_WHEELER: Body = Body { radius: 0.36, spine: &[-0.55, 0.0, 0.6], vehicle: true };
pub const CAR: Body = Body { radius: 0.92, spine: &[-1.35, 0.0, 1.35], vehicle: true };

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HitMover {
    pub kind: MoverKind,
    pub id: usize,
    pub normal: [f32; 2],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slide {
    pub pos: [f32; 2],
    /// Direction in which something pushed back, if anything was hit.
    pub hit: Option<[f32; 2]>,
    /// Dynamic actor that was hit, if the collision involved a vehicle, pedestrian, or train.
    pub hit_mover: Option<HitMover>,
}

/// Push that frees the circle of `body` centered at `c`, plus the hit mover if a dynamic actor caused it.
fn deepest_push(tiles: &[(&TileColliders, [f32; 2])], movers: &[Mover], body: &Body, c: [f32; 2], foot: f32) -> (Option<[f32; 2]>, Option<HitMover>) {
    let longer = |a: &[f32; 2], b: &[f32; 2]| a[0].hypot(a[1]).total_cmp(&b[0].hypot(b[1]));
    let wall_push = tiles
        .iter()
        .filter_map(|(t, o)| t.push_out([c[0] - o[0], c[1] - o[1]], body.radius, foot, body.vehicle))
        .max_by(longer);
    let mover_hit = movers
        .iter()
        .filter_map(|m| m.push_out(c, body.radius, foot).map(|push| (push, m)))
        .max_by(|(a, _), (b, _)| longer(a, b))
        .map(|(push, m)| {
            let l = push[0].hypot(push[1]).max(1e-4);
            (push, HitMover { kind: m.kind, id: m.id, normal: [push[0] / l, push[1] / l] })
        });
    // Walls win on push vector so nobody is pushed into a building by traffic,
    // while still reporting the mover contact.
    match (wall_push, mover_hit) {
        (Some(wp), Some((_, hm))) => (Some(wp), Some(hm)),
        (Some(wp), None) => (Some(wp), None),
        (None, Some((mp, hm))) => (Some(mp), Some(hm)),
        (None, None) => (None, None),
    }
}

/// Whether a body at `at` overlaps nothing.
pub fn is_clear(tiles: &[(&TileColliders, [f32; 2])], movers: &[Mover], body: &Body, dir: [f32; 2], at: [f32; 2], foot: f32) -> bool {
    body.spine.iter().all(|s| deepest_push(tiles, movers, body, [at[0] + dir[0] * s, at[1] + dir[1] * s], foot).0.is_none())
}

/// Moves a body from `from` to `to`, sliding along whatever is in the way. `tiles` are the colliders around
/// it with the position of their south-west corner in the caller's coordinates.
#[allow(clippy::too_many_arguments)]
pub fn slide(tiles: &[(&TileColliders, [f32; 2])], movers: &[Mover], body: &Body, dir: [f32; 2], from: [f32; 2], to: [f32; 2], foot: f32) -> Slide {
    let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
    // Steps shorter than the radius cannot jump over a wall.
    let steps = ((dx.hypot(dy) / (body.radius * 0.6)).ceil() as usize).clamp(1, 200);
    let mut out = Slide { pos: from, hit: None, hit_mover: None };
    // A body that starts out stuck may move in any direction to get free.
    let mut was_free = is_clear(tiles, movers, body, dir, from, foot);
    for _ in 0..steps {
        let before = out.pos;
        out.pos[0] += dx / steps as f32;
        out.pos[1] += dy / steps as f32;
        let mut free = false;
        for _ in 0..6 {
            let mut moved = false;
            for s in body.spine {
                let c = [out.pos[0] + dir[0] * s, out.pos[1] + dir[1] * s];
                let (Some(push), hm) = deepest_push(tiles, movers, body, c, foot) else {
                    continue;
                };
                if let Some(hm) = hm {
                    out.hit_mover = Some(hm);
                }
                let l = push[0].hypot(push[1]);
                if l > 1e-4 {
                    out.pos[0] += push[0];
                    out.pos[1] += push[1];
                    out.hit = Some([push[0] / l, push[1] / l]);
                    moved = true;
                }
            }
            if !moved {
                free = true;
                break;
            }
        }
        if !free && was_free {
            // Too narrow to pass: stay in front of it.
            out.pos = before;
            break;
        }
        was_free = free;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_chunk::{tests::sample_city_chunk, MapChunk};
    use crate::road_graph::point_in_polygon;
    use crate::world_tile::{build_world_tile, WorldTile};

    fn tile() -> WorldTile {
        let chunk = MapChunk::decode(&sample_city_chunk());
        build_world_tile([40, 80], None, Some(&chunk))
    }

    fn go(t: &WorldTile, movers: &[Mover], body: &Body, from: [f32; 2], to: [f32; 2]) -> Slide {
        let l = (to[0] - from[0]).hypot(to[1] - from[1]).max(1e-3);
        let dir = [(to[0] - from[0]) / l, (to[1] - from[1]) / l];
        slide(&[(&t.solids, [0.0, 0.0])], movers, body, dir, from, to, 10.0)
    }

    #[test]
    fn nobody_walks_or_drives_into_a_solid_wall() {
        let t = tile();
        let mut walls = 0;
        for (b, ex) in t.tile.buildings.iter().zip(&t.detail.buildings) {
            for i in (0..b.footprint.len()).filter(|i| *i != ex.front_edge && ex.street_edges >> i & 1 == 0) {
                let (a, c, len) = edge_of(&b.footprint, i);
                if len < 5.0 {
                    continue;
                }
                let out = [(c[1] - a[1]) / len, (a[0] - c[0]) / len];
                let mid = [(a[0] + c[0]) * 0.5, (a[1] + c[1]) * 0.5];
                let at = |k: f32| [mid[0] + out[0] * k, mid[1] + out[1] * k];
                for body in [&PEDESTRIAN, &TWO_WHEELER, &CAR] {
                    // A single long step, as after a dropped frame at full speed.
                    let end = go(&t, &[], body, at(3.0), at(-4.0));
                    assert!(end.hit.is_some());
                    let p = end.pos.map(f64::from);
                    assert!(!point_in_polygon(p, &b.footprint), "building {} edge {i}", b.osm_id);
                }
                walls += 1;
            }
        }
        assert!(walls > 10, "{walls}");
    }

    #[test]
    fn enterable_buildings_open_for_people_but_not_for_cars() {
        let t = tile();
        let (mut entered, mut enterable, mut cars) = (0, 0, 0);
        for (b, ex) in t.tile.buildings.iter().zip(&t.detail.buildings) {
            let doors = openings(b, ex);
            assert_eq!(doors.is_empty(), !b.enterable, "building {}", b.osm_id);
            let Some(d) = doors.first() else { continue };
            enterable += 1;
            let (a, c, len) = edge_of(&b.footprint, d.edge);
            let along = [(c[0] - a[0]) / len, (c[1] - a[1]) / len];
            let u = (d.from + d.to) * 0.5;
            let at = |k: f32| [a[0] + along[0] * u - along[1] * k, a[1] + along[1] * u + along[0] * k];
            let inside = |p: [f32; 2]| point_in_polygon(p.map(f64::from), &b.footprint);
            let walk = go(&t, &[], &PEDESTRIAN, at(-1.0), at(d.depth + 1.2));
            entered += u32::from(inside(walk.pos) && walk.hit.is_none());
            // Only where a car fits in front of the building at all.
            if go(&t, &[], &CAR, at(-3.0), at(-2.9)).hit.is_none() {
                cars += 1;
                assert!(!inside(go(&t, &[], &CAR, at(-3.0), at(d.depth + 1.2)).pos), "building {}", b.osm_id);
            }
        }
        assert!(cars > 5);
        assert!(enterable > 10 && entered * 10 >= enterable * 9, "{entered} of {enterable}");
    }

    #[test]
    fn walls_never_close_a_street() {
        let t = tile();
        for (r, e) in t.tile.roads.iter().zip(&t.detail.roads) {
            if e.structure != RoadStructure::Ground {
                continue;
            }
            for w in e.profile.windows(2) {
                let end = go(&t, &[], &CAR, [w[0][0], w[0][1]], [w[1][0], w[1][1]]);
                assert!((end.pos[0] - w[1][0]).hypot(end.pos[1] - w[1][1]) < 0.4, "{} at {w:?}", r.name);
            }
        }
    }

    #[test]
    fn cars_and_people_block_each_other() {
        let t = tile();
        // On the avenue at y = 128, away from buildings.
        let bus = Mover { p: [200.0, 128.0], dir: [1.0, 0.0], half: [5.9, 1.25], z: 10.0, kind: MoverKind::Vehicle, id: 1 };
        let end = go(&t, &[bus], &PEDESTRIAN, [190.0, 128.0], [210.0, 128.0]);
        assert!(end.hit.is_some() && end.pos[0] <= 200.0 - 5.9 - 0.29, "{:?}", end.pos);
        assert_eq!(end.hit_mover.map(|h| (h.kind, h.id)), Some((MoverKind::Vehicle, 1)));
        // Coming from the side it is stopped by the flank.
        let end = go(&t, &[bus], &PEDESTRIAN, [200.0, 124.0], [200.0, 132.0]);
        assert!(end.pos[1] <= 128.0 - 1.25 - 0.29);
        // On a bridge overhead the bus is in nobody's way.
        let above = Mover { z: 17.0, ..bus };
        assert!(go(&t, &[above], &PEDESTRIAN, [190.0, 128.0], [210.0, 128.0]).hit.is_none());
        let person = Mover { p: [200.0, 128.0], dir: [1.0, 0.0], half: [0.25, 0.25], z: 10.0, kind: MoverKind::Pedestrian, id: 7 };
        let end = go(&t, &[person], &CAR, [190.0, 128.0], [203.0, 128.0]);
        assert!((end.pos[0] - 200.0).hypot(end.pos[1] - 128.0) > 1.0);
        assert_eq!(end.hit_mover.map(|h| (h.kind, h.id)), Some((MoverKind::Pedestrian, 7)));
    }

    #[test]
    fn small_steps_do_not_squeeze_through_a_narrow_gap() {
        // Two walls along x = 50 leave a gap a little narrower than a person.
        let walls = |gap: f32| {
            let mut solids = TileColliders::default();
            for (a, b) in [([50.0, 40.0], [50.0, 50.0 - gap * 0.5]), ([50.0, 50.0 + gap * 0.5], [50.0, 60.0])] {
                solids.wall(Wall { a, b, lo: 0.0, hi: 3.0, door: false }, &[]);
            }
            solids.wall_grid = bucket(solids.walls.iter().map(|w| [w.a[0], w.a[1], w.b[0], w.b[1]]), CELLS, cell_of);
            solids.post_grid = bucket(std::iter::empty(), CELLS, cell_of);
            solids
        };
        // One short step per call, as frame by frame.
        for (gap, step, y) in [(0.5, 0.02, 50.0), (0.5, 0.1, 50.03), (0.58, 0.02, 50.0), (0.58, 0.1, 50.0), (0.58, 0.15, 49.98)] {
            let solids = walls(gap);
            let mut p = [49.0, y];
            for _ in 0..300 {
                p = slide(&[(&solids, [0.0, 0.0])], &[], &PEDESTRIAN, [1.0, 0.0], p, [p[0] + step, p[1]], 0.0).pos;
                assert!(p[0] < 50.0, "slipped through at {p:?} with gap {gap}, step {step}");
            }
        }
        let solids = walls(0.5);
        let tiles = [(&solids, [0.0, 0.0])];
        assert!(is_clear(&tiles, &[], &PEDESTRIAN, [1.0, 0.0], [49.0, 50.0], 0.0));
        assert!(!is_clear(&tiles, &[], &PEDESTRIAN, [1.0, 0.0], [50.0, 45.0], 0.0));
        // A car reaches the wall with its nose while its middle is still clear of it.
        assert!(!is_clear(&tiles, &[], &CAR, [1.0, 0.0], [48.0, 45.0], 0.0));
    }

    #[test]
    fn height_decides_whether_a_wall_is_in_the_way() {
        let t = tile();
        let (b, ex) = (&t.tile.buildings[0], &t.detail.buildings[0]);
        let (a, c, _) = edge_of(&b.footprint, 1);
        let mid = [(a[0] + c[0]) * 0.5, (a[1] + c[1]) * 0.5];
        assert!(t.solids.push_out(mid, 0.3, ex.base_z, false).is_some());
        assert!(t.solids.push_out(mid, 0.3, ex.base_z + ex.height_m + 1.0, false).is_none());
        assert!(t.solids.push_out(mid, 0.3, ex.base_z - 8.0, false).is_none());
    }
}
