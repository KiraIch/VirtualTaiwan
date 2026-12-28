//! The surfaces of a tile exactly as they are drawn: carriageways, junction plates, decks, tunnel floors and
//! raised pavements.
//!
//! The renderer builds its road meshes from the same cross sections and heights ([`sections`],
//! [`section_point`]), and everything that stands or drives asks [`stand_height`], so nobody ends up below
//! the visible road.

use crate::contracts::{RoadClass, RoadSegment, TILE_SIZE_M};
use crate::street_layout::SIDEWALK_M;
use crate::world_tile::{point_segment, GroundGrid, Junction, RoadStructure, TileRoad};

const SIZE: f32 = TILE_SIZE_M as f32;
/// Pavement surface above the roadway.
pub const KERB_M: f32 = 0.15;
/// Ground roads are drawn at least this far above the terrain.
pub const ROAD_CLEARANCE_M: f32 = 0.07;
/// Junction plates cover the ends of the road ribbons.
pub const PLATE_LIFT_M: f32 = 0.045;
/// A surface this far above the feet is still stepped onto; higher ones are passed underneath.
pub const STEP_UP_M: f32 = 1.8;
/// Whoever is on a road (within [`ON_ROAD_M`] of its surface) steps up only this far, and so does not hop onto the
/// edge of a higher road that reaches over it.
const ROAD_STEP_UP_M: f32 = 0.35;
const ON_ROAD_M: f32 = 0.2;
const CELL_M: f32 = 16.0;
const CELLS: usize = 16;

/// Cross section of a road: position, left normal (mitred) and distance along the line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Section {
    pub p: [f32; 3],
    pub n: [f32; 2],
    pub s: f32,
}

pub fn sections(profile: &[[f32; 3]]) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::with_capacity(profile.len());
    let mut s = 0.0;
    let dir = |a: &[f32; 3], b: &[f32; 3]| {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l = (dx * dx + dy * dy).sqrt();
        (l > 1e-3).then(|| [dx / l, dy / l])
    };
    for i in 0..profile.len() {
        if i > 0 {
            s += ((profile[i][0] - profile[i - 1][0]).powi(2) + (profile[i][1] - profile[i - 1][1]).powi(2)).sqrt();
        }
        let a = (i > 0).then(|| dir(&profile[i - 1], &profile[i])).flatten();
        let b = profile.get(i + 1).and_then(|q| dir(&profile[i], q));
        let (a, b) = match (a, b) {
            (Some(a), Some(b)) => (a, b),
            (Some(a), None) => (a, a),
            (None, Some(b)) => (b, b),
            _ => continue,
        };
        let m = [-(a[1] + b[1]), a[0] + b[0]];
        let l = (m[0] * m[0] + m[1] * m[1]).sqrt();
        let n = if l < 0.4 { [-a[1], a[0]] } else { [m[0] / l, m[1] / l] };
        let k = (1.0 / (n[0] * -a[1] + n[1] * a[0]).max(0.5)).min(1.6);
        out.push(Section {
            p: profile[i],
            n: [n[0] * k, n[1] * k],
            s,
        });
    }
    out
}

/// Main roads are drawn above minor ones where ribbons overlap; `index` separates equal classes.
pub fn road_lift(class: RoadClass, index: usize) -> f32 {
    let order = match class {
        RoadClass::Motorway => 5.0,
        RoadClass::Arterial => 4.0,
        RoadClass::Secondary => 3.0,
        RoadClass::Residential => 2.0,
        _ => 1.0,
    };
    0.008 * order + (index % 7) as f32 * 0.0008
}

fn above_ground(ground: &GroundGrid, x: f32, y: f32) -> f32 {
    ground.height(x.clamp(0.0, SIZE), y.clamp(0.0, SIZE)) + ROAD_CLEARANCE_M
}

