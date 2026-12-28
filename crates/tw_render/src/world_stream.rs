//! World streaming: map chunk loading, floating origin, tile and terrain level of detail, player motion.
//!
//! World coordinates are f64 meters (`east`, `north`); Bevy space is `x = east - origin`,
//! `z = -(north - origin)` around a tile-aligned origin that follows the player, because f32 loses
//! centimeters a few hundred kilometers away from zero.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, LoadContext, LoadState};
use bevy::input::mouse::AccumulatedMouseMotion;
use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use bevy::tasks::{block_on, futures_lite::future, AsyncComputeTaskPool, Task};
use tw_core::contracts::{BuildingFootprint, TileV1, TILE_SIZE_M};
use tw_core::collision::{arcade_depth, is_clear, is_storefront, slide, Body, Mover, Slide, TileColliders, CAR, PEDESTRIAN, TILE_OVERHANG_M, TWO_WHEELER};
use tw_core::landmarks;
use tw_core::motion::{walk_velocity, Suspension, SuspensionSpec};
use tw_core::map_chunk::{ChunkLevel, Cover, MapChunk, MapChunkV1, MapIndexV1, MapOverview};
use tw_core::road_graph::point_in_polygon;
use tw_core::road_surface::{stand_height, SurfaceKind};
use tw_core::terrain_lod::{select_nodes, LodParams, TerrainNode};
use tw_core::world_region::{is_in_region, latlon_to_world_region, tile_at, REGION_WORLD_X_M, REGION_WORLD_Y_M, SPAWN_LATLON};
use tw_core::world_tile::{build_world_tile, TileSource, WorldTile};

use crate::camera_photo::{fly_camera, CameraViewMode, PhotoModeState};
use crate::external::{ExternalModels, ModelTable};
use crate::frame_gate::next_frame;
use crate::lod_fade::{self, LodFade, FADE_S as LOD_FADE_S};
use crate::mesh_kit::{rgb, MeshBuf};
use crate::props;
use crate::shaders::{AsphaltMaterial, DecalMaterial, FacadeMaterial, Flutter, GroundMaterial, Haze, PropsMaterial, Puddles, Ripples, SignalMaterial, Slopes, WaterMaterial, WindowLights};
use crate::textures;
use crate::tier_config::TierConfig;
use crate::tile_mesh::{self, TileGeometry, TileLod, FACADE_STYLES};
use crate::vehicle_ctrl::VehicleControlState;
use crate::weather::Shelter;

const TILE: f32 = TILE_SIZE_M as f32;
/// The origin moves once the player is this far from it.
const REBASE_DISTANCE_M: f32 = 1536.0;
const EYE_HEIGHT_M: f32 = 1.65;
/// Distance between two unevennesses of the road that can be felt.
const BUMP_EVERY_M: f32 = 19.0;
const LANDMARK_RANGE_M: f64 = 14_000.0;

// ------------------------------------------------------------------------------------------- assets

/// Decoded map chunk.
#[derive(Asset, TypePath)]
pub struct ChunkAsset(pub Arc<MapChunk>);

/// Any other JSON document of the map folder, parsed by its consumer.
#[derive(Asset, TypePath)]
pub struct JsonAsset(pub Vec<u8>);

#[derive(Default, TypePath)]
struct ChunkLoader;

#[derive(Default, TypePath)]
struct JsonLoader;

impl AssetLoader for ChunkLoader {
    type Asset = ChunkAsset;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(&self, reader: &mut dyn Reader, _: &(), _: &mut LoadContext<'_>) -> Result<ChunkAsset, std::io::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let raw = MapChunkV1::from_json_slice(&bytes).map_err(std::io::Error::other)?;
        Ok(ChunkAsset(Arc::new(MapChunk::decode(&raw))))
    }

    fn extensions(&self) -> &[&str] {
        &["chunk.json"]
    }
}

impl AssetLoader for JsonLoader {
    type Asset = JsonAsset;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(&self, reader: &mut dyn Reader, _: &(), _: &mut LoadContext<'_>) -> Result<JsonAsset, std::io::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        Ok(JsonAsset(bytes))
    }

    fn extensions(&self) -> &[&str] {
        &["map.json", "json"]
    }
}

// -------------------------------------------------------------------------------------------- store

enum ChunkState {
    Loading(Handle<ChunkAsset>),
    Ready(Arc<MapChunk>),
    Failed,
}

/// Index state: chunk requests wait for it; without any index the world is synthetic.
#[derive(Default)]
enum IndexState {
    #[default]
    Unrequested,
    Loading(Handle<JsonAsset>),
    Ready {
        region: HashSet<[i32; 2]>,
        city: HashSet<[i32; 2]>,
    },
    Missing,
}

/// Loaded map data and the coordinate frame.
#[derive(Resource)]
pub struct WorldTileStore {
    pub attribution: String,
    /// Origin tile of Bevy space.
    origin: [i32; 2],
    tiles: HashMap<[i32; 2], Arc<WorldTile>>,
    index: IndexState,
    overview_handle: Option<Handle<JsonAsset>>,
    pub overview: Option<Arc<MapOverview>>,
    region: HashMap<[i32; 2], ChunkState>,
    city: HashMap<[i32; 2], ChunkState>,
    /// Increases whenever `tiles` changes.
    pub revision: u64,
}

impl WorldTileStore {
    fn new() -> Self {
        let [e, n] = latlon_to_world_region(SPAWN_LATLON[0], SPAWN_LATLON[1]);
        Self {
            attribution: "© OpenStreetMap contributors (ODbL)".into(),
            origin: tile_at(e, n),
            tiles: HashMap::new(),
            index: IndexState::Unrequested,
            overview_handle: None,
            overview: None,
            region: HashMap::new(),
            city: HashMap::new(),
            revision: 0,
        }
    }

    pub fn origin_m(&self) -> [f64; 2] {
        [f64::from(self.origin[0]) * TILE_SIZE_M, f64::from(self.origin[1]) * TILE_SIZE_M]
    }

    pub fn to_world(&self, x: f32, z: f32) -> [f64; 2] {
        let o = self.origin_m();
        [o[0] + f64::from(x), o[1] - f64::from(z)]
    }

    pub fn to_local(&self, east: f64, north: f64) -> Vec2 {
        let o = self.origin_m();
        Vec2::new((east - o[0]) as f32, (o[1] - north) as f32)
    }

    pub fn tile_of(&self, x: f32, z: f32) -> [i32; 2] {
        [
            self.origin[0] + (x / TILE).floor() as i32,
            self.origin[1] + (-z / TILE).floor() as i32,
        ]
    }

    /// Bevy-space position of a tile's south-west corner.
    pub fn tile_corner(&self, tid: [i32; 2]) -> Vec3 {
        Vec3::new((tid[0] - self.origin[0]) as f32 * TILE, 0.0, -((tid[1] - self.origin[1]) as f32) * TILE)
    }

    pub fn world_tile(&self, tid: [i32; 2]) -> Option<&Arc<WorldTile>> {
        self.tiles.get(&tid)
    }

    pub fn get_tile(&self, tid: &[i32; 2]) -> Option<&TileV1> {
        self.tiles.get(tid).map(|t| &t.tile)
    }

    /// Tiles within a Chebyshev radius that are already built.
    pub fn tiles_around(&self, center: [i32; 2], radius: i32) -> impl Iterator<Item = &Arc<WorldTile>> {
        // Always in the same order, so that callers can compare results.
        (center[0] - radius..=center[0] + radius)
            .flat_map(move |x| (center[1] - radius..=center[1] + radius).map(move |y| [x, y]))
            .filter_map(|id| self.tiles.get(&id))
    }

    fn split(&self, x: f32, z: f32) -> ([i32; 2], f32, f32) {
        let t = self.tile_of(x, z);
        let c = self.tile_corner(t);
        (t, (x - c.x).clamp(0.0, TILE), (c.z - z).clamp(0.0, TILE))
    }

    pub fn sample_elevation(&self, x: f32, z: f32) -> f32 {
        self.surface(x, z, None)
    }

    /// Walkable height; decks and tunnel floors within reach of `foot_y` win over the ground.
    pub fn surface(&self, x: f32, z: f32, foot_y: Option<f32>) -> f32 {
        let (t, lx, ly) = self.split(x, z);
        let Some(w) = self.tiles.get(&t) else {
            let [e, n] = self.to_world(x, z);
            return self.base_height(e, n);
        };
        // Wide roads and decks of the tiles next door reach over the border.
        let neighbours = self.neighbours(t, [lx, ly], 22.0).map(|(d, n)| (&n.surface, [lx - d[0], ly - d[1]]));
        stand_height(w.detail.ground.height(lx, ly), &w.surface, [lx, ly], neighbours, foot_y)
    }

    /// Loaded tiles next to `t` that are closer than `reach` to a point in it, with their offset.
    fn neighbours(&self, t: [i32; 2], p: [f32; 2], reach: f32) -> impl Iterator<Item = ([f32; 2], &WorldTile)> {
        let side = |v: f32| if v < reach { -1 } else if v > TILE - reach { 1 } else { 0 };
        let (sx, sy) = (side(p[0]), side(p[1]));
        [[sx, 0], [0, sy], [sx, sy]]
            .into_iter()
            .enumerate()
            .filter(move |(i, d)| *d != [0, 0] && (*i < 2 || (sx != 0 && sy != 0)))
            .filter_map(move |(_, d)| Some((d.map(|v| v as f32 * TILE), &**self.tiles.get(&[t[0] + d[0], t[1] + d[1]])?)))
    }

    /// Moves a body past walls and `movers`. Positions are `[x, -z]`.
    pub fn slide(&self, movers: &[Mover], body: &Body, dir: [f32; 2], from: [f32; 2], to: [f32; 2], foot: f32) -> Slide {
        slide(&self.solids_around(from), movers, body, dir, from, to, foot)
    }

    /// Whether a body at `at` (`[x, -z]`) overlaps neither walls nor `movers`.
    pub fn fits(&self, movers: &[Mover], body: &Body, dir: [f32; 2], at: [f32; 2], foot: f32) -> bool {
        is_clear(&self.solids_around(at), movers, body, dir, at, foot)
    }

    /// Colliders of the tiles around `p` (`[x, -z]`) with the position of their south-west corner.
    fn solids_around(&self, p: [f32; 2]) -> Vec<(&TileColliders, [f32; 2])> {
        let (t, lx, ly) = self.split(p[0], -p[1]);
        let c = self.tile_corner(t);
        let own = self.tiles.get(&t).map(|w| ([0.0; 2], &**w));
        own.into_iter()
            .chain(self.neighbours(t, [lx, ly], TILE_OVERHANG_M))
            .map(|(d, w)| (&w.solids, [c.x + d[0], d[1] - c.z]))
            .collect()
    }

