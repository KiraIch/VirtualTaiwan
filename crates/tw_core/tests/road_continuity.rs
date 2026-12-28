//! Drives over the joints of the baked road network: every place where two pieces of road meet, inside a tile
//! and across tile borders, must be a continuous surface.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use tw_core::contracts::{RoadClass, TILE_SIZE_M};
use tw_core::map_chunk::{ChunkLevel, MapChunk, MapChunkV1, MapIndexV1, MapView};
use tw_core::road_surface::stand_height;
use tw_core::world_region::{latlon_to_world_region, tile_at, world_region_to_latlon};
use tw_core::world_tile::{build_tile_in, RoadStructure, WorldTile, GROUND_RES};

const SIZE: f32 = TILE_SIZE_M as f32;
/// A step in the roadway that a wheel notices.
const STEP_M: f32 = 0.35;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets")
}

fn read(path: &str) -> Vec<u8> {
    std::fs::read(root().join(path)).unwrap_or_else(|e| panic!("assets/{path}: {e}"))
}

struct Patch {
    tiles: HashMap<[i32; 2], WorldTile>,
}

impl Patch {
    /// The tiles within `radius` of a place.
    fn load(index: &MapIndexV1, lat: f64, lon: f64, radius: i32) -> Self {
        let [e, n] = latlon_to_world_region(lat, lon);
        let c = tile_at(e, n);
        let mut chunks: HashMap<(ChunkLevel, [i32; 2]), Option<MapChunk>> = HashMap::new();
        let mut tiles = HashMap::new();
        for y in c[1] - radius..=c[1] + radius {
            for x in c[0] - radius..=c[0] + radius {
                let ids: Vec<_> = [ChunkLevel::Region, ChunkLevel::City].into_iter().flat_map(|l| MapView::needs(l, [x, y]).map(move |id| (l, id))).collect();
                for &(level, id) in &ids {
                    let listed = if level == ChunkLevel::Region { &index.region } else { &index.city };
                    chunks.entry((level, id)).or_insert_with(|| {
                        listed.contains(&id).then(|| MapChunk::decode(&MapChunkV1::from_json_slice(&read(&level.asset_path(id))).expect("chunk")))
                    });
                }
                tiles.insert([x, y], build_tile_in([x, y], &MapView::new(ids.iter().filter_map(|id| chunks[id].as_ref()))));
            }
        }
        Self { tiles }
    }

    /// Same rule as `WorldTileStore::surface` of the client. `p` may lie outside tile `tid`.
    fn stand(&self, tid: [i32; 2], p: [f32; 2], foot: f32) -> Option<f32> {
        let d = p.map(|v| (v / SIZE).floor());
        let t = [tid[0] + d[0] as i32, tid[1] + d[1] as i32];
        let q = [p[0] - d[0] * SIZE, p[1] - d[1] * SIZE];
        let own = self.tiles.get(&t)?;
        let near = (-1..=1).flat_map(|x| (-1..=1).map(move |y| [x, y])).filter(|d| *d != [0, 0]).filter_map(|d| {
            let n = self.tiles.get(&[t[0] + d[0], t[1] + d[1]])?;
            Some((&n.surface, [q[0] - d[0] as f32 * SIZE, q[1] - d[1] as f32 * SIZE]))
        });
        Some(stand_height(own.detail.ground.height(q[0], q[1]), &own.surface, q, near, Some(foot)))
    }
}

/// One end of a road piece at a joint.
#[derive(Clone)]
struct Arm {
    tid: [i32; 2],
    road: usize,
    z: f32,
    structure: RoadStructure,
    class: RoadClass,
    width: f32,
    /// Direction away from the joint.
    dir: [f32; 2],
    /// Profile index of the joint.
    at: usize,
}

