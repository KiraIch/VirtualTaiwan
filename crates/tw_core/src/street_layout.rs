//! Street furniture, vegetation and readable signs of a tile.
//!
//! Placement is deterministic and purely derived from the tile: lamps and trees follow the kerbs,
//! signals and name blades stand at junctions, gantries span motorways, and shop signs hang on the
//! street front of the building that owns them.

use crate::contracts::{BuildingUsage, RoadClass, TileV1, TILE_SIZE_M};
use crate::lots::Occupancy;
use crate::map_chunk::{Cover, MapChunk, PoiKind, ShopKind};
use crate::pcg_interior::SplitMix64;
use crate::world_tile::{point_segment, RoadStructure, TileDetail, GROUND_RES};

const SIZE: f32 = TILE_SIZE_M as f32;
/// Width of the pavement along arterial and secondary streets.
pub const SIDEWALK_M: f32 = 3.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ItemKind {
    StreetLamp,
    HighwayLamp,
    /// Broad-leaved street tree (banyan, camphor).
    Tree,
    Palm,
    /// Mountain forest tree.
    Conifer,
    Shrub,
    UtilityPole,
    /// Mast-arm vehicle signal; the variant is its [`crate::signals::offset_group`].
    TrafficSignal,
    BusStop,
    BikeDock,
    MetroExit,
    Scooter,
    ParkedCar,
    VendingMachine,
    Hydrant,
    TransformerBox,
    TrashBin,
    ConvexMirror,
    /// Green and red pair of post boxes.
    PostBox,
    /// Barriers and cones around a small excavation.
    RoadWorks,
    /// Keeps cars off the pavement at a crossing.
    Bollard,
    /// Kerbstones around the foot of an avenue tree.
    TreePit,
    /// Old banyan with aerial roots.
    Banyan,
    /// Tree in flower: the variant modulo 4 is golden shower, flame tree, cherry or flame tree.
    Blossom,
    Bamboo,
    /// Slender areca palm of the countryside.
    BetelPalm,
    Bench,
    /// Cart of a night market with canopy and bulbs.
    FoodStall,
    /// Incense burner between two stone lions in front of a temple.
    TempleCourt,
    /// Concrete tetrapods on the shore; `dir` points to the sea.
    Tetrapods,
    /// Sampan or fishing boat at anchor.
    Boat,
    /// Basketball court; `dir` runs along it.
    Court,
    /// Freeway eTag ETC gantry anchored on the outer shoulder.
    EtagGantry,
    /// Variable LED traffic message board (CMS) on motorways.
    CmsBoard,
    /// 100 m green-and-white freeway kilometre marker post.
    KmPost,
    /// Yellow/black water-filled crash attenuator barrels at ramp gores.
    CrashBarrel,
    /// Yellow/black tunnel clearance height-limit portal bar (4.2 m).
    HeightBar,
    /// Warm sodium-vapor wall lamp inside tunnels.
    TunnelLamp,
    /// Green illuminated tunnel SOS phone / exit cabinet.
    EmergencyBox,
    /// Freeway on-ramp metering traffic signal pole.
    RampMeter,
    /// Speed camera enforcement pole with warning plate.
    SpeedCam,
    /// Temporary steel trench cover plate laid flush on urban roads.
    SteelPlate,
    /// Roadside gas station island with twin dispensers, canopy, and price pylon.
    FuelPump,
    /// Gogoro-style GoStation scooter battery swap cabinet.
    BatterySwap,
    /// Green illuminated tunnel emergency parking bay marker.
    EmergencyBay,
    /// Smart solar-powered roadside parking meter pillar.
    ParkingMeter,
    /// Yellow/black rubber speed bump across local lanes.
    SpeedBump,
    /// Recessed asphalt pothole patch on older local streets.
    Pothole,
}

impl ItemKind {
    pub fn is_plant(self) -> bool {
        matches!(self, Self::Tree | Self::Palm | Self::Conifer | Self::Shrub | Self::Banyan | Self::Blossom | Self::Bamboo | Self::BetelPalm)
    }

    /// Broad-leaved crowns that shed leaves.
    pub fn is_leafy(self) -> bool {
        matches!(self, Self::Tree | Self::Banyan | Self::Blossom)
    }
}

/// Half length and half width of a basketball court.
pub const COURT_M: [f32; 2] = [14.0, 7.5];

/// Well-known night markets: latitude, longitude and radius in meters, all approximate.
const NIGHT_MARKETS: [(f64, f64, f64); 17] = [
    (25.0880, 121.5242, 170.0),  // 士林
    (25.0507, 121.5765, 190.0),  // 饒河街
    (25.0561, 121.5154, 130.0),  // 寧夏
    (25.0246, 121.5293, 110.0),  // 師大
    (25.0149, 121.5338, 90.0),   // 公館
    (25.0304, 121.5542, 130.0),  // 臨江街
    (25.0385, 121.4985, 110.0),  // 華西街
    (25.1283, 121.7434, 110.0),  // 基隆廟口
    (24.1795, 120.6460, 180.0),  // 逢甲
    (24.1490, 120.6850, 120.0),  // 一中街
    (23.4780, 120.4500, 130.0),  // 嘉義文化路
    (23.0115, 120.2005, 130.0),  // 臺南花園
    (22.6318, 120.3010, 170.0),  // 六合
    (22.6660, 120.3000, 120.0),  // 瑞豐
    (24.6767, 121.7700, 120.0),  // 羅東
    (23.9722, 121.6130, 130.0),  // 花蓮東大門
    (24.8042, 120.9655, 100.0),  // 新竹城隍廟
];

/// One placed object. `dir` is the horizontal unit vector the object faces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StreetItem {
    pub kind: ItemKind,
    pub pos: [f32; 3],
    pub dir: [f32; 2],
    /// 0..=255, used for size and color variation.
    pub variant: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SignKind {
    /// Green street name blade on a corner post.
    StreetName,
    /// Overhead motorway or expressway direction sign.
    Gantry,
    /// Horizontal board above a shopfront.
    ShopFascia,
    /// Vertical projecting sign, readable along the street.
    ShopVertical,
    /// Building, station or attraction name plate.
    Plate,
}

/// Text to draw on a sign face.
#[derive(Debug, Clone, PartialEq)]
pub struct SignText {
    pub kind: SignKind,
    pub zh: String,
    pub en: Option<String>,
    /// Route shield shown on gantries.
    pub route: Option<String>,
    pub shop: Option<ShopKind>,
    /// Center of the face.
    pub pos: [f32; 3],
    pub dir: [f32; 2],
    pub size: [f32; 2],
}

/// Invented storefront names for premises OSM does not name. None of them is a real chain.
pub fn generic_shop_name(kind: ShopKind, seed: u64) -> &'static str {
    let list: &[&str] = match kind {
        ShopKind::Convenience => &["便利商店", "好鄰居超商", "日日超商"],
        ShopKind::BubbleTea => &["珍珠奶茶", "手搖飲料", "青茶舖", "鮮奶茶專賣"],
        ShopKind::Restaurant => &["牛肉麵", "滷肉飯", "自助餐", "水餃館", "鍋貼", "小火鍋", "雞肉飯", "熱炒100", "鵝肉店"],
        ShopKind::Cafe => &["咖啡館", "巷口咖啡", "手沖咖啡"],
        ShopKind::Breakfast => &["早餐店", "豆漿大王", "晨間廚房", "永和豆漿"],
        ShopKind::Bakery => &["麵包坊", "烘焙屋", "糕餅舖"],
        ShopKind::Supermarket => &["生鮮超市", "超級市場"],
        ShopKind::Pharmacy => &["健保藥局", "大藥局", "中藥行"],
        ShopKind::Clinic => &["牙醫診所", "耳鼻喉科", "小兒科診所", "眼科診所"],
        ShopKind::Bank => &["銀行", "信用合作社"],
        ShopKind::Clothes => &["服飾店", "流行女裝", "鞋店"],
        ShopKind::Electronics => &["電器行", "手機通訊", "電腦維修"],
        ShopKind::Optician => &["眼鏡行"],
        ShopKind::HairSalon => &["美髮沙龍", "快速剪髮", "理髮廳"],
        ShopKind::ScooterRepair => &["機車行", "輪胎行", "汽機車保養"],
        ShopKind::Hardware => &["五金行", "水電材料", "油漆行"],
        ShopKind::Books => &["書局", "文具行", "影印輸出"],
        ShopKind::BetelNut => &["檳榔", "菸酒檳榔"],
        ShopKind::Hotel => &["商務旅館", "民宿"],
        ShopKind::School => &["補習班", "英語教室", "安親班"],
        ShopKind::Temple => &["福德宮", "土地公廟"],
        ShopKind::Fuel => &["加油站"],
        ShopKind::Post => &["郵局"],
        ShopKind::Other => &["洗衣店", "彩券行", "花店", "房屋仲介", "雜貨店"],
    };
    list[(seed % list.len() as u64) as usize]
}

