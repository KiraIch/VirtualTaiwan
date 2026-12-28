//! Taiwan-wide world frame, administrative labels, travel hubs and the asset-free fallback generator.
//!
//! The world covers **1120 × 1536 tiles (286.7 km × 393.2 km)** at 1:1 scale: the whole main island,
//! Penghu, Lanyu, Ludao and Xiaoliuqiu. Real terrain, roads, rivers and buildings come from the baked
//! chunks (see [`crate::map_chunk`]); [`generate_regional_tile`] only exists so the game still runs when
//! no baked data is present.
//!
//! Pure headless implementation with zero rendering, windowing, or audio dependencies.

use crate::contracts::{
    compute_building_seed, BuildingFootprint, BuildingUsage, Intersection, RoadClass, RoadSegment,
    TerrainData, TileProp, TileV1, SCHEMA_VERSION_V1, TILE_SIZE_M,
};
use crate::geo::{latlon_to_tm2, tm2_to_latlon, WORLD_ORIGIN_TM2};
use crate::pcg_interior::SplitMix64;
use crate::road_graph::point_in_polygon;

/// Total tiles along the East–West axis (1120 × 256 m = 286.72 km).
pub const REGION_TILES_X: i32 = 1120;
/// Total tiles along the North–South axis (1536 × 256 m = 393.216 km).
pub const REGION_TILES_Y: i32 = 1536;
/// Total regional width in meters.
pub const REGION_WORLD_X_M: f64 = REGION_TILES_X as f64 * TILE_SIZE_M;
/// Total regional height in meters.
pub const REGION_WORLD_Y_M: f64 = REGION_TILES_Y as f64 * TILE_SIZE_M;

/// Default spawn point: Roosevelt Rd. in front of the NTU main gate / MRT Gongguan (lat, lon).
pub const SPAWN_LATLON: [f64; 2] = [25.01660, 121.53345];

/// Returns true if tile `[tx, ty]` lies within the world bounds.
pub const fn is_in_region(tx: i32, ty: i32) -> bool {
    tx >= 0 && tx < REGION_TILES_X && ty >= 0 && ty < REGION_TILES_Y
}

/// Tile containing world meters `[east_m, north_m]`.
pub fn tile_at(east_m: f64, north_m: f64) -> [i32; 2] {
    [
        (east_m / TILE_SIZE_M).floor() as i32,
        (north_m / TILE_SIZE_M).floor() as i32,
    ]
}

/// Administrative counties / special municipalities covered by the world.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum County {
    Taipei,
    NewTaipei,
    Keelung,
    Taoyuan,
    HsinchuCity,
    HsinchuCounty,
    Miaoli,
    Taichung,
    Changhua,
    Nantou,
    Yunlin,
    ChiayiCity,
    ChiayiCounty,
    Tainan,
    Kaohsiung,
    Pingtung,
    Yilan,
    Hualien,
    Taitung,
    Penghu,
}

impl County {
    pub const ALL: [Self; 20] = [
        Self::Taipei,
        Self::NewTaipei,
        Self::Keelung,
        Self::Taoyuan,
        Self::HsinchuCity,
        Self::HsinchuCounty,
        Self::Miaoli,
        Self::Taichung,
        Self::Changhua,
        Self::Nantou,
        Self::Yunlin,
        Self::ChiayiCity,
        Self::ChiayiCounty,
        Self::Tainan,
        Self::Kaohsiung,
        Self::Pingtung,
        Self::Yilan,
        Self::Hualien,
        Self::Taitung,
        Self::Penghu,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Taipei => "台北市",
            Self::NewTaipei => "新北市",
            Self::Keelung => "基隆市",
            Self::Taoyuan => "桃園市",
            Self::HsinchuCity => "新竹市",
            Self::HsinchuCounty => "新竹縣",
            Self::Miaoli => "苗栗縣",
            Self::Taichung => "台中市",
            Self::Changhua => "彰化縣",
            Self::Nantou => "南投縣",
            Self::Yunlin => "雲林縣",
            Self::ChiayiCity => "嘉義市",
            Self::ChiayiCounty => "嘉義縣",
            Self::Tainan => "台南市",
            Self::Kaohsiung => "高雄市",
            Self::Pingtung => "屏東縣",
            Self::Yilan => "宜蘭縣",
            Self::Hualien => "花蓮縣",
            Self::Taitung => "台東縣",
            Self::Penghu => "澎湖縣",
        }
    }

    /// Match an administrative name as written in OpenStreetMap (`臺` and `台` are equivalent).
    pub fn from_name(name: &str) -> Option<Self> {
        let folded = name.replace('臺', "台");
        Self::ALL.into_iter().find(|c| folded.starts_with(c.label()))
    }
}

