//! Checks the baked island map in `assets/map` against the loaders the game uses.

use std::path::{Path, PathBuf};

use tw_core::collision::{slide, CAR, TILE_OVERHANG_M};
use tw_core::contracts::{TransitV1, TILE_SIZE_M};
use tw_core::crowd::{Crowd, WalkNet};
use tw_core::map_chunk::{ChunkLevel, MapChunk, MapChunkV1, MapIndexV1, MapOverview};
use tw_core::rail_network::{RailNetwork, TrainCar};
use tw_core::road_graph::{point_in_polygon, RoadGraph};
use tw_core::road_surface::SurfaceKind;
use tw_core::world_region::{latlon_to_world_region, tile_at, County, DISTRICT_HUBS};
use tw_core::world_tile::{build_world_tile, RoadStructure, TileSource, WorldTile};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets")
}

fn read(path: &str) -> Vec<u8> {
    std::fs::read(root().join(path)).unwrap_or_else(|e| panic!("assets/{path}: {e}"))
}

fn index() -> MapIndexV1 {
    serde_json::from_slice(&read("map/index.json")).expect("index.json")
}

fn chunk(level: ChunkLevel, id: [i32; 2]) -> MapChunk {
    let raw = MapChunkV1::from_json_slice(&read(&level.asset_path(id))).unwrap_or_else(|e| panic!("{level:?} {id:?}: {e}"));
    assert_eq!((raw.level, raw.chunk), (level, id));
    MapChunk::decode(&raw)
}

#[test]
fn sampled_chunks_decode_and_credit_their_source() {
    let i = index();
    assert!(i.attribution.contains("OpenStreetMap"));
    assert!(i.region.len() > 2000 && !i.city.is_empty());
    for id in i.region.iter().step_by(97) {
        chunk(ChunkLevel::Region, *id);
    }
    for id in i.city.iter().step_by(7) {
        // Mountain and shore chunks may hold a few buildings and no drivable road.
        let c = chunk(ChunkLevel::City, *id);
        assert!(!c.roads.is_empty() || !c.buildings.is_empty());
    }
}

#[test]
fn every_travel_hub_stands_on_mapped_land() {
    let i = index();
    let overview = MapOverview::from_json_slice(&read("map/overview.map.json")).expect("overview");
    assert!(overview.heights_m.iter().copied().fold(0.0, f32::max) > 3_000.0, "Yushan is missing");
    for h in DISTRICT_HUBS {
        let [e, n] = latlon_to_world_region(h.lat, h.lon);
        assert!(i.region.contains(&ChunkLevel::Region.chunk_of(tile_at(e, n))), "{} has no map chunk", h.name);
        // OSM writes 臺, the game 台; `from_name` accepts both.
        assert_eq!(overview.county(e, n).and_then(County::from_name), Some(h.county), "{}", h.name);
    }
}

#[test]
fn spawn_tile_has_real_streets_and_a_connected_graph() {
    let i = index();
    let [e, n] = latlon_to_world_region(25.0166, 121.5335);
    let center = tile_at(e, n);
    let (rid, cid) = (ChunkLevel::Region.chunk_of(center), ChunkLevel::City.chunk_of(center));
    assert!(i.city.contains(&cid));
    let (region, city) = (chunk(ChunkLevel::Region, rid), chunk(ChunkLevel::City, cid));
    let tile = build_world_tile(center, Some(&region), Some(&city));
    assert_eq!(tile.detail.source, TileSource::City);
    assert!(tile.tile.validate().is_ok());
    assert!(tile.tile.buildings.len() > 5 && !tile.detail.signs.is_empty());
    let graph = RoadGraph::from_world_tiles([&tile]);
    assert!(graph.edges.len() > 20);
    assert!(graph.edges.iter().any(|e| e.name.contains('路') || e.name.contains('街')));
}

#[test]
fn trains_and_transit_documents_load() {
    let rail = RailNetwork::from_json_slice(&read("map/rail_lines.json")).expect("rail lines");
    assert!(rail.lines.len() > 20);
    // Around Taipei Main Station something runs at rush hour.
    let [e, n] = latlon_to_world_region(25.0478, 121.5170);
    let mut cars: Vec<TrainCar> = Vec::new();
    let seen = (0..60).any(|m| {
        rail.cars_near(e, n, 3_000.0, 8.0 * 3600.0 + f64::from(m) * 20.0, &mut cars);
        !cars.is_empty()
    });
    assert!(seen);
    let transit: TransitV1 = serde_json::from_slice(&read("map/transit.json")).expect("transit");
    transit.validate().expect("transit contract");
    assert!(!transit.youbike_stations.is_empty());
    assert!(!transit.mrt_lines.is_empty());
    assert!(transit.bus_routes.len() > 20, "only {} bus routes", transit.bus_routes.len());
    assert!(transit.bus_routes.iter().all(|r| r.stops.len() >= 4 && r.polyline.len() >= 2));
}