#[derive(Default, Debug)]
struct Report {
    joints: usize,
    /// Joints whose arms end at different heights, by structures and place (inside a tile or on its border).
    steps: BTreeMap<String, usize>,
    worst: Vec<(f32, String)>,
    drives: usize,
    /// Drives across a joint with a jump or a fall.
    broken: BTreeMap<String, usize>,
    broken_at: Vec<(f32, String)>,
    /// Points along single roads, and those where the ride jumps.
    ride: usize,
    jumps: BTreeMap<String, usize>,
    /// Points inside tunnels, and those with visible terrain across the bore.
    bore: usize,
    blocked: usize,
    /// Terrain samples on tile borders, and those that differ next door.
    seam: usize,
    seam_open: usize,
    seams: Vec<(f32, String)>,
    jumps_at: Vec<(f32, String)>,
}

fn short(s: RoadStructure) -> &'static str {
    match s {
        RoadStructure::Ground => "ground",
        RoadStructure::Bridge => "bridge",
        RoadStructure::Tunnel => "tunnel",
    }
}

fn place(tid: [i32; 2], p: [f32; 2]) -> String {
    let [lat, lon] = world_region_to_latlon(f64::from(tid[0]) * TILE_SIZE_M + f64::from(p[0]), f64::from(tid[1]) * TILE_SIZE_M + f64::from(p[1]));
    format!("{lat:.5},{lon:.5} tile {tid:?} {:.0},{:.0}", p[0], p[1])
}