/// Drawn surface point `off` meters left of the centerline (without [`road_lift`]).
pub fn section_point(ground: &GroundGrid, structure: RoadStructure, s: &Section, off: f32) -> [f32; 3] {
    let (x, y) = (s.p[0] + s.n[0] * off, s.p[1] + s.n[1] * off);
    let z = match structure {
        // Keep bridge decks from ever being sliced through by bulging hillside DEM cells.
        RoadStructure::Ground | RoadStructure::Bridge => s.p[2].max(above_ground(ground, x, y)),
        RoadStructure::Tunnel => s.p[2],
    };
    [x, y, z]
}

/// Drawn height of the plate over a junction. On a slope it tilts with the roads.
pub fn plate_height(ground: &GroundGrid, j: &Junction, x: f32, y: f32) -> f32 {
    let (dx, dy) = (x - j.pos[0], y - j.pos[1]);
    let r = dx.hypot(dy);
    // Follow the roads out of the junction; between two of them blend by direction.
    let (mut rise, mut total) = (0.0f32, 0.0f32);
    for a in &j.arms {
        let w = ((dx * a.dir[0] + dy * a.dir[1]) / r.max(1e-3)).max(0.0).powi(6) * a.half_width;
        rise += w * a.grade * r;
        total += w;
    }
    // The floor keeps a single faint arm from claiming its whole grade: the plate eases off instead of folding.
    let z = j.z + rise / (total + 0.25 * junction_radius(j)).max(1e-3);
    z.max(above_ground(ground, x, y)) + PLATE_LIFT_M
}

pub fn junction_radius(j: &Junction) -> f32 {
    j.arms.iter().map(|a| a.half_width).fold(0.0, f32::max)
}

/// A tunnel near a tile, not clipped to it.
#[derive(Debug, Clone, PartialEq)]
pub struct Bore {
    pub line: Vec<[f32; 3]>,
    pub half: f32,
}

/// The walls stand this far outside the carriageway.
pub const TUNNEL_WALL_M: f32 = 0.8;
/// From this much ground above the roadway on, a tunnel has a roof and the terrain closes over it.
pub const TUNNEL_COVER_M: f32 = 5.2;
/// Cells per tile edge of the opening cut into the terrain.
const CUT_N: usize = TILE_SIZE_M as usize;

/// The terrain is left out where a tunnel runs through it, meter by meter so that the opening fits its walls.
fn cut_terrain(bores: &[Bore], ground: &GroundGrid) -> Vec<bool> {
    let mut cut = Vec::new();
    for b in bores {
        let (w, last) = (b.half + TUNNEL_WALL_M + 0.1, b.line.len().saturating_sub(2));
        for (i, s) in b.line.windows(2).enumerate() {
            let (p, q) = (s[0], s[1]);
            let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
            let len = dx.hypot(dy).max(1e-3);
            let range = |a: f32, b: f32| (a.min(b) - w).floor().max(0.0) as usize..(a.max(b) + w).ceil().clamp(0.0, SIZE) as usize;
            for r in range(p[1], q[1]) {
                for c in range(p[0], q[0]) {
                    let (x, y) = (c as f32 + 0.5, r as f32 + 0.5);
                    let along = ((x - p[0]) * dx + (y - p[1]) * dy) / len;
                    // Open at the mouths, but not into the road in front of them.
                    if (i == 0 && along < -1.0) || (i == last && along > len + 1.0) {
                        continue;
                    }
                    let (d, t) = point_segment([x, y], [p[0], p[1]], [q[0], q[1]]);
                    let over = ground.height(x, y) - (p[2] + (q[2] - p[2]) * t);
                    if d < w && over > -0.4 && over < TUNNEL_COVER_M + 0.1 {
                        cut.resize(CUT_N * CUT_N, false);
                        cut[r * CUT_N + c] = true;
                    }
                }
            }
        }
    }
    cut
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceKind {
    /// Carriageway lying on the terrain, including pavements and junction plates.
    Ground,
    Deck,
    Tunnel,
}

/// Drawn road surfaces of one tile in a uniform grid.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RoadSurface {
    tris: Vec<([[f32; 3]; 3], SurfaceKind)>,
    /// `items[start[c]..start[c + 1]]` are the triangles touching cell `c`.
    start: Vec<u32>,
    items: Vec<u32>,
    /// Per road: sections with a pavement on the right (index 0) and left side; empty without pavements.
    pub sidewalks: Vec<[Vec<bool>; 2]>,
    /// Square meters of terrain removed for tunnels, row-major; empty without tunnels.
    cut: Vec<bool>,
}