/// The tiles within `radius` of a place, from the baked chunks.
fn neighbourhood(lat: f64, lon: f64, radius: i32) -> Vec<WorldTile> {
    let i = index();
    let [e, n] = latlon_to_world_region(lat, lon);
    let c = tile_at(e, n);
    let mut chunks: std::collections::HashMap<(bool, [i32; 2]), Option<MapChunk>> = std::collections::HashMap::new();
    let mut out = Vec::new();
    for y in c[1] - radius..=c[1] + radius {
        for x in c[0] - radius..=c[0] + radius {
            let (r, k) = (ChunkLevel::Region.chunk_of([x, y]), ChunkLevel::City.chunk_of([x, y]));
            chunks.entry((false, r)).or_insert_with(|| i.region.contains(&r).then(|| chunk(ChunkLevel::Region, r)));
            chunks.entry((true, k)).or_insert_with(|| i.city.contains(&k).then(|| chunk(ChunkLevel::City, k)));
            out.push(build_world_tile([x, y], chunks[&(false, r)].as_ref(), chunks[&(true, k)].as_ref()));
        }
    }
    out
}

/// Flat streets, river banks with viaducts, and mountain roads.
const PLACES: [(&str, f64, f64); 4] = [("公館", 25.0166, 121.5335), ("中興橋", 25.0436, 121.4960), ("合歡山", 24.1430, 121.2750), ("清水斷崖", 24.2450, 121.7330)];

#[test]
fn feet_and_wheels_stay_on_the_visible_road() {
    for (name, lat, lon) in PLACES {
        let (mut points, mut under_old_rule) = (0u32, 0u32);
        for t in neighbourhood(lat, lon, 2) {
            for (r, ex) in t.tile.roads.iter().zip(&t.detail.roads) {
                for w in ex.profile.windows(2) {
                    for k in 0..4 {
                        let f = k as f32 / 4.0;
                        let [x, y, z] = std::array::from_fn(|i| w[0][i] + (w[1][i] - w[0][i]) * f);
                        // Same rule as the client: only bridges, ramps and tunnels know their height.
                        let foot = t.surface_height(x, y, ex.graded.then_some(z));
                        let ground = t.detail.ground.height(x, y);
                        // `z` of an ungraded road is the terrain before neighbouring roads reshaped it.
                        assert!(!ex.graded || foot >= z - 0.02, "{name} {}: {foot} below the roadway at {z}", r.name);
                        t.surface.visit(x, y, |kind, drawn| {
                            assert!(ex.graded || kind != SurfaceKind::Ground || foot >= drawn - 1e-3, "{name} {}: {foot} below the drawn road at {drawn}", r.name);
                        });
                        // Where a tunnel ramp cuts through, no terrain is drawn.
                        let mut ramp = false;
                        t.surface.visit(x, y, |kind, _| ramp |= kind == SurfaceKind::Tunnel);
                        if ex.structure == RoadStructure::Ground && !ramp {
                            assert!(foot >= ground - 1e-3, "{name} {}: {foot} below the ground at {ground} (roadway {z}, graded {}, {:?})", r.name, ex.graded, r.road_class);
                            under_old_rule += u32::from(!ex.graded && ground < z - 0.3);
                        }
                        points += 1;
                    }
                }
            }
        }
        println!("{name}: {points} points, {under_old_rule} where the terrain lies more than 0.3 m below the road");
        assert!(points > 100, "{name}: {points}");
    }
}

#[test]
fn real_streets_stay_passable_for_cars() {
    let tiles = neighbourhood(25.0166, 121.5335, 2);
    let (mut driven, mut blocked) = (0.0f64, 0.0f64);
    for t in &tiles {
        let near: Vec<_> = tiles
            .iter()
            .map(|n| (&n.solids, [0, 1].map(|k| (n.tile.tile_id[k] - t.tile.tile_id[k]) as f32 * TILE_SIZE_M as f32)))
            .filter(|(_, o)| o.iter().all(|v| v.abs() <= TILE_SIZE_M as f32 + TILE_OVERHANG_M))
            .collect();
        for (r, ex) in t.tile.roads.iter().zip(&t.detail.roads) {
            if r.width_m < 4.0 {
                continue;
            }
            for w in ex.profile.windows(2) {
                let (a, b) = ([w[0][0], w[0][1]], [w[1][0], w[1][1]]);
                let len = (b[0] - a[0]).hypot(b[1] - a[1]);
                if len < 0.5 {
                    continue;
                }
                let end = slide(&near, &[], &CAR, [(b[0] - a[0]) / len, (b[1] - a[1]) / len], a, b, w[0][2]);
                driven += f64::from(len);
                if (end.pos[0] - b[0]).hypot(end.pos[1] - b[1]) > 1.0 {
                    blocked += f64::from(len);
                }
            }
        }
    }
    println!("{blocked:.0} m of {driven:.0} m blocked");
    assert!(driven > 5_000.0 && blocked < driven * 0.01, "{blocked:.0} m of {driven:.0} m blocked");
}