/// Deterministic shop for a building without mapped premises.
pub(crate) fn generic_shop(usage: BuildingUsage, rng: &mut SplitMix64) -> crate::world_tile::Shop {
    const MIX: [ShopKind; 24] = [
        ShopKind::Restaurant,
        ShopKind::Restaurant,
        ShopKind::Restaurant,
        ShopKind::BubbleTea,
        ShopKind::BubbleTea,
        ShopKind::Breakfast,
        ShopKind::Cafe,
        ShopKind::Convenience,
        ShopKind::Pharmacy,
        ShopKind::Clinic,
        ShopKind::HairSalon,
        ShopKind::ScooterRepair,
        ShopKind::Hardware,
        ShopKind::Electronics,
        ShopKind::Optician,
        ShopKind::Clothes,
        ShopKind::Bakery,
        ShopKind::Books,
        ShopKind::BetelNut,
        ShopKind::School,
        ShopKind::Bank,
        ShopKind::Other,
        ShopKind::Other,
        ShopKind::Supermarket,
    ];
    let kind = match usage {
        BuildingUsage::ConvenienceStore => ShopKind::Convenience,
        BuildingUsage::Restaurant => ShopKind::Restaurant,
        _ => MIX[rng.gen_range_usize(MIX.len())],
    };
    crate::world_tile::Shop {
        kind,
        name: generic_shop_name(kind, rng.next_u64()).to_string(),
        name_en: None,
    }
}

struct RoadFootprint {
    pts: Vec<[f32; 2]>,
    z: Option<Vec<f32>>,
    half: f32,
    structure: RoadStructure,
}

struct Placer<'a> {
    /// Night markets near the tile: center in tile coordinates and radius.
    markets: Vec<[f32; 3]>,
    tile: &'a TileV1,
    detail: &'a TileDetail,
    /// Unclipped nearby roads from the chunk so wide roads just outside `[0, 256]` are still respected.
    nearby_roads: Vec<RoadFootprint>,
    free: Occupancy,
    items: Vec<StreetItem>,
}

impl Placer<'_> {
    /// Place at ground level if the point is inside the tile, dry and off every carriageway.
    fn try_place(&mut self, kind: ItemKind, x: f32, y: f32, dir: [f32; 2], variant: u8) -> bool {
        let margin = if kind.is_plant() {
            0.85
        } else if matches!(kind, ItemKind::StreetLamp | ItemKind::UtilityPole | ItemKind::TrafficSignal) {
            0.55
        } else {
            0.35
        };
        if !(0.5..SIZE - 0.5).contains(&x) || !(0.5..SIZE - 0.5).contains(&y) || self.on_road(x, y, margin) {
            return false;
        }
        let z = self.detail.ground.height(x, y);
        if z < 0.4 || self.detail.ground.water_at(x, y).is_some() {
            return false;
        }
        self.items.push(StreetItem {
            kind,
            pos: [x, y, z],
            dir,
            variant,
        });
        true
    }

    fn on_road(&self, x: f32, y: f32, margin: f32) -> bool {
        let ground_z = self.detail.ground.height(x, y);
        let hits_tile = self.tile.roads.iter().zip(&self.detail.roads).any(|(road, ex)| {
            if ex.structure == RoadStructure::Tunnel {
                return false;
            }
            ex.profile.windows(2).any(|w| {
                let (d, t) = point_segment([x, y], [w[0][0], w[0][1]], [w[1][0], w[1][1]]);
                if d >= road.width_m * 0.5 + margin {
                    return false;
                }
                if ex.structure == RoadStructure::Ground {
                    true
                } else {
                    // Reject low bridge ramps and approaches (< 5 m clearance above ground).
                    let deck_z = w[0][2] + (w[1][2] - w[0][2]) * t;
                    deck_z - ground_z < 5.0
                }
            })
        });
        if hits_tile {
            return true;
        }
        let hits_nearby = self.nearby_roads.iter().any(|r| {
            if r.structure == RoadStructure::Tunnel {
                return false;
            }
            r.pts.windows(2).enumerate().any(|(idx, w)| {
                let (d, t) = point_segment([x, y], w[0], w[1]);
                if d >= r.half + margin {
                    return false;
                }
                if r.structure == RoadStructure::Ground {
                    true
                } else if let Some(zs) = &r.z {
                    let deck_z = zs[idx] + (zs[idx + 1] - zs[idx]) * t;
                    deck_z - ground_z < 5.0
                } else {
                    true
                }
            })
        });
        if hits_nearby {
            return true;
        }
        // Keep junction plates clear of poles and trees.
        self.detail.junctions.iter().any(|j| {
            let jr = j.arms.iter().map(|a| a.half_width).fold(0.0f32, f32::max);
            (j.pos[0] - x).hypot(j.pos[1] - y) < jr + margin * 0.6
        })
    }

    /// True if `(x, y, z)` lands on any other carriageway at a similar elevation (used for `HighwayLamp`).
    fn on_road_at_height(&self, x: f32, y: f32, z: f32, margin: f32, skip_idx: usize) -> bool {
        self.tile.roads.iter().zip(&self.detail.roads).enumerate().any(|(ri, (road, ex))| {
            if ri == skip_idx || ex.structure == RoadStructure::Tunnel {
                return false;
            }
            ex.profile.windows(2).any(|w| {
                let (d, t) = point_segment([x, y], [w[0][0], w[0][1]], [w[1][0], w[1][1]]);
                if d >= road.width_m * 0.5 + margin {
                    return false;
                }
                let other_z = w[0][2] + (w[1][2] - w[0][2]) * t;
                (other_z - z).abs() < 5.0
            })
        })
    }

    fn in_building(&self, x: f32, y: f32) -> bool {
        self.tile
            .buildings
            .iter()
            .any(|b| crate::road_graph::point_in_polygon([f64::from(x), f64::from(y)], &b.footprint))
    }

    /// Inside the lanes of a night market.
    fn in_market(&self, x: f32, y: f32) -> bool {
        self.markets.iter().any(|m| (m[0] - x).hypot(m[1] - y) < m[2])
    }

    fn near(&self, kind: ItemKind, x: f32, y: f32, r: f32) -> bool {
        self.items
            .iter()
            .any(|i| i.kind == kind && (i.pos[0] - x).powi(2) + (i.pos[1] - y).powi(2) < r * r)
    }
}

fn has_sidewalk(class: RoadClass) -> bool {
    matches!(class, RoadClass::Arterial | RoadClass::Secondary)
}