/// Uniform grid of `n × n` cells: `(start, items)` for objects given by their bounds.
pub(crate) fn bucket(bounds: impl Iterator<Item = [f32; 4]> + Clone, n: usize, cell_of: impl Fn(f32) -> usize) -> (Vec<u32>, Vec<u32>) {
    let mut start = vec![0u32; n * n + 1];
    let cells = |b: [f32; 4]| {
        let (x0, y0, x1, y1) = (cell_of(b[0]), cell_of(b[1]), cell_of(b[2]), cell_of(b[3]));
        (y0..=y1).flat_map(move |y| (x0..=x1).map(move |x| y * n + x))
    };
    for b in bounds.clone() {
        for c in cells(b) {
            start[c + 1] += 1;
        }
    }
    for c in 0..n * n {
        start[c + 1] += start[c];
    }
    let mut next = start.clone();
    let mut items = vec![0u32; start[n * n] as usize];
    for (i, b) in bounds.enumerate() {
        for c in cells(b) {
            items[next[c] as usize] = i as u32;
            next[c] += 1;
        }
    }
    (start, items)
}

fn cell_of(v: f32) -> usize {
    ((v / CELL_M).floor() as i32).clamp(0, CELLS as i32 - 1) as usize
}

impl RoadSurface {
    pub fn build(roads: &[RoadSegment], extra: &[TileRoad], junctions: &[Junction], ground: &GroundGrid, bores: &[Bore]) -> Self {
        let mut out = Self {
            sidewalks: vec![Default::default(); roads.len()],
            ..Self::default()
        };
        for (ri, (road, ex)) in roads.iter().zip(extra).enumerate() {
            let sec = sections(&ex.profile);
            let half = road.width_m * 0.5;
            let lift = road_lift(road.road_class, ri);
            let kind = match ex.structure {
                RoadStructure::Ground => SurfaceKind::Ground,
                RoadStructure::Bridge => SurfaceKind::Deck,
                RoadStructure::Tunnel => SurfaceKind::Tunnel,
            };
            let at = |i: usize, off: f32, up: f32| {
                let p = section_point(ground, ex.structure, &sec[i], off);
                [p[0], p[1], p[2] + lift + up]
            };
            for i in 0..sec.len().saturating_sub(1) {
                out.quad([at(i, -half, 0.0), at(i + 1, -half, 0.0), at(i + 1, half, 0.0), at(i, half, 0.0)], kind);
            }
            if ex.structure != RoadStructure::Ground || !matches!(road.road_class, RoadClass::Arterial | RoadClass::Secondary) || ex.is_link {
                continue;
            }
            for (k, side) in [-1.0f32, 1.0].into_iter().enumerate() {
                let walk: Vec<bool> = sec
                    .iter()
                    .map(|s| {
                        let (x, y) = (s.p[0] + s.n[0] * side * (half + 1.5), s.p[1] + s.n[1] * side * (half + 1.5));
                        ground.cover_at(x.clamp(0.0, SIZE), y.clamp(0.0, SIZE)).is_built_up() && !on_carriageway(roads, extra, Some(ri), x, y, 1.2)
                    })
                    .collect();
                let (a, b) = (half + 0.02, half + SIDEWALK_M);
                let (lo, hi) = if side > 0.0 { (a, b) } else { (-b, -a) };
                for i in 0..sec.len().saturating_sub(1) {
                    if walk[i] && walk[i + 1] {
                        out.quad([at(i, lo, KERB_M), at(i + 1, lo, KERB_M), at(i + 1, hi, KERB_M), at(i, hi, KERB_M)], kind);
                    }
                }
                out.sidewalks[ri][k] = walk;
            }
        }
        for j in junctions {
            let r = junction_radius(j) * 1.04;
            let at = |a: f32, r: f32| {
                let (x, y) = (j.pos[0] + a.cos() * r, j.pos[1] + a.sin() * r);
                [x, y, plate_height(ground, j, x, y)]
            };
            for k in 0..12u8 {
                let a = |k: u8| f32::from(k) / 12.0 * std::f32::consts::TAU;
                out.tris.push(([at(0.0, 0.0), at(a(k), r), at(a(k + 1), r)], SurfaceKind::Ground));
            }
        }
        out.cut = cut_terrain(bores, ground);
        let bounds = |t: &[[f32; 3]; 3]| {
            let f = |k: usize, m: fn(f32, f32) -> f32| m(m(t[0][k], t[1][k]), t[2][k]);
            [f(0, f32::min), f(1, f32::min), f(0, f32::max), f(1, f32::max)]
        };
        (out.start, out.items) = bucket(out.tris.iter().map(|t| bounds(&t.0)), CELLS, cell_of);
        out
    }