/// Real-world anchor hub used for labels, travel destinations and the fallback generator.
#[derive(Debug, Clone, Copy)]
pub struct DistrictHub {
    pub county: County,
    pub name: &'static str,
    pub name_en: &'static str,
    pub lat: f64,
    pub lon: f64,
    pub urban_radius_m: f64,
    pub max_floors: u32,
    pub arterial_name: &'static str,
    pub cross_street_name: &'static str,
}

#[allow(clippy::too_many_arguments)]
const fn hub(
    county: County,
    name: &'static str,
    name_en: &'static str,
    lat: f64,
    lon: f64,
    urban_radius_m: f64,
    max_floors: u32,
    arterial_name: &'static str,
    cross_street_name: &'static str,
) -> DistrictHub {
    DistrictHub {
        county,
        name,
        name_en,
        lat,
        lon,
        urban_radius_m,
        max_floors,
        arterial_name,
        cross_street_name,
    }
}

/// Hand-picked hubs spanning every county of the world. The first 14 are the original 北北基桃宜 set.
pub const DISTRICT_HUBS: &[DistrictHub] = &[
    hub(County::Taipei, "公館／台大", "Gongguan / NTU", 25.0166, 121.53345, 3_500.0, 12, "羅斯福路四段", "新生南路三段"),
    hub(County::Taipei, "台北 101 信義", "Taipei 101", 25.0330, 121.5628, 4_500.0, 20, "信義路五段", "松智路"),
    hub(County::Taipei, "台北車站", "Taipei Main Station", 25.0459, 121.5169, 5_000.0, 16, "忠孝西路一段", "重慶南路一段"),
    hub(County::Taipei, "陽明山", "Yangmingshan", 25.1560, 121.5470, 1_500.0, 3, "陽金公路", "竹子湖路"),
    hub(County::NewTaipei, "板橋新板特區", "Banqiao", 25.0143, 121.4637, 5_000.0, 16, "文化路一段", "縣民大道二段"),
    hub(County::NewTaipei, "淡水老街", "Tamsui Old Street", 25.1697, 121.4417, 3_200.0, 7, "中正路", "中山路"),
    hub(County::NewTaipei, "九份山城", "Jiufen", 25.1099, 121.8452, 2_000.0, 4, "基山街", "豎崎路"),
    hub(County::NewTaipei, "新店碧潭", "Bitan, Xindian", 24.9570, 121.5365, 3_500.0, 10, "北新路一段", "新店路"),
    hub(County::Keelung, "基隆港廟口", "Keelung Harbor", 25.1283, 121.7415, 4_000.0, 10, "忠一路", "仁三路"),
    hub(County::Taoyuan, "桃園國際機場", "Taoyuan Airport", 25.0797, 121.2342, 4_500.0, 5, "航站南路", "航站北路"),
    hub(County::Taoyuan, "桃園車站", "Taoyuan Station", 24.9892, 121.3135, 6_000.0, 12, "復興路", "中正路"),
    hub(County::Yilan, "礁溪溫泉", "Jiaoxi Hot Springs", 24.8270, 121.7715, 3_000.0, 8, "礁溪路五段", "中山路二段"),
    hub(County::Yilan, "宜蘭市", "Yilan City", 24.7546, 121.7580, 4_000.0, 8, "中山路三段", "舊城北路"),
    hub(County::Yilan, "羅東夜市", "Luodong Night Market", 24.6770, 121.7685, 3_500.0, 7, "興東路", "民權路"),
    hub(County::HsinchuCity, "新竹城隍廟", "Hsinchu", 24.8045, 120.9660, 5_000.0, 12, "中山路", "北門街"),
    hub(County::HsinchuCounty, "竹北高鐵", "Hsinchu HSR", 24.8080, 121.0403, 4_000.0, 14, "光明六路", "高鐵七路"),
    hub(County::Miaoli, "苗栗車站", "Miaoli", 24.5703, 120.8223, 3_000.0, 8, "中正路", "為公路"),
    hub(County::Taichung, "台中歌劇院", "Taichung Theater", 24.1628, 120.6405, 6_000.0, 20, "台灣大道三段", "惠來路二段"),
    hub(County::Taichung, "台中車站", "Taichung Station", 24.1369, 120.6850, 5_000.0, 14, "台灣大道一段", "建國路"),
    hub(County::Taichung, "高美濕地", "Gaomei Wetlands", 24.3120, 120.5497, 1_200.0, 3, "護岸路", "高美路"),
    hub(County::Changhua, "彰化車站", "Changhua", 24.0817, 120.5385, 3_500.0, 9, "中正路", "光復路"),
    hub(County::Nantou, "日月潭水社", "Sun Moon Lake", 23.8650, 120.9110, 1_200.0, 6, "中山路", "名勝街"),
    hub(County::Yunlin, "斗六車站", "Douliu", 23.7118, 120.5410, 3_000.0, 8, "雲林路", "中山路"),
    hub(County::ChiayiCity, "嘉義文化路", "Chiayi", 23.4790, 120.4490, 4_000.0, 9, "中山路", "文化路"),
    hub(County::ChiayiCounty, "阿里山", "Alishan", 23.5105, 120.8050, 900.0, 3, "阿里山公路", "祝山林道"),
    hub(County::Tainan, "台南赤崁樓", "Chihkan Tower, Tainan", 22.9973, 120.2025, 5_000.0, 10, "民族路二段", "赤嵌街"),
    hub(County::Tainan, "安平古堡", "Anping", 23.0013, 120.1606, 2_500.0, 6, "安平路", "國勝路"),
    hub(County::Kaohsiung, "高雄 85 大樓", "Kaohsiung 85", 22.6115, 120.3003, 6_000.0, 20, "三多四路", "自強三路"),
    hub(County::Kaohsiung, "左營蓮池潭", "Lotus Pond", 22.6790, 120.2925, 4_000.0, 12, "翠華路", "勝利路"),
    hub(County::Kaohsiung, "駁二藝術特區", "Pier-2", 22.6200, 120.2818, 4_000.0, 12, "大勇路", "公園二路"),
    hub(County::Pingtung, "墾丁大街", "Kenting", 21.9462, 120.7977, 1_200.0, 5, "墾丁路", "文化巷"),
    hub(County::Pingtung, "鵝鑾鼻燈塔", "Eluanbi Lighthouse", 21.9022, 120.8527, 700.0, 2, "燈塔路", "鵝鑾路"),
    hub(County::Hualien, "花蓮東大門", "Hualien", 23.9752, 121.6110, 4_000.0, 9, "中山路", "中華路"),
    hub(County::Hualien, "太魯閣長春祠", "Taroko Gorge", 24.1622, 121.6085, 500.0, 2, "中橫公路", "台 8 線"),
    hub(County::Hualien, "清水斷崖", "Qingshui Cliff", 24.2170, 121.6890, 300.0, 2, "蘇花公路", "台 9 線"),
    hub(County::Taitung, "台東市區", "Taitung", 22.7540, 121.1465, 3_500.0, 7, "中華路一段", "正氣路"),
    hub(County::Penghu, "馬公天后宮", "Magong, Penghu", 23.5652, 119.5640, 2_500.0, 6, "中正路", "惠安路"),
];