    /// Longest free distance from `from` backwards along `dir`, up to `want`, for the follow camera.
    fn clear_behind(&self, from: Vec3, forward: Vec3, want: f32) -> f32 {
        const PROBE: Body = Body { radius: 0.3, spine: &[0.0], vehicle: true };
        let steps = (want / 0.5).ceil() as usize;
        let at = |k: usize| from - forward * (want * k as f32 / steps as f32);
        let free = (1..=steps).take_while(|k| {
            let p = at(*k);
            let q = [p.x, -p.z];
            self.slide(&[], &PROBE, [1.0, 0.0], q, q, from.y).hit.is_none()
        });
        want * free.count() as f32 / steps as f32
    }

    pub fn water_level(&self, x: f32, z: f32) -> Option<f32> {
        let (t, lx, ly) = self.split(x, z);
        let g = &self.tiles.get(&t)?.detail.ground;
        g.water_at(lx, ly).or_else(|| (g.height(lx, ly) < 0.0).then_some(0.0))
    }

    /// Terrain height from the best loaded source.
    pub fn base_height(&self, east: f64, north: f64) -> f32 {
        let id = ChunkLevel::Region.chunk_of(tile_at(east, north));
        if let Some(ChunkState::Ready(c)) = self.region.get(&id) {
            let o = c.origin_m();
            return c.height_local((east - o[0]) as f32, (north - o[1]) as f32);
        }
        match &self.overview {
            Some(o) => o.height(east, north),
            None => tw_core::world_region::regional_elevation_m(east, north),
        }
    }

    pub fn building_at(&self, x: f32, z: f32) -> Option<&BuildingFootprint> {
        let (t, lx, ly) = self.split(x, z);
        self.tiles
            .get(&t)?
            .tile
            .buildings
            .iter()
            .find(|b| point_in_polygon([f64::from(lx), f64::from(ly)], &b.footprint))
    }

    /// Roof over somebody who stands at height `foot`.
    pub fn shelter(&self, x: f32, z: f32, foot: f32) -> Shelter {
        let (t, lx, ly) = self.split(x, z);
        let Some(w) = self.tiles.get(&t) else { return Shelter::None };
        if w.detail.ground.height(lx, ly) - foot > 5.0 && w.in_tunnel(lx, ly, foot) {
            return Shelter::Vault;
        }
        let mut deck = false;
        w.surface.visit(lx, ly, |kind, h| deck |= kind == SurfaceKind::Deck && h > foot + 3.0);
        if deck {
            return Shelter::Vault;
        }
        let house = w.tile.buildings.iter().zip(&w.detail.buildings).find(|(b, ex)| {
            (ex.base_z - 2.0..ex.base_z + ex.height_m - 1.0).contains(&foot) && point_in_polygon([f64::from(lx), f64::from(ly)], &b.footprint)
        });
        let Some((b, ex)) = house else { return Shelter::None };
        let n = b.footprint.len();
        let corner = |i: usize| Vec2::new(b.footprint[i % n][0] as f32, b.footprint[i % n][1] as f32);
        let (p, q) = (corner(ex.front_edge), corner(ex.front_edge + 1));
        // Counterclockwise outlines: outwards is to the right.
        let out = -(q - p).normalize_or(Vec2::X).perp();
        let inside = (p - Vec2::new(lx, ly)).dot(out);
        let arcade = b.has_arcade && is_storefront(b, ex, ex.front_edge, p.distance(q)) && inside < arcade_depth(b);
        let mid = (p + q) * 0.5;
        let c = self.tile_corner(t);
        Shelter::House { front: Vec2::new(c.x + mid.x, c.z - mid.y), out: Vec2::new(out.x, -out.y), arcade }
    }

    /// Rough distance to the sea, up to 400 m.
    pub fn sea_distance(&self, x: f32, z: f32) -> Option<f32> {
        [0.0f32, 25.0, 60.0, 110.0, 180.0, 280.0, 400.0].into_iter().find(|r| {
            (0..12).any(|k| {
                let a = k as f32 / 12.0 * std::f32::consts::TAU;
                let (t, lx, ly) = self.split(x + a.cos() * r, z + a.sin() * r);
                self.tiles.get(&t).is_some_and(|w| w.detail.ground.cover_at(lx, ly) == Cover::Sea)
            })
        })
    }

    /// Floor of the generated rooms at a point inside an enterable building.
    pub fn interior_floor(&self, x: f32, z: f32) -> Option<f32> {
        let b = self.building_at(x, z).filter(|b| b.enterable)?;
        let c = self.tile_corner(self.tile_of(x, z));
        Some(self.interior_base(b, c) + 0.08)
    }

    /// Height at which the rooms of a building in the tile with corner `c` are placed.
    pub fn interior_base(&self, b: &BuildingFootprint, c: Vec3) -> f32 {
        self.sample_elevation(c.x + b.footprint[0][0] as f32, c.z - b.footprint[0][1] as f32)
    }

    /// `None` while the chunk is still on its way; `Some(None)` when there is no such chunk.
    fn chunk(&self, level: ChunkLevel, tid: [i32; 2]) -> Option<Option<Arc<MapChunk>>> {
        let id = level.chunk_of(tid);
        let IndexState::Ready { region, city } = &self.index else {
            return matches!(self.index, IndexState::Missing).then_some(None);
        };
        let (listed, map) = match level {
            ChunkLevel::Region => (region, &self.region),
            ChunkLevel::City => (city, &self.city),
        };
        if !listed.contains(&id) {
            return Some(None);
        }
        match map.get(&id) {
            Some(ChunkState::Ready(c)) => Some(Some(c.clone())),
            Some(ChunkState::Failed) => Some(None),
            _ => None,
        }
    }

    /// The overview is still on its way; without one, heights come from a coarse formula.
    fn awaits_overview(&self) -> bool {
        self.overview_handle.is_some() || matches!(self.index, IndexState::Unrequested)
    }

    /// Loaded region chunk that covers a whole terrain node.
    fn node_region(&self, n: TerrainNode) -> Option<Arc<MapChunk>> {
        if n.level > 4 {
            return None;
        }
        let [w, s, ..] = n.tile_rect();
        match self.region.get(&ChunkLevel::Region.chunk_of([w, s])) {
            Some(ChunkState::Ready(c)) => Some(c.clone()),
            _ => None,
        }
    }

    /// Coarse chunks around the player: main roads far beyond the detailed tiles.
    pub fn region_chunks(&self) -> Vec<Arc<MapChunk>> {
        self.region.values().filter_map(|c| if let ChunkState::Ready(c) = c { Some(c.clone()) } else { None }).collect()
    }

    pub fn loaded_chunks(&self) -> (usize, usize) {
        let n = |m: &HashMap<[i32; 2], ChunkState>| m.values().filter(|c| matches!(c, ChunkState::Ready(_))).count();
        (n(&self.region), n(&self.city))
    }
}

/// Shared meshes and materials.
#[derive(Debug, Resource)]
pub struct SharedVisualPalette {
    pub unit_cube: Handle<Mesh>,
    pub door_mat: Handle<StandardMaterial>,
    pub ground_mat: Handle<GroundMaterial>,
    pub asphalt_mat: Handle<AsphaltMaterial>,
    pub paving_mat: Handle<StandardMaterial>,
    pub facade_mats: [Handle<FacadeMaterial>; 6],
    /// Vertex-coloured material shared by all props, vehicles, people and landmarks.
    pub props_mat: Handle<PropsMaterial>,
    /// Unlit, brightened at night.
    pub glow_mat: Handle<StandardMaterial>,
    /// The same for shop fronts, following the opening hours.
    pub shop_mat: Handle<StandardMaterial>,
    pub signal_mat: Handle<SignalMaterial>,
    /// Rivers, lakes and the sea.
    pub water_mat: Handle<WaterMaterial>,
    /// Road lettering, flags and grilles, see [`crate::decals`].
    pub decal_mat: Handle<DecalMaterial>,
    /// Current brightness of illuminated signs, applied to new sign materials.
    pub sign_glow: f32,
}

/// Keeps an entity at a fixed world position when the origin moves.
#[derive(Debug, Component)]
pub struct WorldAnchor {
    pub east: f64,
    pub north: f64,
    pub y: f32,
}

/// Systems that move the player and the origin; everything placed in Bevy space runs after them.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct OriginSet;

/// Request to move the player: world meters plus heading in radians (0 = north, clockwise), and optionally the
/// pitch of the view with the height above the ground.
#[derive(Debug, Default, Resource)]
pub struct TravelRequest(pub Option<([f64; 2], f32)>, pub Option<[f32; 2]>);

/// The picture goes dark on the way and comes back once the streets around the new place are complete.
#[derive(Debug, Resource)]
pub struct Journey {
    phase: Leg,
    /// Without any fading, for measurements.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub instant: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Leg {
    Here,
    /// Darkness 0..=1.
    Leaving(f32),
    /// Seconds waited in the dark.
    Arriving(f32),
    Opening(f32),
}

const FADE_S: f32 = 0.3;
/// Slow connections see the unfinished place after this time.
const MAX_WAIT_S: f32 = 20.0;

impl Default for Journey {
    fn default() -> Self {
        // The first arrival is the start of the program.
        Self { phase: Leg::Arriving(0.0), instant: false }
    }
}

impl Journey {
    /// Advances by one frame; `true` when the player has to be moved now.
    fn step(&mut self, requested: bool, ready: bool, dt: f32) -> bool {
        if self.instant {
            self.phase = Leg::Here;
            return requested;
        }
        let (next, go) = match self.phase {
            Leg::Here if requested => (Leg::Leaving(0.0), false),
            Leg::Opening(a) if requested => (Leg::Leaving(a), false),
            Leg::Leaving(a) if a >= 1.0 => (Leg::Arriving(0.0), requested),
            Leg::Leaving(a) => (Leg::Leaving((a + dt / FADE_S).min(1.0)), false),
            Leg::Arriving(_) if requested => (Leg::Arriving(0.0), true),
            Leg::Arriving(s) if ready || s > MAX_WAIT_S => (Leg::Opening(1.0), false),
            Leg::Arriving(s) => (Leg::Arriving(s + dt), false),
            Leg::Opening(a) if a <= 0.0 => (Leg::Here, false),
            Leg::Opening(a) => (Leg::Opening((a - dt / FADE_S).max(0.0)), false),
            Leg::Here => (Leg::Here, false),
        };
        self.phase = next;
        go
    }