    fn quad(&mut self, q: [[f32; 3]; 4], kind: SurfaceKind) {
        self.tris.push(([q[0], q[1], q[2]], kind));
        self.tris.push(([q[0], q[2], q[3]], kind));
    }

    /// Calls `f` with every drawn road surface above or below a point. Roads of this tile that reach over its
    /// border answer for points up to a road width outside.
    pub fn visit(&self, x: f32, y: f32, mut f: impl FnMut(SurfaceKind, f32)) {
        if self.start.is_empty() {
            return;
        }
        let c = cell_of(y) * CELLS + cell_of(x);
        for i in &self.items[self.start[c] as usize..self.start[c + 1] as usize] {
            let (t, kind) = &self.tris[*i as usize];
            let (a, b, c) = (t[0], t[1], t[2]);
            let det = (b[1] - c[1]) * (a[0] - c[0]) + (c[0] - b[0]) * (a[1] - c[1]);
            if det.abs() < 1e-6 {
                continue;
            }
            let u = ((b[1] - c[1]) * (x - c[0]) + (c[0] - b[0]) * (y - c[1])) / det;
            let v = ((c[1] - a[1]) * (x - c[0]) + (a[0] - c[0]) * (y - c[1])) / det;
            let w = 1.0 - u - v;
            if u >= -1e-3 && v >= -1e-3 && w >= -1e-3 {
                f(*kind, u * a[2] + v * b[2] + w * c[2]);
            }
        }
    }

    /// True where the terrain is left out for a tunnel.
    pub fn is_cut(&self, x: f32, y: f32) -> bool {
        let c = |v: f32| (v.max(0.0) as usize).min(CUT_N - 1);
        self.cut.get(c(y) * CUT_N + c(x)).copied().unwrap_or(false)
    }

    /// True when [`is_cut`](Self::is_cut) holds anywhere in this tile.
    pub fn has_cut(&self) -> bool {
        !self.cut.is_empty()
    }
}

/// True within `margin` of a carriageway on the ground other than road `skip`.
pub fn on_carriageway(roads: &[RoadSegment], extra: &[TileRoad], skip: Option<usize>, x: f32, y: f32, margin: f32) -> bool {
    roads.iter().zip(extra).enumerate().any(|(k, (r, e))| {
        let reach = r.width_m * 0.5 + margin;
        Some(k) != skip
            && e.structure == RoadStructure::Ground
            && e.profile.windows(2).any(|w| {
                x > w[0][0].min(w[1][0]) - reach
                    && x < w[0][0].max(w[1][0]) + reach
                    && y > w[0][1].min(w[1][1]) - reach
                    && y < w[0][1].max(w[1][1]) + reach
                    && point_segment([x, y], [w[0][0], w[0][1]], [w[1][0], w[1][1]]).0 < reach
            })
    })
}