#[test]
fn people_in_real_streets_keep_off_the_carriageway_and_out_of_houses() {
    let tiles = neighbourhood(25.0166, 121.5335, 2);
    let started = std::time::Instant::now();
    let graph = RoadGraph::from_world_tiles(&tiles);
    let net = WalkNet::build(&graph, &tiles.iter().collect::<Vec<_>>());
    println!("walking network built in {:?}", started.elapsed());
    let viewer = latlon_to_world_region(25.0166, 121.5335);
    let mut c = Crowd::new(3);
    c.rebind(net);
    c.repopulate(viewer, 200, 0.0, 400.0);
    assert!(c.walkers.len() > 150, "{}", c.walkers.len());
    let mut out = Vec::new();
    let (mut all, mut on_road, mut indoors, mut crossing) = (0u32, 0u32, 0u32, 0u32);
    for i in 0..1_200 {
        c.step(0.25, 9.0 * 3600.0 + f64::from(i) * 0.25);
        if i % 20 > 0 {
            continue;
        }
        c.poses(&mut out);
        for p in &out {
            all += 1;
            if p.crossing {
                crossing += 1;
                continue;
            }
            on_road += u32::from(graph.edges.iter().any(|e| {
                let (a, b) = (graph.nodes[e.from].position, graph.nodes[e.to].position);
                let t = (((p.pos[0] - a[0]) * (b[0] - a[0]) + (p.pos[1] - a[1]) * (b[1] - a[1])) / e.length_m.powi(2)).clamp(0.0, 1.0);
                let d = (a[0] + (b[0] - a[0]) * t - p.pos[0]).hypot(a[1] + (b[1] - a[1]) * t - p.pos[1]);
                !e.graded && e.road_class != tw_core::contracts::RoadClass::Service && d < f64::from(e.width_m) * 0.5 - 0.1
            }));
            let tid = p.pos.map(|v| (v / TILE_SIZE_M).floor() as i32);
            indoors += u32::from(tiles.iter().filter(|t| t.tile.tile_id == tid).any(|t| {
                let q = [0, 1].map(|k| p.pos[k] - f64::from(tid[k]) * TILE_SIZE_M);
                t.tile.buildings.iter().any(|b| point_in_polygon(q, &b.footprint))
            }));
        }
    }
    println!("{all} samples: {on_road} on the road, {crossing} on crossings, {indoors} inside buildings");
    assert!(on_road * 200 < all, "{on_road} of {all} on the road");
    assert!(crossing > 0);
    assert!(indoors * 20 < all, "{indoors} of {all} inside buildings");
}

#[test]
fn real_tiles_show_crossings_banks_markets_and_shores() {
    use tw_core::street_layout::ItemKind;
    let count = |tiles: &[WorldTile], k: ItemKind| tiles.iter().flat_map(|t| &t.detail.items).filter(|i| i.kind == k).count();
    // Raohe Street, the riverside at Gongguan, Keelung harbour, and the line through the fields of Changhua.
    let raohe = neighbourhood(25.0507, 121.5765, 1);
    let bank = neighbourhood(25.0100, 121.5320, 2);
    let harbour = neighbourhood(25.1500, 121.7650, 3);
    println!("Raohe: {} stalls, {} benches", count(&raohe, ItemKind::FoodStall), count(&raohe, ItemKind::Bench));
    let paths: usize = bank.iter().map(|t| t.detail.waterside.paths.len()).sum();
    let levees: usize = bank.iter().map(|t| t.detail.waterside.levees.len()).sum();
    println!("bank: {paths} pieces of path, {levees} of wall, {} courts", count(&bank, ItemKind::Court));
    println!("harbour: {} tetrapods, {} boats", count(&harbour, ItemKind::Tetrapods), count(&harbour, ItemKind::Boat));
    assert!(count(&raohe, ItemKind::FoodStall) > 15);
    assert!(paths > 20);
    assert!(count(&harbour, ItemKind::Tetrapods) > 10 && count(&harbour, ItemKind::Boat) > 2);
    let mut crossings = 0;
    for (lat, lon) in [(23.9560, 120.5700), (23.7120, 120.5410), (23.3050, 120.3150), (24.0000, 120.5300), (22.9000, 120.2700)] {
        for t in neighbourhood(lat, lon, 5) {
            for c in &t.detail.crossings {
                crossings += 1;
                if crossings <= 6 {
                    let [e, n] = [0, 1].map(|k| f64::from(t.tile.tile_id[k]) * TILE_SIZE_M + f64::from(c.pos[k]));
                    println!("crossing at {:?}: {c:?}", tw_core::world_region::world_region_to_latlon(e, n));
                }
            }
        }
    }
    println!("{crossings} level crossings");
    assert!(crossings > 0);
}