    pub fn darkness(&self) -> f32 {
        match self.phase {
            Leg::Here => 0.0,
            Leg::Leaving(a) | Leg::Opening(a) => a,
            Leg::Arriving(_) => 1.0,
        }
    }
}

/// Emitted after the origin moved by the given Bevy-space offset.
#[derive(Debug, Message)]
pub struct OriginShifted;

#[derive(Debug, Component)]
pub struct PlayerExplorer {
    pub yaw_rad: f32,
    pub pitch_rad: f32,
    pub speed_mps: f32,
    pub current_speed_mps: f32,
    pub lean_roll_rad: f32,
    pub floor_offset_m: f32,
    pub walk_bob_phase: f32,
    /// Smoothed height of the surface under the player.
    pub foot_y: f32,
    /// Distance of the camera behind the player's body; 0 in first person.
    pub follow_m: f32,
    /// Movement of the vehicle body on its springs.
    pub sway: Suspension,
    /// Walking velocity `[x, z]` and the direction the body faces in third person.
    pub walk_mps: [f32; 2],
    pub body_yaw: f32,
    /// Sitting down: height of the eyes above the feet, and where to stand up again.
    pub seat: Option<Seat>,
    /// Extra height of the eyes, eases into and out of a seat.
    pub crouch_m: f32,
    /// Snap to the ground once terrain is loaded (after spawn and travel).
    pub settle: bool,
}

/// A place to sit, in Bevy space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Seat {
    pub at: Vec2,
    pub eye_m: f32,
    /// Where to stand up again.
    pub back: Vec2,
    /// About to stand up.
    pub rise: bool,
}

/// Where the player stands, at eye height. In third person the camera transform hangs behind this point.
pub fn body_position(tf: &Transform, ex: &PlayerExplorer) -> Vec3 {
    if ex.follow_m <= 0.0 {
        return tf.translation;
    }
    let p = tf.translation + Vec3::new(-ex.yaw_rad.sin(), 0.0, -ex.yaw_rad.cos()) * ex.follow_m;
    Vec3::new(p.x, ex.foot_y + ex.floor_offset_m + EYE_HEIGHT_M, p.z)
}

/// Collision outline of the player in or on `vehicle`.
pub fn body_of(vehicle: Option<tw_core::traffic_ai::VehicleKind>) -> Body {
    use tw_core::traffic_ai::VehicleKind;
    match vehicle {
        None => PEDESTRIAN,
        Some(VehicleKind::Scooter125cc | VehicleKind::YouBike) => TWO_WHEELER,
        Some(_) => CAR,
    }
}

/// Vehicles and people near the player, positions `[x, -z]`; rewritten every frame.
#[derive(Debug, Default, Resource)]
pub struct Obstacles(pub Vec<Mover>);

/// Virtual stick input written by touch controls.
#[derive(Debug, Default, Resource)]
pub struct TouchInput {
    pub walk: Vec2,
    pub look: Vec2,
}

#[derive(Component)]
struct OceanFollower;

/// Material with a per-tile sign atlas.
#[derive(Component)]
pub struct SignFace;

/// Material of a tile part.
enum Paint {
    Ground,
    Asphalt,
    Paving,
    Facade(usize),
    Props,
    Glow,
    Shops,
    Decals,
    Water,
    Signal,
    Signs(Box<Image>),
}

struct TilePart {
    mesh: Mesh,
    paint: Paint,
    casts: bool,
    bytes: usize,
}

struct BuiltTile {
    tile: Arc<WorldTile>,
    parts: VecDeque<TilePart>,
    triangles: usize,
    vents: Vec<Vec3>,
}

/// A built tile whose parts are still being uploaded; its root is hidden until then.
struct Placing {
    root: Entity,
    lod: TileLod,
    parts: VecDeque<TilePart>,
    triangles: usize,
    vents: Vec<Vec3>,
}

#[derive(Default)]
struct TileSlot {
    shown: Option<(Entity, TileLod)>,
    triangles: usize,
    pending: Option<(Task<BuiltTile>, TileLod)>,
    placing: Option<Placing>,
    /// Kitchen vents in tile space.
    vents: Vec<Vec3>,
    /// Nothing was here before; until this time (seconds since the start) the tile only fades in.
    solid_from_s: f32,
    /// Open sea or outside the map: nothing to draw.
    empty: bool,
}

struct NodeSlot {
    entity: Option<Entity>,
    task: Option<Task<Mesh>>,
    /// Waits for a free build slot.
    queued: bool,
    /// Built, but shown only together with the rest of the selection.
    hidden: bool,
    detailed: bool,
}

enum LandmarkSlot {
    /// Solid, glass and glowing parts, as far as there are any.
    Building(Task<[Option<Mesh>; 3]>),
    Shown(Entity),
}

#[derive(Resource, Default)]
pub struct StreamedTiles {
    slots: HashMap<[i32; 2], TileSlot>,
    nodes: HashMap<TerrainNode, NodeSlot>,
    landmarks: HashMap<usize, LandmarkSlot>,
    /// Nodes of an earlier selection that still fill the gaps of the current one.
    retired_nodes: Vec<Entity>,
    last_select: Option<([i32; 2], i32, usize)>,
    /// Chebyshev radius around the player within which every tile is on screen; negative for none.
    covered: i32,
    pub builds: u64,
    /// All tiles of the ring are on screen in their final detail.
    pub settled: bool,
}

pub struct WorldStreamPlugin;

impl StreamedTiles {
    /// The tile and its eight neighbours are on screen in full detail.
    fn is_ready_around(&self, here: [i32; 2]) -> bool {
        (-1..=1).flat_map(|y| (-1..=1).map(move |x| [here[0] + x, here[1] + y])).all(|t| self.slots.get(&t).is_some_and(|s| s.empty || s.shown.is_some_and(|x| x.1 == TileLod::Full)))
    }

    /// Kitchen vents of the tiles around `here`, with the tile whose corner they are measured from.
    pub fn vents_around(&self, here: [i32; 2]) -> impl Iterator<Item = ([i32; 2], &Vec3)> {
        (-1..=1).flat_map(move |y| (-1..=1).map(move |x| [here[0] + x, here[1] + y])).filter_map(|t| Some((t, self.slots.get(&t)?))).flat_map(|(t, s)| s.vents.iter().map(move |v| (t, v)))
    }

    /// Triangles of all loaded tiles.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn triangles(&self) -> usize {
        self.slots.values().map(|s| s.triangles).sum()
    }

    /// No map chunk, tile or terrain node is loading any more.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn is_idle(&self, store: &WorldTileStore) -> bool {
        let loading = |m: &HashMap<[i32; 2], ChunkState>| m.values().any(|c| matches!(c, ChunkState::Loading(_)));
        let landmarks = self.landmarks.values().all(|l| matches!(l, LandmarkSlot::Shown(_)));
        self.settled && landmarks && store.overview_handle.is_none() && !loading(&store.region) && !loading(&store.city) && self.nodes.values().all(|n| n.task.is_none() && !n.queued)
    }
}

impl Plugin for WorldStreamPlugin {
    fn build(&self, app: &mut App) {
        app.init_asset::<ChunkAsset>()
            .init_asset::<JsonAsset>()
            .init_asset_loader::<ChunkLoader>()
            .init_asset_loader::<JsonLoader>()
            .insert_resource(WorldTileStore::new())
            .init_resource::<StreamedTiles>()
            .init_resource::<TravelRequest>()
            .init_resource::<Journey>()
            .init_resource::<TouchInput>()
            .init_resource::<Obstacles>()
            .add_message::<OriginShifted>()
            .add_systems(Startup, (create_palette, spawn_world).chain())
            .add_systems(
                Update,
                (
                    (apply_travel, move_explorer, fly_camera, enforce_soft_boundary, rebase_origin).chain().in_set(OriginSet),
                    load_chunks,
                    stream_tiles,
                    stream_terrain,
                    stream_landmarks,
                    lod_fade::advance,
                    move_sea,
                    crate::signal_lamps::switch,
                )
                    .chain(),
            );
        #[cfg(target_arch = "wasm32")]
        app.add_systems(First, crate::frame_gate::release);
    }
}

#[allow(clippy::type_complexity)]
fn create_palette(
    mut commands: Commands,
    tier: Res<TierConfig>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    (mut waters, mut facades, mut roads, mut signals): (ResMut<Assets<WaterMaterial>>, ResMut<Assets<FacadeMaterial>>, ResMut<Assets<AsphaltMaterial>>, ResMut<Assets<SignalMaterial>>),
    (mut props, mut grounds, mut decals): (ResMut<Assets<PropsMaterial>>, ResMut<Assets<GroundMaterial>>, ResMut<Assets<DecalMaterial>>),
    mut images: ResMut<Assets<Image>>,
) {
    let n = tier.facade_px;
    let facade_mats = FACADE_STYLES.map(|style| {
        let t = textures::facade(style, n);
        let base = StandardMaterial {
            base_color_texture: Some(images.add(t.albedo)),
            normal_map_texture: Some(images.add(t.normal)),
            metallic_roughness_texture: Some(images.add(t.orm)),
            emissive_texture: t.emissive.map(|e| images.add(e)),
            emissive: LinearRgba::BLACK,
            metallic: 1.0,
            perceptual_roughness: 1.0,
            reflectance: 0.5,
            ..default()
        };
        facades.add(FacadeMaterial { base, extension: WindowLights { on: Vec4::new(1.0, 0.0, 0.0, 0.0), mist: Vec4::ZERO } })
    });
    let mut surface = |t: textures::TextureSet| {
        StandardMaterial {
            base_color_texture: Some(images.add(t.albedo)),
            normal_map_texture: Some(images.add(t.normal)),
            metallic_roughness_texture: Some(images.add(t.orm)),
            metallic: 0.0,
            perceptual_roughness: 1.0,
            reflectance: 0.3,
            ..default()
        }
    };
    let asphalt_mat = roads.add(AsphaltMaterial { base: surface(textures::asphalt(n)), extension: Puddles::default() });
    let paving_mat = materials.add(surface(textures::pavers(n / 2)));
    let ground_tex = images.add(textures::ground(n / 2));
    let water = WaterMaterial {
        base: StandardMaterial {
            alpha_mode: AlphaMode::Blend,
            perceptual_roughness: 0.09,
            reflectance: 0.5,
            ..default()
        },
        extension: Ripples {
            normals: images.add(textures::water_normal(n / 2)),
            mist: Vec4::ZERO,
        },
    };
    commands.insert_resource(SharedVisualPalette {
        unit_cube: meshes.add(Cuboid::new(1.0, 1.0, 1.0)),
        door_mat: materials.add(StandardMaterial {
            base_color: Color::srgb(0.55, 0.36, 0.22),
            perceptual_roughness: 0.65,
            ..default()
        }),
        ground_mat: grounds.add(GroundMaterial {
            base: StandardMaterial {
                base_color_texture: Some(ground_tex.clone()),
                perceptual_roughness: 0.96,
                reflectance: 0.18,
                ..default()
            },
            extension: Slopes { mist: Vec4::ZERO, grain: ground_tex },
        }),
        asphalt_mat,
        paving_mat,
        facade_mats,
        props_mat: props.add(PropsMaterial {
            base: StandardMaterial {
                perceptual_roughness: 0.68,
                reflectance: 0.42,
                ..default()
            },
            extension: Haze::default(),
        }),
        glow_mat: materials.add(StandardMaterial {
            unlit: true,
            ..default()
        }),
        shop_mat: materials.add(StandardMaterial {
            unlit: true,
            ..default()
        }),
        signal_mat: signals.add(SignalMaterial::default()),
        water_mat: waters.add(water),
        decal_mat: decals.add(DecalMaterial {
            base: StandardMaterial {
                base_color_texture: Some(images.add(crate::decals::atlas())),
                alpha_mode: AlphaMode::Blend,
                perceptual_roughness: 0.7,
                reflectance: 0.3,
                ..default()
            },
            extension: Flutter::default(),
        }),
        sign_glow: 0.04,
    });
}

