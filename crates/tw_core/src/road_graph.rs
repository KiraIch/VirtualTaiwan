//! Directed road graph, lanes, traffic signal phases, scooter waiting boxes, and geometry checks.
//!
//! Pure headless implementation with zero rendering, windowing, or audio dependencies.

use std::collections::HashMap;

use crate::contracts::{BuildingUsage, RoadClass, TerrainData, TileV1, TILE_SIZE_M};
use crate::world_tile::{TileDetail, WorldTile};

/// Quantized endpoint snapping resolution (0.5 m grid cell).
const SNAP_SCALE: f64 = 2.0;

/// Directed road graph node in world meters `[east_m, north_m]`.
#[derive(Debug, Clone, PartialEq)]
pub struct RoadNode {
    pub id: usize,
    pub position: [f64; 2],
    pub has_traffic_signal: bool,
    pub signal_cycle_s: f32,
    /// Position in the green wave, see [`crate::signals`].
    pub signal_group: u8,
    pub has_scooter_two_stage_box: bool,
}

/// Directed road graph edge representing one direction of travel along a road segment.
#[derive(Debug, Clone, PartialEq)]
pub struct RoadEdge {
    pub id: usize,
    pub road_id: String,
    pub name: String,
    pub road_class: RoadClass,
    pub from: usize,
    pub to: usize,
    pub length_m: f64,
    pub lanes: u32,
    pub speed_limit_kph: f32,
    pub width_m: f32,
    pub has_bus_lane: bool,
    pub has_scooter_waiting_box: bool,
    pub oneway: bool,
    /// Surface height at both ends (0 when built from bare contract tiles).
    pub z: [f32; 2],
    /// The roadway has its own elevation (bridge, tunnel, ramp) instead of lying on the ground.
    pub graded: bool,
}

/// Four-phase traffic signal state at an intersection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalPhaseState {
    GreenNs,
    YellowNs,
    GreenEw,
    YellowEw,
}

/// Stitched multi-tile directed road network.
#[derive(Debug, Clone, Default)]
pub struct RoadGraph {
    pub nodes: Vec<RoadNode>,
    pub edges: Vec<RoadEdge>,
    pub outgoing: Vec<Vec<usize>>,
    node_lookup: HashMap<(i64, i64, i64, u8), usize>,
}

impl RoadGraph {
    /// For every edge the edge of `new` between the same two places, if there still is one.
    pub fn matching_edges(&self, new: &RoadGraph) -> Vec<Option<usize>> {
        let key = |g: &RoadGraph, e: &RoadEdge| {
            let q = |n: usize| {
                let p = g.nodes[n].position;
                ((p[0] * 2.0).round() as i64, (p[1] * 2.0).round() as i64)
            };
            (q(e.from), q(e.to))
        };
        let lookup: HashMap<_, usize> = new.edges.iter().map(|e| (key(new, e), e.id)).collect();
        self.edges.iter().map(|e| lookup.get(&key(self, e)).copied()).collect()
    }

    /// Build a stitched directed road graph across all provided tiles.
    ///
    /// Endpoints within 0.5 m across adjacent tile boundaries snap into shared nodes.
    pub fn from_tiles(tiles: &[TileV1]) -> Self {
        let mut graph = Self::default();
        for tile in tiles {
            graph.add_tile(tile, None);
        }
        graph
    }