/// Fill `detail.items` and `detail.signs`.
pub(crate) fn furnish(tile: &mut TileV1, detail: &mut TileDetail, src: &MapChunk, off: [f32; 2]) {
    let free = Occupancy::of_tile(tile, detail, 3.5);
    let mut rng = SplitMix64::new(
        ((tile.tile_id[1] as u64) << 32 ^ tile.tile_id[0] as u64).wrapping_mul(0xd1b5_4a32_d192_ed03),
    );
    let corner = tile.tile_id.map(|t| f64::from(t) * TILE_SIZE_M);
    let markets = NIGHT_MARKETS
        .iter()
        .map(|(lat, lon, r)| (crate::world_region::latlon_to_world_region(*lat, *lon), *r))
        .filter(|(c, r)| (0..2).all(|k| c[k] > corner[k] - r && c[k] < corner[k] + TILE_SIZE_M + r))
        .map(|(c, r)| [(c[0] - corner[0]) as f32, (c[1] - corner[1]) as f32, r as f32])
        .collect();
    let nearby_roads = src
        .roads_near_tile(tile.tile_id)
        .map(|(_, r)| RoadFootprint {
            pts: r.pts.iter().map(|p| [p[0] - off[0], p[1] - off[1]]).collect(),
            z: r.z.clone(),
            half: r.width_m * 0.5,
            structure: if r.is_tunnel() {
                RoadStructure::Tunnel
            } else if r.is_bridge() {
                RoadStructure::Bridge
            } else {
                RoadStructure::Ground
            },
        })
        .collect();
    let mut p = Placer {
        markets,
        tile,
        detail,
        nearby_roads,
        free,
        items: Vec::with_capacity(256),
    };
    let mut signs = Vec::new();
    junction_furniture(&mut p, &mut signs);
    mapped_features(&mut p, &mut signs, src, off);
    temple_courts(&mut p);
    fuel_and_swap_stations(&mut p);
    night_market(&mut p);
    roadside(&mut p, &mut signs, &mut rng);
    benches(&mut p);
    court(&mut p);
    shore(&mut p);
    vegetation(&mut p, &mut rng);
    shop_signs(tile, detail, &mut signs);
    let items = p.items;
    detail.items = items;
    detail.signs = signs;
}

fn junction_furniture(p: &mut Placer, signs: &mut Vec<SignText>) {
    let detail = p.detail;
    for j in &detail.junctions {
        if j.signal {
            for arm in &j.arms {
                // Far-side mast on the driver's right: past the junction, facing oncoming traffic.
                let right = [-arm.dir[1], arm.dir[0]];
                let reach = j.arms.iter().map(|a| a.half_width).fold(0.0, f32::max) + 1.6;
                let x = j.pos[0] - arm.dir[0] * reach + right[0] * (arm.half_width + 1.0);
                let y = j.pos[1] - arm.dir[1] * reach + right[1] * (arm.half_width + 1.0);
                if !p.near(ItemKind::TrafficSignal, x, y, 5.0) {
                    // The variant of a mast is the offset group of its junction.
                    let corner = p.tile.tile_id.map(|t| f64::from(t) * crate::contracts::TILE_SIZE_M);
                    let group = crate::signals::offset_group([corner[0] + f64::from(j.pos[0]), corner[1] + f64::from(j.pos[1])]);
                    p.try_place(ItemKind::TrafficSignal, x, y, arm.dir, group);
                }
                // Bollards where the zebra crossing (1.2 to 4.2 m beyond the junction) meets the pavement.
                if has_sidewalk(p.tile.roads[arm.road].road_class) {
                    let zebra = reach - 0.4;
                    for side in [-1.0f32, 1.0] {
                        for k in 0..3 {
                            let (u, v) = (zebra + 0.4 + k as f32 * 1.1, side * (arm.half_width + 0.3));
                            let (x, y) = (j.pos[0] + arm.dir[0] * u + right[0] * v, j.pos[1] + arm.dir[1] * u + right[1] * v);
                            p.try_place(ItemKind::Bollard, x, y, arm.dir, 0);
                        }
                    }
                }
            }
        }
        // Name blades: one post per named junction with the first two distinct streets.
        let mut named: Vec<(&str, Option<&String>, [f32; 2], f32)> = Vec::new();
        for arm in &j.arms {
            let name = p.tile.roads[arm.road].name.as_str();
            if !name.is_empty() && !named.iter().any(|n| n.0 == name) {
                named.push((name, detail.roads[arm.road].name_en.as_ref(), arm.dir, arm.half_width));
            }
        }
        if named.len() >= 2 {
            let (a, b) = (&named[0], &named[1]);
            let (ra, rb) = (b.3 + 1.0, a.3 + 1.0);
            let x = j.pos[0] + a.2[0] * ra + b.2[0] * rb;
            let y = j.pos[1] + a.2[1] * ra + b.2[1] * rb;
            if (0.0..SIZE).contains(&x) && (0.0..SIZE).contains(&y) && !p.on_road(x, y, 0.1) && !p.in_building(x, y) {
                let z = detail.ground.height(x, y);
                for (i, n) in named.iter().take(2).enumerate() {
                    signs.push(SignText {
                        kind: SignKind::StreetName,
                        zh: n.0.to_string(),
                        en: n.1.cloned(),
                        route: None,
                        shop: None,
                        pos: [x, y, z + 3.2 + i as f32 * 0.62],
                        // The blade lies along its street, so its face is perpendicular to it.
                        dir: [-n.2[1], n.2[0]],
                        size: [2.4, 0.56],
                    });
                }
            }
        }
    }
}

fn mapped_features(p: &mut Placer, signs: &mut Vec<SignText>, src: &MapChunk, off: [f32; 2]) {
    let tid = p.tile.tile_id;
    let nearest_road_dir = |tile: &TileV1, x: f32, y: f32| -> [f32; 2] {
        let mut best = (f32::MAX, [0.0, -1.0]);
        for road in &tile.roads {
            for w in road.centerline.windows(2) {
                let a = [w[0][0] as f32, w[0][1] as f32];
                let b = [w[1][0] as f32, w[1][1] as f32];
                let (d, t) = point_segment([x, y], a, b);
                if d < best.0 && d > 0.05 {
                    let q = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                    best = (d, [(q[0] - x) / d, (q[1] - y) / d]);
                }
            }
        }
        best.1
    };
    for poi in src.pois_in_tile(tid) {
        let (mut x, mut y) = (poi.pos[0] - off[0], poi.pos[1] - off[1]);
        let kind = match poi.kind {
            PoiKind::BusStop => ItemKind::BusStop,
            PoiKind::BikeShare => ItemKind::BikeDock,
            PoiKind::StationExit => ItemKind::MetroExit,
            PoiKind::Tree => ItemKind::Tree,
            PoiKind::Attraction | PoiKind::Station => {
                if let Some(name) = src.name(poi.name) {
                    let dir = nearest_road_dir(p.tile, x, y);
                    signs.push(SignText {
                        kind: SignKind::Plate,
                        zh: name.zh.clone(),
                        en: name.en.clone(),
                        route: None,
                        shop: None,
                        pos: [x, y, p.detail.ground.height(x, y) + 2.4],
                        dir,
                        size: [3.2, 1.0],
                    });
                }
                continue;
            }
            _ => continue,
        };
        let dir = nearest_road_dir(p.tile, x, y);
        // OSM often maps stops on the carriageway: push them to the kerb.
        let mut tries = 0;
        while p.on_road(x, y, 0.9) && tries < 24 {
            x -= dir[0];
            y -= dir[1];
            tries += 1;
        }
        if kind != ItemKind::Tree && p.in_building(x, y) {
            continue;
        }
        if p.try_place(kind, x, y, dir, poi.name.unwrap_or(0) as u8) && kind != ItemKind::Tree {
            if let Some(name) = src.name(poi.name) {
                signs.push(SignText {
                    kind: SignKind::Plate,
                    zh: name.zh.clone(),
                    en: name.en.clone(),
                    route: None,
                    shop: None,
                    pos: [x, y, p.detail.ground.height(x, y) + if kind == ItemKind::MetroExit { 3.4 } else { 2.75 }],
                    dir,
                    size: if kind == ItemKind::MetroExit { [3.0, 0.7] } else { [1.3, 0.42] },
                });
            }
        }
    }
}