/// Convert WGS-84 `(lat, lon)` to regional world meters `[east_m, north_m]`.
pub fn latlon_to_world_region(lat: f64, lon: f64) -> [f64; 2] {
    let [e, n] = latlon_to_tm2(lat, lon);
    [e - WORLD_ORIGIN_TM2[0], n - WORLD_ORIGIN_TM2[1]]
}

/// Convert regional world meters `[east_m, north_m]` back to WGS-84 `(lat, lon)`.
pub fn world_region_to_latlon(east_m: f64, north_m: f64) -> [f64; 2] {
    tm2_to_latlon(east_m + WORLD_ORIGIN_TM2[0], north_m + WORLD_ORIGIN_TM2[1])
}

fn nearest_hub(east_m: f64, north_m: f64) -> (&'static DistrictHub, f64) {
    let mut best = &DISTRICT_HUBS[0];
    let mut best_d2 = f64::MAX;
    for hub in DISTRICT_HUBS {
        let [hx, hy] = latlon_to_world_region(hub.lat, hub.lon);
        let d2 = (east_m - hx).powi(2) + (north_m - hy).powi(2);
        if d2 < best_d2 {
            best_d2 = d2;
            best = hub;
        }
    }
    (best, best_d2.sqrt())
}

/// Identify the county and nearest district/landmark name at regional world meters.
pub fn county_and_district_at(east_m: f64, north_m: f64) -> (County, &'static str) {
    let (hub, _dist) = nearest_hub(east_m, north_m);
    (hub.county, hub.name)
}