    /// Drivable network of streamed tiles including deck elevations. Foot and cycle paths are left out.
    pub fn from_world_tiles<'a>(tiles: impl IntoIterator<Item = &'a WorldTile>) -> Self {
        let mut graph = Self::default();
        for t in tiles {
            graph.add_tile(&t.tile, Some(&t.detail));
        }
        graph
    }

    fn add_tile(&mut self, tile: &TileV1, detail: Option<&TileDetail>) {
        let ox = f64::from(tile.tile_id[0]) * TILE_SIZE_M;
        let oy = f64::from(tile.tile_id[1]) * TILE_SIZE_M;

        for (ri, road) in tile.roads.iter().enumerate() {
            let extra = detail.map(|d| &d.roads[ri]);
            if road.centerline.len() < 2
                || (extra.is_some() && matches!(road.road_class, RoadClass::Footway | RoadClass::Cycleway))
            {
                continue;
            }
            // The densified profile contains every centerline vertex in order.
            let mut cursor = 0usize;
            let mut height_at = |p: [f64; 2]| -> f32 {
                let Some(ex) = extra else { return 0.0 };
                while cursor + 1 < ex.profile.len() {
                    let q = ex.profile[cursor];
                    if (f64::from(q[0]) - p[0]).abs() + (f64::from(q[1]) - p[1]).abs() < 0.02 {
                        break;
                    }
                    cursor += 1;
                }
                ex.profile[cursor][2]
            };
            let is_link = extra.is_some_and(|e| e.is_link);
            let grade_tag: u8 = if extra.is_some() && road.road_class == RoadClass::Motorway && !is_link {
                1
            } else {
                0
            };
            let mut z0 = height_at(road.centerline[0]);
            for seg in road.centerline.windows(2) {
                let z1 = height_at(seg[1]);
                let z = [std::mem::replace(&mut z0, z1), z1];
                let p0 = [ox + seg[0][0], oy + seg[0][1]];
                let p1 = [ox + seg[1][0], oy + seg[1][1]];
                let zb0 = if extra.is_some() { (z[0] / 3.5).round() as i64 } else { 0 };
                let zb1 = if extra.is_some() { (z[1] / 3.5).round() as i64 } else { 0 };
                let u = self.get_or_insert_node_graded(p0, zb0, grade_tag, is_link);
                let v = self.get_or_insert_node_graded(p1, zb1, grade_tag, is_link);
                if u == v {
                    continue;
                }
                let length_m = ((p1[0] - p0[0]).powi(2) + (p1[1] - p0[1]).powi(2)).sqrt();
                let edge = RoadEdge {
                    id: 0,
                    road_id: road.id.clone(),
                    name: road.name.clone(),
                    road_class: road.road_class,
                    from: u,
                    to: v,
                    length_m,
                    lanes: road.lanes_forward.max(1),
                    speed_limit_kph: road.speed_limit_kph,
                    width_m: road.width_m,
                    has_bus_lane: road.has_bus_lane,
                    has_scooter_waiting_box: road.has_scooter_waiting_box,
                    oneway: road.oneway,
                    z,
                    graded: extra.is_some_and(|e| e.graded),
                };
                if !road.oneway && road.lanes_backward > 0 {
                    let back = RoadEdge {
                        road_id: format!("{}_rev", road.id),
                        from: v,
                        to: u,
                        lanes: road.lanes_backward,
                        z: [z[1], z[0]],
                        ..edge.clone()
                    };
                    if road.lanes_forward > 0 {
                        self.add_edge(edge);
                    }
                    self.add_edge(back);
                } else if road.lanes_forward > 0 || road.oneway {
                    self.add_edge(edge);
                }
            }
        }

        for isec in &tile.intersections {
            let pos = [ox + isec.position[0], oy + isec.position[1]];
            let z_isec = detail
                .and_then(|d| {
                    d.junctions
                        .iter()
                        .find(|j| (f64::from(j.pos[0]) - isec.position[0]).abs() + (f64::from(j.pos[1]) - isec.position[1]).abs() < 1.0)
                        .map(|j| j.z)
                })
                .unwrap_or(0.0);
            let zb = if detail.is_some() { (z_isec / 3.5).round() as i64 } else { 0 };
            let nid = self.get_or_insert_node_graded(pos, zb, 0, false);
            let node = &mut self.nodes[nid];
            node.has_traffic_signal |= isec.has_traffic_signal;
            if isec.has_traffic_signal {
                // From the junction itself, exactly like the lamps: nodes snap to a grid.
                node.signal_group = crate::signals::offset_group(pos);
            }
            node.signal_cycle_s = node.signal_cycle_s.max(isec.signal_cycle_s);
            node.has_scooter_two_stage_box |= isec.has_scooter_two_stage_box;
        }
    }

    fn snap_key(pos: [f64; 2], z_bucket: i64, grade_tag: u8) -> (i64, i64, i64, u8) {
        (
            (pos[0] * SNAP_SCALE).round() as i64,
            (pos[1] * SNAP_SCALE).round() as i64,
            z_bucket,
            grade_tag,
        )
    }

    fn get_or_insert_node_graded(&mut self, pos: [f64; 2], z_bucket: i64, grade_tag: u8, is_link: bool) -> usize {
        // Ramps (`is_link`) bridge motorways (grade 1) and surface streets (grade 0).
        if is_link {
            for tag in [1u8, 0u8] {
                if let Some(&id) = self.node_lookup.get(&Self::snap_key(pos, z_bucket, tag)) {
                    return id;
                }
            }
        }
        let key = Self::snap_key(pos, z_bucket, grade_tag);
        if let Some(&id) = self.node_lookup.get(&key) {
            return id;
        }
        let id = self.nodes.len();
        self.nodes.push(RoadNode {
            id,
            position: pos,
            has_traffic_signal: false,
            signal_cycle_s: 0.0,
            signal_group: 0,
            has_scooter_two_stage_box: false,
        });
        self.outgoing.push(Vec::new());
        self.node_lookup.insert(key, id);
        id
    }

    fn add_edge(&mut self, mut edge: RoadEdge) {
        let from = edge.from;
        let eid = self.edges.len();
        edge.id = eid;
        self.edges.push(edge);
        self.outgoing[from].push(eid);
    }

    /// Compute largest strongly connected component ratio using iterative Tarjan's algorithm.
    ///
    /// Returns a value in `0.0..=1.0` (`1.0` means every node can reach every other node).
    pub fn connectivity_ratio(&self) -> f64 {
        let n = self.nodes.len();
        if n == 0 {
            return 1.0;
        }

        let mut index = 0usize;
        let mut indices: Vec<Option<usize>> = vec![None; n];
        let mut lowlink = vec![0usize; n];
        let mut on_stack = vec![false; n];
        let mut scc_stack: Vec<usize> = Vec::with_capacity(n);
        let mut call_stack: Vec<(usize, usize)> = Vec::new();
        let mut largest_scc = 0usize;

        for start in 0..n {
            if indices[start].is_some() {
                continue;
            }
            indices[start] = Some(index);
            lowlink[start] = index;
            index += 1;
            scc_stack.push(start);
            on_stack[start] = true;
            call_stack.push((start, 0));

            while let Some((v, next_idx)) = call_stack.pop() {
                if next_idx < self.outgoing[v].len() {
                    let eid = self.outgoing[v][next_idx];
                    let w = self.edges[eid].to;
                    call_stack.push((v, next_idx + 1));
                    if indices[w].is_none() {
                        indices[w] = Some(index);
                        lowlink[w] = index;
                        index += 1;
                        scc_stack.push(w);
                        on_stack[w] = true;
                        call_stack.push((w, 0));
                    } else if on_stack[w] {
                        if let Some(wi) = indices[w] {
                            lowlink[v] = lowlink[v].min(wi);
                        }
                    }
                } else {
                    if lowlink[v] == indices[v].unwrap_or(0) {
                        let mut size = 0usize;
                        while let Some(w) = scc_stack.pop() {
                            on_stack[w] = false;
                            size += 1;
                            if w == v {
                                break;
                            }
                        }
                        largest_scc = largest_scc.max(size);
                    }
                    if let Some(&(parent, _)) = call_stack.last() {
                        lowlink[parent] = lowlink[parent].min(lowlink[v]);
                    }
                }
            }
        }

        largest_scc as f64 / n as f64
    }

    /// Evaluate the four-phase traffic signal state at simulation time `time_s`.
    pub fn signal_phase_at(cycle_s: f32, time_s: f64) -> SignalPhaseState {
        if !cycle_s.is_finite() || cycle_s <= 0.0 {
            return SignalPhaseState::GreenNs;
        }
        let c = f64::from(cycle_s);
        let t = time_s.rem_euclid(c);
        let half = c * 0.5;
        let yellow = (c * 0.06).clamp(2.5, 4.0);
        if t < half - yellow {
            SignalPhaseState::GreenNs
        } else if t < half {
            SignalPhaseState::YellowNs
        } else if t < c - yellow {
            SignalPhaseState::GreenEw
        } else {
            SignalPhaseState::YellowEw
        }
    }

    /// Return the name of the road edge closest to world coordinates `[east_m, north_m]`.
    pub fn nearest_road_name(&self, east_m: f64, north_m: f64) -> Option<&str> {
        let mut best_d2 = f64::INFINITY;
        let mut best_name: Option<&str> = None;
        for edge in &self.edges {
            let a = self.nodes[edge.from].position;
            let b = self.nodes[edge.to].position;
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let len2 = dx * dx + dy * dy;
            let t = if len2 > 1e-9 {
                (((east_m - a[0]) * dx + (north_m - a[1]) * dy) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let px = a[0] + t * dx;
            let py = a[1] + t * dy;
            let d2 = (east_m - px).powi(2) + (north_m - py).powi(2);
            if d2 < best_d2 {
                best_d2 = d2;
                best_name = Some(edge.name.as_str());
            }
        }
        best_name
    }
}

/// Signed area of a 2D polygon (positive for counter-clockwise winding).
pub fn polygon_signed_area(pts: &[[f64; 2]]) -> f64 {
    if pts.len() < 3 {
        return 0.0;
    }
    let mut area2 = 0.0;
    for i in 0..pts.len() {
        let j = (i + 1) % pts.len();
        area2 += pts[i][0] * pts[j][1] - pts[j][0] * pts[i][1];
    }
    area2 * 0.5
}

fn cross(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn on_segment(a: [f64; 2], b: [f64; 2], p: [f64; 2]) -> bool {
    const EPS: f64 = 1e-9;
    p[0] >= a[0].min(b[0]) - EPS
        && p[0] <= a[0].max(b[0]) + EPS
        && p[1] >= a[1].min(b[1]) - EPS
        && p[1] <= a[1].max(b[1]) + EPS
}

fn segments_intersect(p1: [f64; 2], p2: [f64; 2], p3: [f64; 2], p4: [f64; 2]) -> bool {
    const EPS: f64 = 1e-9;
    let d1 = cross(p3, p4, p1);
    let d2 = cross(p3, p4, p2);
    let d3 = cross(p1, p2, p3);
    let d4 = cross(p1, p2, p4);

    if ((d1 > EPS && d2 < -EPS) || (d1 < -EPS && d2 > EPS))
        && ((d3 > EPS && d4 < -EPS) || (d3 < -EPS && d4 > EPS))
    {
        return true;
    }
    if d1.abs() <= EPS && on_segment(p3, p4, p1) {
        return true;
    }
    if d2.abs() <= EPS && on_segment(p3, p4, p2) {
        return true;
    }
    if d3.abs() <= EPS && on_segment(p1, p2, p3) {
        return true;
    }
    if d4.abs() <= EPS && on_segment(p1, p2, p4) {
        return true;
    }
    false
}

/// Returns `true` iff `pts` forms a non-degenerate simple polygon (zero self-intersections).
pub fn polygon_is_simple(pts: &[[f64; 2]]) -> bool {
    let n = pts.len();
    if n < 3 {
        return false;
    }
    if pts.iter().any(|p| !p[0].is_finite() || !p[1].is_finite()) {
        return false;
    }
    if polygon_signed_area(pts).abs() <= 1e-4 {
        return false;
    }
    for i in 0..n {
        let i2 = (i + 1) % n;
        for j in (i + 1)..n {
            let j2 = (j + 1) % n;
            if i == j || i2 == j || j2 == i {
                continue;
            }
            if segments_intersect(pts[i], pts[i2], pts[j], pts[j2]) {
                return false;
            }
        }
    }
    true
}

/// Exact even-odd ray-casting point-in-polygon check in 2D `[east_m, north_m]` space.
pub fn point_in_polygon(pt: [f64; 2], poly: &[[f64; 2]]) -> bool {
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let xi = poly[i][0];
        let yi = poly[i][1];
        let xj = poly[j][0];
        let yj = poly[j][1];
        let intersects = ((yi > pt[1]) != (yj > pt[1]))
            && (pt[0] < (xj - xi) * (pt[1] - yi) / (yj - yi + f64::EPSILON) + xi);
        if intersects {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Metadata returned when querying which building footprint encloses a world coordinate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildingHit {
    pub osm_id: u64,
    pub name: Option<String>,
    pub usage: BuildingUsage,
    pub floors: u32,
    pub enterable: bool,
}

/// Find the building footprint enclosing world coordinates `[east_m, north_m]`.
pub fn find_building_at(tiles: &[TileV1], east_m: f64, north_m: f64) -> Option<BuildingHit> {
    let tx = (east_m / TILE_SIZE_M).floor() as i32;
    let ty = (north_m / TILE_SIZE_M).floor() as i32;
    for tile in tiles {
        if tile.tile_id != [tx, ty] {
            continue;
        }
        let lx = east_m - f64::from(tx) * TILE_SIZE_M;
        let ly = north_m - f64::from(ty) * TILE_SIZE_M;
        for b in &tile.buildings {
            if point_in_polygon([lx, ly], &b.footprint) {
                return Some(BuildingHit {
                    osm_id: b.osm_id,
                    name: b.name.clone(),
                    usage: b.usage,
                    floors: b.floors,
                    enterable: b.enterable,
                });
            }
        }
    }
    None
}

/// Returns `true` iff terrain height samples are finite, complete, and within declared bounds.
pub fn terrain_is_valid(terrain: &TerrainData) -> bool {
    if terrain.resolution < 2 {
        return false;
    }
    let expected = match (terrain.resolution as usize).checked_mul(terrain.resolution as usize) {
        Some(v) => v,
        None => return false,
    };
    if terrain.heights_m.len() != expected {
        return false;
    }
    if !terrain.min_elevation_m.is_finite()
        || !terrain.max_elevation_m.is_finite()
        || terrain.min_elevation_m > terrain.max_elevation_m
    {
        return false;
    }
    terrain.heights_m.iter().copied().all(|h| {
        h.is_finite() && h >= terrain.min_elevation_m - 1e-4 && h <= terrain.max_elevation_m + 1e-4
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::{compute_building_seed, TransitV1};
    use std::path::PathBuf;

    #[test]
    fn polygon_simplicity_checks_convex_concave_and_bowtie() {
        let rect = [[0.0, 0.0], [10.0, 0.0], [10.0, 8.0], [0.0, 8.0]];
        assert!(polygon_is_simple(&rect));

        let l_shape = [
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 4.0],
            [4.0, 4.0],
            [4.0, 10.0],
            [0.0, 10.0],
        ];
        assert!(polygon_is_simple(&l_shape));

        let bowtie = [[0.0, 0.0], [10.0, 10.0], [10.0, 0.0], [0.0, 10.0]];
        assert!(!polygon_is_simple(&bowtie));

        let collinear = [[0.0, 0.0], [5.0, 0.0], [10.0, 0.0]];
        assert!(!polygon_is_simple(&collinear));
    }

    #[test]
    fn point_in_polygon_handles_rect_and_l_shape_cutout() {
        let l_shape = [
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 4.0],
            [4.0, 4.0],
            [4.0, 10.0],
            [0.0, 10.0],
        ];
        assert!(point_in_polygon([2.0, 2.0], &l_shape));
        assert!(point_in_polygon([2.0, 8.0], &l_shape));
        assert!(!point_in_polygon([8.0, 8.0], &l_shape), "concave notch must be outside");
        assert!(!point_in_polygon([-1.0, 5.0], &l_shape));
    }

    #[test]
    fn connectivity_ratio_detects_disconnected_components() {
        use crate::contracts::{RoadClass, RoadSegment, TerrainData, SCHEMA_VERSION_V1};
        let tile = TileV1 {
            schema_version: SCHEMA_VERSION_V1.to_string(),
            tile_id: [0, 0],
            origin_lat: 25.01,
            origin_lon: 121.53,
            tile_size_m: TILE_SIZE_M,
            terrain: TerrainData {
                resolution: 2,
                heights_m: vec![9.0; 4],
                min_elevation_m: 9.0,
                max_elevation_m: 9.0,
                heightmap_file: None,
            },
            roads: vec![
                RoadSegment {
                    id: "a".to_string(),
                    name: "路段A".to_string(),
                    road_class: RoadClass::Residential,
                    oneway: false,
                    lanes_forward: 1,
                    lanes_backward: 1,
                    speed_limit_kph: 30.0,
                    has_bus_lane: false,
                    has_scooter_waiting_box: false,
                    width_m: 8.0,
                    centerline: vec![[0.0, 0.0], [50.0, 0.0]],
                },
                RoadSegment {
                    id: "b".to_string(),
                    name: "孤島路段".to_string(),
                    road_class: RoadClass::Residential,
                    oneway: false,
                    lanes_forward: 1,
                    lanes_backward: 1,
                    speed_limit_kph: 30.0,
                    has_bus_lane: false,
                    has_scooter_waiting_box: false,
                    width_m: 8.0,
                    centerline: vec![[200.0, 200.0], [250.0, 200.0]],
                },
            ],
            intersections: vec![],
            buildings: vec![],
            props: vec![],
        };
        let graph = RoadGraph::from_tiles(&[tile]);
        assert!((graph.connectivity_ratio() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn signal_phase_cycles_through_all_four_states() {
        assert_eq!(RoadGraph::signal_phase_at(100.0, 10.0), SignalPhaseState::GreenNs);
        assert_eq!(RoadGraph::signal_phase_at(100.0, 48.0), SignalPhaseState::YellowNs);
        assert_eq!(RoadGraph::signal_phase_at(100.0, 70.0), SignalPhaseState::GreenEw);
        assert_eq!(RoadGraph::signal_phase_at(100.0, 98.0), SignalPhaseState::YellowEw);
    }

    #[test]
    fn baked_gongguan_tiles_meet_phase_1a_gates() {
        let baked_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("assets")
            .join("baked_tiles");

        let mut tiles: Vec<TileV1> = Vec::new();
        for entry in std::fs::read_dir(&baked_dir).expect("assets/baked_tiles must exist") {
            let path = entry.unwrap().path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with("tile_") && name.ends_with(".json") {
                let raw = std::fs::read_to_string(&path).unwrap();
                let tile: TileV1 = serde_json::from_str(&raw)
                    .unwrap_or_else(|e| panic!("failed to parse {name}: {e}"));
                tile.validate()
                    .unwrap_or_else(|e| panic!("tile {name} failed validation: {e}"));
                assert!(terrain_is_valid(&tile.terrain), "tile {name} terrain invalid");
                tiles.push(tile);
            }
        }

        assert_eq!(tiles.len(), 100, "expected 10x10 = 100 South Taipei tiles");

        let transit_raw = std::fs::read_to_string(baked_dir.join("transit.json"))
            .expect("transit.json must exist");
        let transit: TransitV1 = serde_json::from_str(&transit_raw).unwrap();
        transit.validate().expect("transit.json must validate");
        assert!(transit.bus_routes.len() >= 3);
        assert!(!transit.mrt_lines.is_empty());
        assert!(!transit.youbike_stations.is_empty());

        let mut total_buildings = 0usize;
        let mut enterable_buildings = 0usize;
        for tile in &tiles {
            for b in &tile.buildings {
                total_buildings += 1;
                if b.enterable {
                    enterable_buildings += 1;
                }
                assert!(
                    polygon_is_simple(&b.footprint),
                    "building {} in tile {:?} has self-intersecting footprint",
                    b.osm_id,
                    tile.tile_id
                );
                let expected_seed =
                    compute_building_seed(b.osm_id, b.centroid_lat, b.centroid_lon);
                assert_eq!(
                    b.seed, expected_seed,
                    "building {} seed mismatch between Python baker and Rust core",
                    b.osm_id
                );
            }
        }

        assert!(
            total_buildings >= 350,
            "expected >= 350 buildings across 10x10 world, found {total_buildings}"
        );
        let enterable_ratio = enterable_buildings as f64 / total_buildings as f64;
        assert!(
            enterable_ratio >= 0.80,
            "expected >= 80% enterable buildings, got {:.1}%",
            enterable_ratio * 100.0
        );

        let graph = RoadGraph::from_tiles(&tiles);
        let ratio = graph.connectivity_ratio();
        assert!(
            ratio > 0.98,
            "road graph connectivity must be > 98%, got {:.2}% ({} nodes, {} edges)",
            ratio * 100.0,
            graph.nodes.len(),
            graph.edges.len()
        );

        let name_mrt = graph.nearest_road_name(640.0, 1152.0).unwrap();
        assert!(
            name_mrt == "羅斯福路四段" || name_mrt == "舟山路／公館廣場",
            "unexpected street near Gongguan MRT: {name_mrt}"
        );
        let name_palm = graph.nearest_road_name(896.0, 1664.0).unwrap();
        assert!(
            name_palm == "台大椰林大道" || name_palm == "新生南路三段",
            "unexpected street near NTU Royal Palm Blvd: {name_palm}"
        );

        // Inside Gongguan MRT building footprint in tile (2, 4) NE quadrant
        let hit = find_building_at(&tiles, 512.0 + 185.0, 1024.0 + 185.0)
            .expect("should detect building inside NE quadrant of tile (2, 4)");
        assert_eq!(hit.usage, BuildingUsage::TransitStation);
        assert!(find_building_at(&tiles, 640.0, 1152.0).is_none(), "road center must not hit a building");
    }
}