fn spawn_world(mut commands: Commands, store: Res<WorldTileStore>, palette: Res<SharedVisualPalette>, mut meshes: ResMut<Assets<Mesh>>) {
    let [e, n] = latlon_to_world_region(SPAWN_LATLON[0], SPAWN_LATLON[1]);
    let p = store.to_local(e, n);
    let y = store.base_height(e, n);
    commands.spawn((
        Camera3d::default(),
        Transform::from_xyz(p.x, y + EYE_HEIGHT_M, p.y),
        PlayerExplorer {
            yaw_rad: 0.35,
            pitch_rad: -0.02,
            speed_mps: 6.0,
            current_speed_mps: 0.0,
            lean_roll_rad: 0.0,
            floor_offset_m: 0.0,
            walk_bob_phase: 0.0,
            foot_y: y,
            follow_m: 0.0,
            sway: Suspension::default(),
            walk_mps: [0.0; 2],
            body_yaw: 0.35,
            seat: None,
            crouch_m: 0.0,
            settle: true,
        },
    ));

    // The sea: one far-reaching sheet that follows the player.
    let mut m = MeshBuf::default();
    let rings = [0.0f32, 400.0, 1_600.0, 6_000.0, 24_000.0, 90_000.0];
    let col = rgb([26, 74, 96]);
    for w in rings.windows(2) {
        let seg = 32;
        for k in 0..seg {
            let p = |k: usize, r: f32| {
                let a = k as f32 / seg as f32 * std::f32::consts::TAU;
                Vec3::new(a.cos() * r, 0.0, -a.sin() * r)
            };
            let q = [p(k, w[0]), p(k, w[1]), p(k + 1, w[1]), p(k + 1, w[0])];
            let i = m.pos.len() as u32;
            for v in q {
                m.vertex(v, Vec3::Y, [0.0; 2], [col[0], col[1], col[2], 0.96]);
            }
            m.idx.extend_from_slice(&[i, i + 1, i + 2, i, i + 2, i + 3]);
        }
    }
    commands.spawn((
        Mesh3d(meshes.add(m.build_plain())),
        MeshMaterial3d(palette.water_mat.clone()),
        Transform::default(),
        NotShadowCaster,
        OceanFollower,
    ));
}

#[allow(clippy::too_many_arguments)]
fn apply_travel(time: Res<Time>, mut journey: ResMut<Journey>, mut waited: Local<bool>, streamed: Res<StreamedTiles>, mut hud: ResMut<tw_debug::hud::HudPanels>, mut req: ResMut<TravelRequest>, mut store: ResMut<WorldTileStore>, mut shifted: MessageWriter<OriginShifted>, mut player: Query<(&mut Transform, &mut PlayerExplorer)>, mut ctrl: ResMut<VehicleControlState>, mut photo: ResMut<PhotoModeState>) {
    let Some((mut tf, mut ex)) = player.iter_mut().next() else { return };
    let ready = streamed.is_ready_around(store.tile_of(tf.translation.x, tf.translation.z));
    let go = journey.step(req.0.is_some(), ready, time.delta_secs().min(0.1));
    hud.set_fade(journey.darkness());
    let waits = matches!(journey.phase, Leg::Arriving(_));
    if waits != *waited {
        *waited = waits;
        hud.set(tw_debug::hud::HudSlot::Prompt, if waits { "正在載入街區" } else { "" });
    }
    #[cfg(target_arch = "wasm32")]
    crate::frame_gate::hurry(waits);
    if !go {
        return;
    }
    let Some(([e, n], heading)) = req.0.take() else { return };
    let [pitch, height] = req.1.take().unwrap_or_default();
    let e = e.clamp(2_000.0, REGION_WORLD_X_M - 2_000.0);
    let n = n.clamp(2_000.0, REGION_WORLD_Y_M - 2_000.0);
    store.origin = tile_at(e, n);
    let p = store.to_local(e, n);
    let y = store.base_height(e, n).max(0.0);
    tf.translation = Vec3::new(p.x, y + EYE_HEIGHT_M, p.y);
    ex.yaw_rad = -heading;
    ex.pitch_rad = pitch;
    ex.foot_y = y;
    ex.floor_offset_m = height;
    ex.current_speed_mps = 0.0;
    ex.walk_mps = [0.0; 2];
    ex.seat = None;
    ex.follow_m = 0.0;
    ex.settle = true;
    // Whatever asked for the journey, the player leaves vehicles and the free camera behind.
    ctrl.riding = None;
    ex.lean_roll_rad = 0.0;
    photo.free = None;
    shifted.write(OriginShifted);
}

fn rebase_origin(
    mut store: ResMut<WorldTileStore>,
    mut shifted: MessageWriter<OriginShifted>,
    mut reader: Local<Option<[i32; 2]>>,
    mut player: Query<&mut Transform, With<PlayerExplorer>>,
    mut anchored: Query<(&mut Transform, &WorldAnchor), Without<PlayerExplorer>>,
) {
    let Some(mut tf) = player.iter_mut().next() else { return };
    if tf.translation.x.abs() > REBASE_DISTANCE_M || tf.translation.z.abs() > REBASE_DISTANCE_M {
        let t = store.tile_of(tf.translation.x, tf.translation.z);
        let c = store.tile_corner(t);
        tf.translation.x -= c.x;
        tf.translation.z -= c.z;
        store.origin = t;
        shifted.write(OriginShifted);
    }
    if *reader != Some(store.origin) {
        *reader = Some(store.origin);
        for (mut a, w) in &mut anchored {
            let p = store.to_local(w.east, w.north);
            a.translation = Vec3::new(p.x, w.y, p.y);
        }
    }
}

fn load_chunks(
    mut store: ResMut<WorldTileStore>,
    server: Res<AssetServer>,
    tier: Res<TierConfig>,
    mut chunks: ResMut<Assets<ChunkAsset>>,
    jsons: Res<Assets<JsonAsset>>,
    player: Query<&Transform, With<PlayerExplorer>>,
) {
    let store = &mut *store;
    match &store.index {
        IndexState::Unrequested => {
            store.index = IndexState::Loading(server.load("map/index.json"));
            store.overview_handle = Some(server.load("map/overview.map.json"));
        }
        IndexState::Loading(h) => {
            if let Some(doc) = jsons.get(h) {
                store.index = match serde_json::from_slice::<MapIndexV1>(&doc.0) {
                    Ok(i) => {
                        store.attribution = i.attribution;
                        IndexState::Ready {
                            region: i.region.into_iter().collect(),
                            city: i.city.into_iter().collect(),
                        }
                    }
                    Err(e) => {
                        error!("map/index.json is invalid: {e}");
                        IndexState::Missing
                    }
                };
            } else if matches!(server.load_state(h), LoadState::Failed(_)) {
                warn!("no baked map found; using the synthetic fallback world");
                store.index = IndexState::Missing;
            }
        }
        _ => {}
    }
    if let Some(h) = &store.overview_handle {
        if let Some(doc) = jsons.get(h) {
            match MapOverview::from_json_slice(&doc.0) {
                Ok(o) => store.overview = Some(Arc::new(o)),
                Err(e) => error!("map/overview.map.json is invalid: {e}"),
            }
            store.overview_handle = None;
        } else if matches!(server.load_state(h), LoadState::Failed(_)) {
            warn!("map/overview.map.json could not be loaded; distant terrain is approximate");
            store.overview_handle = None;
        }
    }
    let Some(ptf) = player.iter().next() else { return };
    let here = store.tile_of(ptf.translation.x, ptf.translation.z);

    for (level, reach, cap) in [
        (ChunkLevel::Region, tier.mid_radius.max(if tier.build_slots > 1 { 40 } else { 18 }), if tier.build_slots > 1 { 72 } else { 20 }),
        (ChunkLevel::City, tier.mid_radius, if tier.build_slots > 1 { 40 } else { 12 }),
    ] {
        let IndexState::Ready { region, city } = &store.index else { break };
        let (listed, map) = match level {
            ChunkLevel::Region => (region, &mut store.region),
            ChunkLevel::City => (city, &mut store.city),
        };
        for (id, state) in map.iter_mut() {
            if let ChunkState::Loading(h) = state {
                if let Some(c) = chunks.remove(&*h) {
                    *state = ChunkState::Ready(c.0);
                } else if matches!(server.load_state(&*h), LoadState::Failed(_)) {
                    warn!("chunk {} could not be loaded", level.asset_path(*id));
                    *state = ChunkState::Failed;
                }
            }
        }
        let (lo, hi) = (level.chunk_of([here[0] - reach, here[1] - reach]), level.chunk_of([here[0] + reach, here[1] + reach]));
        let dist = |id: [i32; 2]| {
            let t = level.tiles();
            let c = [id[0] * t + t / 2 - here[0], id[1] * t + t / 2 - here[1]];
            c[0].abs().max(c[1].abs())
        };
        let loading = map.values().filter(|s| matches!(s, ChunkState::Loading(_))).count();
        let mut want: Vec<[i32; 2]> = (lo[0]..=hi[0])
            .flat_map(|x| (lo[1]..=hi[1]).map(move |y| [x, y]))
            .filter(|id| listed.contains(id) && !map.contains_key(id))
            .collect();
        want.sort_by_key(|id| (dist(*id), *id));
        for id in want.into_iter().take(6usize.saturating_sub(loading)) {
            map.insert(id, ChunkState::Loading(server.load(level.asset_path(id))));
        }
        if map.len() > cap {
            let mut ids: Vec<[i32; 2]> = map.keys().copied().collect();
            ids.sort_by_key(|id| std::cmp::Reverse((dist(*id), *id)));
            for id in ids.into_iter().take(map.len() - cap) {
                if dist(id) > reach + level.tiles() {
                    map.remove(&id);
                }
            }
        }
    }
}

