//! Baked map chunks: `contracts/map_chunk_v1.schema.json`, plus the Taiwan-wide overview grid and index.
//!
//! Two levels share one format:
//! * `region` — 4096 m (16×16 tiles): terrain at 64 m, land cover at 32 m, tertiary-and-up roads, rail.
//! * `city` — 1024 m (4×4 tiles): terrain at 16 m, land cover at 16 m, every street, building and shop.
//!
//! Files are plain JSON. Coordinates are integer decimeters relative to the chunk's south-west corner,
//! delta-encoded, so the text stays compact and diffable. [`MapChunk::decode`] turns one file into
//! metric, per-tile indexed data; [`crate::world_tile`] cuts the standard 256 m tiles out of it.

use serde::{Deserialize, Serialize};

use crate::contracts::{BuildingUsage, ContractError, RoadClass, SCHEMA_VERSION_V1, TILE_SIZE_M};
use crate::road_level::Joints;

/// Tiles per edge of a region chunk (4096 m).
pub const REGION_CHUNK_TILES: i32 = 16;
/// Tiles per edge of a city chunk (1024 m).
pub const CITY_CHUNK_TILES: i32 = 4;

pub const ROAD_ONEWAY: u8 = 1;
pub const ROAD_BRIDGE: u8 = 2;
pub const ROAD_TUNNEL: u8 = 4;
pub const ROAD_BUS_LANE: u8 = 8;
pub const ROAD_LINK: u8 = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChunkLevel {
    Region,
    City,
}

impl ChunkLevel {
    pub const fn tiles(self) -> i32 {
        match self {
            Self::Region => REGION_CHUNK_TILES,
            Self::City => CITY_CHUNK_TILES,
        }
    }

    pub fn size_m(self) -> f64 {
        f64::from(self.tiles()) * TILE_SIZE_M
    }

    /// Chunk coordinate containing tile `tid`.
    pub fn chunk_of(self, tid: [i32; 2]) -> [i32; 2] {
        [tid[0].div_euclid(self.tiles()), tid[1].div_euclid(self.tiles())]
    }

    /// Path of a chunk file relative to the asset root.
    pub fn asset_path(self, chunk: [i32; 2]) -> String {
        let dir = match self {
            Self::Region => "region",
            Self::City => "city",
        };
        format!("map/{dir}/{}_{}.chunk.json", chunk[0], chunk[1])
    }
}

/// Land-cover class of one grid cell (numeric codes are part of the file format).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum Cover {
    #[default]
    Open = 0,
    Water = 1,
    Forest = 2,
    Park = 3,
    Farmland = 4,
    Urban = 5,
    Industrial = 6,
    Beach = 7,
    Rock = 8,
    Sea = 9,
    Pond = 10,
}

impl Cover {
    pub fn from_code(code: u32) -> Option<Self> {
        Some(match code {
            0 => Self::Open,
            1 => Self::Water,
            2 => Self::Forest,
            3 => Self::Park,
            4 => Self::Farmland,
            5 => Self::Urban,
            6 => Self::Industrial,
            7 => Self::Beach,
            8 => Self::Rock,
            9 => Self::Sea,
            10 => Self::Pond,
            _ => return None,
        })
    }

    pub fn is_wet(self) -> bool {
        matches!(self, Self::Water | Self::Sea)
    }

    pub fn is_built_up(self) -> bool {
        matches!(self, Self::Urban | Self::Industrial)
    }
}

/// Storefront category derived from OSM `shop=*` / `amenity=*` tags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShopKind {
    Convenience,
    BubbleTea,
    Restaurant,
    Cafe,
    Breakfast,
    Bakery,
    Supermarket,
    Pharmacy,
    Clinic,
    Bank,
    Clothes,
    Electronics,
    Optician,
    HairSalon,
    ScooterRepair,
    Hardware,
    Books,
    BetelNut,
    Hotel,
    School,
    Temple,
    Fuel,
    Post,
    Other,
}

/// Point feature category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PoiKind {
    TrafficSignal,
    BusStop,
    BikeShare,
    Station,
    StationExit,
    Tree,
    Attraction,
    Place,
    Peak,
    Shop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RailKind {
    HighSpeed,
    Mainline,
    Metro,
    LightRail,
    Narrow,
}