fn roadside(p: &mut Placer, signs: &mut Vec<SignText>, rng: &mut SplitMix64) {
    let (tile, detail) = (p.tile, p.detail);
    for (ri, (road, ex)) in tile.roads.iter().zip(&detail.roads).enumerate() {
        let half = road.width_m * 0.5;
        let motorway = road.road_class == RoadClass::Motorway;
        let total: f32 = ex
            .profile
            .windows(2)
            .map(|w| ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt())
            .sum();
        if ex.structure == RoadStructure::Tunnel {
            if total > 16.0 {
                if let Some((pt, dir)) = along(&ex.profile, 4.0) {
                    let n = [-dir[1], dir[0]];
                    let (lx, ly) = (pt[0] + n[0] * (half + 0.45), pt[1] + n[1] * (half + 0.45));
                    if (0.5..SIZE - 0.5).contains(&lx) && (0.5..SIZE - 0.5).contains(&ly) {
                        p.items.push(StreetItem { kind: ItemKind::HeightBar, pos: [lx, ly, pt[2]], dir: [-n[0], -n[1]], variant: 0 });
                    }
                }
                let mut ts = 12.0;
                while ts < total - 4.0 {
                    if let Some((pt, dir)) = along(&ex.profile, ts) {
                        let n = [-dir[1], dir[0]];
                        let (lx, ly) = (pt[0] + n[0] * (half + 0.35), pt[1] + n[1] * (half + 0.35));
                        if (0.5..SIZE - 0.5).contains(&lx) && (0.5..SIZE - 0.5).contains(&ly) {
                            p.items.push(StreetItem { kind: ItemKind::TunnelLamp, pos: [lx, ly, pt[2]], dir: [-n[0], -n[1]], variant: 0 });
                            if ((ts / 24.0) as usize).is_multiple_of(3) {
                                p.items.push(StreetItem { kind: ItemKind::EmergencyBox, pos: [lx, ly, pt[2]], dir: [-n[0], -n[1]], variant: 0 });
                            }
                            if ((ts / 24.0) as usize).is_multiple_of(5) {
                                p.items.push(StreetItem { kind: ItemKind::EmergencyBay, pos: [lx, ly, pt[2]], dir: [-n[0], -n[1]], variant: 0 });
                            }
                        }
                    }
                    ts += 24.0;
                }
            }
            continue;
        }

        // Overhead direction sign on longer through roads.
        if !ex.is_link && total > 60.0 && (motorway || (ex.route.is_some() && road.width_m > 13.0)) {
            if let Some((pt, dir)) = along(&ex.profile, total * 0.5) {
                let name = if road.name.is_empty() { ex.route.clone().unwrap_or_default() } else { road.name.clone() };
                let far = [
                    f64::from(tile.tile_id[0]) * TILE_SIZE_M + f64::from(pt[0]) + f64::from(dir[0]) * 6000.0,
                    f64::from(tile.tile_id[1]) * TILE_SIZE_M + f64::from(pt[1]) + f64::from(dir[1]) * 6000.0,
                ];
                let (_, ahead) = crate::world_region::county_and_district_at(far[0], far[1]);
                // Every fourth tile keeps the gantries sparse on long roads.
                if (tile.tile_id[0] + tile.tile_id[1] * 3).rem_euclid(if motorway { 4 } else { 3 }) == 0 {
                    signs.push(SignText {
                        kind: SignKind::Gantry,
                        zh: if ahead == name { name.clone() } else { format!("{name} {ahead}") },
                        en: ex.name_en.clone(),
                        route: ex.route.clone(),
                        shop: None,
                        pos: [pt[0], pt[1], pt[2] + 6.9],
                        dir: [-dir[0], -dir[1]],
                        size: [(road.width_m * 0.68).clamp(6.2, 10.5), 3.1],
                    });
                }
            }
        }
        if motorway || ex.graded {
            if road.road_class != RoadClass::Residential && !ex.is_link {
                let mut s = 20.0;
                while s < total {
                    if let Some((pt, dir)) = along(&ex.profile, s) {
                        let n = [-dir[1], dir[0]];
                        let (lx, ly) = (pt[0] + n[0] * (half + 0.35), pt[1] + n[1] * (half + 0.35));
                        if (0.5..SIZE - 0.5).contains(&lx)
                            && (0.5..SIZE - 0.5).contains(&ly)
                            && !p.on_road_at_height(lx, ly, pt[2], 0.5, ri)
                        {
                            p.items.push(StreetItem {
                                kind: ItemKind::HighwayLamp,
                                pos: [lx, ly, pt[2]],
                                dir: [-n[0], -n[1]],
                                variant: 0,
                            });
                        }
                    }
                    s += 45.0;
                }
            }
            // Freeway shoulder infrastructure: 100 m km posts, eTag gantries, CMS boards, and ramp crash barrels.
            if motorway && !ex.is_link {
                let mut km = 50.0;
                while km < total {
                    if let Some((pt, dir)) = along(&ex.profile, km) {
                        let n = [-dir[1], dir[0]];
                        let (kx, ky) = (pt[0] + n[0] * (half + 0.45), pt[1] + n[1] * (half + 0.45));
                        if (0.5..SIZE - 0.5).contains(&kx) && (0.5..SIZE - 0.5).contains(&ky) && !p.on_road_at_height(kx, ky, pt[2], 0.4, ri) {
                            p.items.push(StreetItem { kind: ItemKind::KmPost, pos: [kx, ky, pt[2]], dir: [-dir[0], -dir[1]], variant: (km / 100.0) as u8 });
                        }
                    }
                    km += 100.0;
                }
                let hash = (tile.tile_id[0] + tile.tile_id[1] * 5).rem_euclid(11);
                if total > 70.0 && (hash == 2 || hash == 7) {
                    if let Some((pt, dir)) = along(&ex.profile, total * 0.35) {
                        let n = [-dir[1], dir[0]];
                        let (gx, gy) = (pt[0] + n[0] * (half + 0.55), pt[1] + n[1] * (half + 0.55));
                        if (0.5..SIZE - 0.5).contains(&gx) && (0.5..SIZE - 0.5).contains(&gy) && !p.on_road_at_height(gx, gy, pt[2], 0.45, ri) {
                            let kind = if hash == 2 { ItemKind::EtagGantry } else { ItemKind::CmsBoard };
                            p.items.push(StreetItem { kind, pos: [gx, gy, pt[2]], dir: [-n[0], -n[1]], variant: 0 });
                        }
                    }
                }
                if total > 80.0 && (tile.tile_id[0] * 3 + tile.tile_id[1]).rem_euclid(13) == 3 {
                    if let Some((pt, dir)) = along(&ex.profile, total * 0.72) {
                        let n = [-dir[1], dir[0]];
                        let (sx, sy) = (pt[0] + n[0] * (half + 0.6), pt[1] + n[1] * (half + 0.6));
                        if (0.5..SIZE - 0.5).contains(&sx) && (0.5..SIZE - 0.5).contains(&sy) && !p.on_road_at_height(sx, sy, pt[2], 0.4, ri) {
                            p.items.push(StreetItem { kind: ItemKind::SpeedCam, pos: [sx, sy, pt[2]], dir: [-dir[0], -dir[1]], variant: 0 });
                        }
                    }
                }
            } else if motorway && ex.is_link && total > 24.0 {
                if let Some((pt, dir)) = along(&ex.profile, 8.0) {
                    let n = [-dir[1], dir[0]];
                    let (bx, by) = (pt[0] + n[0] * (half + 0.55), pt[1] + n[1] * (half + 0.55));
                    if (0.5..SIZE - 0.5).contains(&bx) && (0.5..SIZE - 0.5).contains(&by) && !p.on_road_at_height(bx, by, pt[2], 0.4, ri) {
                        p.items.push(StreetItem { kind: ItemKind::CrashBarrel, pos: [bx, by, pt[2]], dir: [-dir[0], -dir[1]], variant: 0 });
                    }
                }
                if let Some((pt, dir)) = along(&ex.profile, total * 0.65) {
                    let n = [-dir[1], dir[0]];
                    let (mx, my) = (pt[0] + n[0] * (half + 0.55), pt[1] + n[1] * (half + 0.55));
                    if (0.5..SIZE - 0.5).contains(&mx) && (0.5..SIZE - 0.5).contains(&my) && !p.on_road_at_height(mx, my, pt[2], 0.4, ri) {
                        p.items.push(StreetItem { kind: ItemKind::RampMeter, pos: [mx, my, pt[2]], dir: [-dir[0], -dir[1]], variant: 0 });
                    }
                }
            }
            continue;
        }

        // Occasional flush steel utility trench cover plates on narrow local lanes.
        if matches!(road.road_class, RoadClass::Residential | RoadClass::Service) && total > 36.0 && (ri + tile.tile_id[0] as usize).is_multiple_of(9) {
            if let Some((pt, dir)) = along(&ex.profile, total * 0.52) {
                if (1.0..SIZE - 1.0).contains(&pt[0]) && (1.0..SIZE - 1.0).contains(&pt[1]) {
                    p.items.push(StreetItem { kind: ItemKind::SteelPlate, pos: [pt[0], pt[1], pt[2]], dir: [-dir[0], -dir[1]], variant: 0 });
                }
            }
        }

        let sidewalk = has_sidewalk(road.road_class);
        if !sidewalk && road.road_class == RoadClass::Residential && total > 35.0 {
            let h = (road.id.len() as u32).wrapping_mul(17).wrapping_add(tile.tile_id[0] as u32);
            if h.is_multiple_of(5) {
                if let Some((pt, dir)) = along(&ex.profile, total * 0.45) {
                    p.items.push(StreetItem { kind: ItemKind::SpeedBump, pos: [pt[0], pt[1], pt[2]], dir: [-dir[0], -dir[1]], variant: 0 });
                }
            } else if h.is_multiple_of(7) {
                if let Some((pt, dir)) = along(&ex.profile, total * 0.62) {
                    p.items.push(StreetItem { kind: ItemKind::Pothole, pos: [pt[0], pt[1], pt[2]], dir: [-dir[0], -dir[1]], variant: 0 });
                }
            }
        }
        let built = |d: &TileDetail, x: f32, y: f32| d.ground.cover_at(x, y).is_built_up();
        // Street lamps alternate sides; lanes get utility poles instead, all on one side to carry their wires.
        let mut s = 8.0 + rng.next_f32() * 10.0;
        let mut side = 1.0f32;
        while s < total {
            if let Some((pt, dir)) = along(&ex.profile, s) {
                let n = [-dir[1] * side, dir[0] * side];
                let d = half + if sidewalk { 0.7 } else { 0.55 };
                let (x, y) = (pt[0] + n[0] * d, pt[1] + n[1] * d);
                if !p.in_building(x, y) {
                    let kind = if sidewalk { ItemKind::StreetLamp } else { ItemKind::UtilityPole };
                    if sidewalk || built(detail, x, y) || rng.next_f32() < 0.5 {
                        p.try_place(kind, x, y, [-n[0], -n[1]], (rng.next_u64() & 255) as u8);
                    }
                }
            }
            if sidewalk {
                side = -side;
            }
            s += if sidewalk { 17.0 } else { 32.0 };
        }
        // Avenue trees between the lamps.
        if sidewalk {
            let palms = road.width_m > 20.0 && road.id.len() % 3 == 0;
            // Some avenues are known for their golden showers or flame trees.
            let avenue = road.name.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b))) % 9;
            let mut s = 3.0 + rng.next_f32() * 6.0;
            while s < total {
                if let Some((pt, dir)) = along(&ex.profile, s) {
                    for side in [-1.0f32, 1.0] {
                        let n = [-dir[1] * side, dir[0] * side];
                        let (x, y) = (pt[0] + n[0] * (half + 1.3), pt[1] + n[1] * (half + 1.3));
                        if rng.next_f32() < 0.72
                            && built(detail, x, y)
                            && !p.in_building(x, y)
                            && !p.near(ItemKind::StreetLamp, x, y, 2.5)
                            && !p.near(ItemKind::BusStop, x, y, 5.0)
                            && !p.near(ItemKind::TrafficSignal, x, y, 4.0)
                        {
                            let roll = (rng.next_u64() & 127) as u8;
                            let (kind, variant) = match avenue {
                                _ if palms => (ItemKind::Palm, roll),
                                0 => (ItemKind::Blossom, roll & !3),
                                1 => (ItemKind::Blossom, roll & !3 | 1),
                                2 => (ItemKind::Banyan, roll),
                                _ => (ItemKind::Tree, roll),
                            };
                            if p.try_place(kind, x, y, dir, variant) {
                                p.try_place(ItemKind::TreePit, x, y, dir, 0);
                            }
                        }
                    }
                }
                s += 11.0;
            }
        }
        // Scooter rows, parked cars and small furniture in town.
        let mut s = 6.0 + rng.next_f32() * 20.0;
        while s + 12.0 < total {
            if let Some((pt, dir)) = along(&ex.profile, s) {
                let side = if rng.next_f32() < 0.5 { -1.0 } else { 1.0 };
                let n = [-dir[1] * side, dir[0] * side];
                let edge = [pt[0] + n[0] * (half + 1.0), pt[1] + n[1] * (half + 1.0)];
                if built(detail, edge[0], edge[1]) && !p.in_market(edge[0], edge[1]) {
                    let roll = rng.next_f32();
                    if roll < 0.55 {
                        let count = 3 + rng.gen_range_usize(7);
                        for k in 0..count {
                            let u = k as f32 * 0.82;
                            let (x, y) = (edge[0] + dir[0] * u + n[0] * 0.4, edge[1] + dir[1] * u + n[1] * 0.4);
                            if !p.in_building(x, y) && !p.near(ItemKind::StreetLamp, x, y, 0.7) && !p.near(ItemKind::Tree, x, y, 0.8) {
                                p.try_place(ItemKind::Scooter, x, y, [-n[0], -n[1]], (rng.next_u64() & 255) as u8);
                            }
                        }
                    } else if roll < 0.75 && !sidewalk && road.width_m >= 6.0 {
                        let (x, y) = (pt[0] + n[0] * (half + 1.15), pt[1] + n[1] * (half + 1.15));
                        if !p.in_building(x, y) && !p.near(ItemKind::UtilityPole, x, y, 3.4) {
                            let var = (rng.next_u64() & 255) as u8;
                            if p.try_place(ItemKind::ParkedCar, x, y, dir, var) && var.is_multiple_of(3) {
                                let (mx, my) = (pt[0] + n[0] * (half + 1.95) + dir[0] * 2.4, pt[1] + n[1] * (half + 1.95) + dir[1] * 2.4);
                                if !p.in_building(mx, my) && !p.on_road(mx, my, 0.2) {
                                    p.try_place(ItemKind::ParkingMeter, mx, my, [-n[0], -n[1]], var);
                                }
                            }
                        }
                    } else {
                        const SMALL: [ItemKind; 8] = [
                            ItemKind::VendingMachine,
                            ItemKind::Hydrant,
                            ItemKind::TransformerBox,
                            ItemKind::TransformerBox,
                            ItemKind::TrashBin,
                            ItemKind::ConvexMirror,
                            ItemKind::PostBox,
                            ItemKind::RoadWorks,
                        ];
                        let (x, y) = (edge[0] + n[0] * 0.3, edge[1] + n[1] * 0.3);
                        if !p.in_building(x, y) {
                            p.try_place(SMALL[rng.gen_range_usize(SMALL.len())], x, y, [-n[0], -n[1]], (rng.next_u64() & 255) as u8);
                        }
                    }
                }
            }
            s += 14.0 + rng.next_f32() * 14.0;
        }
    }
}