/// Builds a tile off-thread; on the web it pauses between steps instead of blocking the page.
async fn build_tile(tid: [i32; 2], lod: TileLod, models: Arc<ModelTable>, sign_px: u32, cached: Option<Arc<WorldTile>>, region: Option<Arc<MapChunk>>, city: Option<Arc<MapChunk>>) -> BuiltTile {
    let tile = match cached {
        Some(t) => t,
        None => {
            let t = Arc::new(build_world_tile(tid, region.as_deref(), city.as_deref()));
            next_frame().await;
            t
        }
    };
    let mut geo = TileGeometry { models, ..default() };
    for step in 0..tile_mesh::BUILD_STEPS {
        tile_mesh::build_step(&tile, lod, sign_px, &mut geo, step);
        next_frame().await;
    }
    let triangles = geo.triangles();
    let full = lod == TileLod::Full;
    let mut raw = vec![
        (geo.ground, Paint::Ground, false),
        (geo.asphalt, Paint::Asphalt, false),
        (geo.paving, Paint::Paving, false),
        (geo.props, Paint::Props, full),
        (geo.deco, Paint::Props, false),
        (geo.glow, Paint::Glow, false),
        (geo.shops, Paint::Shops, false),
        (geo.decals, Paint::Decals, false),
        (geo.water, Paint::Water, false),
        (geo.signals, Paint::Signal, false),
    ];
    raw.extend(geo.facade.into_iter().enumerate().map(|(i, m)| (m, Paint::Facade(i), full)));
    raw.extend(geo.signs.map(|(img, m)| (m, Paint::Signs(Box::new(img)), false)));
    let mut parts = VecDeque::new();
    for (m, paint, casts) in raw {
        if m.is_empty() {
            continue;
        }
        let mesh = if matches!(paint, Paint::Props | Paint::Glow | Paint::Shops | Paint::Water) { m.build_plain() } else { m.build() };
        let texels = if let Paint::Signs(img) = &paint { img.data.as_ref().map_or(0, Vec::len) } else { 0 };
        let bytes = mesh.get_vertex_buffer_size() + mesh.get_index_buffer_bytes().map_or(0, <[u8]>::len) + texels;
        parts.push_back(TilePart { mesh, paint, casts, bytes });
        next_frame().await;
    }
    BuiltTile { tile, parts, triangles, vents: geo.vents }
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::type_complexity)]
fn stream_tiles(
    mut commands: Commands,
    mut store: ResMut<WorldTileStore>,
    mut state: ResMut<StreamedTiles>,
    (journey, time, models): (Res<Journey>, Res<Time>, Res<ExternalModels>),
    tier: Res<TierConfig>,
    palette: Res<SharedVisualPalette>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    (player, fading): (Query<&Transform, With<PlayerExplorer>>, Query<(), With<LodFade>>),
) {
    let Some(ptf) = player.iter().next() else { return };
    if !models.settled {
        return;
    }
    let now = time.elapsed_secs();
    let here = store.tile_of(ptf.translation.x, ptf.translation.z);
    let state = &mut *state;
    let cheb = |t: [i32; 2]| (t[0] - here[0]).abs().max((t[1] - here[1]).abs());

    // Collect finished builds.
    let mut placing: Vec<(i32, [i32; 2])> = Vec::new();
    for (tid, slot) in &mut state.slots {
        if let Some((task, lod)) = &mut slot.pending {
            if let Some(built) = block_on(future::poll_once(task)) {
                let root = commands
                    .spawn((
                        Transform::from_translation(store.tile_corner(*tid)),
                        Visibility::Hidden,
                        WorldAnchor {
                            east: f64::from(tid[0]) * TILE_SIZE_M,
                            north: f64::from(tid[1]) * TILE_SIZE_M,
                            y: 0.0,
                        },
                    ))
                    .id();
                slot.placing = Some(Placing {
                    root,
                    lod: *lod,
                    parts: built.parts,
                    triangles: built.triangles,
                    vents: built.vents,
                });
                slot.pending = None;
                state.builds += 1;
                // Another level of detail of a known tile changes nothing for simulations.
                if store.tiles.get(tid).is_none_or(|t| !Arc::ptr_eq(t, &built.tile)) {
                    store.tiles.insert(*tid, built.tile);
                    store.revision += 1;
                }
            }
        }
        if slot.placing.is_some() {
            placing.push((cheb(*tid), *tid));
        }
    }

    // Hand their meshes to the GPU in small portions, nearest tile first, and swap complete tiles in.
    placing.sort_unstable();
    // Behind the curtain a long frame does not hurt.
    let mut budget = tier.upload_bytes as isize * if journey.darkness() >= 1.0 { 8 } else { 1 };
    for (_, tid) in placing {
        let Some(slot) = state.slots.get_mut(&tid) else { continue };
        let Some(p) = &mut slot.placing else { continue };
        while budget > 0 {
            let Some(part) = p.parts.pop_front() else { break };
            budget -= part.bytes as isize;
            spawn_part(&mut commands, &palette, &mut meshes, &mut materials, &mut images, p.root, part);
        }
        if p.parts.is_empty() {
            commands.entity(p.root).insert((Visibility::Inherited, LodFade::ARRIVING));
            slot.triangles = p.triangles;
            slot.vents = std::mem::take(&mut p.vents);
            if let Some((old, _)) = slot.shown.replace((p.root, p.lod)) {
                commands.entity(old).entry::<LodFade>().and_modify(|mut f| f.leave()).or_insert(LodFade::LEAVING);
            } else {
                slot.solid_from_s = now + LOD_FADE_S * 1.5;
            }
            slot.placing = None;
        }
        if budget <= 0 {
            break;
        }
    }

    // Drop tiles that fell out of range, with one ring of hysteresis.
    let gone: Vec<[i32; 2]> = state.slots.keys().copied().filter(|t| cheb(*t) > tier.mid_radius + 1).collect();
    for tid in gone {
        if let Some(slot) = state.slots.remove(&tid) {
            for e in slot.shown.map(|s| s.0).into_iter().chain(slot.placing.map(|p| p.root)) {
                commands.entity(e).despawn();
            }
        }
        if store.tiles.remove(&tid).is_some() {
            store.revision += 1;
        }
    }

    let mut want: Vec<[i32; 2]> = (-tier.mid_radius..=tier.mid_radius)
        .flat_map(|dy| (-tier.mid_radius..=tier.mid_radius).map(move |dx| [here[0] + dx, here[1] + dy]))
        .collect();
    want.sort_by_key(|t| ((t[0] - here[0]).pow(2) + (t[1] - here[1]).pow(2), *t));
    let mut running = state.slots.values().filter(|s| s.pending.is_some()).count();
    // Finished tiles that wait for their upload keep their whole geometry in memory.
    let waiting = state.slots.values().filter(|s| s.placing.is_some()).count();
    let slots = if waiting > tier.build_slots * 2 { 0 } else { tier.build_slots };
    let lod_at = |d: i32| {
        if d <= tier.near_radius {
            TileLod::Full
        } else if d <= tier.detail_radius {
            TileLod::Reduced
        } else {
            TileLod::Far
        }
    };
    state.covered = tier.mid_radius;
    let mut busy = running > 0 || waiting > 0;
    for tid in want {
        let slot = state.slots.entry(tid).or_default();
        if slot.empty {
            continue;
        }
        let d = cheb(tid);
        let lod = lod_at(d);
        if let Some((root, shown)) = slot.shown {
            // Set for a tile with nothing shown before it. Slow frames stretch the fade past the estimate.
            if slot.solid_from_s > 0.0 && slot.solid_from_s <= now && !fading.contains(root) {
                slot.solid_from_s = 0.0;
            }
            if slot.solid_from_s > 0.0 {
                // The terrain below stays until the tile covers it.
                state.covered = state.covered.min(d - 1);
            }
            // Keep a detailed tile until the player is well away from it.
            if shown == lod || shown == lod_at(d - 1) {
                continue;
            }
        } else {
            state.covered = state.covered.min(d - 1);
        }
        busy = true;
        if slot.pending.is_some() || slot.placing.is_some() || running >= slots {
            continue;
        }
        if !is_in_region(tid[0], tid[1]) {
            slot.empty = true;
            continue;
        }
        let (Some(region), Some(city)) = (store.chunk(ChunkLevel::Region, tid), store.chunk(ChunkLevel::City, tid)) else {
            continue;
        };
        if region.is_none() && city.is_none() && matches!(store.index, IndexState::Ready { .. }) {
            slot.empty = true;
            continue;
        }
        let cached = store.tiles.get(&tid).cloned();
        slot.pending = Some((AsyncComputeTaskPool::get().spawn(build_tile(tid, lod, models.table.clone(), tier.sign_atlas_px, cached, region, city)), lod));
        running += 1;
    }
    state.settled = !busy;
}