#[inline]
fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Simplified main-island outline (`[lon, lat]`), only used by the asset-free fallback terrain.
const FALLBACK_COAST: [[f64; 2]; 35] = [
    [121.537, 25.298],
    [121.690, 25.210],
    [121.770, 25.155],
    [121.920, 25.125],
    [122.005, 25.010],
    [121.870, 24.900],
    [121.830, 24.720],
    [121.870, 24.590],
    [121.770, 24.310],
    [121.650, 24.120],
    [121.625, 23.970],
    [121.530, 23.600],
    [121.390, 23.100],
    [121.170, 22.740],
    [120.970, 22.470],
    [120.890, 22.200],
    [120.858, 21.890],
    [120.735, 21.920],
    [120.700, 22.100],
    [120.580, 22.370],
    [120.440, 22.470],
    [120.255, 22.610],
    [120.180, 22.850],
    [120.040, 23.020],
    [120.100, 23.300],
    [120.130, 23.600],
    [120.170, 23.850],
    [120.370, 24.070],
    [120.500, 24.300],
    [120.700, 24.600],
    [120.910, 24.850],
    [121.060, 25.050],
    [121.220, 25.110],
    [121.390, 25.160],
    [121.460, 25.240],
];

/// `(lat, lon, ridge height m)` spine of the Central Mountain / Xueshan ranges for the fallback terrain.
const FALLBACK_RIDGE: [(f64, f64, f64); 10] = [
    (24.80, 121.50, 1_300.0),
    (24.58, 121.42, 2_500.0),
    (24.38, 121.25, 3_500.0),
    (24.10, 121.28, 3_300.0),
    (23.70, 121.15, 3_100.0),
    (23.47, 120.98, 3_700.0),
    (23.20, 121.00, 3_200.0),
    (22.90, 120.90, 2_800.0),
    (22.60, 120.76, 2_700.0),
    (22.20, 120.80, 600.0),
];