/// Direction of the front of a building and the middle of that wall.
fn front_of(tile: &TileV1, detail: &TileDetail, k: usize) -> Option<([f32; 2], [f32; 2], f32)> {
    let (b, ex) = (&tile.buildings[k], &detail.buildings[k]);
    let n = b.footprint.len();
    let [a, c] = [0, 1].map(|i| b.footprint[(ex.front_edge + i) % n].map(|v| v as f32));
    let len = (c[0] - a[0]).hypot(c[1] - a[1]);
    (len > 3.0).then(|| ([(a[0] + c[0]) * 0.5, (a[1] + c[1]) * 0.5], [(c[1] - a[1]) / len, (a[0] - c[0]) / len], len))
}

fn temple_courts(p: &mut Placer) {
    let (tile, detail) = (p.tile, p.detail);
    for (k, ex) in detail.buildings.iter().enumerate() {
        if !ex.shops.iter().any(|s| s.kind == ShopKind::Temple) {
            continue;
        }
        let Some((mid, out, _)) = front_of(tile, detail, k) else { continue };
        for d in [5.0, 3.6] {
            let (x, y) = (mid[0] + out[0] * d, mid[1] + out[1] * d);
            if !p.in_building(x, y) && p.try_place(ItemKind::TempleCourt, x, y, out, ((k * 37) & 255) as u8) {
                break;
            }
        }
    }
}