fn spawn_part(
    commands: &mut Commands,
    palette: &SharedVisualPalette,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
    root: Entity,
    part: TilePart,
) {
    let mesh = Mesh3d(meshes.add(part.mesh));
    let mut sign = false;
    let mat = match part.paint {
        Paint::Ground | Paint::Props => {
            let casts = part.casts;
            let mut e = commands.spawn((mesh, Transform::default(), ChildOf(root)));
            if matches!(part.paint, Paint::Ground) {
                e.insert(MeshMaterial3d(palette.ground_mat.clone()));
            } else {
                e.insert(MeshMaterial3d(palette.props_mat.clone()));
            }
            if !casts {
                e.insert(NotShadowCaster);
            }
            return;
        }
        Paint::Asphalt => {
            commands.spawn((mesh, MeshMaterial3d(palette.asphalt_mat.clone()), Transform::default(), ChildOf(root), NotShadowCaster));
            return;
        }
        Paint::Paving => palette.paving_mat.clone(),
        Paint::Facade(i) => {
            let mut e = commands.spawn((mesh, MeshMaterial3d(palette.facade_mats[i].clone()), Transform::default(), ChildOf(root)));
            if !part.casts {
                e.insert(NotShadowCaster);
            }
            return;
        }
        Paint::Shops => palette.shop_mat.clone(),
        Paint::Glow => palette.glow_mat.clone(),
        Paint::Decals => {
            commands.spawn((mesh, MeshMaterial3d(palette.decal_mat.clone()), Transform::default(), ChildOf(root), NotShadowCaster));
            return;
        }
        Paint::Water => {
            commands.spawn((mesh, MeshMaterial3d(palette.water_mat.clone()), Transform::default(), ChildOf(root), NotShadowCaster));
            return;
        }
        Paint::Signal => {
            commands.spawn((mesh, MeshMaterial3d(palette.signal_mat.clone()), Transform::default(), ChildOf(root), NotShadowCaster));
            return;
        }
        Paint::Signs(img) => {
            sign = true;
            let tex = images.add(*img);
            materials.add(StandardMaterial {
                base_color_texture: Some(tex.clone()),
                emissive_texture: Some(tex),
                emissive: LinearRgba::gray(palette.sign_glow),
                perceptual_roughness: 0.5,
                ..default()
            })
        }
    };
    let mut e = commands.spawn((mesh, MeshMaterial3d(mat), Transform::default(), ChildOf(root)));
    if !part.casts {
        e.insert(NotShadowCaster);
    }
    if sign {
        e.insert(SignFace);
    }
}

/// Regular grid with skirts; colors follow land cover where a region chunk is loaded.
fn node_mesh(node: TerrainNode, region: Option<Arc<MapChunk>>, overview: Option<Arc<MapOverview>>) -> MeshBuf {
    const N: usize = 24;
    let size = node.size_m();
    let (w, s) = (f64::from(node.x) * size, f64::from(node.y) * size);
    let step = size / N as f64;
    let height = |e: f64, n: f64| -> f32 {
        if let Some(c) = &region {
            let o = c.origin_m();
            let (x, y) = (e - o[0], n - o[1]);
            if (0.0..=4096.0).contains(&x) && (0.0..=4096.0).contains(&y) {
                return c.height_local(x as f32, y as f32);
            }
        }
        match &overview {
            Some(o) => o.height(e, n),
            None => tw_core::world_region::regional_elevation_m(e, n),
        }
    };
    let mut m = MeshBuf::default();
    for r in 0..=N {
        for c in 0..=N {
            let (dx, dy) = (c as f64 * step, r as f64 * step);
            let (e, n) = (w + dx, s + dy);
            let h = height(e, n);
            let gx = height(e + step, n) - height(e - step, n);
            let gy = height(e, n + step) - height(e, n - step);
            let nor = Vec3::new(-gx, 2.0 * step as f32, gy).normalize();
            let cover = match &region {
                Some(c) => {
                    let o = c.origin_m();
                    c.cover_local((e - o[0]) as f32, (n - o[1]) as f32)
                }
                None if h > 180.0 || nor.y < 0.97 => Cover::Forest,
                None => Cover::Farmland,
            };
            let mut col = tile_mesh::cover_color(cover, h);
            if cover == Cover::Forest {
                // Large-scale mottling keeps distant slopes from looking flat.
                let k = 0.86 + 0.14 * ((e * 0.004).sin() * (n * 0.0035).cos()) as f32;
                col = crate::mesh_kit::shade(col, k);
            }
            if h > 3500.0 || nor.y < 0.62 {
                col = rgb([128, 122, 112]);
            }
            m.vertex(Vec3::new(dx as f32, h, -dy as f32), nor, [(dx / 48.0) as f32, (dy / 48.0) as f32], col);
        }
    }
    let id = |c: usize, r: usize| (r * (N + 1) + c) as u32;
    for r in 0..N {
        for c in 0..N {
            m.tri(id(c, r), id(c + 1, r), id(c + 1, r + 1));
            m.tri(id(c, r), id(c + 1, r + 1), id(c, r + 1));
        }
    }
    let ring: Vec<u32> = (0..N)
        .map(|c| id(c, 0))
        .chain((0..N).map(|r| id(N, r)))
        .chain((1..=N).rev().map(|c| id(c, N)))
        .chain((1..=N).rev().map(|r| id(0, r)))
        .collect();
    let base = m.pos.len() as u32;
    let drop = (size as f32 * 0.06).max(12.0);
    for &i in &ring {
        let i = i as usize;
        let (p, nr, uv, col) = (Vec3::from_array(m.pos[i]), Vec3::from_array(m.nor[i]), m.uv[i], m.col[i]);
        m.vertex(p - Vec3::Y * drop, nr, uv, col);
    }
    for k in 0..ring.len() {
        let j = (k + 1) % ring.len();
        let (a, b, c, d) = (ring[k], ring[j], base + j as u32, base + k as u32);
        m.idx.extend_from_slice(&[a, d, c, a, c, b]);
    }
    m
}

#[allow(clippy::too_many_arguments)]
fn stream_terrain(
    mut commands: Commands,
    time: Res<Time>,
    store: Res<WorldTileStore>,
    mut state: ResMut<StreamedTiles>,
    tier: Res<TierConfig>,
    palette: Res<SharedVisualPalette>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut since_select: Local<f32>,
    player: Query<&Transform, With<PlayerExplorer>>,
) {
    let Some(ptf) = player.iter().next() else { return };
    if store.awaits_overview() {
        return;
    }
    let state = &mut *state;
    let here = store.tile_of(ptf.translation.x, ptf.translation.z);
    // Terrain leaves out the rings of tiles that are on screen and fills in underneath the others,
    // slightly lowered.
    let r = state.covered;
    let hole = if r >= 0 { [here[0] - r, here[1] - r, here[0] + r + 1, here[1] + r + 1] } else { [0; 4] };
    let key = (here, r, store.loaded_chunks().0);
    *since_select += time.delta_secs();
    let moved = state.last_select.is_none_or(|k| k.0 != here);
    if state.last_select != Some(key) && (moved || *since_select > 0.3) {
        *since_select = 0.0;
        let jumped = state.last_select.is_none_or(|k| (k.0[0] - here[0]).abs().max((k.0[1] - here[1]).abs()) > 8);
        state.last_select = Some(key);
        let center = [(f64::from(here[0]) + 0.5) * TILE_SIZE_M, (f64::from(here[1]) + 0.5) * TILE_SIZE_M];
        let nodes: HashSet<TerrainNode> = select_nodes(center, hole, LodParams {
            max_level: 7,
            split: 1.25,
            max_distance_m: tier.terrain_distance_m,
        })
        .into_iter()
        // Whole nodes of open sea need no geometry.
        .filter(|n| {
            let (s, x, y) = (n.size_m(), f64::from(n.x), f64::from(n.y));
            (0..=4).any(|i| (0..=4).any(|j| store.base_height((x + f64::from(i) * 0.25) * s, (y + f64::from(j) * 0.25) * s) > -2.0))
        })
        .collect();
        // Replaced nodes stay on screen until all of their successors are ready.
        let retired = &mut state.retired_nodes;
        state.nodes.retain(|n, slot| {
            let keep = nodes.contains(n);
            if let (false, Some(e)) = (keep, slot.entity) {
                if slot.hidden || jumped {
                    commands.entity(e).despawn();
                } else {
                    retired.push(e);
                }
            }
            keep
        });
        if jumped {
            retired.drain(..).for_each(|e| commands.entity(e).despawn());
        }
        for n in nodes {
            let detailed = store.node_region(n).is_some();
            let slot = state.nodes.entry(n).or_insert(NodeSlot {
                entity: None,
                task: None,
                queued: true,
                hidden: false,
                detailed,
            });
            if detailed && !slot.detailed {
                (slot.detailed, slot.queued) = (true, true);
            }
        }
    }

    let center = |n: &TerrainNode| [(f64::from(n.x) + 0.5) * n.size_m(), (f64::from(n.y) + 0.5) * n.size_m()];
    let [pe, pn] = store.to_world(ptf.translation.x, ptf.translation.z);
    let mut running = state.nodes.values().filter(|s| s.task.is_some()).count();
    let most = tier.build_slots * 3;
    if running < most && state.nodes.values().any(|s| s.queued) {
        let mut queue: Vec<(TerrainNode, &mut NodeSlot)> = state.nodes.iter_mut().filter(|(_, s)| s.queued && s.task.is_none()).map(|(n, s)| (*n, s)).collect();
        queue.sort_by_cached_key(|(n, _)| ((center(n)[0] - pe).hypot(center(n)[1] - pn) as i64, n.level, n.x, n.y));
        for (n, slot) in queue {
            if running >= most {
                break;
            }
            running += 1;
            slot.queued = false;
            let (region, overview) = (store.node_region(n), store.overview.clone());
            slot.task = Some(AsyncComputeTaskPool::get().spawn(async move { node_mesh(n, region, overview).build() }));
        }
    }

    let sink = if r >= tier.mid_radius { 0.0 } else { -1.5 };
    let mut arrivals = if tier.build_slots > 1 { 6 } else { 1 };
    for (n, slot) in &mut state.nodes {
        if arrivals == 0 {
            break;
        }
        let Some(mesh) = slot.task.as_mut().and_then(|t| block_on(future::poll_once(t))) else { continue };
        arrivals -= 1;
        slot.task = None;
        // A better version of a visible node replaces it at once; new nodes appear together.
        slot.hidden = if slot.entity.is_some() { slot.hidden } else { !state.retired_nodes.is_empty() };
        if let Some(e) = slot.entity.take() {
            commands.entity(e).despawn();
        }
        let (east, north) = (f64::from(n.x) * n.size_m(), f64::from(n.y) * n.size_m());
        let p = store.to_local(east, north);
        slot.entity = Some(
            commands
                .spawn((
                    Mesh3d(meshes.add(mesh)),
                    MeshMaterial3d(palette.ground_mat.clone()),
                    Transform::from_xyz(p.x, sink, p.y),
                    WorldAnchor { east, north, y: sink },
                    if slot.hidden { Visibility::Hidden } else { Visibility::Inherited },
                    NotShadowCaster,
                ))
                .id(),
        );
    }
    if !state.retired_nodes.is_empty() && state.nodes.values().all(|s| s.entity.is_some()) {
        for slot in state.nodes.values_mut().filter(|s| s.hidden) {
            slot.hidden = false;
            if let Some(e) = slot.entity {
                commands.entity(e).insert(Visibility::Inherited);
            }
        }
        for e in state.retired_nodes.drain(..) {
            commands.entity(e).despawn();
        }
    }
}

