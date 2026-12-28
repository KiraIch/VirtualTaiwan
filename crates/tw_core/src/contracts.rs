//! Cross-language data contracts matching `contracts/*_v1.schema.json`.
//!
//! All numeric invariants (finite floats, positive dimensions, normalized color channels,
//! bounded `tw_chaos`, and non-degenerate polygons) are validated explicitly via `.validate()`.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Current contract schema version shared with Python `tools/bake_tw`.
pub const SCHEMA_VERSION_V1: &str = "1.0";

/// Standard baked tile edge length in meters (256m × 256m).
pub const TILE_SIZE_M: f64 = 256.0;

/// Seconds in one simulated day.
pub const SECONDS_PER_DAY: f64 = 86_400.0;

/// Validation and lookup errors for Virtual Taiwan data contracts.
#[derive(Debug, Error)]
pub enum ContractError {
    #[error("unsupported schema_version: expected '{expected}', got '{actual}'")]
    SchemaVersionMismatch {
        expected: &'static str,
        actual: String,
    },
    #[error("field '{field}' contains a non-finite number (NaN or Inf)")]
    NonFiniteValue { field: String },
    #[error("field '{field}' value {value} is out of valid range ({constraint})")]
    OutOfRange {
        field: String,
        value: f64,
        constraint: String,
    },
    #[error("field '{field}' violates invariant: {message}")]
    InvalidField { field: String, message: String },
    #[error("duplicate asset id in manifest: '{0}'")]
    DuplicateAssetId(String),
    #[error("asset id not found in manifest: '{0}'")]
    AssetNotFound(String),
    #[error("JSON serialization/deserialization error: {0}")]
    Json(#[from] serde_json::Error),
}

fn check_version(actual: &str) -> Result<(), ContractError> {
    if actual != SCHEMA_VERSION_V1 {
        return Err(ContractError::SchemaVersionMismatch {
            expected: SCHEMA_VERSION_V1,
            actual: actual.to_string(),
        });
    }
    Ok(())
}

fn check_finite(field: &str, value: f64) -> Result<(), ContractError> {
    if !value.is_finite() {
        return Err(ContractError::NonFiniteValue {
            field: field.to_string(),
        });
    }
    Ok(())
}

fn check_finite_f32(field: &str, value: f32) -> Result<(), ContractError> {
    if !value.is_finite() {
        return Err(ContractError::NonFiniteValue {
            field: field.to_string(),
        });
    }
    Ok(())
}

fn check_positive_vec3(field: &str, v: [f32; 3]) -> Result<(), ContractError> {
    for (idx, comp) in v.iter().copied().enumerate() {
        check_finite_f32(&format!("{field}[{idx}]"), comp)?;
        if comp <= 0.0 {
            return Err(ContractError::OutOfRange {
                field: format!("{field}[{idx}]"),
                value: f64::from(comp),
                constraint: "> 0.0".to_string(),
            });
        }
    }
    Ok(())
}

fn check_finite_vec2(field: &str, v: [f64; 2]) -> Result<(), ContractError> {
    check_finite(&format!("{field}[0]"), v[0])?;
    check_finite(&format!("{field}[1]"), v[1])?;
    Ok(())
}

fn check_finite_vec3(field: &str, v: [f32; 3]) -> Result<(), ContractError> {
    for (idx, comp) in v.iter().copied().enumerate() {
        check_finite_f32(&format!("{field}[{idx}]"), comp)?;
    }
    Ok(())
}

fn check_rgba(field: &str, rgba: [f32; 4]) -> Result<(), ContractError> {
    for (idx, ch) in rgba.iter().copied().enumerate() {
        check_finite_f32(&format!("{field}[{idx}]"), ch)?;
        if !(0.0..=1.0).contains(&ch) {
            return Err(ContractError::OutOfRange {
                field: format!("{field}[{idx}]"),
                value: f64::from(ch),
                constraint: "0.0..=1.0".to_string(),
            });
        }
    }
    Ok(())
}

fn check_unit_f32(field: &str, v: f32) -> Result<(), ContractError> {
    check_finite_f32(field, v)?;
    if !(0.0..=1.0).contains(&v) {
        return Err(ContractError::OutOfRange {
            field: field.to_string(),
            value: f64::from(v),
            constraint: "0.0..=1.0".to_string(),
        });
    }
    Ok(())
}

fn check_non_empty(field: &str, value: &str) -> Result<(), ContractError> {
    if value.trim().is_empty() {
        return Err(ContractError::InvalidField {
            field: field.to_string(),
            message: "must not be empty".to_string(),
        });
    }
    Ok(())
}

/// Deterministic 64-bit FNV-1a seed from building OSM ID and centroid coordinates.
///
/// Guarantees identical PCG interior layouts across runs and platforms with zero storage cost.
pub fn compute_building_seed(osm_id: u64, centroid_lat: f64, centroid_lon: f64) -> u64 {
    const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;

    let mut hash = FNV_OFFSET_BASIS;
    let feed = |h: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *h ^= u64::from(b);
            *h = h.wrapping_mul(FNV_PRIME);
        }
    };

    // Quantize lat/lon to 1e-6 deg (~0.11 m) to avoid floating-point noise across exporters.
    let lat_q = (centroid_lat * 1_000_000.0).round() as i64;
    let lon_q = (centroid_lon * 1_000_000.0).round() as i64;

    feed(&mut hash, &osm_id.to_le_bytes());
    feed(&mut hash, &lat_q.to_le_bytes());
    feed(&mut hash, &lon_q.to_le_bytes());
    hash
}