/// Gas stations in front of `Fuel` premises (plus sparse arterial stations) and GoStation cabinets near convenience stores.
fn fuel_and_swap_stations(p: &mut Placer) {
    let (tile, detail) = (p.tile, p.detail);
    let mut fuel_placed = 0usize;
    let mut swap_placed = 0usize;
    for (k, ex) in detail.buildings.iter().enumerate() {
        if ex.shops.iter().any(|s| s.kind == ShopKind::Fuel) {
            if let Some((mid, out, _)) = front_of(tile, detail, k) {
                for d in [5.5, 4.0] {
                    let (x, y) = (mid[0] + out[0] * d, mid[1] + out[1] * d);
                    if !p.in_building(x, y)
                        && !p.on_road(x, y, 0.5)
                        && p.try_place(ItemKind::FuelPump, x, y, out, ((k * 41) & 255) as u8)
                    {
                        fuel_placed += 1;
                        break;
                    }
                }
            }
        }
        if swap_placed < 3 && ex.shops.iter().any(|s| s.kind == ShopKind::Convenience) {
            if let Some((mid, out, _)) = front_of(tile, detail, k) {
                for d in [2.6, 1.8] {
                    let (x, y) = (mid[0] + out[0] * d, mid[1] + out[1] * d);
                    if !p.in_building(x, y)
                        && !p.on_road(x, y, 0.3)
                        && !p.near(ItemKind::BatterySwap, x, y, 25.0)
                        && p.try_place(ItemKind::BatterySwap, x, y, out, ((k * 53) & 255) as u8)
                    {
                        swap_placed += 1;
                        break;
                    }
                }
            }
        }
    }
    let built = |d: &TileDetail, x: f32, y: f32| d.ground.cover_at(x, y).is_built_up();
    let profile_len = |prof: &[[f32; 3]]| -> f32 {
        prof.windows(2)
            .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
            .sum()
    };
    // Sparse roadside gas stations along wide arterial streets so players can always refuel.
    let tile_hash = (p.tile.tile_id[0].wrapping_mul(73) ^ p.tile.tile_id[1].wrapping_mul(151)).unsigned_abs();
    if fuel_placed == 0 && tile_hash.is_multiple_of(5) {
        'outer: for (road, ex) in p.tile.roads.iter().zip(&p.detail.roads) {
            let len = profile_len(&ex.profile);
            if ex.structure != RoadStructure::Ground || road.width_m < 14.0 || len < 60.0 {
                continue;
            }
            let half = road.width_m * 0.5;
            if let Some((pt, dir)) = along(&ex.profile, len * 0.5) {
                for side in [1.0f32, -1.0] {
                    let n = [-dir[1] * side, dir[0] * side];
                    let (x, y) = (pt[0] + n[0] * (half + 4.8), pt[1] + n[1] * (half + 4.8));
                    if built(p.detail, x, y)
                        && !p.in_building(x, y)
                        && !p.on_road(x, y, 0.5)
                        && !p.in_market(x, y)
                        && p.try_place(ItemKind::FuelPump, x, y, [-n[0], -n[1]], (tile_hash & 255) as u8)
                    {
                        break 'outer;
                    }
                }
            }
        }
    }
    // Sparse GoStation cabinets along secondary/arterial pavements.
    if swap_placed == 0 && tile_hash.is_multiple_of(3) {
        'swap: for (road, ex) in p.tile.roads.iter().zip(&p.detail.roads) {
            let len = profile_len(&ex.profile);
            if ex.structure != RoadStructure::Ground || !has_sidewalk(road.road_class) || len < 45.0 {
                continue;
            }
            let half = road.width_m * 0.5;
            if let Some((pt, dir)) = along(&ex.profile, len * 0.35) {
                let n = [-dir[1], dir[0]];
                let (x, y) = (pt[0] + n[0] * (half + 1.6), pt[1] + n[1] * (half + 1.6));
                if built(p.detail, x, y)
                    && !p.in_building(x, y)
                    && !p.on_road(x, y, 0.2)
                    && p.try_place(ItemKind::BatterySwap, x, y, [-n[0], -n[1]], (tile_hash & 255) as u8)
                {
                    break 'swap;
                }
            }
        }
    }
}

/// Stalls along both kerbs of the lanes of a night market.
fn night_market(p: &mut Placer) {
    const MAX_STALLS: usize = 70;
    if p.markets.is_empty() {
        return;
    }
    let mut count = 0;
    for (road, ex) in p.tile.roads.iter().zip(&p.detail.roads) {
        if ex.structure != RoadStructure::Ground || matches!(road.road_class, RoadClass::Motorway) || road.width_m > 16.0 {
            continue;
        }
        let half = road.width_m * 0.5;
        let mut s = 5.0;
        while let Some((pt, dir)) = along(&ex.profile, s) {
            s += 3.3;
            if !p.in_market(pt[0], pt[1]) || p.detail.junctions.iter().any(|j| (j.pos[0] - pt[0]).hypot(j.pos[1] - pt[1]) < half + 6.0) {
                continue;
            }
            for side in [-1.0f32, 1.0] {
                let n = [-dir[1] * side, dir[0] * side];
                let at = |d: f32| (pt[0] + n[0] * d, pt[1] + n[1] * d);
                let ((x, y), (bx, by)) = (at(half + 0.85), at(half + 1.4));
                if count < MAX_STALLS && !p.in_building(bx, by) && !p.in_building(x, y) && !p.near(ItemKind::FoodStall, x, y, 2.6) {
                    let variant = ((s * 7.7) as u32 ^ (road.id.len() as u32 * 29) ^ (side.to_bits() >> 31)) as u8;
                    count += usize::from(p.try_place(ItemKind::FoodStall, x, y, [-n[0], -n[1]], variant));
                }
            }
        }
    }
}

/// Benches on wide pavements and beside river paths.
fn benches(p: &mut Placer) {
    let (tile, detail) = (p.tile, p.detail);
    for (road, ex) in tile.roads.iter().zip(&detail.roads) {
        if ex.structure != RoadStructure::Ground || !has_sidewalk(road.road_class) || ex.graded {
            continue;
        }
        let mut s = 27.0;
        while let Some((pt, dir)) = along(&ex.profile, s) {
            s += 74.0;
            let side = if (s as i32 / 74) % 2 == 0 { 1.0 } else { -1.0 };
            let n = [-dir[1] * side, dir[0] * side];
            let d = road.width_m * 0.5 + 0.95;
            let (x, y) = (pt[0] + n[0] * d, pt[1] + n[1] * d);
            let free = !p.in_building(x + n[0], y + n[1]) && !p.items.iter().any(|i| (i.pos[0] - x).hypot(i.pos[1] - y) < 1.6);
            if free {
                // Turned towards the shops instead of the traffic.
                p.try_place(ItemKind::Bench, x, y, n, (s as i32 & 255) as u8);
            }
        }
    }
    for (i, s) in detail.waterside.paths.iter().enumerate().filter(|(i, _)| i % 5 == 2) {
        let (x, y) = (s.a[0] + s.out_a[0] * 2.6, s.a[1] + s.out_a[1] * 2.6);
        p.try_place(ItemKind::Bench, x, y, [-s.out_a[0], -s.out_a[1]], i as u8);
    }
}