fn stream_landmarks(
    mut commands: Commands,
    store: Res<WorldTileStore>,
    mut state: ResMut<StreamedTiles>,
    palette: Res<SharedVisualPalette>,
    mut meshes: ResMut<Assets<Mesh>>,
    player: Query<&Transform, With<PlayerExplorer>>,
) {
    let Some(ptf) = player.iter().next() else { return };
    if store.awaits_overview() {
        return;
    }
    let [e, n] = store.to_world(ptf.translation.x, ptf.translation.z);
    for (i, l) in landmarks::all().iter().enumerate() {
        let d = (l.pos[0] - e).hypot(l.pos[1] - n);
        let range = (f64::from(l.height_m()) * 60.0).clamp(1_500.0, LANDMARK_RANGE_M);
        if d > range * 1.1 {
            if let Some(LandmarkSlot::Shown(e)) = state.landmarks.remove(&i) {
                commands.entity(e).despawn();
            }
            continue;
        }
        let built = match state.landmarks.get_mut(&i) {
            None if d < range => {
                let task = AsyncComputeTaskPool::get().spawn(async move {
                    let (solid, glass, glow) = props::landmark(l);
                    next_frame().await;
                    [solid, glass, glow].map(|m| (!m.is_empty()).then(|| m.build()))
                });
                state.landmarks.insert(i, LandmarkSlot::Building(task));
                continue;
            }
            Some(LandmarkSlot::Building(task)) => block_on(future::poll_once(task)),
            _ => None,
        };
        let Some(parts) = built else { continue };
        let p = store.to_local(l.pos[0], l.pos[1]);
        let y = store.base_height(l.pos[0], l.pos[1]).max(0.2);
        // The model front is +z; heading 180° (south) needs no rotation.
        let root = commands
            .spawn((
                Transform::from_xyz(p.x, y, p.y).with_rotation(Quat::from_rotation_y((180.0 - l.heading_deg).to_radians())),
                Visibility::default(),
                LodFade::ARRIVING,
                WorldAnchor {
                    east: l.pos[0],
                    north: l.pos[1],
                    y,
                },
            ))
            .id();
        let [solid, glass, glow] = parts;
        if let Some(m) = solid {
            commands.spawn((Mesh3d(meshes.add(m)), MeshMaterial3d(palette.props_mat.clone()), Transform::default(), ChildOf(root)));
        }
        if let Some(m) = glow {
            commands.spawn((Mesh3d(meshes.add(m)), MeshMaterial3d(palette.glow_mat.clone()), Transform::default(), ChildOf(root)));
        }
        if let Some(m) = glass {
            commands.spawn((Mesh3d(meshes.add(m)), MeshMaterial3d(palette.facade_mats[2].clone()), Transform::default(), ChildOf(root)));
        }
        state.landmarks.insert(i, LandmarkSlot::Shown(root));
        // One upload per frame.
        break;
    }
}

/// The sheet stays centered on the player; its ripples are fixed to the world and move in the shader.
fn move_sea(player: Query<&Transform, With<PlayerExplorer>>, mut ocean: Query<&mut Transform, (With<OceanFollower>, Without<PlayerExplorer>)>) {
    let Some(p) = player.iter().next().map(|t| t.translation) else { return };
    // Steps keep it from being uploaded in every frame.
    let snap = |v: f32| (v / 64.0).round() * 64.0;
    for mut tf in &mut ocean {
        tf.set_if_neq(Transform::from_xyz(snap(p.x), 0.0, snap(p.z)));
    }
}

// ------------------------------------------------------------------------------------------- player