/// Height somebody stands on at a point. `ground` is the terrain, `own` the road surfaces of the tile holding
/// the point and `neighbours` those of adjacent tiles with the point in their coordinates.
///
/// With the current height `foot` the highest surface that can be stepped onto wins, so viaducts can be
/// driven on and walked under. Without it the topmost surface lying on the terrain is returned.
pub fn stand_height<'a>(ground: f32, own: &RoadSurface, p: [f32; 2], neighbours: impl IntoIterator<Item = (&'a RoadSurface, [f32; 2])>, foot: Option<f32>) -> f32 {
    let (near, far) = foot.map_or((f32::INFINITY, f32::INFINITY), |z| (z + ROAD_STEP_UP_M, z + STEP_UP_M));
    let (mut best, mut steady, mut lowest) = (f32::NEG_INFINITY, f32::NEG_INFINITY, f32::INFINITY);
    let (mut in_tunnel, mut on_road) = (false, false);
    let mut take = |kind: SurfaceKind, z: f32| {
        in_tunnel |= kind == SurfaceKind::Tunnel;
        if foot.is_none() && kind != SurfaceKind::Ground {
            return;
        }
        lowest = lowest.min(z);
        on_road |= foot.is_some_and(|f| (z - f).abs() <= ON_ROAD_M);
        if z <= far {
            best = best.max(z);
        }
        if z <= near {
            steady = steady.max(z);
        }
    };
    own.visit(p[0], p[1], &mut take);
    for (s, q) in neighbours {
        s.visit(q[0], q[1], &mut take);
    }
    // Inside a ramp cut there is no terrain above the roadway.
    if !(foot.is_some() && in_tunnel && own.is_cut(p[0], p[1])) {
        lowest = lowest.min(ground);
        if ground <= far {
            best = best.max(ground);
            // Never below the terrain, not even on a road.
            steady = steady.max(ground);
        }
    }
    if on_road {
        steady
    } else if best.is_finite() {
        best
    } else {
        lowest
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_chunk::{tests::sample_city_chunk, MapChunk};
    use crate::world_tile::{build_world_tile, WorldTile};

    /// The sample city on a slope that is steep across and along its roads.
    fn hilly() -> Vec<WorldTile> {
        let mut raw = sample_city_chunk();
        let res = raw.terrain.resolution as usize;
        // Heights are stored as differences along the rows.
        let h = |c: usize, r: usize| 100 + (c as i32 * 13 % 21) + (r as i32 * 11 % 27) + ((c * r) as i32 % 9);
        let mut flat = Vec::with_capacity(res * res);
        for r in 0..res {
            for c in 0..res {
                flat.push(h(c, r));
            }
        }
        let mut last = 0;
        raw.terrain.heights_dm = flat
            .iter()
            .map(|v| {
                let d = v - last;
                last = *v;
                d
            })
            .collect();
        let chunk = MapChunk::decode(&raw);
        (80..84).flat_map(|y| (40..44).map(move |x| [x, y])).map(|t| build_world_tile(t, None, Some(&chunk))).collect()
    }

    /// Two decks that overlap: whoever drives on one stays on it.
    #[test]
    fn driving_does_not_hop_onto_the_edge_of_a_higher_road() {
        let flat = |z: f32, y: f32| {
            let mut s = RoadSurface::default();
            s.quad([[0.0, y, z], [100.0, y, z], [100.0, y + 10.0, z], [0.0, y + 10.0, z]], SurfaceKind::Deck);
            (s.start, s.items) = bucket(s.tris.iter().map(|_| [0.0, y, 100.0, y + 10.0]), CELLS, cell_of);
            s
        };
        let (low, high) = (flat(20.0, 40.0), flat(21.2, 45.0));
        let at = |foot: f32| stand_height(5.0, &low, [50.0, 47.0], [(&high, [50.0, 47.0])], Some(foot));
        assert!((at(20.05) - 20.0).abs() < 1e-3);
        assert!((at(21.2) - 21.2).abs() < 1e-3);
        // Coming from neither of them, the higher one within reach still wins.
        assert!((at(20.6) - 21.2).abs() < 1e-3);
    }

    #[test]
    fn standing_on_a_road_is_never_below_the_terrain_or_the_drawn_road() {
        let mut checked = 0;
        for t in hilly() {
            for (ri, (road, ex)) in t.tile.roads.iter().zip(&t.detail.roads).enumerate() {
                let sec = sections(&ex.profile);
                let half = road.width_m * 0.5;
                for w in sec.windows(2) {
                    for k in 0..=6 {
                        for side in [-0.95f32, -0.5, 0.0, 0.5, 0.95] {
                            let f = k as f32 / 6.0;
                            let q = [0, 1].map(|i| section_point(&t.detail.ground, ex.structure, &w[i], side * half));
                            let p = [q[0][0] + (q[1][0] - q[0][0]) * f, q[0][1] + (q[1][1] - q[0][1]) * f];
                            if !(0.0..SIZE).contains(&p[0]) || !(0.0..SIZE).contains(&p[1]) {
                                continue;
                            }
                            // Anybody already on the road, a little too low after a climb.
                            let line = q[0][2] + (q[1][2] - q[0][2]) * f;
                            let foot = t.surface_height(p[0], p[1], Some(line - 0.5));
                            if ex.structure == RoadStructure::Ground {
                                assert!(foot >= t.detail.ground.height(p[0], p[1]) - 1e-3);
                                assert!(t.surface_height(p[0], p[1], None) >= foot - 1e-3);
                            }
                            let mut drawn = f32::NEG_INFINITY;
                            t.surface.visit(p[0], p[1], |_, z| {
                                if (z - line).abs() < 1.0 {
                                    drawn = drawn.max(z);
                                }
                            });
                            assert!(drawn.is_finite(), "road {ri} is not drawn at {p:?}");
                            assert!(foot >= drawn - 1e-3, "{foot} is below the road at {drawn}");
                            checked += 1;
                        }
                    }
                }
            }
        }
        assert!(checked > 2_000, "{checked}");
    }

    #[test]
    fn roads_beside_water_stay_above_the_river_bed() {
        let mut raw = sample_city_chunk();
        // A road along the bank, where the terrain is shaped into a river bed.
        raw.roads[1].p = vec![300, 1280, 0, 3000];
        let chunk = MapChunk::decode(&raw);
        let t = build_world_tile([40, 81], None, Some(&chunk));
        let mut sunk = 0;
        for i in 1..150 {
            let (x, y) = (30.0, i as f32);
            let ground = t.detail.ground.height(x, y);
            sunk += u32::from(ground < 9.0);
            assert!((t.surface_height(x, y, Some(10.0)) - 10.0).abs() < 0.2);
        }
        assert!(sunk > 50, "the test road does not cross a depression");
    }

    #[test]
    fn decks_reach_over_the_tile_border() {
        let mut raw = sample_city_chunk();
        // A viaduct whose centerline runs 3 m north of the border between tiles (41, 80) and (41, 81).
        raw.roads[2].p = vec![0, 2590, 5000, 0, 5240, 0];
        let chunk = MapChunk::decode(&raw);
        let [south, north] = [80, 81].map(|y| build_world_tile([41, y], None, Some(&chunk)));
        let p = [100.0, 253.0];
        let ground = south.detail.ground.height(p[0], p[1]);
        assert!(south.surface_height(p[0], p[1], Some(18.5)) < 12.0);
        let z = stand_height(ground, &south.surface, p, [(&north.surface, [p[0], p[1] - SIZE])], Some(18.5));
        assert!((z - 18.7).abs() < 0.4, "{z}");
        // Walking underneath is still possible.
        let z = stand_height(ground, &south.surface, p, [(&north.surface, [p[0], p[1] - SIZE])], Some(ground));
        assert!(z < 12.0);
    }

    #[test]
    fn a_ramp_is_climbed_instead_of_driven_under() {
        let mut raw = sample_city_chunk();
        raw.roads[2].p = vec![100, 2000, 1200, 0, 3000, 0];
        raw.roads[2].z = vec![100, 180, 180];
        let chunk = MapChunk::decode(&raw);
        let t = build_world_tile([40, 80], None, Some(&chunk));
        let mut foot = 10.0;
        for i in 11..240 {
            foot = t.surface_height(i as f32, 200.0, Some(foot));
        }
        assert!((foot - 18.0).abs() < 0.3, "{foot}");
    }
}