/// At most one basketball court per tile, on level ground in a park.
fn court(p: &mut Placer) {
    let ground = &p.detail.ground;
    for k in 0..36 {
        let (x, y) = (24.0 + (k % 6) as f32 * 41.6, 24.0 + (k / 6) as f32 * 41.6);
        if ground.cover_at(x, y) != Cover::Park {
            continue;
        }
        let dir = if k % 2 == 0 { [1.0, 0.0] } else { [0.0, 1.0] };
        let at = |u: f32, v: f32| (x + dir[0] * u - dir[1] * v, y + dir[1] * u + dir[0] * v);
        let spots: Vec<(f32, f32)> = (-4..=4).flat_map(|i| (-2..=2).map(move |j| (i as f32 * (COURT_M[0] + 2.0) / 4.0, j as f32 * (COURT_M[1] + 1.5) / 2.0))).map(|(u, v)| at(u, v)).collect();
        let (lo, hi) = spots.iter().map(|(x, y)| ground.height(*x, *y)).fold((f32::MAX, f32::MIN), |(a, b), h| (a.min(h), b.max(h)));
        let clear = |q: &(f32, f32)| p.free.is_free(q.0, q.1) && ground.cover_at(q.0, q.1) == Cover::Park;
        let path = p.detail.waterside.paths.iter().any(|s| (s.a[0] - x).hypot(s.a[1] - y) < 22.0);
        if hi - lo < 0.5 && !path && spots.iter().all(clear) {
            p.items.push(StreetItem { kind: ItemKind::Court, pos: [x, y, hi], dir, variant: k as u8 });
            return;
        }
    }
}

/// Wave breakers along built-up coasts and boats on sheltered water.
fn shore(p: &mut Placer) {
    let g = &p.detail.ground;
    if !g.has_water && g.heights.iter().all(|h| *h > 0.3) {
        return;
    }
    const N: i32 = GROUND_RES as i32;
    const STEP: f32 = SIZE / (GROUND_RES - 1) as f32;
    let cell = |c: i32, r: i32| (r.clamp(0, N - 1) * N + c.clamp(0, N - 1)) as usize;
    let sea = |i: usize| g.cover[i] == Cover::Sea || (g.heights[i] < -0.2 && !g.water[i].is_finite());
    let wet = |i: usize| sea(i) || matches!(g.cover[i], Cover::Water) && g.water[i].is_finite();
    let mut found = Vec::new();
    for r in 1..N - 1 {
        for c in 1..N - 1 {
            let i = cell(c, r);
            let code = (c as u32 * 73 + r as u32 * 151 + p.tile.tile_id[0] as u32 * 11 + p.tile.tile_id[1] as u32 * 7) & 255;
            let (x, y) = (c as f32 * STEP, r as f32 * STEP);
            if wet(i) {
                let open = (-1..=1).all(|b| (-1..=1).all(|a| wet(cell(c + a, r + b))));
                let harbour = || (-5..=5).any(|b| (-5..=5).any(|a| g.cover[cell(c + a, r + b)].is_built_up()));
                if code.is_multiple_of(13) && open && harbour() && !p.on_road(x, y, 2.0) {
                    let a = code as f32 * 0.7;
                    let level = if g.water[i].is_finite() { g.water[i] } else { 0.0 };
                    found.push(StreetItem { kind: ItemKind::Boat, pos: [x, y, level], dir: [a.cos(), a.sin()], variant: (code / 13 * 5 + u32::from(sea(i))) as u8 });
                }
                continue;
            }
            // Gentle land beside the sea that is no beach.
            if !(0.2..7.0).contains(&g.heights[i]) || g.cover[i] == Cover::Beach || code.is_multiple_of(4) {
                continue;
            }
            if let Some(d) = [[1, 0], [-1, 0], [0, 1], [0, -1]].into_iter().find(|d| sea(cell(c + d[0], r + d[1]))) {
                let q = [x + d[0] as f32 * STEP * 0.6, y + d[1] as f32 * STEP * 0.6];
                if !p.on_road(q[0], q[1], 2.0) {
                    found.push(StreetItem { kind: ItemKind::Tetrapods, pos: [q[0], q[1], g.height(q[0], q[1]).max(-0.6)], dir: d.map(|v| v as f32), variant: code as u8 });
                }
            }
        }
    }
    p.items.extend(found);
}

/// What grows on a spot, given the land cover, its height and a random number.
fn species(cover: Cover, z: f32, variant: u8) -> (f32, ItemKind, u8) {
    let v = variant;
    match cover {
        Cover::Forest if z > 1500.0 => (0.62, ItemKind::Conifer, v),
        Cover::Forest if v.is_multiple_of(13) && z < 1300.0 => (0.6, ItemKind::Bamboo, v),
        Cover::Forest if v % 13 == 1 && z < 700.0 => (0.6, ItemKind::BetelPalm, v),
        // Cherries bloom in the hills.
        Cover::Forest if v % 17 == 2 && z > 250.0 => (0.6, ItemKind::Blossom, v & !3 | 2),
        Cover::Forest => (0.6, ItemKind::Tree, v),
        Cover::Park if v.is_multiple_of(6) => (0.3, ItemKind::Banyan, v),
        Cover::Park if v % 6 == 1 => (0.3, ItemKind::Blossom, v),
        Cover::Park => (0.3, ItemKind::Tree, v),
        Cover::Open if v < 128 => (0.12, ItemKind::Shrub, v),
        Cover::Open if v.is_multiple_of(7) => (0.12, ItemKind::Bamboo, v),
        Cover::Open => (0.12, ItemKind::Tree, v),
        Cover::Farmland if v < 40 => (0.015, ItemKind::Bamboo, v),
        Cover::Farmland if v < 150 => (0.015, ItemKind::BetelPalm, v),
        Cover::Farmland => (0.015, ItemKind::Tree, v),
        Cover::Beach => (0.02, ItemKind::Palm, v),
        Cover::Urban if v.is_multiple_of(4) => (0.03, ItemKind::Banyan, v),
        Cover::Urban => (0.03, ItemKind::Tree, v),
        _ => (0.0, ItemKind::Shrub, v),
    }
}

fn vegetation(p: &mut Placer, rng: &mut SplitMix64) {
    // Jittered grid, thinned per land-cover class.
    const STEP: f32 = 9.0;
    let n = (SIZE / STEP) as i32;
    let mut budget = 420;
    for gy in 0..n {
        for gx in 0..n {
            let x = (gx as f32 + rng.next_f32()) * STEP;
            let y = (gy as f32 + rng.next_f32()) * STEP;
            let (roll, variant) = (rng.next_f32(), (rng.next_u64() & 255) as u8);
            let z = p.detail.ground.height(x, y);
            let (chance, kind, variant) = species(p.detail.ground.cover_at(x, y), z, variant);
            // Courts and paths stay clear.
            let kept = roll < chance && !p.near(ItemKind::Court, x, y, 18.0) && !p.detail.waterside.paths.iter().any(|s| (s.a[0] - x).hypot(s.a[1] - y) < 6.0);
            if kept && budget > 0 && p.free.is_free(x, y) {
                let a = f32::from(variant) / 255.0 * std::f32::consts::TAU;
                if p.try_place(kind, x, y, [a.cos(), a.sin()], variant) {
                    budget -= 1;
                }
            }
        }
    }
}