#[allow(clippy::too_many_arguments)]
fn move_explorer(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    mouse_motion: Res<AccumulatedMouseMotion>,
    touch: Res<TouchInput>,
    ctrl: Res<VehicleControlState>,
    (view, photo): (Res<CameraViewMode>, Res<PhotoModeState>),
    obstacles: Res<Obstacles>,
    mut query: Query<(&mut Transform, &mut PlayerExplorer)>,
    store: Res<WorldTileStore>,
    mut odometer_m: Local<f32>,
) {
    let odometer = *odometer_m;
    use tw_core::traffic_ai::{VehicleKind, VehiclePhysicsParams};
    let forward_of = |yaw: f32| Vec3::new(-yaw.sin(), 0.0, -yaw.cos());
    let dt = time.delta_secs().min(0.1);
    let mounted = ctrl.active_vehicle;
    if ctrl.menu_open || photo.free.is_some() {
        return;
    }

    for (mut tf, mut explorer) in &mut query {
        // The body is what moves and collides; in third person the camera hangs behind it.
        let mut start = tf.translation + forward_of(explorer.yaw_rad) * explorer.follow_m;
        let speed_before = explorer.current_speed_mps;
        let mut lateral = 0.0;
        let mut steer_input = -touch.walk.x * if mounted.is_some() { 1.0 } else { 0.0 };
        if keys.pressed(KeyCode::ArrowLeft) || keys.pressed(KeyCode::KeyQ) || (mounted.is_some() && keys.pressed(KeyCode::KeyA)) {
            steer_input += 1.0;
        }
        if keys.pressed(KeyCode::ArrowRight) || keys.pressed(KeyCode::KeyE) || (mounted.is_some() && keys.pressed(KeyCode::KeyD)) {
            steer_input -= 1.0;
        }
        let mut look = touch.look;
        if mouse_buttons.pressed(MouseButton::Right) || mouse_buttons.pressed(MouseButton::Left) {
            look += mouse_motion.delta;
        }
        explorer.yaw_rad -= look.x * 0.0045;
        explorer.pitch_rad = (explorer.pitch_rad - look.y * 0.0045).clamp(-1.35, 1.35);
        let forward_key = keys.pressed(KeyCode::KeyW) || keys.pressed(KeyCode::ArrowUp);
        let back_key = keys.pressed(KeyCode::KeyS) || keys.pressed(KeyCode::ArrowDown);

        let walks = forward_key || back_key || touch.walk.length() > 0.2 || keys.any_pressed([KeyCode::KeyA, KeyCode::KeyD]);
        if let Some(seat) = explorer.seat.filter(|s| s.rise || walks || mounted.is_some() || ctrl.riding.is_some()) {
            // Stand up where there is room to stand.
            (start.x, start.z) = (seat.back.x, seat.back.y);
            explorer.seat = None;
        }
        let seated = explorer.seat;
        if let Some(seat) = seated {
            (start.x, start.z) = (seat.at.x, seat.at.y);
        }
        let mut body = start;

        if let Some(kind) = mounted.filter(|_| ctrl.riding.is_none()) {
            let params = VehiclePhysicsParams::for_vehicle(kind, ctrl.driving_mode);
            let boost = if keys.pressed(KeyCode::ShiftLeft) { 1.25 } else { 1.0 };
            let throttle = if forward_key {
                1.0
            } else if back_key {
                -1.0
            } else if touch.walk.y.abs() > 0.1 {
                touch.walk.y.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            if throttle > 0.0 {
                explorer.current_speed_mps = (explorer.current_speed_mps + params.accel_mps2 * throttle * dt).min(params.max_speed_mps * boost);
            } else if throttle < 0.0 {
                explorer.current_speed_mps = (explorer.current_speed_mps + params.brake_mps2 * throttle * dt).max(-params.max_speed_mps * 0.35);
            } else {
                explorer.current_speed_mps *= (1.0 - 0.6 * dt).max(0.0);
                if explorer.current_speed_mps.abs() < 0.08 {
                    explorer.current_speed_mps = 0.0;
                }
            }
            let speed_factor = (explorer.current_speed_mps.abs() / 3.0).clamp(0.0, 1.0);
            // Steering gets heavier with speed.
            let heavy = 1.0 / (1.0 + explorer.current_speed_mps.abs() * 0.07);
            let turn_rate = steer_input * params.steer_rate_rad_s * speed_factor * heavy * explorer.current_speed_mps.signum();
            explorer.yaw_rad += turn_rate * dt;
            lateral = turn_rate * explorer.current_speed_mps;
            let forward = Vec3::new(-explorer.yaw_rad.sin(), 0.0, -explorer.yaw_rad.cos());
            body += forward * explorer.current_speed_mps * dt;
            let target_lean = if matches!(kind, VehicleKind::Scooter125cc | VehicleKind::YouBike) { steer_input * 0.14 * speed_factor } else { 0.0 };
            explorer.lean_roll_rad += (target_lean - explorer.lean_roll_rad) * (8.0 * dt).min(1.0);
            explorer.walk_bob_phase = 0.0;
        } else if ctrl.riding.is_none() {
            explorer.yaw_rad += steer_input * 1.6 * dt;
            let forward = Vec3::new(-explorer.yaw_rad.sin(), 0.0, -explorer.yaw_rad.cos());
            let right = Vec3::new(explorer.yaw_rad.cos(), 0.0, -explorer.yaw_rad.sin());
            let mut dir = forward * touch.walk.y + right * touch.walk.x;
            if forward_key {
                dir += forward;
            }
            if back_key {
                dir -= forward;
            }
            if keys.pressed(KeyCode::KeyD) {
                dir += right;
            }
            if keys.pressed(KeyCode::KeyA) {
                dir -= right;
            }
            let boost = if keys.pressed(KeyCode::ShiftLeft) { 4.0 } else { 1.0 };
            let want = if seated.is_some() { Vec3::ZERO } else { dir.clamp_length_max(1.0) * explorer.speed_mps * boost };
            let v = walk_velocity(explorer.walk_mps, [want.x, want.z], dt);
            explorer.walk_mps = v;
            let pace = v[0].hypot(v[1]);
            if pace > 0.05 {
                explorer.current_speed_mps = pace;
                explorer.walk_bob_phase += 8.5 * dt * (pace / explorer.speed_mps).min(1.0);
                body += Vec3::new(v[0], 0.0, v[1]) * dt;
                let turn = ((-v[0]).atan2(-v[1]) - explorer.body_yaw + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
                explorer.body_yaw += turn * (9.0 * dt).min(1.0);
            } else {
                explorer.current_speed_mps = 0.0;
                explorer.walk_bob_phase = 0.0;
            }
            explorer.lean_roll_rad *= (1.0 - 10.0 * dt).max(0.0);
        }

        if keys.pressed(KeyCode::PageUp) {
            explorer.floor_offset_m = (explorer.floor_offset_m + (6.0 + explorer.floor_offset_m * 0.8) * dt).min(1_500.0);
        }
        if keys.pressed(KeyCode::PageDown) || keys.pressed(KeyCode::KeyZ) {
            explorer.floor_offset_m = (explorer.floor_offset_m - (6.0 + explorer.floor_offset_m * 0.8) * dt).max(0.0);
        }

        let bob_y = if mounted.is_none() && explorer.current_speed_mps > 0.1 {
            explorer.walk_bob_phase.sin() * 0.03 * (explorer.current_speed_mps / explorer.speed_mps).min(1.0)
        } else {
            0.0
        };
        // In third person the camera shakes less than the vehicle it follows.
        let felt = if *view == CameraViewMode::ThirdPerson { 0.35 } else { 1.0 };
        tf.rotation = Quat::from_euler(EulerRot::YXZ, explorer.yaw_rad, explorer.pitch_rad + explorer.sway.pitch * felt, explorer.lean_roll_rad - explorer.sway.roll * felt);
        if ctrl.riding.is_some() {
            continue;
        }
        let forward = forward_of(explorer.yaw_rad);
        let shape = body_of(mounted);
        let (eye, behind) = match mounted {
            None => (EYE_HEIGHT_M, 3.4),
            Some(VehicleKind::Scooter125cc | VehicleKind::YouBike) => (EYE_HEIGHT_M, 4.6),
            Some(VehicleKind::SedanTaxi | VehicleKind::PrivateCar) => (1.32, 7.5),
            Some(VehicleKind::Truck | VehicleKind::CityBus) => (2.1, 9.0),
        };
        if !explorer.settle && seated.is_none() {
            let dir = [forward.x, -forward.z];
            let end = store.slide(&obstacles.0, &shape, dir, [start.x, -start.z], [body.x, -body.z], explorer.foot_y + explorer.floor_offset_m);
            (body.x, body.z) = (end.pos[0], -end.pos[1]);
            if let (Some(n), true) = (end.hit, mounted.is_some()) {
                // Head-on impacts stop the vehicle, scraping along a wall only slows it.
                let into = -(n[0] * dir[0] + n[1] * dir[1]) * explorer.current_speed_mps.signum();
                let keep = 1.0 - into.clamp(0.0, 1.0).powi(2);
                let lost = explorer.current_speed_mps * (1.0 - keep);
                if lost.abs() > 0.8 {
                    explorer.sway.impact(lost);
                }
                explorer.current_speed_mps *= keep;
            }
        }
        let (x, z) = (body.x, body.z);
        let loaded = store.world_tile(store.tile_of(x, z)).is_some();
        let hint = (!explorer.settle).then_some(explorer.foot_y);
        let mut ground = store.surface(x, z, hint);
        if let Some(level) = store.water_level(x, z) {
            // Swim or drive at the surface instead of along the river bed.
            ground = ground.max(level - 0.9);
        }
        if explorer.settle {
            // Arrivals can fall inside a building: step out of it in the direction of view first.
            if loaded && explorer.floor_offset_m == 0.0 && store.building_at(x, z).is_some() {
                let free = (1..40).map(|i| body + forward * (i as f32 * 3.0)).find(|p| store.building_at(p.x, p.z).is_none());
                if let Some(p) = free {
                    tf.translation = p + forward * (2.0 - explorer.follow_m);
                    continue;
                }
            }
            explorer.foot_y = ground;
            explorer.settle = !loaded;
        } else {
            if !loaded {
                // The terrain estimate knows no roads and bridges: keep the height until the tile is there.
                ground = ground.max(explorer.foot_y);
            } else if let (None, Some(floor)) = (mounted, store.interior_floor(x, z).filter(|f| (f - explorer.foot_y).abs() < 2.0)) {
                // Only a floor within a step or two: a tunnel may pass under a building.
                ground = ground.max(floor);
            }
            // Drop off ledges smoothly, follow slopes closely, and never sink into a rising road.
            let k = if ground < explorer.foot_y - 1.5 { (6.0 * dt).min(1.0) } else { (18.0 * dt).min(1.0) };
            explorer.foot_y += (ground - explorer.foot_y) * k;
            explorer.foot_y = explorer.foot_y.max(ground - 0.05);
        }
        if let Some(kind) = mounted.filter(|_| dt > 0.0) {
            let spec = SuspensionSpec::of(kind);
            let accel = ((explorer.current_speed_mps - speed_before) / dt).clamp(-12.0, 12.0);
            // Patched asphalt, manhole covers and bridge joints every couple of meters.
            let (from, to) = (odometer, odometer + explorer.current_speed_mps.abs() * dt);
            *odometer_m = to.rem_euclid(10_000.0);
            if (from / BUMP_EVERY_M).floor() != (to / BUMP_EVERY_M).floor() && explorer.floor_offset_m < 0.5 {
                let k = ((to / BUMP_EVERY_M).floor() * 0.618_034).fract();
                let up = (0.25 + 0.5 * k) * (explorer.current_speed_mps.abs() / 14.0).min(1.0);
                explorer.sway.jolt(&spec, up);
            }
            explorer.sway.step(&spec, dt, accel, lateral);
        } else {
            explorer.sway = Suspension::default();
        }
        let foot = explorer.foot_y + explorer.floor_offset_m;
        let third = *view == CameraViewMode::ThirdPerson;
        let want = if third { store.clear_behind(Vec3::new(x, foot, z), forward, behind) } else { 0.0 };
        explorer.follow_m = if third && want > explorer.follow_m { explorer.follow_m + (want - explorer.follow_m) * (6.0 * dt).min(1.0) } else { want };
        tf.translation = body - forward * explorer.follow_m;
        let crouch = seated.map_or(0.0, |s| s.eye_m - eye);
        explorer.crouch_m += (crouch - explorer.crouch_m) * (7.0 * dt).min(1.0);
        tf.translation.y = foot + eye + bob_y + explorer.crouch_m + explorer.sway.heave * felt;
        if explorer.follow_m > 0.1 {
            // Higher than the head, and above whatever rises behind.
            let behind = store.surface(tf.translation.x, tf.translation.z, Some(explorer.foot_y)) + explorer.floor_offset_m;
            tf.translation.y = (tf.translation.y + 0.09 * explorer.follow_m).max(behind + 0.6);
        }
    }
}

fn enforce_soft_boundary(store: Res<WorldTileStore>, mut hud: ResMut<tw_debug::hud::HudPanels>, mut warned: Local<bool>, mut player: Query<&mut Transform, With<PlayerExplorer>>) {
    const MARGIN: f64 = 1_200.0;
    for mut tf in &mut player {
        let [e, n] = store.to_world(tf.translation.x, tf.translation.z);
        let (ce, cn) = (e.clamp(MARGIN, REGION_WORLD_X_M - MARGIN), n.clamp(MARGIN, REGION_WORLD_Y_M - MARGIN));
        if (ce, cn) != (e, n) {
            let p = store.to_local(ce, cn);
            (tf.translation.x, tf.translation.z) = (p.x, p.y);
            hud.set(tw_debug::hud::HudSlot::Prompt, "已到達地圖邊界");
            *warned = true;
        } else if std::mem::take(&mut *warned) {
            hud.set(tw_debug::hud::HudSlot::Prompt, "");
        }
    }
}

/// Human-readable provenance of the current tile.
pub fn source_label(s: TileSource) -> &'static str {
    match s {
        TileSource::City => "OSM 街區",
        TileSource::Region => "OSM 路網＋程序化街區",
        TileSource::Fallback => "合成示意",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journeys_go_dark_before_they_move_and_open_when_the_place_is_ready() {
        let mut j = Journey::default();
        assert_eq!(j.darkness(), 1.0);
        while j.darkness() > 0.0 {
            assert!(!j.step(false, true, 0.05));
        }
        j.step(false, true, 0.05);
        assert_eq!(j.phase, Leg::Here);
        // The request waits until nothing is visible any more.
        let mut frames = 0;
        while !j.step(true, true, 0.05) {
            frames += 1;
        }
        assert!((6..=9).contains(&frames) && j.darkness() == 1.0, "{frames}");
        for _ in 0..40 {
            j.step(false, false, 0.05);
        }
        assert_eq!(j.darkness(), 1.0);
        // Another request in the dark starts at once; a place that never loads is shown anyway.
        assert!(j.step(true, false, 0.05));
        for _ in 0..(MAX_WAIT_S / 0.05) as usize + 20 {
            j.step(false, false, 0.05);
        }
        assert_eq!(j.darkness(), 0.0);
        let mut quick = Journey { instant: true, ..Journey::default() };
        assert!(quick.step(true, false, 0.05) && quick.darkness() == 0.0);
    }

    #[test]
    fn local_and_world_coordinates_round_trip() {
        let s = WorldTileStore::new();
        let o = s.origin_m();
        let p = s.to_local(o[0] + 300.25, o[1] + 40.5);
        assert_eq!((p.x, p.y), (300.25, -40.5));
        assert_eq!(s.to_world(p.x, p.y), [o[0] + 300.25, o[1] + 40.5]);
        assert_eq!(s.tile_of(p.x, p.y), [s.origin[0] + 1, s.origin[1]]);
    }

    #[test]
    fn surrounding_tiles_come_in_a_fixed_order() {
        let mut s = WorldTileStore::new();
        let tile = Arc::new(build_world_tile([500, 900], None, None));
        for id in [[501, 899], [499, 901], [500, 900], [499, 899], [502, 900]] {
            s.tiles.insert(id, tile.clone());
        }
        let seen = s.tiles_around([500, 900], 1).count();
        assert_eq!(seen, 4, "the tile two columns away is out of reach");
        assert_eq!(s.tiles_around([500, 900], 2).count(), 5);
    }

    #[test]
    fn terrain_nodes_follow_their_source() {
        let n = TerrainNode { level: 2, x: 130, y: 330 };
        let m = node_mesh(n, None, None);
        assert_eq!(m.pos.len(), 25 * 25 + 96);
        assert!(m.nor.iter().all(|v| v[1] > 0.0));
    }
}