/// On-disk chunk (see `contracts/map_chunk_v1.schema.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MapChunkV1 {
    pub schema_version: String,
    pub level: ChunkLevel,
    pub chunk: [i32; 2],
    pub terrain: ChunkTerrain,
    pub cover: ChunkCover,
    /// `"中文|English"` or just `"中文"`; other records refer to entries by index.
    pub names: Vec<String>,
    pub roads: Vec<ChunkRoad>,
    pub rails: Vec<ChunkRail>,
    pub buildings: Vec<ChunkBuilding>,
    pub pois: Vec<ChunkPoi>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChunkTerrain {
    pub resolution: u32,
    /// Row-major (south to north) decimeters; each value is the difference to the previous sample.
    pub heights_dm: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChunkCover {
    pub resolution: u32,
    /// Run-length pairs `code, count, code, count, ...` in row-major order.
    pub rle: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChunkRoad {
    /// Road class.
    pub c: RoadClass,
    /// Name index.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n: Option<u32>,
    /// Route number (`"1"`, `"台9"`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r: Option<String>,
    /// Lanes forward / backward.
    pub l: [u8; 2],
    /// Width in decimeters.
    pub w: u16,
    /// Speed limit km/h.
    pub s: u16,
    /// Bit flags (`ROAD_*`).
    #[serde(default)]
    pub f: u8,
    /// Delta-encoded `x, y` decimeters.
    pub p: Vec<i32>,
    /// Absolute deck elevation in decimeters per vertex; empty when the road follows the ground.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub z: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChunkRail {
    pub k: RailKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n: Option<u32>,
    #[serde(default)]
    pub f: u8,
    pub p: Vec<i32>,
    pub z: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChunkBuilding {
    /// OSM way / relation id.
    pub i: u64,
    pub u: BuildingUsage,
    /// Floors above ground.
    pub f: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n: Option<u32>,
    /// Storefronts on the ground floor: kind and optional name index.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub s: Vec<(ShopKind, Option<u32>)>,
    pub p: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChunkPoi {
    pub k: PoiKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n: Option<u32>,
    pub x: i32,
    pub y: i32,
}

fn invalid(field: &str, message: impl Into<String>) -> ContractError {
    ContractError::InvalidField {
        field: field.to_string(),
        message: message.into(),
    }
}

impl MapChunkV1 {
    pub fn from_json_slice(raw: &[u8]) -> Result<Self, ContractError> {
        let chunk: Self = serde_json::from_slice(raw)?;
        chunk.validate()?;
        Ok(chunk)
    }

    pub fn validate(&self) -> Result<(), ContractError> {
        if self.schema_version != SCHEMA_VERSION_V1 {
            return Err(ContractError::SchemaVersionMismatch {
                expected: SCHEMA_VERSION_V1,
                actual: self.schema_version.clone(),
            });
        }
        let res = self.terrain.resolution as usize;
        if !(2..=257).contains(&res) || self.terrain.heights_dm.len() != res * res {
            return Err(invalid("terrain.heights_dm", "length must equal resolution²"));
        }
        let cres = self.cover.resolution as usize;
        if !(1..=256).contains(&cres) || !self.cover.rle.len().is_multiple_of(2) {
            return Err(invalid("cover", "bad resolution or odd run-length list"));
        }
        let mut cells = 0usize;
        for pair in self.cover.rle.as_chunks::<2>().0 {
            if Cover::from_code(pair[0]).is_none() {
                return Err(invalid("cover.rle", format!("unknown cover code {}", pair[0])));
            }
            cells = cells.saturating_add(pair[1] as usize);
        }
        if cells != cres * cres {
            return Err(invalid("cover.rle", format!("covers {cells} cells, expected {}", cres * cres)));
        }
        let names = self.names.len();
        let name_ok = |n: Option<u32>| n.is_none_or(|i| (i as usize) < names);
        for (i, r) in self.roads.iter().enumerate() {
            let pts = r.p.len() / 2;
            if pts < 2 || r.p.len() % 2 != 0 || r.w == 0 || r.s == 0 || !name_ok(r.n) {
                return Err(invalid(&format!("roads[{i}]"), "bad geometry, width, speed or name index"));
            }
            if !r.z.is_empty() && r.z.len() != pts {
                return Err(invalid(&format!("roads[{i}].z"), "must have one value per vertex"));
            }
        }
        for (i, r) in self.rails.iter().enumerate() {
            let pts = r.p.len() / 2;
            if pts < 2 || r.p.len() % 2 != 0 || r.z.len() != pts || !name_ok(r.n) {
                return Err(invalid(&format!("rails[{i}]"), "bad geometry or name index"));
            }
        }
        for (i, b) in self.buildings.iter().enumerate() {
            if b.p.len() < 6 || b.p.len() % 2 != 0 || b.f == 0 || !name_ok(b.n) {
                return Err(invalid(&format!("buildings[{i}]"), "bad footprint, floors or name index"));
            }
            if b.s.iter().any(|(_, n)| !name_ok(*n)) {
                return Err(invalid(&format!("buildings[{i}].s"), "bad name index"));
            }
        }
        if self.pois.iter().any(|p| !name_ok(p.n)) {
            return Err(invalid("pois", "bad name index"));
        }
        Ok(())
    }
}

/// Bilingual display name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MapName {
    pub zh: String,
    pub en: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MapRoad {
    pub class: RoadClass,
    pub name: Option<u32>,
    pub route: Option<String>,
    pub lanes: [u8; 2],
    pub width_m: f32,
    pub speed_kph: f32,
    pub flags: u8,
    pub pts: Vec<[f32; 2]>,
    pub z: Option<Vec<f32>>,
}

impl MapRoad {
    pub fn is_bridge(&self) -> bool {
        self.flags & ROAD_BRIDGE != 0
    }

    pub fn is_tunnel(&self) -> bool {
        self.flags & ROAD_TUNNEL != 0
    }

    pub fn is_oneway(&self) -> bool {
        self.flags & ROAD_ONEWAY != 0
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MapRail {
    pub kind: RailKind,
    pub name: Option<u32>,
    pub flags: u8,
    pub pts: Vec<[f32; 2]>,
    pub z: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MapBuilding {
    pub osm_id: u64,
    pub usage: BuildingUsage,
    pub floors: u32,
    pub name: Option<u32>,
    pub shops: Vec<(ShopKind, Option<u32>)>,
    pub footprint: Vec<[f32; 2]>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MapPoi {
    pub kind: PoiKind,
    pub name: Option<u32>,
    pub pos: [f32; 2],
}

/// Decoded chunk in meters relative to its south-west corner, indexed per tile.
#[derive(Debug, Clone)]
pub struct MapChunk {
    pub level: ChunkLevel,
    pub chunk: [i32; 2],
    pub terrain_res: usize,
    pub heights_m: Vec<f32>,
    pub cover_res: usize,
    pub cover: Vec<Cover>,
    pub names: Vec<MapName>,
    pub roads: Vec<MapRoad>,
    pub rails: Vec<MapRail>,
    pub buildings: Vec<MapBuilding>,
    pub pois: Vec<MapPoi>,
    pub(crate) joints: Joints,
    tile_roads: Vec<Vec<u32>>,
    tile_rails: Vec<Vec<u32>>,
    tile_buildings: Vec<Vec<u32>>,
    tile_pois: Vec<Vec<u32>>,
}

/// Roads within this distance of a tile still shape its ground (see `world_tile`).
/// The baker lists every road within 40 m of a chunk, so tiles on both sides of a chunk border see the same ones.
pub const ROAD_INFLUENCE_M: f32 = 40.0;

fn decode_points(p: &[i32]) -> Vec<[f32; 2]> {
    let (mut x, mut y) = (0i32, 0i32);
    p.as_chunks::<2>().0.iter()
        .map(|d| {
            x += d[0];
            y += d[1];
            [x as f32 * 0.1, y as f32 * 0.1]
        })
        .collect()
}

impl MapChunk {
    pub fn decode(raw: &MapChunkV1) -> Self {
        let tiles = raw.level.tiles();
        let slots = (tiles * tiles) as usize;
        let mut acc = 0i32;
        let heights_m = raw
            .terrain
            .heights_dm
            .iter()
            .map(|d| {
                acc += d;
                acc as f32 * 0.1
            })
            .collect();
        let mut cover = Vec::with_capacity((raw.cover.resolution * raw.cover.resolution) as usize);
        for pair in raw.cover.rle.as_chunks::<2>().0 {
            let c = Cover::from_code(pair[0]).unwrap_or_default();
            cover.extend(std::iter::repeat_n(c, pair[1] as usize));
        }
        let names = raw
            .names
            .iter()
            .map(|n| match n.split_once('|') {
                Some((zh, en)) => MapName {
                    zh: zh.to_string(),
                    en: Some(en.to_string()),
                },
                None => MapName {
                    zh: n.clone(),
                    en: None,
                },
            })
            .collect();
        let mut out = Self {
            level: raw.level,
            chunk: raw.chunk,
            terrain_res: raw.terrain.resolution as usize,
            heights_m,
            cover_res: raw.cover.resolution as usize,
            cover,
            names,
            roads: Vec::with_capacity(raw.roads.len()),
            rails: Vec::with_capacity(raw.rails.len()),
            buildings: Vec::with_capacity(raw.buildings.len()),
            pois: Vec::with_capacity(raw.pois.len()),
            joints: Joints::default(),
            tile_roads: vec![Vec::new(); slots],
            tile_rails: vec![Vec::new(); slots],
            tile_buildings: vec![Vec::new(); slots],
            tile_pois: vec![Vec::new(); slots],
        };
        for r in &raw.roads {
            let pts = decode_points(&r.p);
            index_line(&mut out.tile_roads, tiles, &pts, ROAD_INFLUENCE_M, out.roads.len());
            out.roads.push(MapRoad {
                class: r.c,
                name: r.n,
                route: r.r.clone(),
                lanes: r.l,
                width_m: f32::from(r.w) * 0.1,
                speed_kph: f32::from(r.s),
                flags: r.f,
                pts,
                z: (!r.z.is_empty()).then(|| r.z.iter().map(|z| *z as f32 * 0.1).collect()),
            });
        }
        out.joints = Joints::find(&out.roads);
        for r in &raw.rails {
            let pts = decode_points(&r.p);
            index_line(&mut out.tile_rails, tiles, &pts, ROAD_INFLUENCE_M, out.rails.len());
            out.rails.push(MapRail {
                kind: r.k,
                name: r.n,
                flags: r.f,
                pts,
                z: r.z.iter().map(|z| *z as f32 * 0.1).collect(),
            });
        }
        for b in &raw.buildings {
            let footprint = decode_points(&b.p);
            let n = footprint.len() as f32;
            let cx = footprint.iter().map(|p| p[0]).sum::<f32>() / n;
            let cy = footprint.iter().map(|p| p[1]).sum::<f32>() / n;
            out.tile_buildings[slot_of(tiles, cx, cy)].push(out.buildings.len() as u32);
            out.buildings.push(MapBuilding {
                osm_id: b.i,
                usage: b.u,
                floors: u32::from(b.f),
                name: b.n,
                shops: b.s.clone(),
                footprint,
            });
        }
        for p in &raw.pois {
            let pos = [p.x as f32 * 0.1, p.y as f32 * 0.1];
            out.tile_pois[slot_of(tiles, pos[0], pos[1])].push(out.pois.len() as u32);
            out.pois.push(MapPoi {
                kind: p.k,
                name: p.n,
                pos,
            });
        }
        out
    }

    /// World meters of the chunk's south-west corner.
    pub fn origin_m(&self) -> [f64; 2] {
        let s = self.level.size_m();
        [f64::from(self.chunk[0]) * s, f64::from(self.chunk[1]) * s]
    }

    pub fn contains_tile(&self, tid: [i32; 2]) -> bool {
        self.level.chunk_of(tid) == self.chunk
    }

    fn tile_slot(&self, tid: [i32; 2]) -> usize {
        let t = self.level.tiles();
        (tid[1].rem_euclid(t) * t + tid[0].rem_euclid(t)) as usize
    }

    pub fn roads_near_tile(&self, tid: [i32; 2]) -> impl Iterator<Item = (u32, &MapRoad)> {
        self.tile_roads[self.tile_slot(tid)]
            .iter()
            .map(|&i| (i, &self.roads[i as usize]))
    }

    pub fn rails_near_tile(&self, tid: [i32; 2]) -> impl Iterator<Item = &MapRail> {
        self.tile_rails[self.tile_slot(tid)]
            .iter()
            .map(|&i| &self.rails[i as usize])
    }

    pub fn buildings_in_tile(&self, tid: [i32; 2]) -> impl Iterator<Item = &MapBuilding> {
        self.tile_buildings[self.tile_slot(tid)]
            .iter()
            .map(|&i| &self.buildings[i as usize])
    }

    pub fn pois_in_tile(&self, tid: [i32; 2]) -> impl Iterator<Item = &MapPoi> {
        self.tile_pois[self.tile_slot(tid)]
            .iter()
            .map(|&i| &self.pois[i as usize])
    }

    pub fn name(&self, idx: Option<u32>) -> Option<&MapName> {
        self.names.get(idx? as usize)
    }

    /// Bilinear terrain height at chunk-local meters (clamped to the chunk).
    pub fn height_local(&self, x: f32, y: f32) -> f32 {
        bilinear(&self.heights_m, self.terrain_res, x / self.level.size_m() as f32, y / self.level.size_m() as f32)
    }

    pub fn cover_local(&self, x: f32, y: f32) -> Cover {
        let cell = self.level.size_m() as f32 / self.cover_res as f32;
        let max = self.cover_res as i32 - 1;
        let cx = ((x / cell).floor() as i32).clamp(0, max) as usize;
        let cy = ((y / cell).floor() as i32).clamp(0, max) as usize;
        self.cover[cy * self.cover_res + cx]
    }
}

/// The chunks around a tile. Roads shape the ground up to [`ROAD_INFLUENCE_M`] away, so a tile at the edge of a
/// chunk also reads the terrain next door; with it, tiles on both sides of the border come out the same.
#[derive(Debug, Default)]
pub struct MapView<'a> {
    region: Vec<&'a MapChunk>,
    city: Vec<&'a MapChunk>,
}

impl<'a> MapView<'a> {
    pub fn new(chunks: impl IntoIterator<Item = &'a MapChunk>) -> Self {
        let mut out = Self::default();
        for c in chunks {
            match c.level {
                ChunkLevel::Region => out.region.push(c),
                ChunkLevel::City => out.city.push(c),
            }
        }
        out
    }

    /// Chunks a tile depends on: its own and those of the tiles next to it.
    pub fn needs(level: ChunkLevel, tid: [i32; 2]) -> impl Iterator<Item = [i32; 2]> {
        let (lo, hi) = (level.chunk_of([tid[0] - 1, tid[1] - 1]), level.chunk_of([tid[0] + 1, tid[1] + 1]));
        (lo[1]..=hi[1]).flat_map(move |y| (lo[0]..=hi[0]).map(move |x| [x, y]))
    }

    pub fn chunks(&self, level: ChunkLevel) -> impl Iterator<Item = &'a MapChunk> + '_ {
        match level {
            ChunkLevel::Region => &self.region,
            ChunkLevel::City => &self.city,
        }
        .iter()
        .copied()
    }

    pub fn chunk(&self, level: ChunkLevel, tid: [i32; 2]) -> Option<&'a MapChunk> {
        self.chunks(level).find(|c| c.contains_tile(tid))
    }

    /// Best chunk for a point in the coordinates of tile `tid`, and the point in its coordinates.
    fn at(&self, tid: [i32; 2], p: [f32; 2]) -> Option<(&'a MapChunk, [f32; 2])> {
        let size = TILE_SIZE_M as f32;
        let t = [0, 1].map(|k| tid[k] + (p[k] / size).floor() as i32);
        let c = self.chunk(ChunkLevel::City, t).or_else(|| self.chunk(ChunkLevel::Region, t))?;
        let n = c.level.tiles();
        Some((c, [0, 1].map(|k| (tid[k] - c.chunk[k] * n) as f32 * size + p[k])))
    }

    /// Terrain height at a point in the coordinates of tile `tid`.
    pub fn height(&self, tid: [i32; 2], p: [f32; 2]) -> Option<f32> {
        self.at(tid, p).map(|(c, q)| c.height_local(q[0], q[1]))
    }

    pub fn cover(&self, tid: [i32; 2], p: [f32; 2]) -> Option<Cover> {
        self.at(tid, p).map(|(c, q)| c.cover_local(q[0], q[1]))
    }
}

fn slot_of(tiles: i32, x: f32, y: f32) -> usize {
    let t = |v: f32| ((v / TILE_SIZE_M as f32).floor() as i32).clamp(0, tiles - 1);
    (t(y) * tiles + t(x)) as usize
}

fn index_line(slots: &mut [Vec<u32>], tiles: i32, pts: &[[f32; 2]], margin: f32, id: usize) {
    let size = TILE_SIZE_M as f32;
    for seg in pts.windows(2) {
        let lo = |a: f32, b: f32| (((a.min(b) - margin) / size).floor() as i32).max(0);
        let hi = |a: f32, b: f32| (((a.max(b) + margin) / size).floor() as i32).min(tiles - 1);
        for ty in lo(seg[0][1], seg[1][1])..=hi(seg[0][1], seg[1][1]) {
            for tx in lo(seg[0][0], seg[1][0])..=hi(seg[0][0], seg[1][0]) {
                let slot = &mut slots[(ty * tiles + tx) as usize];
                if slot.last() != Some(&(id as u32)) {
                    slot.push(id as u32);
                }
            }
        }
    }
}

/// Bilinear sample of a row-major square grid at normalized coordinates `0..=1`.
pub fn bilinear(grid: &[f32], res: usize, u: f32, v: f32) -> f32 {
    let max = (res - 1) as f32;
    let fx = (u * max).clamp(0.0, max);
    let fy = (v * max).clamp(0.0, max);
    let x0 = (fx as usize).min(res - 2);
    let y0 = (fy as usize).min(res - 2);
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let at = |x: usize, y: usize| grid[y * res + x];
    let a = at(x0, y0) + (at(x0 + 1, y0) - at(x0, y0)) * tx;
    let b = at(x0, y0 + 1) + (at(x0 + 1, y0 + 1) - at(x0, y0 + 1)) * tx;
    a + (b - a) * ty
}

// ---------------------------------------------------------------------------
// Overview grid and index
// ---------------------------------------------------------------------------

/// County samples per terrain sample and axis.
const COUNTY_DIV: usize = 4;

/// Taiwan-wide coarse terrain plus county raster (`assets/map/overview.map.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MapOverviewV1 {
    pub schema_version: String,
    /// Sample spacing in meters; sample `(0, 0)` sits on the world origin.
    pub spacing_m: u32,
    pub size: [u32; 2],
    /// Row-major meters, delta-encoded; sea samples are negative.
    pub heights: Vec<i32>,
    pub counties: Vec<String>,
    /// Run-length pairs `county index + 1 (0 = none), count` on a grid [`COUNTY_DIV`] times finer than the
    /// heights: `(size - 1) * COUNTY_DIV + 1` samples per axis.
    pub county_rle: Vec<u32>,
}

/// List of available chunk files, so the client never requests a missing file.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MapIndexV1 {
    pub schema_version: String,
    pub attribution: String,
    pub region: Vec<[i32; 2]>,
    pub city: Vec<[i32; 2]>,
}

/// Decoded overview.
#[derive(Debug, Clone)]
pub struct MapOverview {
    pub spacing_m: f64,
    pub size: [usize; 2],
    pub heights_m: Vec<f32>,
    counties: Vec<String>,
    county: Vec<u8>,
}

impl MapOverview {
    pub fn from_json_slice(raw: &[u8]) -> Result<Self, ContractError> {
        let doc: MapOverviewV1 = serde_json::from_slice(raw)?;
        let size = [doc.size[0] as usize, doc.size[1] as usize];
        let cells = size[0] * size[1];
        if size[0] < 2 || size[1] < 2 || doc.spacing_m == 0 || doc.heights.len() != cells {
            return Err(invalid("overview.heights", "length must equal size[0] * size[1]"));
        }
        let mut acc = 0i32;
        let heights_m = doc
            .heights
            .iter()
            .map(|d| {
                acc += d;
                acc as f32
            })
            .collect();
        let cells = ((size[0] - 1) * COUNTY_DIV + 1) * ((size[1] - 1) * COUNTY_DIV + 1);
        let mut county = Vec::with_capacity(cells);
        for pair in doc.county_rle.as_chunks::<2>().0 {
            if pair[0] as usize > doc.counties.len() || county.len() + pair[1] as usize > cells {
                return Err(invalid("overview.county_rle", "index or length out of range"));
            }
            county.extend(std::iter::repeat_n(pair[0] as u8, pair[1] as usize));
        }
        if county.len() != cells {
            return Err(invalid("overview.county_rle", "must cover every cell"));
        }
        Ok(Self {
            spacing_m: f64::from(doc.spacing_m),
            size,
            heights_m,
            counties: doc.counties,
            county,
        })
    }

    pub fn height(&self, east_m: f64, north_m: f64) -> f32 {
        let fx = (east_m / self.spacing_m).clamp(0.0, (self.size[0] - 1) as f64);
        let fy = (north_m / self.spacing_m).clamp(0.0, (self.size[1] - 1) as f64);
        let x0 = (fx as usize).min(self.size[0] - 2);
        let y0 = (fy as usize).min(self.size[1] - 2);
        let (tx, ty) = ((fx - x0 as f64) as f32, (fy - y0 as f64) as f32);
        let at = |x: usize, y: usize| self.heights_m[y * self.size[0] + x];
        let a = at(x0, y0) + (at(x0 + 1, y0) - at(x0, y0)) * tx;
        let b = at(x0, y0 + 1) + (at(x0 + 1, y0 + 1) - at(x0, y0 + 1)) * tx;
        a + (b - a) * ty
    }

    /// Official county name at a world position, if on land.
    pub fn county(&self, east_m: f64, north_m: f64) -> Option<&str> {
        let cell = self.spacing_m / COUNTY_DIV as f64;
        let [nx, ny] = self.size.map(|n| (n - 1) * COUNTY_DIV + 1);
        let (x, y) = ((east_m / cell).round(), (north_m / cell).round());
        if x < 0.0 || y < 0.0 || x >= nx as f64 || y >= ny as f64 {
            return None;
        }
        let code = self.county[y as usize * nx + x as usize] as usize;
        self.counties.get(code.checked_sub(1)?).map(String::as_str)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Small hand-written city chunk used by several test modules: flat ground at 10 m, a river on the
    /// west edge, one avenue with a bridge, one lane and one building with a shop.
    pub(crate) fn sample_city_chunk() -> MapChunkV1 {
        let res = 65u32;
        let mut heights_dm = vec![0; (res * res) as usize];
        heights_dm[0] = 100;
        MapChunkV1 {
            schema_version: SCHEMA_VERSION_V1.to_string(),
            level: ChunkLevel::City,
            chunk: [10, 20],
            terrain: ChunkTerrain { resolution: res, heights_dm },
            cover: ChunkCover {
                resolution: 64,
                rle: (0..64).flat_map(|_| [1, 4, 5, 60]).collect(),
            },
            names: vec!["忠孝路|Zhongxiao Rd.".into(), "公園巷".into(), "阿明麵店".into()],
            roads: vec![
                ChunkRoad {
                    c: RoadClass::Arterial,
                    n: Some(0),
                    r: Some("台1".into()),
                    l: [2, 2],
                    w: 160,
                    s: 50,
                    f: 0,
                    p: vec![1000, 1280, 1500, 0, 2500, 0, 5240, 0],
                    z: vec![],
                },
                ChunkRoad {
                    c: RoadClass::Residential,
                    n: Some(1),
                    r: None,
                    l: [1, 1],
                    w: 60,
                    s: 30,
                    f: 0,
                    p: vec![2500, 1280, 0, 2000],
                    z: vec![],
                },
                ChunkRoad {
                    c: RoadClass::Motorway,
                    n: None,
                    r: Some("1".into()),
                    l: [3, 0],
                    w: 140,
                    s: 100,
                    f: ROAD_ONEWAY | ROAD_BRIDGE,
                    p: vec![0, 2000, 5000, 0, 5240, 0],
                    z: vec![180, 190, 180],
                },
            ],
            rails: vec![],
            buildings: vec![ChunkBuilding {
                i: 77,
                u: BuildingUsage::Restaurant,
                f: 4,
                n: None,
                s: vec![(ShopKind::Restaurant, Some(2))],
                p: vec![1400, 1420, 120, 0, 0, 150, -120, 0],
            }],
            pois: vec![ChunkPoi {
                k: PoiKind::TrafficSignal,
                n: None,
                x: 2500,
                y: 1300,
            }],
        }
    }

    #[test]
    fn chunk_round_trips_and_decodes_to_meters() {
        let raw = sample_city_chunk();
        let text = serde_json::to_vec(&raw).unwrap();
        let back = MapChunkV1::from_json_slice(&text).unwrap();
        assert_eq!(raw, back);

        let chunk = MapChunk::decode(&back);
        assert_eq!(chunk.origin_m(), [10_240.0, 20_480.0]);
        assert!((chunk.height_local(500.0, 500.0) - 10.0).abs() < 1e-3);
        assert_eq!(chunk.cover_local(10.0, 500.0), Cover::Water);
        assert_eq!(chunk.cover_local(500.0, 500.0), Cover::Urban);
        assert_eq!(chunk.roads[0].pts[3], [1024.0, 128.0]);
        assert_eq!(chunk.name(Some(0)).unwrap().en.as_deref(), Some("Zhongxiao Rd."));
        // The avenue touches the whole southern tile row, the building sits in tile (0, 0).
        assert_eq!(chunk.roads_near_tile([43, 80]).filter(|(_, r)| r.class == RoadClass::Arterial).count(), 1);
        assert_eq!(chunk.buildings_in_tile([40, 80]).count(), 1);
        assert_eq!(chunk.buildings_in_tile([41, 80]).count(), 0);
    }

    #[test]
    fn malformed_chunks_are_rejected() {
        let mut bad = sample_city_chunk();
        bad.cover.rle[1] = 5;
        assert!(bad.validate().is_err());
        let mut bad = sample_city_chunk();
        bad.roads[0].n = Some(99);
        assert!(bad.validate().is_err());
        let mut bad = sample_city_chunk();
        bad.roads[2].z.pop();
        assert!(bad.validate().is_err());
        let mut bad = sample_city_chunk();
        bad.terrain.heights_dm.pop();
        assert!(bad.validate().is_err());
    }

    #[test]
    fn levels_map_tiles_to_chunks_and_paths() {
        assert_eq!(ChunkLevel::Region.chunk_of([31, 16]), [1, 1]);
        assert_eq!(ChunkLevel::City.chunk_of([31, 16]), [7, 4]);
        assert_eq!(ChunkLevel::City.asset_path([7, 4]), "map/city/7_4.chunk.json");
    }

    #[test]
    fn overview_samples_heights_and_counties() {
        let doc = MapOverviewV1 {
            schema_version: "1.0".into(),
            spacing_m: 512,
            size: [2, 2],
            heights: vec![0, 100, 0, 100],
            counties: vec!["臺北市".into()],
            county_rle: vec![0, 1, 1, 24],
        };
        let ov = MapOverview::from_json_slice(&serde_json::to_vec(&doc).unwrap()).unwrap();
        assert!((ov.height(256.0, 0.0) - 50.0).abs() < 1e-3);
        assert!((ov.height(512.0, 512.0) - 200.0).abs() < 1e-3);
        assert_eq!(ov.county(512.0, 512.0), Some("臺北市"));
        assert_eq!(ov.county(0.0, 0.0), None);
    }
}