/// Asset-free fallback elevation in meters: island outline, central ridge and flattened hubs.
///
/// Real terrain comes from the 20 m government DTM baked into the map chunks.
pub fn regional_elevation_m(east_m: f64, north_m: f64) -> f32 {
    let [lat, lon] = world_region_to_latlon(east_m, north_m);
    let (hub, hub_dist) = nearest_hub(east_m, north_m);
    let on_land = point_in_polygon([lon, lat], &FALLBACK_COAST) || hub_dist < hub.urban_radius_m.min(1_500.0);
    if !on_land {
        return -6.0;
    }
    let mut ridge = 0.0_f64;
    for pair in FALLBACK_RIDGE.windows(2) {
        let (la0, lo0, h0) = pair[0];
        let (la1, lo1, h1) = pair[1];
        let (dx, dy) = ((lo1 - lo0) * 0.915, la1 - la0);
        let (px, py) = ((lon - lo0) * 0.915, lat - la0);
        let t = ((px * dx + py * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        let d2 = (px - t * dx).powi(2) + (py - t * dy).powi(2);
        ridge = ridge.max((h0 + (h1 - h0) * t) * (-d2 / (2.0 * 0.13 * 0.13)).exp());
    }
    let ripple = 1.0 + 0.18 * (east_m * 0.0011).sin() * (north_m * 0.0013).cos();
    let flatten = smoothstep(hub.urban_radius_m * 0.8, hub.urban_radius_m * 2.2, hub_dist);
    (10.0 + ridge * ripple * flatten) as f32
}

/// Deterministically synthesize a contract-valid 256m × 256m placeholder tile for `[tx, ty]`.
///
/// Only used when no baked chunk covers the tile. Adjacent land tiles share exact border endpoints
/// `(0, 128)`, `(256, 128)`, `(128, 0)`, and `(128, 256)` so stitched blocks stay connected.
pub fn generate_regional_tile(tx: i32, ty: i32) -> TileV1 {
    let origin_east = f64::from(tx) * TILE_SIZE_M;
    let origin_north = f64::from(ty) * TILE_SIZE_M;
    let [origin_lat, origin_lon] = world_region_to_latlon(origin_east, origin_north);

    // 17×17 DEM grid (16m spacing).
    let res: u32 = 17;
    let step = TILE_SIZE_M / f64::from(res - 1);
    let mut heights_m = Vec::with_capacity((res * res) as usize);
    for row in 0..res {
        for col in 0..res {
            heights_m.push(regional_elevation_m(
                origin_east + f64::from(col) * step,
                origin_north + f64::from(row) * step,
            ));
        }
    }
    let min_elev = heights_m.iter().copied().fold(f32::MAX, f32::min);
    let max_elev = heights_m.iter().copied().fold(f32::MIN, f32::max);

    let center_east = origin_east + TILE_SIZE_M * 0.5;
    let center_north = origin_north + TILE_SIZE_M * 0.5;
    let center_elev = regional_elevation_m(center_east, center_north);

    let mut tile = TileV1 {
        schema_version: SCHEMA_VERSION_V1.to_string(),
        tile_id: [tx, ty],
        origin_lat,
        origin_lon,
        tile_size_m: TILE_SIZE_M,
        terrain: TerrainData {
            resolution: res,
            heights_m,
            min_elevation_m: min_elev,
            max_elevation_m: max_elev,
            heightmap_file: None,
        },
        roads: Vec::new(),
        intersections: Vec::new(),
        buildings: Vec::new(),
        props: Vec::new(),
    };
    // Ocean tiles stay bare seabed.
    if center_elev < 0.5 {
        return tile;
    }

    let (hub, hub_dist_m) = nearest_hub(center_east, center_north);
    let seed = ((tx as u64).wrapping_mul(73_856_093)) ^ ((ty as u64).wrapping_mul(19_349_663)) ^ 0x9E37_79B9_7F4A_7C15;
    let mut rng = SplitMix64::new(seed);

    let is_mountain = center_elev > 220.0;
    let is_urban = !is_mountain && hub_dist_m <= hub.urban_radius_m;
    let slope_m = max_elev - min_elev;

    let (ew_name, ns_name) = if is_mountain {
        ("山區產業道路", "山區連絡道")
    } else {
        (hub.arterial_name, hub.cross_street_name)
    };
    let (road_class, road_width, speed_kph) = if is_urban {
        (RoadClass::Arterial, 14.0, 50.0)
    } else if is_mountain {
        (RoadClass::Service, 7.5, 35.0)
    } else {
        (RoadClass::Secondary, 10.0, 60.0)
    };
    let lanes = if is_urban { 2 } else { 1 };

    // Seamless cross-grid meeting exact midpoints on all 4 tile borders.
    let arms: [(&str, &str, [f64; 2], [f64; 2]); 4] = [
        ("ew_w", ew_name, [0.0, 128.0], [128.0, 128.0]),
        ("ew_e", ew_name, [128.0, 128.0], [256.0, 128.0]),
        ("ns_s", ns_name, [128.0, 0.0], [128.0, 128.0]),
        ("ns_n", ns_name, [128.0, 128.0], [128.0, 256.0]),
    ];
    for (suffix, name, a, b) in arms {
        tile.roads.push(RoadSegment {
            id: format!("r_{tx}_{ty}_{suffix}"),
            name: name.to_string(),
            road_class,
            oneway: false,
            lanes_forward: lanes,
            lanes_backward: lanes,
            speed_limit_kph: speed_kph,
            has_bus_lane: is_urban && hub.county == County::Taipei && suffix.starts_with("ew"),
            has_scooter_waiting_box: is_urban,
            width_m: road_width,
            centerline: vec![a, b],
        });
    }

    tile.intersections.push(Intersection {
        id: format!("i_{tx}_{ty}_c"),
        position: [128.0, 128.0],
        has_traffic_signal: is_urban || hub_dist_m < hub.urban_radius_m * 1.4,
        signal_cycle_s: 60.0 + ((tx.abs() + ty.abs()) % 3) as f32 * 15.0,
        has_scooter_two_stage_box: is_urban,
        connected_road_ids: tile.roads.iter().map(|r| r.id.clone()).collect(),
    });

    // Clean CCW building footprints inside the 4 safe quadrants.
    let building_density = if is_urban {
        4
    } else if !is_mountain && slope_m < 24.0 {
        2
    } else {
        usize::from(slope_m < 32.0)
    };
    let quadrants: [(f64, f64); 4] = [(36.0, 36.0), (158.0, 36.0), (36.0, 158.0), (158.0, 158.0)];

    for (q_idx, &(qx, qy)) in quadrants.iter().take(building_density).enumerate() {
        let w = 24.0 + f64::from(rng.next_f32()) * 28.0;
        let d = 22.0 + f64::from(rng.next_f32()) * 26.0;
        let x0 = qx + f64::from(rng.next_f32()) * 8.0;
        let y0 = qy + f64::from(rng.next_f32()) * 8.0;
        let x1 = (x0 + w).min(if qx < 128.0 { 112.0 } else { 242.0 });
        let y1 = (y0 + d).min(if qy < 128.0 { 112.0 } else { 242.0 });
        let [c_lat, c_lon] =
            world_region_to_latlon(origin_east + (x0 + x1) * 0.5, origin_north + (y0 + y1) * 0.5);

        let osm_id = 9_000_000_000_u64 + (tx.max(0) as u64) * 100_000 + (ty.max(0) as u64) * 10 + q_idx as u64;
        let usage = match (q_idx, hub.county) {
            (0, _) if is_urban => BuildingUsage::ConvenienceStore,
            (1, County::Taipei | County::NewTaipei) if is_urban => BuildingUsage::Commercial,
            (1 | 2, _) if is_urban => BuildingUsage::Restaurant,
            _ => BuildingUsage::Residential,
        };
        let min_floors = if is_urban { 3 } else { 2 };
        let max_floors = hub.max_floors.max(min_floors);
        let floors = min_floors + (rng.next_u64() as u32 % (max_floors - min_floors + 1));

        tile.buildings.push(BuildingFootprint {
            osm_id,
            name: Some(format!("{}・{}區 {} 號", hub.county.label(), hub.name, q_idx + 1)),
            centroid_lat: c_lat,
            centroid_lon: c_lon,
            footprint: vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]],
            floors,
            floor_height_m: if matches!(usage, BuildingUsage::Commercial | BuildingUsage::ConvenienceStore) {
                3.6
            } else {
                3.2
            },
            usage,
            has_arcade: is_urban,
            arcade_depth_m: if is_urban { 2.8 } else { 0.0 },
            arcade_sides: if is_urban { vec![0, 1] } else { Vec::new() },
            enterable: true,
            seed: compute_building_seed(osm_id, c_lat, c_lon),
        });
    }

    // Valid manifest street props along the central intersection.
    let mut push_prop = |suffix: &str, asset_id: &str, x: f64, y: f64| {
        let h = regional_elevation_m(origin_east + x, origin_north + y);
        tile.props.push(TileProp {
            uid: format!("p_{tx}_{ty}_{suffix}"),
            asset_id: asset_id.to_string(),
            position: [x as f32, h, y as f32],
            yaw_rad: 0.0,
            scale: [1.0, 1.0, 1.0],
        });
    };
    push_prop("lamp_sw", "tw_street_lamp", 118.0, 118.0);
    if is_urban {
        push_prop("sig_ne", "tw_traffic_light", 139.0, 139.0);
        push_prop("stop", "tw_bus_stop_pole", 96.0, 118.0);
    }

    tile
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::road_graph::{polygon_is_simple, terrain_is_valid, RoadGraph};

    #[test]
    fn all_counties_and_hubs_inside_region_and_above_sea_level() {
        assert!(DISTRICT_HUBS.len() >= 14 + 20);
        let mut seen_counties = Vec::new();
        for hub in DISTRICT_HUBS {
            let [east, north] = latlon_to_world_region(hub.lat, hub.lon);
            let [tx, ty] = tile_at(east, north);
            assert!(
                is_in_region(tx, ty),
                "hub {} out of bounds: tile ({tx}, {ty})",
                hub.name
            );
            let elev = regional_elevation_m(east, north);
            assert!(
                elev.is_finite() && elev >= 1.0,
                "hub {} should be dry land >= 1.0m, got {elev}",
                hub.name
            );
            if !seen_counties.contains(&hub.county) {
                seen_counties.push(hub.county);
            }
        }
        assert_eq!(seen_counties.len(), County::ALL.len());
    }

    #[test]
    fn county_names_match_osm_spellings() {
        assert_eq!(County::from_name("臺中市"), Some(County::Taichung));
        assert_eq!(County::from_name("台南市"), Some(County::Tainan));
        assert_eq!(County::from_name("新竹縣"), Some(County::HsinchuCounty));
        assert_eq!(County::from_name("福建省"), None);
    }

    #[test]
    fn generated_tiles_validate_and_stitch_cleanly_across_five_counties() {
        let representative_hubs = [
            "台北 101 信義",
            "板橋新板特區",
            "基隆港廟口",
            "桃園車站",
            "羅東夜市",
        ];

        for hub_name in representative_hubs {
            let hub = DISTRICT_HUBS
                .iter()
                .find(|h| h.name == hub_name)
                .expect("hub must exist");
            let [east, north] = latlon_to_world_region(hub.lat, hub.lon);
            let cx = (east / TILE_SIZE_M).floor() as i32;
            let cy = (north / TILE_SIZE_M).floor() as i32;

            let mut block = Vec::with_capacity(9);
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let tile = generate_regional_tile(cx + dx, cy + dy);
                    tile.validate().expect("generated tile must satisfy schema");
                    assert!(terrain_is_valid(&tile.terrain));
                    for b in &tile.buildings {
                        assert!(polygon_is_simple(&b.footprint));
                    }
                    // Determinism check
                    assert_eq!(tile, generate_regional_tile(cx + dx, cy + dy));
                    block.push(tile);
                }
            }

            let graph = RoadGraph::from_tiles(&block);
            let ratio = graph.connectivity_ratio();
            assert!(
                ratio > 0.98,
                "hub {hub_name} 3×3 stitched connectivity must exceed 0.98, got {ratio:.4}"
            );
        }
    }

    #[test]
    fn ocean_zones_generate_bare_seabed_tiles() {
        // Pacific east of Yilan and the Taiwan Strait west of Chiayi.
        let [px, py] = latlon_to_world_region(24.75, 122.08);
        let [sx, sy] = latlon_to_world_region(23.55, 119.85);
        for [e, n] in [[px, py], [sx, sy]] {
            let [tx, ty] = tile_at(e, n);
            assert!(is_in_region(tx, ty));
            let tile = generate_regional_tile(tx, ty);
            tile.validate().unwrap();
            assert!(tile.roads.is_empty());
            assert!(tile.buildings.is_empty());
        }
    }
}