fn inspect(patch: &Patch, r: &mut Report) {
    let mut joints: BTreeMap<[i64; 2], Vec<Arm>> = BTreeMap::new();
    let mut ids: Vec<[i32; 2]> = patch.tiles.keys().copied().collect();
    ids.sort_unstable();
    for tid in &ids {
        let t = &patch.tiles[tid];
        for (ri, (road, ex)) in t.tile.roads.iter().zip(&t.detail.roads).enumerate() {
            if matches!(road.road_class, RoadClass::Footway | RoadClass::Cycleway) {
                continue;
            }
            let mut cursor = 0;
            for c in &road.centerline {
                while cursor + 1 < ex.profile.len() && (ex.profile[cursor][0] - c[0] as f32).abs() + (ex.profile[cursor][1] - c[1] as f32).abs() > 0.02 {
                    cursor += 1;
                }
                let p = ex.profile[cursor];
                let key = [0, 1].map(|k| ((f64::from(tid[k]) * TILE_SIZE_M + f64::from(p[k])) * 5.0).round() as i64);
                let ground = t.detail.ground.height(p[0], p[1]) + 0.07;
                let z = if ex.structure == RoadStructure::Tunnel { p[2] } else { p[2].max(ground) };
                joints.entry(key).or_default().push(Arm { tid: *tid, road: ri, z, structure: ex.structure, class: road.road_class, width: road.width_m, dir: heading(&ex.profile, cursor), at: cursor });
            }
            // Ride along the piece itself.
            let mut foot = ex.profile[0][2];
            for (i, w) in ex.profile.windows(2).enumerate() {
                let len = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
                let n = (len / 1.0).ceil().max(1.0) as usize;
                for k in 0..=n {
                    let p: [f32; 3] = std::array::from_fn(|a| w[0][a] + (w[1][a] - w[0][a]) * k as f32 / n as f32);
                    let Some(z) = patch.stand(*tid, [p[0], p[1]], foot) else { continue };
                    r.ride += 1;
                    let slope = (w[1][2] - w[0][2]).abs() / len.max(0.5);
                    if (i > 0 || k > 0) && (z - foot).abs() > STEP_M + slope * 1.5 {
                        *r.jumps.entry(short(ex.structure).into()).or_default() += 1;
                        let mut near = String::new();
                        t.surface.visit(p[0], p[1], |k, z| near += &format!(" {k:?} {z:.1}"));
                        r.jumps_at.push(((z - foot).abs(), format!("{:.1} m {:?} {} own {:.1} foot {foot:.1} to {z:.1} ground {:.1} |{near}", (z - foot).abs(), road.road_class, place(*tid, [p[0], p[1]]), p[2], t.detail.ground.height(p[0], p[1]))));
                    }
                    foot = z;
                    if ex.structure == RoadStructure::Tunnel {
                        // What the client draws: the terrain, except where it is cut open.
                        for off in [-0.4, 0.0, 0.4] {
                            let l = len.max(1e-3);
                            let q = [p[0] - (w[1][1] - w[0][1]) / l * off * road.width_m, p[1] + (w[1][0] - w[0][0]) / l * off * road.width_m];
                            let d = q.map(|v| (v / SIZE).floor());
                            let Some(o) = patch.tiles.get(&[tid[0] + d[0] as i32, tid[1] + d[1] as i32]) else { continue };
                            let q = [q[0] - d[0] * SIZE, q[1] - d[1] * SIZE];
                            let g = o.detail.ground.height(q[0], q[1]);
                            r.bore += 1;
                            r.blocked += usize::from(g > p[2] + 0.1 && g < p[2] + 4.6 && !o.surface.is_cut(q[0], q[1]));
                        }
                    }
                }
            }
        }
        for (d, along) in [([1, 0], 1), ([0, 1], 0)] {
            let Some(o) = patch.tiles.get(&[tid[0] + d[0], tid[1] + d[1]]) else { continue };
            for i in 0..GROUND_RES {
                let (a, b) = if along == 1 { (i * GROUND_RES + GROUND_RES - 1, i * GROUND_RES) } else { ((GROUND_RES - 1) * GROUND_RES + i, i) };
                r.seam += 1;
                let (u, v) = (t.detail.ground.heights[a], o.detail.ground.heights[b]);
                r.seam_open += usize::from((u - v).abs() > STEP_M);
                if (u - v).abs() > STEP_M && i % 5 == 0 {
                    let f = |g: &tw_core::world_tile::GroundGrid, i: usize| format!("{:.1} water {:.1} {:?}", g.heights[i], g.water[i], g.cover[i]);
                    r.seams.push(((u - v).abs(), format!("{:.1} m {:?}-{:?} {} | {} | {}", (u - v).abs(), t.detail.source, o.detail.source, place(*tid, if along == 1 { [SIZE, i as f32 * 8.0] } else { [i as f32 * 8.0, SIZE] }), f(&t.detail.ground, a), f(&o.detail.ground, b))));
                }
            }
        }
    }
    for (key, arms) in joints.iter().flat_map(|(k, arms)| split_border(arms).into_iter().map(move |a| (k, a))) {
        if arms.len() < 2 {
            continue;
        }
        r.joints += 1;
        let (lo, hi) = arms.iter().fold((&arms[0], &arms[0]), |(l, h), a| (if a.z < l.z { a } else { l }, if a.z > h.z { a } else { h }));
        let mut kinds = [short(lo.structure), short(hi.structure)];
        kinds.sort_unstable();
        let border = if arms.iter().any(|a| a.tid != arms[0].tid) { "border" } else { "inside" };
        let label = format!("{border} {}-{}", kinds[0], kinds[1]);
        let at = [0, 1].map(|k| (key[k] as f64 / 5.0 - f64::from(lo.tid[k]) * TILE_SIZE_M) as f32);
        let info = |v: f32| (v, format!("{v:.1} m {label} {:?}-{:?} {}", lo.class, hi.class, place(lo.tid, at)));
        if hi.z - lo.z > STEP_M {
            *r.steps.entry(label.clone()).or_default() += 1;
            r.worst.push(info(hi.z - lo.z));
        }
        // Drive from each arm to the next one, up to 10 m on both sides.
        for (i, a) in arms.iter().enumerate() {
            for b in &arms[i + 1..] {
                if (a.tid, a.road) == (b.tid, b.road) {
                    continue;
                }
                for (from, to) in [(a, b), (b, a)] {
                    let (mut path, tail) = (walk(patch, from, 10.0), walk(patch, to, 10.0));
                    path.reverse();
                    let Some(first) = path.first().copied() else { continue };
                    let (mut foot, mut worst, mut trace) = (first[2], 0.0f32, String::new());
                    let mut prev: Option<[f32; 3]> = None;
                    for q in path.into_iter().chain(tail.into_iter().map(|q| {
                        let d = [0, 1].map(|k| (to.tid[k] - from.tid[k]) as f32 * SIZE);
                        [q[0] + d[0], q[1] + d[1], q[2]]
                    })) {
                        let Some(z) = patch.stand(from.tid, [q[0], q[1]], foot) else { break };
                        if let Some(p) = prev {
                            worst = worst.max((z - foot).abs() - (q[2] - p[2]).abs().min(0.35));
                        }
                        worst = worst.max((z - q[2]).min(0.0).abs() - 0.5);
                        if (z - foot).abs() > 0.3 {
                            let d = [q[0], q[1]].map(|v| (v / SIZE).floor());
                            trace += &format!(" | {:.1},{:.1} road {:.2}: {foot:.2} to {z:.2}", q[0], q[1], q[2]);
                            for (dx, dy) in [(0.0, 0.0), (1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                                let o = [d[0] + dx, d[1] + dy];
                                if let Some(t) = patch.tiles.get(&[from.tid[0] + o[0] as i32, from.tid[1] + o[1] as i32]) {
                                    let l = [q[0] - o[0] * SIZE, q[1] - o[1] * SIZE];
                                    if dx == 0.0 && dy == 0.0 {
                                        trace += &format!(" ground {:.2}", t.detail.ground.height(l[0], l[1]));
                                    }
                                    t.surface.visit(l[0], l[1], |k, z| trace += &format!(" {k:?}{dx:.0}{dy:.0} {z:.2}"));
                                }
                            }
                        }
                        (foot, prev) = (z, Some(q));
                    }
                    r.drives += 1;
                    if worst > STEP_M {
                        *r.broken.entry(label.clone()).or_default() += 1;
                        let (v, s) = info(worst);
                        r.broken_at.push((v, s + &trace));
                    }
                }
            }
        }
    }
}

fn heading(profile: &[[f32; 3]], at: usize) -> [f32; 2] {
    let q = if at + 1 < profile.len() { at + 1 } else { at.saturating_sub(1) };
    let (dx, dy) = (profile[q][0] - profile[at][0], profile[q][1] - profile[at][1]);
    let l = dx.hypot(dy).max(1e-3);
    [dx / l, dy / l]
}

/// Roads that merely cross each other exactly on a tile border do not meet there: pairs up the two halves of
/// each road. Joints inside a tile are vertices of the map data and stay whole.
fn split_border(arms: &[Arm]) -> Vec<Vec<Arm>> {
    if arms.iter().all(|a| a.tid == arms[0].tid) {
        return vec![arms.to_vec()];
    }
    let mut left = arms.to_vec();
    let mut out = Vec::new();
    while let Some(a) = left.pop() {
        let twin = left
            .iter()
            .enumerate()
            .filter(|(_, b)| b.tid != a.tid && b.class == a.class && b.width == a.width && a.dir[0] * b.dir[0] + a.dir[1] * b.dir[1] < -0.9)
            .min_by(|(_, x), (_, y)| (x.z - a.z).abs().total_cmp(&(y.z - a.z).abs()))
            .map(|(i, _)| i);
        if let Some(i) = twin {
            out.push(vec![left.remove(i), a]);
        }
    }
    out
}

/// Points of a road going away from the joint.
fn walk(patch: &Patch, a: &Arm, reach: f32) -> Vec<[f32; 3]> {
    let prof = &patch.tiles[&a.tid].detail.roads[a.road].profile;
    let forward = a.at + 1 < prof.len();
    let (mut i, mut left, mut out) = (a.at, reach, vec![prof[a.at]]);
    while left > 0.0 {
        let j = if forward { i + 1 } else { i.wrapping_sub(1) };
        let Some(q) = prof.get(j) else { break };
        let p = prof[i];
        let len = (q[0] - p[0]).hypot(q[1] - p[1]);
        let n = (len / 0.5).ceil().max(1.0) as usize;
        for k in 1..=n {
            if len * k as f32 / n as f32 > left {
                break;
            }
            out.push(std::array::from_fn(|c| p[c] + (q[c] - p[c]) * k as f32 / n as f32));
        }
        left -= len;
        i = j;
    }
    out
}

/// Interchanges, tunnels, mountain roads, river crossings and plain streets all over the island.
const PLACES: [(&str, f64, f64); 26] = [
    ("公館", 25.0166, 121.5335),
    ("中興橋", 25.0436, 121.4960),
    ("圓山交流道", 25.0720, 121.5230),
    ("內湖國道一", 25.0650, 121.5900),
    ("汐止系統", 25.0680, 121.6460),
    ("南港系統", 25.0380, 121.6240),
    ("木柵交流道", 24.9960, 121.5760),
    ("辛亥隧道", 25.0060, 121.5570),
    ("自強隧道", 25.0850, 121.5480),
    ("雪山隧道北口", 24.9500, 121.6950),
    ("雪山隧道南口", 24.8430, 121.7900),
    ("基隆", 25.1280, 121.7300),
    ("九份", 25.1090, 121.8440),
    ("林口", 25.0750, 121.3800),
    ("機場系統", 25.0200, 121.2700),
    ("新竹系統", 24.7600, 120.9900),
    ("苗栗", 24.5650, 120.8200),
    ("台中系統", 24.2450, 120.7000),
    ("霧峰", 24.0600, 120.7000),
    ("國道六號", 23.9900, 120.8800),
    ("合歡山", 24.1430, 121.2750),
    ("清水斷崖", 24.2450, 121.7330),
    ("阿里山", 23.5100, 120.8000),
    ("高雄鼎金", 22.6650, 120.3200),
    ("台南", 22.9900, 120.2300),
    ("南迴", 22.2700, 120.8800),
];

#[test]
fn roads_meet_without_steps() {
    let index: MapIndexV1 = serde_json::from_slice(&read("map/index.json")).expect("index.json");
    let radius = std::env::var("ROAD_SCAN_RADIUS").ok().and_then(|v| v.parse().ok()).unwrap_or(if cfg!(debug_assertions) { 2 } else { 4 });
    let reports: Vec<(Report, usize)> = std::thread::scope(|s| {
        let jobs: Vec<_> = PLACES
            .chunks(4)
            .map(|places| {
                let index = &index;
                s.spawn(move || {
                    let (mut r, mut tiles) = (Report::default(), 0);
                    for (_, lat, lon) in places {
                        let patch = Patch::load(index, *lat, *lon, radius);
                        tiles += patch.tiles.len();
                        inspect(&patch, &mut r);
                    }
                    (r, tiles)
                })
            })
            .collect();
        jobs.into_iter().map(|j| j.join().expect("scan")).collect()
    });
    let mut all = Report::default();
    let mut tiles = 0;
    for (r, n) in reports {
        tiles += n;
        all.joints += r.joints;
        all.drives += r.drives;
        all.ride += r.ride;
        all.bore += r.bore;
        all.blocked += r.blocked;
        all.seam += r.seam;
        all.seam_open += r.seam_open;
        for (into, from) in [(&mut all.steps, r.steps), (&mut all.broken, r.broken), (&mut all.jumps, r.jumps)] {
            for (k, v) in from {
                *into.entry(k).or_default() += v;
            }
        }
        all.worst.extend(r.worst);
        all.broken_at.extend(r.broken_at);
        all.seams.extend(r.seams);
        all.jumps_at.extend(r.jumps_at);
    }
    let sum = |m: &BTreeMap<String, usize>| m.values().sum::<usize>();
    println!("{tiles} tiles, {} joints: {} with a step {:?}", all.joints, sum(&all.steps), all.steps);
    println!("{} drives over joints: {} broken {:?}", all.drives, sum(&all.broken), all.broken);
    println!("{} m along roads: {} jumps {:?}", all.ride, sum(&all.jumps), all.jumps);
    println!("{} points in tunnels: {} behind terrain", all.bore, all.blocked);
    println!("{} terrain samples on tile borders: {} differ", all.seam, all.seam_open);
    for list in [&mut all.worst, &mut all.broken_at, &mut all.jumps_at, &mut all.seams] {
        list.sort_by(|a, b| b.0.total_cmp(&a.0));
        println!("---");
        for (_, s) in list.iter().step_by((list.len() / 17).max(1)) {
            println!("  {s}");
        }
    }
    assert!(all.joints > 3_000 && all.drives > 10_000);
    // Before the fixes 1 % of the joints had a step (up to 8 m) and 3.5 % of the drives broke off.
    assert!(sum(&all.steps) * 2_000 < all.joints, "{:?}", all.steps);
    assert!(all.worst.iter().all(|w| w.0 < 2.0), "{:?}", all.worst.first());
    assert!(sum(&all.broken) * 100 < all.drives, "{:?}", all.broken);
    assert!(sum(&all.jumps) * 4_000 < all.ride, "{:?}", all.jumps);
    assert_eq!(all.blocked, 0, "terrain across tunnels");
    assert!(all.seam_open * 5_000 < all.seam, "{} of {} terrain samples differ on tile borders", all.seam_open, all.seam);
}

/// Tiles are functions of the map alone: neither the order of the chunks nor unrelated ones change them.
#[test]
fn tiles_do_not_depend_on_the_order_of_loading() {
    let index: MapIndexV1 = serde_json::from_slice(&read("map/index.json")).expect("index.json");
    // On a corner of four city chunks near the Nangang interchange.
    let tid = [920, 1400];
    let load = |level: ChunkLevel, id: [i32; 2]| MapChunk::decode(&MapChunkV1::from_json_slice(&read(&level.asset_path(id))).expect("chunk"));
    let mut chunks = Vec::new();
    for (level, listed) in [(ChunkLevel::Region, &index.region), (ChunkLevel::City, &index.city)] {
        chunks.extend(MapView::needs(level, tid).filter(|id| listed.contains(id)).map(|id| load(level, id)));
    }
    assert!(chunks.len() >= 5, "{}", chunks.len());
    let a = build_tile_in(tid, &MapView::new(&chunks));
    let b = build_tile_in(tid, &MapView::new(chunks.iter().rev()));
    assert!(a == b);
}

/// Where the map data lets a street cross a motorway at grade, the baker builds a bridge (`bridge_motorways`).
#[test]
fn motorways_pass_over_the_streets_they_cross() {
    let side = |a: [f32; 2], b: [f32; 2], p: [f32; 2]| (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
    let mut motorways = 0;
    for (level, id) in [
        (ChunkLevel::City, [132, 256]),
        (ChunkLevel::City, [131, 256]),
        (ChunkLevel::City, [230, 349]),
        (ChunkLevel::City, [229, 349]),
        (ChunkLevel::City, [97, 136]),
        (ChunkLevel::Region, [57, 87]),
        (ChunkLevel::Region, [33, 64]),
    ] {
        let c = MapChunk::decode(&MapChunkV1::from_json_slice(&read(&level.asset_path(id))).expect("chunk"));
        let ground = |r: &&tw_core::map_chunk::MapRoad| !r.is_bridge() && !r.is_tunnel() && r.flags & tw_core::map_chunk::ROAD_LINK == 0;
        for m in c.roads.iter().filter(ground).filter(|r| r.class == RoadClass::Motorway) {
            motorways += 1;
            for r in c.roads.iter().filter(ground).filter(|r| r.class != RoadClass::Motorway) {
                for (w, v) in m.pts.windows(2).flat_map(|w| r.pts.windows(2).map(move |v| (w, v))) {
                    let shared = w.iter().any(|p| v.contains(p));
                    let cross = side(w[0], w[1], v[0]) * side(w[0], w[1], v[1]) < 0.0 && side(v[0], v[1], w[0]) * side(v[0], v[1], w[1]) < 0.0;
                    assert!(shared || !cross, "{level:?} {id:?}: a street crosses the motorway at {:?}", w[0]);
                }
            }
        }
    }
    assert!(motorways > 0);
}