fn shop_signs(tile: &TileV1, detail: &TileDetail, signs: &mut Vec<SignText>) {
    for (b, ex) in tile.buildings.iter().zip(&detail.buildings) {
        let n = b.footprint.len();
        let (a, c) = (b.footprint[ex.front_edge], b.footprint[(ex.front_edge + 1) % n]);
        let (dx, dy) = ((c[0] - a[0]) as f32, (c[1] - a[1]) as f32);
        let len = (dx * dx + dy * dy).sqrt();
        if len < 3.0 {
            continue;
        }
        let along = [dx / len, dy / len];
        let out = [along[1], -along[0]];
        let count = ex.shops.len().min((len / 3.5) as usize).min(6);
        for (i, shop) in ex.shops.iter().take(count).enumerate() {
            let slot = len / count as f32;
            let u = slot * (i as f32 + 0.5);
            let w = (slot - 0.6).clamp(2.0, 7.0);
            let base = [a[0] as f32 + along[0] * u, a[1] as f32 + along[1] * u];
            signs.push(SignText {
                kind: SignKind::ShopFascia,
                zh: shop.name.clone(),
                en: shop.name_en.clone(),
                route: None,
                shop: Some(shop.kind),
                pos: [base[0] + out[0] * 0.14, base[1] + out[1] * 0.14, ex.base_z + b.floor_height_m + 0.1],
                dir: out,
                size: [w, 0.95],
            });
            if b.floors >= 2 && b.seed.wrapping_add(i as u64) % 3 != 0 {
                let h = (b.floor_height_m * (b.floors - 1).min(3) as f32 - 0.6).clamp(2.2, 7.0).min(1.0 + shop.name.chars().count() as f32 * 0.95);
                let e = [base[0] + along[0] * (w * 0.5 - 0.2), base[1] + along[1] * (w * 0.5 - 0.2)];
                signs.push(SignText {
                    kind: SignKind::ShopVertical,
                    zh: shop.name.clone(),
                    en: None,
                    route: None,
                    shop: Some(shop.kind),
                    pos: [e[0] + out[0] * 0.75, e[1] + out[1] * 0.75, ex.base_z + b.floor_height_m + 1.0 + h * 0.5],
                    dir: along,
                    size: [0.95, h],
                });
            }
        }
        if ex.shops.is_empty() && !ex.synthetic {
            if let Some(name) = &b.name {
                signs.push(SignText {
                    kind: SignKind::Plate,
                    zh: name.clone(),
                    en: None,
                    route: None,
                    shop: None,
                    pos: [
                        (a[0] + c[0]) as f32 * 0.5 + out[0] * 0.12,
                        (a[1] + c[1]) as f32 * 0.5 + out[1] * 0.12,
                        ex.base_z + b.floor_height_m.min(ex.height_m) - 0.4,
                    ],
                    dir: out,
                    size: [(len * 0.6).clamp(2.0, 7.0), 0.8],
                });
            }
        }
    }
}

/// Point and unit direction at arc length `s`.
fn along(profile: &[[f32; 3]], s: f32) -> Option<([f32; 3], [f32; 2])> {
    let mut left = s;
    for w in profile.windows(2) {
        let (dx, dy) = (w[1][0] - w[0][0], w[1][1] - w[0][1]);
        let len = (dx * dx + dy * dy).sqrt();
        if left <= len && len > 1e-3 {
            let t = left / len;
            return Some((
                [w[0][0] + dx * t, w[0][1] + dy * t, w[0][2] + (w[1][2] - w[0][2]) * t],
                [dx / len, dy / len],
            ));
        }
        left -= len;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_chunk::tests::sample_city_chunk;
    use crate::world_tile::build_world_tile;

    fn tile(tx: i32) -> crate::world_tile::WorldTile {
        build_world_tile([tx, 80], None, Some(&MapChunk::decode(&sample_city_chunk())))
    }

    #[test]
    fn furniture_stands_beside_the_carriageway() {
        let t = tile(41);
        let count = |k| t.detail.items.iter().filter(|i| i.kind == k).count();
        assert!(count(ItemKind::StreetLamp) >= 6, "{}", count(ItemKind::StreetLamp));
        let trees = t.detail.items.iter().filter(|i| i.kind.is_leafy()).count();
        assert!(trees >= 6, "{trees}");
        for i in t.detail.items.iter().filter(|i| !matches!(i.kind, ItemKind::HighwayLamp | ItemKind::SteelPlate | ItemKind::SpeedBump | ItemKind::Pothole)) {
            for (road, ex) in t.tile.roads.iter().zip(&t.detail.roads) {
                if ex.structure == RoadStructure::Ground {
                    for w in ex.profile.windows(2) {
                        let d = point_segment([i.pos[0], i.pos[1]], [w[0][0], w[0][1]], [w[1][0], w[1][1]]).0;
                        assert!(d >= road.width_m * 0.5, "{:?} on the road", i.kind);
                    }
                }
            }
        }
    }

    #[test]
    fn utility_poles_of_a_lane_share_one_side() {
        // Consecutive poles carry wires, so none may hang across the carriageway.
        let t = tile(41);
        let poles: Vec<&StreetItem> = t.detail.items.iter().filter(|i| i.kind == ItemKind::UtilityPole).collect();
        for w in poles.windows(2) {
            let d = (w[0].pos[0] - w[1].pos[0]).hypot(w[0].pos[1] - w[1].pos[1]);
            let facing = w[0].dir[0] * w[1].dir[0] + w[0].dir[1] * w[1].dir[1];
            assert!((d - 32.0).abs() > 0.5 || facing > -0.5, "{:?}", w);
        }
    }

    #[test]
    fn signs_are_bilingual_and_readable() {
        let t = tile(40);
        let street = t
            .detail
            .signs
            .iter()
            .find(|s| s.kind == SignKind::StreetName && s.zh == "忠孝路")
            .expect("street name blade");
        assert_eq!(street.en.as_deref(), Some("Zhongxiao Rd."));
        assert!(t.detail.signs.iter().any(|s| s.kind == SignKind::ShopFascia && s.zh == "阿明麵店"));
        assert!(t.detail.signs.iter().all(|s| !s.zh.is_empty() && s.size[0] > 0.0));
    }

    #[test]
    fn signalised_junctions_get_masts() {
        let t = tile(40);
        let masts: Vec<_> = t.detail.items.iter().filter(|i| i.kind == ItemKind::TrafficSignal).collect();
        assert!(!masts.is_empty());
        // Lamps and drivers agree on the timing of every junction.
        let graph = crate::road_graph::RoadGraph::from_world_tiles([&t]);
        let corner = t.tile.tile_id.map(|v| f64::from(v) * crate::contracts::TILE_SIZE_M);
        for m in masts {
            let at = [corner[0] + f64::from(m.pos[0]), corner[1] + f64::from(m.pos[1])];
            assert!(graph.nodes.iter().any(|n| {
                n.has_traffic_signal && n.signal_group == m.variant && (n.position[0] - at[0]).hypot(n.position[1] - at[1]) < 60.0
            }));
        }
    }

    #[test]
    fn night_market_stalls_line_the_streets() {
        // Raohe Street in the streets of the sample chunk: only the position of the tile matters.
        let mut t = tile(40);
        let detail = t.detail.clone();
        let mut p = Placer { markets: vec![[128.0, 128.0, 100.0]], nearby_roads: Vec::new(), free: Occupancy::of_tile(&t.tile, &detail, 3.5), tile: &t.tile, detail: &detail, items: Vec::new() };
        night_market(&mut p);
        assert!(p.items.len() > 10, "{}", p.items.len());
        assert!(p.items.iter().all(|i| i.kind == ItemKind::FoodStall && !p.on_road(i.pos[0], i.pos[1], 0.2) && !p.in_building(i.pos[0], i.pos[1])));
        // Nowhere near a market nothing is set up.
        p.markets.clear();
        let n = p.items.len();
        night_market(&mut p);
        assert_eq!(p.items.len(), n);
        t.detail.items.clear();
    }

    #[test]
    fn plants_fit_their_surroundings() {
        let kinds = |c, z| (0..=255u8).map(|v| species(c, z, v)).collect::<Vec<_>>();
        assert!(kinds(Cover::Forest, 2000.0).iter().all(|s| s.1 == ItemKind::Conifer));
        assert!(kinds(Cover::Farmland, 20.0).iter().any(|s| s.1 == ItemKind::BetelPalm));
        assert!(kinds(Cover::Forest, 20.0).iter().all(|s| s.1 != ItemKind::Blossom));
        assert!(kinds(Cover::Forest, 900.0).iter().filter(|s| s.1 == ItemKind::Blossom).all(|s| s.2 % 4 == 2));
        assert!(kinds(Cover::Sea, 0.0).iter().all(|s| s.0 == 0.0));
        assert!(kinds(Cover::Park, 5.0).iter().all(|s| s.1.is_plant()));
    }

    #[test]
    fn every_shop_kind_has_generic_names() {
        for seed in 0..12 {
            assert!(!generic_shop_name(ShopKind::Other, seed).is_empty());
            assert!(!generic_shop_name(ShopKind::Fuel, seed).is_empty());
        }
    }
}