// ---------------------------------------------------------------------------
// tile_v1.schema.json
// ---------------------------------------------------------------------------

/// Offline baked 256m × 256m tile matching `contracts/tile_v1.schema.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TileV1 {
    pub schema_version: String,
    pub tile_id: [i32; 2],
    pub origin_lat: f64,
    pub origin_lon: f64,
    pub tile_size_m: f64,
    pub terrain: TerrainData,
    pub roads: Vec<RoadSegment>,
    pub intersections: Vec<Intersection>,
    pub buildings: Vec<BuildingFootprint>,
    pub props: Vec<TileProp>,
}

impl TileV1 {
    /// Validate all contract invariants for this tile.
    pub fn validate(&self) -> Result<(), ContractError> {
        check_version(&self.schema_version)?;
        check_finite("origin_lat", self.origin_lat)?;
        if !(-90.0..=90.0).contains(&self.origin_lat) {
            return Err(ContractError::OutOfRange {
                field: "origin_lat".to_string(),
                value: self.origin_lat,
                constraint: "-90.0..=90.0".to_string(),
            });
        }
        check_finite("origin_lon", self.origin_lon)?;
        if !(-180.0..=180.0).contains(&self.origin_lon) {
            return Err(ContractError::OutOfRange {
                field: "origin_lon".to_string(),
                value: self.origin_lon,
                constraint: "-180.0..=180.0".to_string(),
            });
        }
        check_finite("tile_size_m", self.tile_size_m)?;
        if (self.tile_size_m - TILE_SIZE_M).abs() > f64::EPSILON {
            return Err(ContractError::InvalidField {
                field: "tile_size_m".to_string(),
                message: format!("expected {TILE_SIZE_M}, got {}", self.tile_size_m),
            });
        }

        self.terrain.validate()?;
        for (i, road) in self.roads.iter().enumerate() {
            road.validate(i)?;
        }
        for (i, isec) in self.intersections.iter().enumerate() {
            isec.validate(i)?;
        }
        for (i, b) in self.buildings.iter().enumerate() {
            b.validate(i)?;
        }
        for (i, p) in self.props.iter().enumerate() {
            p.validate(i)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerrainData {
    pub resolution: u32,
    pub heights_m: Vec<f32>,
    pub min_elevation_m: f32,
    pub max_elevation_m: f32,
    #[serde(default)]
    pub heightmap_file: Option<String>,
}

impl TerrainData {
    fn validate(&self) -> Result<(), ContractError> {
        if self.resolution < 2 {
            return Err(ContractError::InvalidField {
                field: "terrain.resolution".to_string(),
                message: "must be >= 2".to_string(),
            });
        }
        let expected_len = (self.resolution as usize)
            .checked_mul(self.resolution as usize)
            .ok_or_else(|| ContractError::InvalidField {
                field: "terrain.resolution".to_string(),
                message: "resolution overflow".to_string(),
            })?;
        if self.heights_m.len() != expected_len {
            return Err(ContractError::InvalidField {
                field: "terrain.heights_m".to_string(),
                message: format!(
                    "expected {expected_len} samples ({0}x{0}), got {1}",
                    self.resolution,
                    self.heights_m.len()
                ),
            });
        }
        check_finite_f32("terrain.min_elevation_m", self.min_elevation_m)?;
        check_finite_f32("terrain.max_elevation_m", self.max_elevation_m)?;
        if self.min_elevation_m > self.max_elevation_m {
            return Err(ContractError::InvalidField {
                field: "terrain".to_string(),
                message: "min_elevation_m must be <= max_elevation_m".to_string(),
            });
        }
        for (i, h) in self.heights_m.iter().copied().enumerate() {
            check_finite_f32(&format!("terrain.heights_m[{i}]"), h)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoadClass {
    /// National freeways and expressways; no scooters, pedestrians or frontage.
    Motorway,
    Arterial,
    Secondary,
    Residential,
    Service,
    Footway,
    Cycleway,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoadSegment {
    pub id: String,
    pub name: String,
    pub road_class: RoadClass,
    pub oneway: bool,
    pub lanes_forward: u32,
    pub lanes_backward: u32,
    pub speed_limit_kph: f32,
    pub has_bus_lane: bool,
    pub has_scooter_waiting_box: bool,
    pub width_m: f32,
    pub centerline: Vec<[f64; 2]>,
}

impl RoadSegment {
    fn validate(&self, index: usize) -> Result<(), ContractError> {
        let prefix = format!("roads[{index}]");
        check_non_empty(&format!("{prefix}.id"), &self.id)?;
        check_finite_f32(&format!("{prefix}.speed_limit_kph"), self.speed_limit_kph)?;
        if self.speed_limit_kph <= 0.0 {
            return Err(ContractError::OutOfRange {
                field: format!("{prefix}.speed_limit_kph"),
                value: f64::from(self.speed_limit_kph),
                constraint: "> 0.0".to_string(),
            });
        }
        check_finite_f32(&format!("{prefix}.width_m"), self.width_m)?;
        if self.width_m <= 0.0 {
            return Err(ContractError::OutOfRange {
                field: format!("{prefix}.width_m"),
                value: f64::from(self.width_m),
                constraint: "> 0.0".to_string(),
            });
        }
        if self.centerline.len() < 2 {
            return Err(ContractError::InvalidField {
                field: format!("{prefix}.centerline"),
                message: "must contain at least 2 points".to_string(),
            });
        }
        for (pi, pt) in self.centerline.iter().copied().enumerate() {
            check_finite_vec2(&format!("{prefix}.centerline[{pi}]"), pt)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Intersection {
    pub id: String,
    pub position: [f64; 2],
    pub has_traffic_signal: bool,
    pub signal_cycle_s: f32,
    pub has_scooter_two_stage_box: bool,
    pub connected_road_ids: Vec<String>,
}

impl Intersection {
    fn validate(&self, index: usize) -> Result<(), ContractError> {
        let prefix = format!("intersections[{index}]");
        check_non_empty(&format!("{prefix}.id"), &self.id)?;
        check_finite_vec2(&format!("{prefix}.position"), self.position)?;
        check_finite_f32(&format!("{prefix}.signal_cycle_s"), self.signal_cycle_s)?;
        if self.signal_cycle_s < 0.0 {
            return Err(ContractError::OutOfRange {
                field: format!("{prefix}.signal_cycle_s"),
                value: f64::from(self.signal_cycle_s),
                constraint: ">= 0.0".to_string(),
            });
        }
        if self.connected_road_ids.is_empty() {
            return Err(ContractError::InvalidField {
                field: format!("{prefix}.connected_road_ids"),
                message: "must contain at least 1 road id".to_string(),
            });
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildingUsage {
    Residential,
    ConvenienceStore,
    Restaurant,
    Commercial,
    Campus,
    Civic,
    TransitStation,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildingFootprint {
    pub osm_id: u64,
    #[serde(default)]
    pub name: Option<String>,
    pub centroid_lat: f64,
    pub centroid_lon: f64,
    pub footprint: Vec<[f64; 2]>,
    pub floors: u32,
    pub floor_height_m: f32,
    pub usage: BuildingUsage,
    pub has_arcade: bool,
    pub arcade_depth_m: f32,
    pub arcade_sides: Vec<u32>,
    pub enterable: bool,
    pub seed: u64,
}

impl BuildingFootprint {
    fn validate(&self, index: usize) -> Result<(), ContractError> {
        let prefix = format!("buildings[{index}]");
        check_finite(&format!("{prefix}.centroid_lat"), self.centroid_lat)?;
        check_finite(&format!("{prefix}.centroid_lon"), self.centroid_lon)?;
        if self.footprint.len() < 3 {
            return Err(ContractError::InvalidField {
                field: format!("{prefix}.footprint"),
                message: "must have at least 3 vertices".to_string(),
            });
        }
        for (vi, v) in self.footprint.iter().copied().enumerate() {
            check_finite_vec2(&format!("{prefix}.footprint[{vi}]"), v)?;
        }
        if self.floors < 1 {
            return Err(ContractError::InvalidField {
                field: format!("{prefix}.floors"),
                message: "must be >= 1".to_string(),
            });
        }
        check_finite_f32(&format!("{prefix}.floor_height_m"), self.floor_height_m)?;
        if self.floor_height_m <= 0.0 {
            return Err(ContractError::OutOfRange {
                field: format!("{prefix}.floor_height_m"),
                value: f64::from(self.floor_height_m),
                constraint: "> 0.0".to_string(),
            });
        }
        check_finite_f32(&format!("{prefix}.arcade_depth_m"), self.arcade_depth_m)?;
        if self.arcade_depth_m < 0.0 {
            return Err(ContractError::OutOfRange {
                field: format!("{prefix}.arcade_depth_m"),
                value: f64::from(self.arcade_depth_m),
                constraint: ">= 0.0".to_string(),
            });
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TileProp {
    pub uid: String,
    pub asset_id: String,
    pub position: [f32; 3],
    pub yaw_rad: f32,
    pub scale: [f32; 3],
}

impl TileProp {
    fn validate(&self, index: usize) -> Result<(), ContractError> {
        let prefix = format!("props[{index}]");
        check_non_empty(&format!("{prefix}.uid"), &self.uid)?;
        check_non_empty(&format!("{prefix}.asset_id"), &self.asset_id)?;
        check_finite_vec3(&format!("{prefix}.position"), self.position)?;
        check_finite_f32(&format!("{prefix}.yaw_rad"), self.yaw_rad)?;
        check_finite_vec3(&format!("{prefix}.scale"), self.scale)?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// transit_v1.schema.json
// ---------------------------------------------------------------------------

/// Offline baked transit definitions matching `contracts/transit_v1.schema.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransitV1 {
    pub schema_version: String,
    pub region: String,
    pub bus_routes: Vec<BusRoute>,
    pub mrt_lines: Vec<MrtLine>,
    pub youbike_stations: Vec<YouBikeStation>,
}

impl TransitV1 {
    pub fn validate(&self) -> Result<(), ContractError> {
        check_version(&self.schema_version)?;
        check_non_empty("region", &self.region)?;
        for (i, route) in self.bus_routes.iter().enumerate() {
            route.validate(i)?;
        }
        for (i, line) in self.mrt_lines.iter().enumerate() {
            line.validate(i)?;
        }
        for (i, st) in self.youbike_stations.iter().enumerate() {
            st.validate(i)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BusStop {
    pub stop_id: String,
    pub name: String,
    pub position: [f64; 2],
    pub dwell_time_s: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BusRoute {
    pub route_id: String,
    pub route_name: String,
    pub operator: String,
    pub direction: u8,
    pub headway_peak_s: f32,
    pub headway_offpeak_s: f32,
    pub service_start_sec: f64,
    pub service_end_sec: f64,
    pub stops: Vec<BusStop>,
    pub polyline: Vec<[f64; 2]>,
}

impl BusRoute {
    fn validate(&self, index: usize) -> Result<(), ContractError> {
        let prefix = format!("bus_routes[{index}]");
        check_non_empty(&format!("{prefix}.route_id"), &self.route_id)?;
        check_non_empty(&format!("{prefix}.route_name"), &self.route_name)?;
        check_non_empty(&format!("{prefix}.operator"), &self.operator)?;
        if self.direction > 1 {
            return Err(ContractError::InvalidField {
                field: format!("{prefix}.direction"),
                message: "must be 0 or 1".to_string(),
            });
        }
        check_finite_f32(&format!("{prefix}.headway_peak_s"), self.headway_peak_s)?;
        check_finite_f32(&format!("{prefix}.headway_offpeak_s"), self.headway_offpeak_s)?;
        if self.headway_peak_s <= 0.0 || self.headway_offpeak_s <= 0.0 {
            return Err(ContractError::InvalidField {
                field: format!("{prefix}.headway"),
                message: "peak and offpeak headways must be > 0".to_string(),
            });
        }
        check_finite(&format!("{prefix}.service_start_sec"), self.service_start_sec)?;
        check_finite(&format!("{prefix}.service_end_sec"), self.service_end_sec)?;
        if !(0.0..=SECONDS_PER_DAY).contains(&self.service_start_sec)
            || !(0.0..=SECONDS_PER_DAY).contains(&self.service_end_sec)
        {
            return Err(ContractError::InvalidField {
                field: format!("{prefix}.service_window"),
                message: "service_start_sec and service_end_sec must be within 0..=86400".to_string(),
            });
        }
        if self.stops.len() < 2 {
            return Err(ContractError::InvalidField {
                field: format!("{prefix}.stops"),
                message: "must have at least 2 stops".to_string(),
            });
        }
        for (si, stop) in self.stops.iter().enumerate() {
            check_non_empty(&format!("{prefix}.stops[{si}].stop_id"), &stop.stop_id)?;
            check_finite_vec2(&format!("{prefix}.stops[{si}].position"), stop.position)?;
            check_finite_f32(&format!("{prefix}.stops[{si}].dwell_time_s"), stop.dwell_time_s)?;
            if stop.dwell_time_s < 0.0 {
                return Err(ContractError::OutOfRange {
                    field: format!("{prefix}.stops[{si}].dwell_time_s"),
                    value: f64::from(stop.dwell_time_s),
                    constraint: ">= 0.0".to_string(),
                });
            }
        }
        if self.polyline.len() < 2 {
            return Err(ContractError::InvalidField {
                field: format!("{prefix}.polyline"),
                message: "must have at least 2 points".to_string(),
            });
        }
        for (pi, pt) in self.polyline.iter().copied().enumerate() {
            check_finite_vec2(&format!("{prefix}.polyline[{pi}]"), pt)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MrtEntrance {
    pub id: String,
    pub name: String,
    pub position: [f64; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MrtStation {
    pub station_id: String,
    pub name: String,
    pub entrances: Vec<MrtEntrance>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MrtLine {
    pub line_id: String,
    pub line_name: String,
    pub color_hex: String,
    pub headway_peak_s: f32,
    pub headway_offpeak_s: f32,
    pub stations: Vec<MrtStation>,
}

impl MrtLine {
    fn validate(&self, index: usize) -> Result<(), ContractError> {
        let prefix = format!("mrt_lines[{index}]");
        check_non_empty(&format!("{prefix}.line_id"), &self.line_id)?;
        let valid_hex = self.color_hex.len() == 7
            && self.color_hex.starts_with('#')
            && self.color_hex[1..].bytes().all(|b| b.is_ascii_hexdigit());
        if !valid_hex {
            return Err(ContractError::InvalidField {
                field: format!("{prefix}.color_hex"),
                message: format!("expected #RRGGBB, got '{}'", self.color_hex),
            });
        }
        check_finite_f32(&format!("{prefix}.headway_peak_s"), self.headway_peak_s)?;
        check_finite_f32(&format!("{prefix}.headway_offpeak_s"), self.headway_offpeak_s)?;
        if self.headway_peak_s <= 0.0 || self.headway_offpeak_s <= 0.0 {
            return Err(ContractError::InvalidField {
                field: format!("{prefix}.headway"),
                message: "headways must be > 0".to_string(),
            });
        }
        if self.stations.is_empty() {
            return Err(ContractError::InvalidField {
                field: format!("{prefix}.stations"),
                message: "must contain at least 1 station".to_string(),
            });
        }
        for (si, st) in self.stations.iter().enumerate() {
            if st.entrances.is_empty() {
                return Err(ContractError::InvalidField {
                    field: format!("{prefix}.stations[{si}].entrances"),
                    message: "must contain at least 1 entrance".to_string(),
                });
            }
            for (ei, en) in st.entrances.iter().enumerate() {
                check_finite_vec2(
                    &format!("{prefix}.stations[{si}].entrances[{ei}].position"),
                    en.position,
                )?;
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct YouBikeStation {
    pub station_id: String,
    pub name: String,
    pub position: [f64; 2],
    pub capacity: u32,
    pub initial_bikes: u32,
}

impl YouBikeStation {
    fn validate(&self, index: usize) -> Result<(), ContractError> {
        let prefix = format!("youbike_stations[{index}]");
        check_non_empty(&format!("{prefix}.station_id"), &self.station_id)?;
        check_finite_vec2(&format!("{prefix}.position"), self.position)?;
        if self.capacity == 0 {
            return Err(ContractError::InvalidField {
                field: format!("{prefix}.capacity"),
                message: "must be >= 1".to_string(),
            });
        }
        if self.initial_bikes > self.capacity {
            return Err(ContractError::InvalidField {
                field: format!("{prefix}.initial_bikes"),
                message: "must be <= capacity".to_string(),
            });
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// manifest_v1.schema.json
// ---------------------------------------------------------------------------

/// CC0 asset registry matching `contracts/manifest_v1.schema.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetManifestV1 {
    pub schema_version: String,
    pub assets: Vec<AssetEntry>,
}

impl AssetManifestV1 {
    /// Parse a manifest from JSON text and validate all entries.
    pub fn from_json_str(json: &str) -> Result<Self, ContractError> {
        let manifest: Self = serde_json::from_str(json)?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn validate(&self) -> Result<(), ContractError> {
        check_version(&self.schema_version)?;
        if self.assets.is_empty() {
            return Err(ContractError::InvalidField {
                field: "assets".to_string(),
                message: "manifest must contain at least 1 asset".to_string(),
            });
        }
        let mut seen = HashSet::with_capacity(self.assets.len());
        for (i, entry) in self.assets.iter().enumerate() {
            entry.validate(i)?;
            if !seen.insert(entry.id.as_str()) {
                return Err(ContractError::DuplicateAssetId(entry.id.clone()));
            }
        }
        Ok(())
    }

    pub fn get(&self, asset_id: &str) -> Option<&AssetEntry> {
        self.assets.iter().find(|entry| entry.id == asset_id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetCategory {
    StreetFurniture,
    Vehicle,
    BuildingPart,
    InteriorFurniture,
    SmallProp,
    Transit,
    Foliage,
    Character,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColliderShape {
    Box,
    Capsule,
    Cylinder,
    ConvexHull,
    Trimesh,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhysicsTier {
    Static,
    DynamicCritical,
    DynamicSmallProp,
    Kinematic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrimitiveShape {
    Box,
    Cylinder,
    Capsule,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FallbackShape {
    Box,
    Cylinder,
    Capsule,
    Composite,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FallbackSubPart {
    pub shape: PrimitiveShape,
    pub offset_m: [f32; 3],
    pub size_m: [f32; 3],
    pub color_rgba: [f32; 4],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FallbackSpec {
    pub shape: FallbackShape,
    pub base_color_rgba: [f32; 4],
    pub roughness: f32,
    pub metallic: f32,
    #[serde(default)]
    pub emissive_rgba: Option<[f32; 4]>,
    #[serde(default)]
    pub sub_parts: Vec<FallbackSubPart>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cc0Source {
    pub license: String,
    pub author: String,
    pub source_url: String,
    pub local_path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetEntry {
    pub id: String,
    pub display_name: String,
    pub category: AssetCategory,
    pub aabb_m: [f32; 3],
    pub collider: ColliderShape,
    pub physics_tier: PhysicsTier,
    pub interactable: bool,
    pub grabbable: bool,
    pub mass_kg: f32,
    pub cc0_source: Cc0Source,
    pub fallback: FallbackSpec,
}

impl AssetEntry {
    fn validate(&self, index: usize) -> Result<(), ContractError> {
        let prefix = format!("assets[{index}]");
        let valid_id = !self.id.is_empty()
            && self
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        if !valid_id {
            return Err(ContractError::InvalidField {
                field: format!("{prefix}.id"),
                message: format!("must match ^[a-z0-9_]+$, got '{}'", self.id),
            });
        }
        check_non_empty(&format!("{prefix}.display_name"), &self.display_name)?;
        check_positive_vec3(&format!("{prefix}.aabb_m"), self.aabb_m)?;
        check_finite_f32(&format!("{prefix}.mass_kg"), self.mass_kg)?;
        if self.mass_kg < 0.0 {
            return Err(ContractError::OutOfRange {
                field: format!("{prefix}.mass_kg"),
                value: f64::from(self.mass_kg),
                constraint: ">= 0.0".to_string(),
            });
        }
        check_non_empty(&format!("{prefix}.cc0_source.license"), &self.cc0_source.license)?;
        check_non_empty(&format!("{prefix}.cc0_source.author"), &self.cc0_source.author)?;
        check_non_empty(
            &format!("{prefix}.cc0_source.source_url"),
            &self.cc0_source.source_url,
        )?;
        check_non_empty(
            &format!("{prefix}.cc0_source.local_path"),
            &self.cc0_source.local_path,
        )?;

        check_rgba(
            &format!("{prefix}.fallback.base_color_rgba"),
            self.fallback.base_color_rgba,
        )?;
        check_unit_f32(&format!("{prefix}.fallback.roughness"), self.fallback.roughness)?;
        check_unit_f32(&format!("{prefix}.fallback.metallic"), self.fallback.metallic)?;
        if let Some(emissive) = self.fallback.emissive_rgba {
            check_rgba(&format!("{prefix}.fallback.emissive_rgba"), emissive)?;
        }
        if self.fallback.shape == FallbackShape::Composite && self.fallback.sub_parts.is_empty() {
            return Err(ContractError::InvalidField {
                field: format!("{prefix}.fallback.sub_parts"),
                message: "composite fallback must define at least 1 sub_part".to_string(),
            });
        }
        for (si, part) in self.fallback.sub_parts.iter().enumerate() {
            check_finite_vec3(
                &format!("{prefix}.fallback.sub_parts[{si}].offset_m"),
                part.offset_m,
            )?;
            check_positive_vec3(
                &format!("{prefix}.fallback.sub_parts[{si}].size_m"),
                part.size_m,
            )?;
            check_rgba(
                &format!("{prefix}.fallback.sub_parts[{si}].color_rgba"),
                part.color_rgba,
            )?;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// delta_save_v1.schema.json
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WeatherState {
    Sunny,
    AfternoonThunderstorm,
    PlumRain,
    Typhoon,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlayerTransform {
    pub position: [f32; 3],
    pub yaw_rad: f32,
    pub pitch_rad: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectTransform {
    pub position: [f32; 3],
    pub rotation_xyzw: [f32; 4],
    pub scale: [f32; 3],
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectState {
    #[serde(default)]
    pub is_open: Option<bool>,
    #[serde(default)]
    pub is_lit: Option<bool>,
    #[serde(default)]
    pub custom_flags: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectDelta {
    pub building_id: String,
    pub object_uid: String,
    pub transform: ObjectTransform,
    pub state: ObjectState,
}

/// Compact player delta save matching `contracts/delta_save_v1.schema.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeltaSaveV1 {
    pub schema_version: String,
    pub save_id: String,
    pub updated_at_unix_s: u64,
    pub world_time_s: f64,
    pub weather: WeatherState,
    pub tw_chaos: f32,
    pub player_transform: PlayerTransform,
    pub deltas: Vec<ObjectDelta>,
}

impl DeltaSaveV1 {
    pub fn validate(&self) -> Result<(), ContractError> {
        check_version(&self.schema_version)?;
        check_non_empty("save_id", &self.save_id)?;
        check_finite("world_time_s", self.world_time_s)?;
        if !(0.0..SECONDS_PER_DAY).contains(&self.world_time_s) {
            return Err(ContractError::OutOfRange {
                field: "world_time_s".to_string(),
                value: self.world_time_s,
                constraint: "0.0..86400.0".to_string(),
            });
        }
        check_unit_f32("tw_chaos", self.tw_chaos)?;
        check_finite_vec3("player_transform.position", self.player_transform.position)?;
        check_finite_f32("player_transform.yaw_rad", self.player_transform.yaw_rad)?;
        check_finite_f32("player_transform.pitch_rad", self.player_transform.pitch_rad)?;

        for (i, d) in self.deltas.iter().enumerate() {
            let prefix = format!("deltas[{i}]");
            check_non_empty(&format!("{prefix}.building_id"), &d.building_id)?;
            check_non_empty(&format!("{prefix}.object_uid"), &d.object_uid)?;
            check_finite_vec3(&format!("{prefix}.transform.position"), d.transform.position)?;
            for (qi, q) in d.transform.rotation_xyzw.iter().copied().enumerate() {
                check_finite_f32(&format!("{prefix}.transform.rotation_xyzw[{qi}]"), q)?;
            }
            check_finite_vec3(&format!("{prefix}.transform.scale"), d.transform.scale)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sample_tile() -> TileV1 {
        TileV1 {
            schema_version: SCHEMA_VERSION_V1.to_string(),
            tile_id: [0, 0],
            origin_lat: 25.0145,
            origin_lon: 121.5342,
            tile_size_m: TILE_SIZE_M,
            terrain: TerrainData {
                resolution: 2,
                heights_m: vec![8.0, 8.2, 8.1, 8.3],
                min_elevation_m: 8.0,
                max_elevation_m: 8.3,
                heightmap_file: None,
            },
            roads: vec![RoadSegment {
                id: "roosevelt_sec4_n".to_string(),
                name: "羅斯福路四段".to_string(),
                road_class: RoadClass::Arterial,
                oneway: false,
                lanes_forward: 3,
                lanes_backward: 3,
                speed_limit_kph: 50.0,
                has_bus_lane: true,
                has_scooter_waiting_box: true,
                width_m: 28.0,
                centerline: vec![[0.0, 0.0], [0.0, 256.0]],
            }],
            intersections: vec![Intersection {
                id: "isec_roosevelt_xinsheng".to_string(),
                position: [128.0, 128.0],
                has_traffic_signal: true,
                signal_cycle_s: 120.0,
                has_scooter_two_stage_box: true,
                connected_road_ids: vec!["roosevelt_sec4_n".to_string()],
            }],
            buildings: vec![BuildingFootprint {
                osm_id: 100_001,
                name: Some("台大校門側商店".to_string()),
                centroid_lat: 25.0151,
                centroid_lon: 121.5346,
                footprint: vec![[10.0, 10.0], [24.0, 10.0], [24.0, 26.0], [10.0, 26.0]],
                floors: 5,
                floor_height_m: 3.4,
                usage: BuildingUsage::ConvenienceStore,
                has_arcade: true,
                arcade_depth_m: 3.6,
                arcade_sides: vec![0],
                enterable: true,
                seed: compute_building_seed(100_001, 25.0151, 121.5346),
            }],
            props: vec![TileProp {
                uid: "prop_lamp_001".to_string(),
                asset_id: "tw_street_lamp".to_string(),
                position: [5.0, 8.1, 12.0],
                yaw_rad: 0.0,
                scale: [1.0, 1.0, 1.0],
            }],
        }
    }

    fn sample_transit() -> TransitV1 {
        TransitV1 {
            schema_version: SCHEMA_VERSION_V1.to_string(),
            region: "gongguan_ntu".to_string(),
            bus_routes: vec![BusRoute {
                route_id: "236_f".to_string(),
                route_name: "236".to_string(),
                operator: "欣欣客運".to_string(),
                direction: 0,
                headway_peak_s: 300.0,
                headway_offpeak_s: 600.0,
                service_start_sec: 19_800.0,
                service_end_sec: 82_800.0,
                stops: vec![
                    BusStop {
                        stop_id: "stop_gongguan".to_string(),
                        name: "捷運公館站".to_string(),
                        position: [128.0, 60.0],
                        dwell_time_s: 20.0,
                    },
                    BusStop {
                        stop_id: "stop_ntu".to_string(),
                        name: "台大".to_string(),
                        position: [128.0, 220.0],
                        dwell_time_s: 20.0,
                    },
                ],
                polyline: vec![[128.0, 0.0], [128.0, 256.0]],
            }],
            mrt_lines: vec![MrtLine {
                line_id: "G".to_string(),
                line_name: "松山新店線".to_string(),
                color_hex: "#008659".to_string(),
                headway_peak_s: 240.0,
                headway_offpeak_s: 420.0,
                stations: vec![MrtStation {
                    station_id: "G07".to_string(),
                    name: "公館".to_string(),
                    entrances: vec![MrtEntrance {
                        id: "G07_exit3".to_string(),
                        name: "3號出口".to_string(),
                        position: [140.0, 120.0],
                    }],
                }],
            }],
            youbike_stations: vec![YouBikeStation {
                station_id: "YB_NTU_GATE".to_string(),
                name: "捷運公館站(2號出口)".to_string(),
                position: [132.0, 115.0],
                capacity: 40,
                initial_bikes: 24,
            }],
        }
    }

    fn sample_delta_save() -> DeltaSaveV1 {
        DeltaSaveV1 {
            schema_version: SCHEMA_VERSION_V1.to_string(),
            save_id: "slot_01".to_string(),
            updated_at_unix_s: 1_798_367_613,
            world_time_s: 43_200.0,
            weather: WeatherState::AfternoonThunderstorm,
            tw_chaos: 0.65,
            player_transform: PlayerTransform {
                position: [12.5, 8.2, 18.0],
                yaw_rad: 1.57,
                pitch_rad: 0.0,
            },
            deltas: vec![ObjectDelta {
                building_id: "osm_100001".to_string(),
                object_uid: "bento_01".to_string(),
                transform: ObjectTransform {
                    position: [14.0, 9.0, 19.0],
                    rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0, 1.0, 1.0],
                },
                state: ObjectState {
                    is_open: Some(true),
                    is_lit: None,
                    custom_flags: BTreeMap::new(),
                },
            }],
        }
    }

    #[test]
    fn tile_v1_round_trip_and_validate() {
        let tile = sample_tile();
        tile.validate().expect("sample tile should be valid");
        let json = serde_json::to_string(&tile).unwrap();
        let parsed: TileV1 = serde_json::from_str(&json).unwrap();
        parsed.validate().unwrap();
        assert_eq!(tile, parsed);
    }

    #[test]
    fn transit_v1_round_trip_and_validate() {
        let transit = sample_transit();
        transit.validate().expect("sample transit should be valid");
        let json = serde_json::to_string(&transit).unwrap();
        let parsed: TransitV1 = serde_json::from_str(&json).unwrap();
        parsed.validate().unwrap();
        assert_eq!(transit, parsed);
    }

    #[test]
    fn delta_save_v1_round_trip_and_validate() {
        let save = sample_delta_save();
        save.validate().expect("sample delta save should be valid");
        let json = serde_json::to_string(&save).unwrap();
        let parsed: DeltaSaveV1 = serde_json::from_str(&json).unwrap();
        parsed.validate().unwrap();
        assert_eq!(save, parsed);
    }

    #[test]
    fn negative_validation_cases_are_rejected() {
        let mut bad_ver = sample_tile();
        bad_ver.schema_version = "2.0".to_string();
        assert!(matches!(
            bad_ver.validate(),
            Err(ContractError::SchemaVersionMismatch { .. })
        ));

        let mut nan_tile = sample_tile();
        nan_tile.terrain.heights_m[0] = f32::NAN;
        assert!(matches!(
            nan_tile.validate(),
            Err(ContractError::NonFiniteValue { .. })
        ));

        let mut bad_chaos = sample_delta_save();
        bad_chaos.tw_chaos = 1.5;
        assert!(matches!(
            bad_chaos.validate(),
            Err(ContractError::OutOfRange { .. })
        ));

        let mut bad_hex = sample_transit();
        bad_hex.mrt_lines[0].color_hex = "green".to_string();
        assert!(matches!(
            bad_hex.validate(),
            Err(ContractError::InvalidField { .. })
        ));
    }

    #[test]
    fn workspace_manifest_json_loads_and_validates() {
        let manifest_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("assets")
            .join("manifest.json");
        let raw = std::fs::read_to_string(&manifest_path)
            .expect("assets/manifest.json must exist and be readable");
        let manifest = AssetManifestV1::from_json_str(&raw).expect("manifest must validate");
        assert!(
            manifest.assets.len() >= 20,
            "manifest should define at least 20 core assets, found {}",
            manifest.assets.len()
        );

        let json = serde_json::to_string(&manifest).unwrap();
        let round_tripped = AssetManifestV1::from_json_str(&json).unwrap();
        assert_eq!(manifest, round_tripped);
    }

    #[test]
    fn manifest_rejects_duplicate_ids_and_negative_aabb() {
        let manifest_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("assets")
            .join("manifest.json");
        let raw = std::fs::read_to_string(&manifest_path).unwrap();
        let mut manifest = AssetManifestV1::from_json_str(&raw).unwrap();

        let dup = manifest.assets[0].clone();
        manifest.assets.push(dup);
        assert!(matches!(
            manifest.validate(),
            Err(ContractError::DuplicateAssetId(_))
        ));

        manifest.assets.pop();
        manifest.assets[0].aabb_m[1] = -1.0;
        assert!(matches!(
            manifest.validate(),
            Err(ContractError::OutOfRange { .. })
        ));
    }

    #[test]
    fn building_seed_is_deterministic() {
        let s1 = compute_building_seed(123456, 25.0151234, 121.5346789);
        let s2 = compute_building_seed(123456, 25.0151231, 121.5346786);
        let s3 = compute_building_seed(123457, 25.0151234, 121.5346789);
        assert_eq!(s1, s2, "minor sub-0.1m jitter should hash identically");
        assert_ne!(s1, s3, "different OSM IDs should yield different seeds");
    }
}
