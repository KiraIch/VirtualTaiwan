//! Rapier3D physics bridge, nearby PCG interior streaming, grab/throw interaction,
//! delta persistence, tier-aware rigid-body gating, and 50m sleep policy.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use bevy::tasks::{block_on, futures_lite::future, AsyncComputeTaskPool, Task};
use bevy_rapier3d::prelude::*;
use tw_core::collision::{arcade_depth, is_storefront, openings, Opening};
use tw_core::contracts::{
    AssetManifestV1, BuildingFootprint, ObjectDelta, ObjectState, ObjectTransform, PhysicsTier, PrimitiveShape, TILE_SIZE_M,
};
use tw_core::delta_save::DeltaStore;
use tw_core::pcg_interior::{InteriorLayout, InteriorProp};
use tw_core::procedural_fallback::generate_fallback_model;
use tw_core::street_layout::ItemKind;
use tw_core::world_tile::TileBuilding;

use crate::external::{ExternalModels, ModelTable};
use crate::frame_gate::next_frame;
use crate::mesh_kit::{rgb, triangulate, MeshBuf};
use crate::tier_config::TierConfig;
use crate::weather::Surroundings;
use crate::world_stream::{body_position, OriginSet, OriginShifted, PlayerExplorer, Seat, SharedVisualPalette, WorldAnchor, WorldTileStore};
use tw_debug::hud::{HudPanels, HudSlot};
use crate::LoadedManifest;

const INTERIOR_LOAD_RADIUS_M: f32 = 30.0;
const INTERIOR_UNLOAD_RADIUS_M: f32 = 46.0;

/// Metadata attached to spawned interactive/physical interior props and doors.
#[derive(Debug, Clone, Component)]
pub struct PhysicsProp {
    pub building_id: String,
    pub object_uid: String,
    pub physics_tier: PhysicsTier,
    pub interactable: bool,
    pub grabbable: bool,
    pub is_open: Option<bool>,
    pub is_lit: Option<bool>,
    /// Layouts and save files place objects by their base, rigid bodies by their center.
    pub height_m: f32,
    /// Rotation of the building; the transform of the object includes it.
    pub turn: Quat,
    /// Physical mass in kilograms (drives throw impulse and landing sound).
    pub mass_kg: f32,
}

impl PhysicsProp {
    /// [R] has something to do: open or close, switch on or off.
    fn toggles(&self) -> bool {
        self.interactable && (self.is_open.is_some() || self.is_lit.is_some())
    }
}

/// Rigid-body center of an object standing at a layout position (`[x, height, -z]`).
fn body_center(base: [f32; 3], height_m: f32) -> Vec3 {
    Vec3::new(base[0], base[1] + height_m * 0.5, -base[2])
}

/// Inverse of [`body_center`].
fn layout_base(center: Vec3, height_m: f32) -> [f32; 3] {
    [center.x, center.y - height_m * 0.5, -center.z]
}

/// Currently grabbed entity held in front of the player camera.
#[derive(Debug, Default, Resource)]
pub struct GrabState {
    pub held_entity: Option<Entity>,
}

/// Active player delta store persisting modified transforms & states relative to PCG seeds.
#[derive(Debug, Default, Resource)]
pub struct ActiveDeltaStore(pub DeltaStore);

/// Tracks which enterable buildings currently have their PCG interiors spawned.
#[derive(Debug, Default, Resource)]
pub struct StreamedInteriors {
    pub active: HashMap<u64, Entity>,
    pub cached_nav_edges: Vec<([f32; 3], [f32; 3])>,
    /// Buildings without room for an interior.
    unusable: HashSet<u64>,
    building: Option<PendingInterior>,
    /// Meshes of loose objects by asset; `None` for unknown assets.
    object_meshes: HashMap<String, Option<Handle<Mesh>>>,
}

/// The interior that is being generated.
#[derive(Debug)]
struct PendingInterior {
    osm_id: u64,
    task: Task<BuiltInterior>,
    /// World position of the root: east, north and height.
    at: (f64, f64, f32),
    angle: f32,
    half: Vec2,
}

/// Interiors are behind opaque walls: they are drawn, and get their bodies, only from inside or right in front
/// of the building.
#[derive(Debug, Component)]
struct InteriorRoot {
    half: Vec2,
    /// As generated, without the player's changes.
    layout: InteriorLayout,
    solids: Vec<(Vec3, Vec3)>,
    furnished: bool,
    /// Collider, doors and loose objects.
    objects: Vec<Entity>,
    /// Parent of the bodies, see [`level`].
    bodies: Option<Entity>,
}

const INTERIOR_VIEW_MARGIN_M: f32 = 5.0;

#[derive(Debug, Default, Resource)]
pub struct InteractionToast {
    pub message: String,
    pub timer_s: f32,
}

/// Wrapper plugin configuring Rapier3D, tiered physics, 50m sleep, and PCG interior streaming.
pub struct TwPhysicsPlugin;

impl Plugin for TwPhysicsPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(RapierPhysicsPlugin::<NoUserData>::default())
            .init_resource::<GrabState>()
            .init_resource::<ActiveDeltaStore>()
            .init_resource::<StreamedInteriors>()
            .init_resource::<InteractionToast>()
            .add_message::<Landed>()
            .add_systems(Startup, spawn_room_light)
            .add_systems(
                Update,
                (
                    // Removed interiors must be gone before the others are furnished.
                    (stream_nearby_interiors, open_near_interiors).chain(),
                    apply_tier_physics_policy,
                    sleep_distant_rigidbodies,
                    (handle_prop_grab_throw_interact, swing_doors, light_rooms).chain(),
                    sit_down,
                    notice_landings,
                    update_interact_prompt_hud,
                )
                    .after(OriginSet),
            );
    }
}

/// Interiors are generated axis-aligned, real buildings are not: returns the building's rotation and center
/// in the tile plus a rectangle (as a footprint around that center) that lies inside the real outline.
pub(crate) fn oriented_room(footprint: &[[f64; 2]]) -> Option<(f64, [f64; 2], Vec<[f64; 2]>)> {
    let n = footprint.len();
    let edge = |i: usize| [footprint[(i + 1) % n][0] - footprint[i][0], footprint[(i + 1) % n][1] - footprint[i][1]];
    let longest = (0..n).max_by(|a, b| edge(*a)[0].hypot(edge(*a)[1]).total_cmp(&edge(*b)[0].hypot(edge(*b)[1])))?;
    let angle = edge(longest)[1].atan2(edge(longest)[0]);
    let (sin, cos) = angle.sin_cos();
    let local: Vec<[f64; 2]> = footprint.iter().map(|p| [p[0] * cos + p[1] * sin, p[1] * cos - p[0] * sin]).collect();
    let bound = |axis: usize| {
        let v = local.iter().map(|p| p[axis]);
        (v.clone().fold(f64::INFINITY, f64::min), v.fold(f64::NEG_INFINITY, f64::max))
    };
    let ((x0, x1), (y0, y1)) = (bound(0), bound(1));
    let (cx, cy) = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
    for step in 0..12 {
        let k = 0.97 - f64::from(step) * 0.06;
        let (hx, hy) = ((x1 - x0) * 0.5 * k, (y1 - y0) * 0.5 * k);
        if hx.min(hy) < 2.5 {
            return None;
        }
        let inside = (-4..=4).all(|i| {
            let t = f64::from(i) / 4.0;
            [[cx + hx * t, cy - hy], [cx + hx * t, cy + hy], [cx - hx, cy + hy * t], [cx + hx, cy + hy * t]]
                .iter()
                .all(|p| tw_core::road_graph::point_in_polygon(*p, &local))
        });
        if inside {
            let center = [cx * cos - cy * sin, cx * sin + cy * cos];
            return Some((angle, center, vec![[-hx, -hy], [hx, -hy], [hx, hy], [-hx, hy]]));
        }
    }
    None
}

/// Unit meshes of the fallback shapes (box, cylinder, capsule), stretched into merged meshes.
struct UnitShape {
    pos: Vec<Vec3>,
    nor: Vec<Vec3>,
    idx: Vec<u32>,
}

fn unit_shape(shape: PrimitiveShape) -> &'static UnitShape {
    static SHAPES: OnceLock<[UnitShape; 3]> = OnceLock::new();
    let read = |m: Mesh| {
        let points = |id| m.attribute(id).and_then(|a| a.as_float3()).map(|v| v.iter().map(|p| Vec3::from_array(*p)).collect()).unwrap_or_default();
        UnitShape {
            pos: points(Mesh::ATTRIBUTE_POSITION),
            nor: points(Mesh::ATTRIBUTE_NORMAL),
            idx: m.indices().map(|i| i.iter().map(|i| i as u32).collect()).unwrap_or_default(),
        }
    };
    let shapes = SHAPES.get_or_init(|| {
        [
            read(Cuboid::new(1.0, 1.0, 1.0).into()),
            read(Cylinder::new(0.5, 1.0).mesh().resolution(14).build()),
            read(Capsule3d::new(0.5, 1.0).mesh().latitudes(6).longitudes(12).build()),
        ]
    });
    &shapes[match shape {
        PrimitiveShape::Box => 0,
        PrimitiveShape::Cylinder => 1,
        PrimitiveShape::Capsule => 2,
    }]
}

fn push_shape(m: &mut MeshBuf, shape: PrimitiveShape, at: Vec3, rot: Quat, size: Vec3, col: [f32; 4]) {
    let unit = unit_shape(shape);
    let base = m.pos.len() as u32;
    for (p, n) in unit.pos.iter().zip(&unit.nor) {
        m.vertex(at + rot * (*p * size), rot * (*n / size).normalize_or(Vec3::Y), [0.0; 2], col);
    }
    m.idx.extend(unit.idx.iter().map(|i| i + base));
}

/// External model of an asset or its procedural stand-in, with its base at `base`; `None` for unknown assets.
fn push_asset(m: &mut MeshBuf, manifest: &AssetManifestV1, models: &ModelTable, asset_id: &str, base: Vec3) -> Option<()> {
    if let Some(model) = models.get(asset_id) {
        m.append(&model.body, base, 0.0, 1.0, [1.0; 3]);
        m.append(&model.glow, base, 0.0, 1.0, [1.0; 3]);
        return Some(());
    }
    let model = generate_fallback_model(manifest.get(asset_id)?);
    for prim in &model.primitives {
        let [x, y, z] = prim.local_offset_m;
        let [r, g, b, a] = prim.base_color_rgba;
        let col = Color::srgba(r, g, b, a).to_linear().to_f32_array();
        push_shape(m, prim.shape, base + Vec3::new(x, y, -z), Quat::IDENTITY, Vec3::from_array(prim.size_m), col);
    }
    Some(())
}

/// Furniture that never moves and has no state; it becomes part of the building.
fn is_fixed(p: &InteriorProp) -> bool {
    p.physics_tier == PhysicsTier::Static && !p.grabbable && p.is_open.is_none() && p.is_lit.is_none()
}

/// The real outline of a building in the space of its interior root, `[x, north]`. The tile mesh draws the
/// facades from outside only, so the inner faces and ceilings belong to the interior.
#[derive(Debug, Default)]
struct Envelope {
    outline: Vec<[f32; 2]>,
    doors: Vec<Opening>,
    /// Footprint edge of the arcade and how far the shop front is set back behind it.
    arcade: Option<(usize, f32)>,
}

impl Envelope {
    fn of(b: &BuildingFootprint, ex: &TileBuilding, center: [f64; 2], angle: f64) -> Self {
        let (sin, cos) = angle.sin_cos();
        let outline = b
            .footprint
            .iter()
            .map(|p| {
                let d = [p[0] - center[0], p[1] - center[1]];
                [(d[0] * cos + d[1] * sin) as f32, (d[1] * cos - d[0] * sin) as f32]
            })
            .collect();
        let (i, n) = (ex.front_edge, b.footprint.len());
        let (p, q) = (b.footprint[i % n], b.footprint[(i + 1) % n]);
        let len = (q[0] - p[0]).hypot(q[1] - p[1]) as f32;
        let arcade = (b.has_arcade && is_storefront(b, ex, i, len)).then(|| (i, arcade_depth(b)));
        Self { outline, doors: openings(b, ex), arcade }
    }

    /// Half extents around the root.
    fn half(&self) -> Vec2 {
        self.outline.iter().fold(Vec2::ZERO, |m, p| m.max(Vec2::new(p[0].abs(), p[1].abs())))
    }
}

const WINDOW_M: (f32, f32, f32) = (1.2, 1.0, 2.3);
const WINDOW_SPACING_M: f32 = 3.5;
const DOORWAY_M: f32 = 2.6;

/// A wall of one floor from `a` to `b`, seen from its left side only, with rectangular holes given as
/// `[from, to, bottom, top]` in meters along the wall and above its floor.
fn inner_wall(m: &mut MeshBuf, a: Vec2, b: Vec2, floor_y: f32, height: f32, holes: &[[f32; 4]], col: [f32; 4]) {
    let len = a.distance(b);
    let along = (b - a) / len;
    let mut panel = |u0: f32, u1: f32, y0: f32, y1: f32| {
        if u1 - u0 < 0.01 || y1 - y0 < 0.01 {
            return;
        }
        let at = |u: f32, y: f32| {
            let p = a + along * u;
            Vec3::new(p.x, floor_y + y, -p.y)
        };
        m.quad([at(u1, y0), at(u0, y0), at(u0, y1), at(u1, y1)], col);
    };
    // Cut into vertical strips; each strip is solid apart from the hole standing in it.
    let mut cuts: Vec<f32> = holes.iter().flat_map(|h| [h[0], h[1]]).chain([0.0, len]).map(|u| u.clamp(0.0, len)).collect();
    cuts.sort_by(f32::total_cmp);
    for w in cuts.windows(2) {
        let mid = (w[0] + w[1]) * 0.5;
        match holes.iter().find(|h| h[0] < mid && mid < h[1]) {
            Some(h) => {
                panel(w[0], w[1], 0.0, h[2]);
                panel(w[0], w[1], h[3], height);
            }
            None => panel(w[0], w[1], 0.0, height),
        }
    }
}

/// Inner faces of the outer walls, with doorways and window openings, and a ceiling for every floor.
fn push_envelope(m: &mut MeshBuf, env: &Envelope, floors: usize, floor_h: f32) {
    let n = env.outline.len();
    let point = |i: usize| Vec2::from_array(env.outline[i % n]);
    let ceiling = triangulate(&env.outline);
    for floor in 0..floors {
        let y = floor as f32 * floor_h;
        for i in 0..n {
            let (a, b) = (point(i), point(i + 1));
            let len = a.distance(b);
            if len < 0.05 {
                continue;
            }
            // Counterclockwise outlines: inwards is to the left.
            let inwards = (b - a).perp() / len;
            let depth = match env.arcade {
                Some((edge, d)) if edge == i && floor == 0 => d,
                _ => 0.0,
            };
            let shift = inwards * (depth + 0.03);
            let mut holes: Vec<[f32; 4]> = if floor == 0 {
                env.doors.iter().filter(|d| d.edge == i).map(|d| [d.from, d.to, 0.0, DOORWAY_M]).collect()
            } else {
                Vec::new()
            };
            let (width, sill, head) = WINDOW_M;
            let count = (len / WINDOW_SPACING_M) as usize;
            for k in 0..count {
                let mid = (k as f32 + 0.5) * len / count as f32;
                let (from, to) = (mid - width * 0.5, mid + width * 0.5);
                if holes.iter().all(|h| to + 0.2 < h[0] || from - 0.2 > h[1]) {
                    holes.push([from, to, sill, head.min(floor_h - 0.3)]);
                }
            }
            inner_wall(m, a + shift, b + shift, y, floor_h, &holes, rgb([224, 218, 204]));
        }
        let up = y + floor_h - 0.06;
        for t in &ceiling {
            let [a, b, c] = t.map(|k| Vec3::new(env.outline[k][0], up, -env.outline[k][1]));
            // Faces down, whichever way the triangulation winds.
            let (b, c) = if (b - a).cross(c - a).y > 0.0 { (c, b) } else { (b, c) };
            m.flat_tri(a, b, c, rgb([238, 236, 230]));
        }
    }
}

/// Generated rooms of a building in the space of their root entity.
#[derive(Debug)]
struct BuiltInterior {
    layout: InteriorLayout,
    /// Floors, partition walls, stairs and fixed furniture.
    mesh: Mesh,
    /// Center and size of everything fixed that objects can rest on.
    solids: Vec<(Vec3, Vec3)>,
}

/// Floors whose rooms are built.
const SHOWN_FLOORS: usize = 2;

async fn build_interior(shell: BuildingFootprint, envelope: Envelope, manifest: Arc<AssetManifestV1>, models: Arc<ModelTable>) -> BuiltInterior {
    let layout = InteriorLayout::generate(&shell, &manifest);
    next_frame().await;
    let mut m = MeshBuf::default();
    // The tile mesh draws the arcade pillars, here they only collide.
    let mut solids: Vec<(Vec3, Vec3)> = layout
        .arcade_pillars
        .iter()
        .map(|p| (Vec3::new(p.position[0], p.size_m[1] * 0.5, -p.position[1]), Vec3::from_array(p.size_m)))
        .collect();
    for floor in layout.floors.iter().take(SHOWN_FLOORS) {
        let c = floor.bounds.center();
        let slab = (Vec3::new(c[0], floor.elevation_m + 0.04, -c[1]), Vec3::new(floor.bounds.width(), 0.08, floor.bounds.height()));
        push_shape(&mut m, PrimitiveShape::Box, slab.0, Quat::IDENTITY, slab.1, rgb([196, 180, 156]));
        solids.push(slab);
        for wall in floor.walls.iter().filter(|w| !w.is_exterior) {
            let (dx, dy) = (wall.end[0] - wall.start[0], wall.end[1] - wall.start[1]);
            let at = Vec3::new((wall.start[0] + wall.end[0]) * 0.5, floor.elevation_m + wall.height_m * 0.5, -((wall.start[1] + wall.end[1]) * 0.5));
            let size = Vec3::new(wall.thickness_m, wall.height_m, dx.hypot(dy).max(0.2));
            push_shape(&mut m, PrimitiveShape::Box, at, Quat::from_rotation_y(dx.atan2(-dy)), size, rgb([232, 228, 218]));
        }
        if let Some(sw) = &floor.stairwell {
            const STEPS: usize = 8;
            for s in 0..STEPS {
                let k = (s as f32 + 0.5) / STEPS as f32;
                let at = Vec3::new(sw.bounds.center()[0], floor.elevation_m + layout.floor_height_m * k * 0.5, -(sw.bounds.min_y + sw.bounds.height() * k));
                push_shape(&mut m, PrimitiveShape::Box, at, Quat::IDENTITY, Vec3::new(sw.bounds.width(), 0.22, sw.bounds.height() / STEPS as f32), rgb([168, 160, 148]));
            }
        }
        for prop in floor.furniture.iter().filter(|p| is_fixed(p)) {
            let base = body_center(prop.position, 0.0);
            // Assets without an entry are not drawn, but they collide.
            let _ = push_asset(&mut m, &manifest, &models, &prop.asset_id, base);
            solids.push((body_center(prop.position, prop.aabb_m[1]), Vec3::from_array(prop.aabb_m)));
        }
    }
    push_envelope(&mut m, &envelope, layout.floors.len().min(SHOWN_FLOORS), layout.floor_height_m);
    next_frame().await;
    BuiltInterior { layout, mesh: m.build_plain(), solids }
}

/// Starts, places and removes interiors around the player. Rooms are generated and merged off-thread.
#[allow(clippy::too_many_arguments)]
fn stream_nearby_interiors(
    mut commands: Commands,
    time: Res<Time>,
    mut scan_timer: Local<f32>,
    store: Res<WorldTileStore>,
    (manifest, models): (Res<LoadedManifest>, Res<ExternalModels>),
    palette: Res<SharedVisualPalette>,
    mut interiors: ResMut<StreamedInteriors>,
    player_q: Query<(&Transform, &PlayerExplorer)>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut roots: Query<&mut InteriorRoot>,
    mut shifted: MessageReader<OriginShifted>,
    mut grab: ResMut<GrabState>,
) {
    let interiors = &mut *interiors;
    // The rooms move along with the origin. Bodies are created again, because the physics world keeps absolute
    // positions, and because saved changes may have been replaced (quick load).
    if shifted.read().count() > 0 {
        for mut root in &mut roots {
            root.furnished = false;
            root.objects.clear();
            if let Some(e) = root.bodies.take() {
                commands.entity(e).despawn();
            }
        }
        interiors.cached_nav_edges.clear();
        grab.held_entity = None;
    }
    if let Some(pending) = &mut interiors.building {
        if let Some(built) = block_on(future::poll_once(&mut pending.task)) {
            let (east, north, y) = pending.at;
            let p = store.to_local(east, north);
            let root = Transform::from_xyz(p.x, y, p.y).with_rotation(Quat::from_rotation_y(pending.angle));
            interiors.cached_nav_edges = nav_edges(&built.layout, &root);
            let entity = commands
                .spawn((
                    root,
                    Visibility::Hidden,
                    WorldAnchor { east, north, y },
                    InteriorRoot { half: pending.half, layout: built.layout, solids: built.solids, furnished: false, objects: Vec::new(), bodies: None },
                ))
                .with_child((Mesh3d(meshes.add(built.mesh)), MeshMaterial3d(palette.props_mat.clone()), Transform::default(), NotShadowCaster))
                .id();
            interiors.active.insert(pending.osm_id, entity);
            interiors.building = None;
        }
    }

    // Throttle proximity scanning to 4 Hz and inspect only the 3x3 tile neighborhood (O(1)).
    *scan_timer += time.delta_secs();
    if *scan_timer < 0.25 {
        return;
    }
    *scan_timer = 0.0;

    let Some((player_tf, ex)) = player_q.iter().next() else {
        return;
    };
    let p_xz = body_position(player_tf, ex).xz();

    let mut desired = HashSet::new();
    let mut nearest: Option<(f32, Vec3, [i32; 2], &BuildingFootprint, &TileBuilding)> = None;
    for w in store.tiles_around(store.tile_of(p_xz.x, p_xz.y), 1) {
        let corner = store.tile_corner(w.tile.tile_id);
        for (b, placed) in w.tile.buildings.iter().zip(&w.detail.buildings) {
            if !b.enterable || interiors.unusable.contains(&b.osm_id) {
                continue;
            }
            let n = b.footprint.len() as f32;
            let cx = b.footprint.iter().map(|p| p[0]).sum::<f64>() as f32 / n;
            let cy = b.footprint.iter().map(|p| p[1]).sum::<f64>() as f32 / n;
            let dist = p_xz.distance(Vec2::new(corner.x + cx, corner.z - cy));
            let known = interiors.active.contains_key(&b.osm_id) || interiors.building.as_ref().is_some_and(|t| t.osm_id == b.osm_id);
            if dist <= if known { INTERIOR_UNLOAD_RADIUS_M } else { INTERIOR_LOAD_RADIUS_M } {
                desired.insert(b.osm_id);
                if !known && nearest.is_none_or(|n| dist < n.0) {
                    nearest = Some((dist, corner, w.tile.tile_id, b, placed));
                }
            }
        }
    }

    interiors.active.retain(|id, entity| {
        // The carried object is a child of its building: that one stays while it is held.
        let holds = grab.held_entity.is_some_and(|h| roots.get(*entity).is_ok_and(|r| r.objects.contains(&h)));
        let keep = desired.contains(id) || holds;
        if !keep {
            commands.entity(*entity).despawn();
        }
        keep
    });
    interiors.building.take_if(|t| !desired.contains(&t.osm_id));

    if let (Some((_, corner, tid, b, placed)), None) = (nearest, &interiors.building) {
        let Some((angle, center, room)) = oriented_room(&b.footprint) else {
            interiors.unusable.insert(b.osm_id);
            return;
        };
        let envelope = Envelope::of(b, placed, center, angle);
        let half = envelope.half();
        let at = (f64::from(tid[0]) * TILE_SIZE_M + center[0], f64::from(tid[1]) * TILE_SIZE_M + center[1], store.interior_base(b, corner));
        let mut shell = b.clone();
        shell.footprint = room;
        let task = AsyncComputeTaskPool::get().spawn(build_interior(shell, envelope, manifest.0.clone(), models.table.clone()));
        interiors.building = Some(PendingInterior { osm_id: b.osm_id, task, at, angle: angle as f32, half });
    }
}

/// Parent of all bodies of the building at `root`: at its place, but turned back to the axes of the world.
/// bevy_rapier 0.37 writes wrong positions to children of rotated parents.
fn level(root: &Transform) -> (Transform, GlobalTransform) {
    (Transform::from_rotation(root.rotation.inverse()), GlobalTransform::from_translation(root.translation))
}

/// Placement of a body below [`level`], from its place in the building.
fn in_building(root: &Transform, local: Transform) -> (Transform, GlobalTransform) {
    let turned = Transform::from_rotation(root.rotation) * local;
    (turned, GlobalTransform::from_translation(root.translation) * turned)
}

/// Walkable connections for the debug view.
fn nav_edges(layout: &InteriorLayout, root: &Transform) -> Vec<([f32; 3], [f32; 3])> {
    let at = |i: usize| layout.nav_nodes.get(i).map(|n| root.transform_point(body_center(n.position, 0.0)).to_array());
    layout.nav_edges.iter().filter_map(|&(u, v)| Some((at(u)?, at(v)?))).collect()
}

/// Shows interiors from inside or right in front of the building; the first time that happens they also get
/// their colliders, doors and loose objects.
#[allow(clippy::too_many_arguments)]
fn open_near_interiors(
    mut commands: Commands,
    player_q: Query<(&Transform, &PlayerExplorer)>,
    mut roots: Query<(Entity, &Transform, &mut InteriorRoot, &mut Visibility), Without<PlayerExplorer>>,
    grab: Res<GrabState>,
    models: Res<ExternalModels>,
    manifest: Res<LoadedManifest>,
    palette: Res<SharedVisualPalette>,
    tier_cfg: Res<TierConfig>,
    deltas: Res<ActiveDeltaStore>,
    mut interiors: ResMut<StreamedInteriors>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    let Some((player_tf, ex)) = player_q.iter().next() else {
        return;
    };
    let body = body_position(player_tf, ex);
    for (entity, tf, mut room, mut vis) in &mut roots {
        let local = tf.compute_affine().inverse().transform_point3(body);
        let near = local.x.abs() < room.half.x + INTERIOR_VIEW_MARGIN_M && local.z.abs() < room.half.y + INTERIOR_VIEW_MARGIN_M;
        let holds = grab.held_entity.is_some_and(|h| room.objects.contains(&h));
        vis.set_if_neq(if near || holds { Visibility::Visible } else { Visibility::Hidden });
        if !near || room.furnished {
            continue;
        }
        let mut layout = room.layout.clone();
        deltas.0.apply_to_interior(&mut layout);
        interiors.cached_nav_edges = nav_edges(&layout, tf);
        let mut objects = Vec::new();
        let bodies = commands.spawn((ChildOf(entity), level(tf), Visibility::Inherited)).with_children(|parent| {
            let shapes: Vec<_> = room.solids.iter().map(|(c, s)| (*c, Quat::IDENTITY, Collider::cuboid(s.x * 0.5, s.y * 0.5, s.z * 0.5))).collect();
            if !shapes.is_empty() {
                objects.push(parent.spawn((in_building(tf, Transform::default()), RigidBody::Fixed, Collider::compound(shapes))).id());
            }
            for floor in layout.floors.iter().take(SHOWN_FLOORS) {
                for door in &floor.doors {
                    let closed = Transform::from_translation(body_center(door.position, door.height_m)).with_scale(Vec3::new(door.width_m, door.height_m, 0.08));
                    let swing = DoorSwing { closed: in_building(tf, closed).0, turned: f32::from(u8::from(door.is_open)) };
                    let id = parent
                        .spawn((
                            Mesh3d(palette.unit_cube.clone()),
                            MeshMaterial3d(palette.door_mat.clone()),
                            in_building(tf, hinged(&closed, swing.turned)),
                            swing,
                            NotShadowCaster,
                            RigidBody::KinematicPositionBased,
                            Velocity::zero(),
                            // Colliders are scaled by the transform.
                            Collider::cuboid(0.5, 0.5, 0.5),
                            PhysicsProp {
                                building_id: layout.building_id.clone(),
                                object_uid: door.uid.clone(),
                                physics_tier: PhysicsTier::Kinematic,
                                interactable: true,
                                grabbable: false,
                                is_open: Some(door.is_open),
                                is_lit: None,
                                height_m: door.height_m,
                                turn: tf.rotation,
                                mass_kg: 18.0,
                            },
                        ))
                        .id();
                    objects.push(id);
                }
                for prop in floor.furniture.iter().filter(|p| !is_fixed(p)) {
                    let rb = match prop.physics_tier {
                        PhysicsTier::DynamicSmallProp if tier_cfg.enable_small_prop_rigidbodies => RigidBody::Dynamic,
                        PhysicsTier::DynamicCritical => RigidBody::Dynamic,
                        PhysicsTier::Kinematic => RigidBody::KinematicPositionBased,
                        _ => RigidBody::Fixed,
                    };
                    let [w, h, d] = prop.aabb_m;
                    let mut e = parent.spawn((
                        in_building(tf, Transform::from_translation(body_center(prop.position, h))),
                        Visibility::default(),
                        rb,
                        Sleeping::disabled(),
                        Velocity::zero(),
                        Collider::cuboid(w * 0.5, h * 0.5, d * 0.5),
                        weight_of(&prop.asset_id),
                        PhysicsProp {
                            building_id: layout.building_id.clone(),
                            object_uid: prop.uid.clone(),
                            physics_tier: prop.physics_tier,
                            interactable: prop.interactable,
                            grabbable: prop.grabbable,
                            is_open: prop.is_open,
                            is_lit: prop.is_lit,
                            height_m: h,
                            turn: tf.rotation,
                            mass_kg: mass_of(&prop.asset_id),
                        },
                    ));
                    let mesh = interiors.object_meshes.entry(prop.asset_id.clone()).or_insert_with(|| {
                        let mut m = MeshBuf::default();
                        push_asset(&mut m, &manifest.0, &models.table, &prop.asset_id, Vec3::Y * -0.5 * h)?;
                        Some(meshes.add(m.build_plain()))
                    });
                    if let Some(mesh) = mesh {
                        e.insert((Mesh3d(mesh.clone()), MeshMaterial3d(palette.props_mat.clone()), NotShadowCaster));
                    }
                    if let Some(lit) = prop.is_lit {
                        // The bulb below the shade.
                        e.with_child((
                            Mesh3d(palette.unit_cube.clone()),
                            MeshMaterial3d(palette.glow_mat.clone()),
                            Transform::from_xyz(0.0, h * 0.5 - 0.18, 0.0).with_scale(Vec3::new(0.15, 0.05, 0.15)),
                            if lit { Visibility::Inherited } else { Visibility::Hidden },
                            NotShadowCaster,
                            Bulb,
                        ));
                    }
                    objects.push(e.id());
                }
            }
        }).id();
        room.objects = objects;
        room.bodies = Some(bodies);
        room.furnished = true;
        // One building per frame.
        break;
    }
}

/// A door turning on its hinges.
#[derive(Debug, Clone, Component)]
struct DoorSwing {
    /// In the space of the building.
    closed: Transform,
    /// 0 closed, 1 open.
    turned: f32,
}

const DOOR_SWING_S: f32 = 0.4;

/// Transform of a door that is `turned` (0..=1) around the edge on its left.
fn hinged(closed: &Transform, turned: f32) -> Transform {
    let eased = turned * turned * (3.0 - 2.0 * turned);
    let rotation = closed.rotation * Quat::from_rotation_y(eased * std::f32::consts::FRAC_PI_2);
    let half = Vec3::X * closed.scale.x * 0.5;
    Transform { translation: closed.translation - closed.rotation * half + rotation * half, rotation, scale: closed.scale }
}

fn swing_doors(time: Res<Time>, mut doors: Query<(&PhysicsProp, &mut DoorSwing, &mut Transform)>) {
    for (prop, mut door, mut tf) in &mut doors {
        let want = f32::from(u8::from(prop.is_open == Some(true)));
        if door.turned != want {
            let step = time.delta_secs() / DOOR_SWING_S;
            door.turned += (want - door.turned).clamp(-step, step);
            *tf = hinged(&door.closed, door.turned);
        }
    }
}

/// A loose object hit the ground: where, how hard (0..=1), and its mass in kg.
#[derive(Debug, Message)]
pub struct Landed {
    pub at: Vec3,
    pub force: f32,
    pub mass_kg: f32,
}

/// Force of an impact between two vertical speeds, if there was one.
fn impact(before: f32, now: f32) -> Option<f32> {
    (before < -1.6 && now - before > 1.2).then(|| (-before / 7.0).min(1.0))
}

fn notice_landings(props: Query<(Entity, &GlobalTransform, &Velocity, &RigidBody, &PhysicsProp)>, mut landed: MessageWriter<Landed>, mut falling: Local<HashMap<Entity, f32>>) {
    for (e, at, v, body, prop) in &props {
        if *body != RigidBody::Dynamic {
            continue;
        }
        let now = v.linear.y;
        if let Some(force) = falling.remove(&e).and_then(|before| impact(before, now)) {
            landed.write(Landed { at: at.translation() - Vec3::Y * (prop.height_m * 0.5), force, mass_kg: prop.mass_kg });
        }
        if now < -1.0 {
            falling.insert(e, now);
        }
    }
    // Of rooms that have been removed.
    if falling.len() > 64 {
        falling.clear();
    }
}

/// Physical mass (kg) of loose interior props.
fn mass_of(asset_id: &str) -> f32 {
    match asset_id {
        "tw_boba_cup" => 0.55,
        "tw_bento_box" => 0.45,
        "tw_plastic_stool" => 1.3,
        "tw_desk_lamp" => 1.6,
        _ => 9.0,
    }
}

/// Mass, bounce and grip of loose objects by what they are made of.
fn weight_of(asset_id: &str) -> (ColliderMassProperties, Restitution, Friction) {
    let (bounce, grip) = match asset_id {
        "tw_boba_cup" => (0.12, 0.6),
        "tw_bento_box" => (0.05, 0.7),
        "tw_plastic_stool" => (0.42, 0.4),
        "tw_desk_lamp" => (0.1, 0.6),
        _ => (0.05, 0.8),
    };
    (ColliderMassProperties::Mass(mass_of(asset_id)), Restitution::coefficient(bounce), Friction::coefficient(grip))
}

/// Height of the seat above the floor.
fn seat_height(asset_id: &str) -> Option<f32> {
    match asset_id {
        "tw_sofa_2seat" => Some(0.42),
        "tw_plastic_stool" => Some(0.45),
        "tw_bed_single" => Some(0.5),
        _ => None,
    }
}

/// From the seat to the eyes.
const SITTING_EYE_M: f32 = 0.74;

/// `H` sits down on the nearest chair, or on the kerb or floor where there is none; walking stands up again.
fn sit_down(
    keys: Res<ButtonInput<KeyCode>>,
    ctrl: Res<crate::vehicle_ctrl::VehicleControlState>,
    store: Res<WorldTileStore>,
    roots: Query<(&Transform, &InteriorRoot), Without<PlayerExplorer>>,
    mut player: Query<(&Transform, &mut PlayerExplorer)>,
    mut toast: ResMut<InteractionToast>,
) {
    if !keys.just_pressed(KeyCode::KeyH) || ctrl.menu_open || ctrl.active_vehicle.is_some() || ctrl.riding.is_some() {
        return;
    }
    let Some((tf, mut ex)) = player.iter_mut().next() else { return };
    let here = body_position(tf, &ex);
    if let Some(seat) = ex.seat {
        ex.seat = Some(Seat { rise: true, ..seat });
        return;
    }
    let feet = ex.foot_y + ex.floor_offset_m;
    let chairs = roots.iter().filter(|(_, r)| r.furnished).flat_map(|(root, r)| {
        r.layout.floors.iter().take(SHOWN_FLOORS).flat_map(|f| &f.furniture).filter_map(move |p| {
            let at = root.transform_point(Vec3::new(p.position[0], p.position[1], -p.position[2]));
            Some((at, seat_height(&p.asset_id)?))
        })
    });
    let shelters = store.tiles_around(store.tile_of(here.x, here.z), 1).flat_map(|t| {
        let c = store.tile_corner(t.tile.tile_id);
        t.detail.items.iter().filter(|i| matches!(i.kind, ItemKind::BusStop | ItemKind::Bench)).map(move |i| (Vec3::new(c.x + i.pos[0], i.pos[2], c.z - i.pos[1]), 0.45))
    });
    let best = chairs
        .chain(shelters)
        .filter(|(p, _)| p.xz().distance(here.xz()) < 2.2 && (p.y - feet).abs() < 1.0)
        .min_by(|a, b| a.0.distance(here).total_cmp(&b.0.distance(here)));
    let (at, height) = best.map_or((here.xz(), 0.12), |(p, h)| (p.xz(), h));
    ex.seat = Some(Seat { at, eye_m: height + SITTING_EYE_M, back: here.xz(), rise: false });
    toast.message = "已坐下休息（移動即起身）".to_string();
    toast.timer_s = 1.8;
}

/// Glowing part of a lamp, shown while the lamp is on.
#[derive(Component)]
struct Bulb;

/// The one light that serves the room the player is in.
#[derive(Component)]
struct RoomLight;

const LAMP_REACH_M: f32 = 14.0;

fn spawn_room_light(mut commands: Commands) {
    commands.spawn((
        PointLight { intensity: 0.0, range: 11.0, shadow_maps_enabled: false, ..default() },
        Transform::default(),
        Visibility::Hidden,
        RoomLight,
    ));
}

/// Moves the light to the closest lamp that is on. Floors without any lamp have a ceiling light.
#[allow(clippy::type_complexity)]
fn light_rooms(
    time: Res<Time>,
    around: Res<Surroundings>,
    player_q: Query<(&Transform, &PlayerExplorer), Without<RoomLight>>,
    roots: Query<(&Transform, &InteriorRoot), Without<RoomLight>>,
    lamps: Query<(&GlobalTransform, Ref<PhysicsProp>, &Children)>,
    mut bulbs: Query<&mut Visibility, (With<Bulb>, Without<RoomLight>)>,
    light: Single<(&mut PointLight, &mut Transform, &mut Visibility), With<RoomLight>>,
) {
    for (_, prop, children) in lamps.iter().filter(|(_, p, _)| p.is_changed()) {
        for c in children {
            if let Ok(mut vis) = bulbs.get_mut(*c) {
                vis.set_if_neq(if prop.is_lit == Some(true) { Visibility::Inherited } else { Visibility::Hidden });
            }
        }
    }
    let (mut light, mut at, mut vis) = light.into_inner();
    let Some((player_tf, ex)) = player_q.iter().next() else { return };
    let body = body_position(player_tf, ex);
    let mut want: Option<(Vec3, f32, Color)> = None;
    if around.shelter.indoors() {
        let near = lamps
            .iter()
            .filter(|(_, p, _)| p.is_lit == Some(true))
            .map(|(tf, ..)| (tf.translation().distance(body), tf.translation()))
            // Lamps of the floors above and below do not reach through the ceiling.
            .filter(|(d, p)| *d < LAMP_REACH_M && (p.y - body.y).abs() < 1.8)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        want = match near {
            Some((_, p)) => Some((p + Vec3::Y * 0.35, 130_000.0, Color::srgb(1.0, 0.80, 0.55))),
            None => roots.iter().find_map(|(tf, room)| {
                let p = tf.compute_affine().inverse().transform_point3(body);
                let layout = &room.layout;
                let inside = room.furnished && p.x.abs() < room.half.x && p.z.abs() < room.half.y;
                let floor = layout.floors.iter().take(SHOWN_FLOORS).rfind(|f| inside && p.y > f.elevation_m)?;
                if floor.furniture.iter().any(|p| p.is_lit.is_some()) {
                    return None;
                }
                let c = floor.rooms.iter().find(|r| (r.bounds.min_x..=r.bounds.max_x).contains(&p.x) && (r.bounds.min_y..=r.bounds.max_y).contains(&-p.z))?.bounds.center();
                Some((tf.transform_point(Vec3::new(c[0], floor.elevation_m + layout.floor_height_m - 0.5, -c[1])), 260_000.0, Color::srgb(0.93, 0.97, 1.0)))
            }),
        };
    }
    // Fades like a lamp, and out before it moves to another one.
    let moved = want.is_some_and(|w| w.0.distance(at.translation) > 0.6);
    let goal = want.filter(|_| !moved).map_or(0.0, |w| w.1);
    let k = 1.0 - (-14.0 * time.delta_secs()).exp();
    let next = light.intensity + (goal - light.intensity) * k;
    let next = if (next - goal).abs() < 500.0 { goal } else { next };
    if light.intensity != next {
        light.intensity = next;
    }
    if let Some((p, _, color)) = want.filter(|_| moved && next < 1_000.0) {
        at.translation = p;
        light.color = color;
    }
    vis.set_if_neq(if next > 0.0 { Visibility::Inherited } else { Visibility::Hidden });
}

fn apply_tier_physics_policy(
    tier_cfg: Res<TierConfig>,
    mut query: Query<(&PhysicsProp, &mut RigidBody)>,
) {
    if !tier_cfg.is_changed() {
        return;
    }
    for (prop, mut rb) in &mut query {
        if prop.physics_tier == PhysicsTier::DynamicSmallProp {
            *rb = if tier_cfg.enable_small_prop_rigidbodies {
                RigidBody::Dynamic
            } else {
                RigidBody::Fixed
            };
        }
    }
}

fn sleep_distant_rigidbodies(
    tier_cfg: Res<TierConfig>,
    player_q: Query<(&Transform, &PlayerExplorer)>,
    mut bodies_q: Query<(&GlobalTransform, &RigidBody, &mut Sleeping)>,
) {
    let Some((player_tf, ex)) = player_q.iter().next() else {
        return;
    };
    let body = body_position(player_tf, ex);
    let sleep_d2 = tier_cfg.physics_sleep_distance_m * tier_cfg.physics_sleep_distance_m;
    let wake_d2 = tier_cfg.physics_wake_distance_m * tier_cfg.physics_wake_distance_m;

    for (gtf, rb, mut sleeping) in &mut bodies_q {
        if *rb != RigidBody::Dynamic {
            continue;
        }
        let d2 = body.distance_squared(gtf.translation());
        if d2 > sleep_d2 && !sleeping.sleeping {
            sleeping.sleeping = true;
        } else if d2 < wake_d2 && sleeping.sleeping {
            sleeping.sleeping = false;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_prop_grab_throw_interact(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    store: Res<WorldTileStore>,
    mut grab: ResMut<GrabState>,
    mut deltas: ResMut<ActiveDeltaStore>,
    mut toast: ResMut<InteractionToast>,
    player_q: Query<(&Transform, &PlayerExplorer)>,
    mut props_q: Query<(Entity, &mut Transform, &GlobalTransform, &mut Velocity, &mut PhysicsProp), Without<PlayerExplorer>>,
    swings: Query<&DoorSwing>,
) {
    let Some((player_tf, ex)) = player_q.iter().next() else {
        return;
    };
    let forward = player_tf.forward().as_vec3();
    let body = body_position(player_tf, ex);

    // Automatic sliding/opening doors for convenience stores when the player approaches on foot.
    let near_cvs_building = store.tiles_around(store.tile_of(body.x, body.z), 0).any(|t| {
        let c = store.tile_corner(t.tile.tile_id);
        t.tile.buildings.iter().zip(&t.detail.buildings).any(|(b, ex_b)| {
            ex_b.shops.iter().any(|s| s.kind == tw_core::map_chunk::ShopKind::Convenience)
                && !b.footprint.is_empty()
                && {
                    let n = b.footprint.len() as f64;
                    let cx = b.footprint.iter().map(|p| p[0]).sum::<f64>() / n;
                    let cy = b.footprint.iter().map(|p| p[1]).sum::<f64>() / n;
                    Vec2::new(c.x + cx as f32 - body.x, c.z - cy as f32 - body.z).length() < 16.0
                }
        })
    });
    if near_cvs_building {
        for (_e, _tf, gtf, _vel, mut prop) in &mut props_q {
            if prop.is_open.is_none() || !prop.object_uid.contains("door") {
                continue;
            }
            let d = gtf.translation().distance(body);
            if d < 3.2 && prop.is_open == Some(false) {
                prop.is_open = Some(true);
                toast.message = "🚪 便利商店自動門開啟（按 T 結帳買飲料／便當）".to_string();
                toast.timer_s = 2.0;
            } else if d > 5.5 && prop.is_open == Some(true) {
                prop.is_open = Some(false);
            }
        }
    }

    // Update held object position in front of camera
    if let Some(held) = grab.held_entity {
        if let Ok((_e, mut tf, gtf, mut vel, prop)) = props_q.get_mut(held) {
            if keys.just_pressed(KeyCode::KeyG) {
                // Mass-aware throw carrying player momentum and natural tumble spin.
                let throw_speed = (10.5 / prop.mass_kg.max(0.4).powf(0.28)).clamp(4.5, 11.5);
                let walk_vel = Vec3::new(ex.walk_mps[0], 0.0, ex.walk_mps[1]);
                vel.linear = forward * throw_speed + Vec3::Y * 2.5 + walk_vel;
                vel.angular = player_tf.right().as_vec3() * 4.5 + Vec3::Y * 1.8;
                record_prop_delta(&mut deltas.0, &prop, &tf);
                grab.held_entity = None;
                toast.message = "已丟擲物品（已記錄差異存檔）".to_string();
                toast.timer_s = 1.8;
                return;
            }
            if keys.just_pressed(KeyCode::KeyF) {
                // Drop/release held prop
                record_prop_delta(&mut deltas.0, &prop, &tf);
                grab.held_entity = None;
                toast.message = "已放下物品（已記錄差異存檔）".to_string();
                toast.timer_s = 1.8;
                return;
            }
            // Props are children of the interior root: smoothly track target point in its space.
            let root = gtf.affine() * tf.compute_affine().inverse();
            let target = root.inverse().transform_point3(body + forward * 1.65 - Vec3::Y * 0.12);
            let k = (18.0 * time.delta_secs()).min(1.0);
            tf.translation = tf.translation.lerp(target, k);
            vel.linear = Vec3::ZERO;
            vel.angular = Vec3::ZERO;
        } else {
            grab.held_entity = None;
        }
        return;
    }

    // Grab nearest grabbable prop within 3.5m
    if keys.just_pressed(KeyCode::KeyF) {
        let mut best: Option<(Entity, f32)> = None;
        for (e, _tf, gtf, _vel, prop) in &props_q {
            if !prop.grabbable {
                continue;
            }
            let d = gtf.translation().distance(body);
            if d < 3.5 && best.is_none_or(|(_, bd)| d < bd) {
                best = Some((e, d));
            }
        }
        if let Some((e, _)) = best {
            grab.held_entity = Some(e);
            toast.message = "已抓取物品（F 放下 / G 丟擲）".to_string();
            toast.timer_s = 1.8;
        }
    }

    // Toggle nearest interactable door or lamp within 3.5m
    if keys.just_pressed(KeyCode::KeyR) {
        let mut best: Option<(Entity, f32)> = None;
        for (e, _tf, gtf, _vel, prop) in &props_q {
            if !prop.toggles() {
                continue;
            }
            let d = gtf.translation().distance(body);
            if d < 3.5 && best.is_none_or(|(_, bd)| d < bd) {
                best = Some((e, d));
            }
        }
        if let Some((e, _)) = best {
            if let Ok((_e, mut tf, _gtf, _vel, mut prop)) = props_q.get_mut(e) {
                // What is saved is the finished movement; doors keep the place of their frame.
                let mut done = *tf;
                if let Some(open) = prop.is_open {
                    let next = !open;
                    prop.is_open = Some(next);
                    let turn = Quat::from_rotation_y(if next { std::f32::consts::FRAC_PI_2 } else { 0.0 });
                    if let Ok(door) = swings.get(e) {
                        done = door.closed.with_rotation(door.closed.rotation * turn);
                    } else {
                        tf.rotation = prop.turn * turn;
                        done = *tf;
                    }
                    toast.message = if next { "已開門" } else { "已關門" }.to_string();
                    toast.timer_s = 1.8;
                }
                if let Some(lit) = prop.is_lit {
                    let next = !lit;
                    prop.is_lit = Some(next);
                    toast.message = if next { "已開燈" } else { "已關燈" }.to_string();
                    toast.timer_s = 1.8;
                }
                record_prop_delta(&mut deltas.0, &prop, &done);
            }
        }
    }
}

fn record_prop_delta(store: &mut DeltaStore, prop: &PhysicsProp, tf: &Transform) {
    let tf = Transform::from_rotation(prop.turn.inverse()) * *tf;
    store.record_delta(ObjectDelta {
        building_id: prop.building_id.clone(),
        object_uid: prop.object_uid.clone(),
        transform: ObjectTransform {
            position: layout_base(tf.translation, prop.height_m),
            rotation_xyzw: tf.rotation.to_array(),
            scale: tf.scale.to_array(),
        },
        state: ObjectState {
            is_open: prop.is_open,
            is_lit: prop.is_lit,
            custom_flags: BTreeMap::new(),
        },
    });
}

fn update_interact_prompt_hud(
    time: Res<Time>,
    grab: Res<GrabState>,
    mut toast: ResMut<InteractionToast>,
    player_q: Query<(&Transform, &PlayerExplorer)>,
    props_q: Query<(&GlobalTransform, &PhysicsProp)>,
    mut hud: ResMut<HudPanels>,
    mut shown: Local<bool>,
) {
    toast.timer_s = (toast.timer_s - time.delta_secs()).max(0.0);
    let Some((ptf, ex)) = player_q.iter().next() else {
        return;
    };
    let body = body_position(ptf, ex);
    let prompt = if toast.timer_s > 0.0 {
        Some(toast.message.as_str())
    } else if grab.held_entity.is_some() {
        Some("[F] 放下物品  |  [G] 丟擲")
    } else {
        let mut found: Option<&str> = None;
        for (gtf, prop) in &props_q {
            if gtf.translation().distance(body) < 3.5 {
                if prop.grabbable {
                    found = Some("[F] 抓取物品");
                    break;
                }
                if prop.toggles() {
                    found = Some("[R] 互動（開關門／燈）");
                }
            }
        }
        found
    };

    if let Some(msg) = prompt {
        hud.set(HudSlot::Prompt, msg);
        *shown = true;
    } else if std::mem::take(&mut *shown) {
        hud.set(HudSlot::Prompt, "");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doors_turn_around_their_hinges() {
        let closed = Transform::from_xyz(3.0, 1.0, -2.0).with_rotation(Quat::from_rotation_y(0.7)).with_scale(Vec3::new(0.9, 2.1, 0.08));
        let hinge = |t: &Transform| t.transform_point(Vec3::new(-0.5, 0.0, 0.0));
        for turned in [0.0, 0.3, 1.0] {
            assert!(hinge(&hinged(&closed, turned)).distance(hinge(&closed)) < 1e-5);
        }
        assert!(hinged(&closed, 0.0).translation.distance(closed.translation) < 1e-6);
        assert!((hinged(&closed, 1.0).rotation.angle_between(closed.rotation) - std::f32::consts::FRAC_PI_2).abs() < 1e-4);
    }

    use tw_core::contracts::{compute_building_seed, BuildingUsage};

    fn shop() -> BuildingFootprint {
        BuildingFootprint {
            osm_id: 7,
            name: None,
            centroid_lat: 25.0151,
            centroid_lon: 121.5346,
            footprint: vec![[-8.0, -8.0], [8.0, -8.0], [8.0, 8.0], [-8.0, 8.0]],
            floors: 2,
            floor_height_m: 3.4,
            usage: BuildingUsage::ConvenienceStore,
            has_arcade: true,
            arcade_depth_m: 3.6,
            arcade_sides: vec![0],
            enterable: true,
            seed: compute_building_seed(7, 25.0151, 121.5346),
        }
    }

    #[test]
    fn fixed_parts_are_merged_and_loose_ones_stay_separate() {
        let manifest = Arc::new(AssetManifestV1::from_json_str(include_str!("../../../assets/manifest.json")).unwrap());
        let built = block_on(build_interior(shop(), Envelope::default(), manifest.clone(), Arc::default()));
        let props: Vec<_> = built.layout.floors.iter().take(SHOWN_FLOORS).flat_map(|f| &f.furniture).collect();
        let fixed = props.iter().filter(|p| is_fixed(p)).count();
        assert!(fixed > 0 && fixed < props.len());
        assert!(props.iter().all(|p| !(p.grabbable && is_fixed(p))));
        // Pillars, one slab per floor and the fixed furniture carry objects.
        assert_eq!(built.solids.len(), built.layout.arcade_pillars.len() + SHOWN_FLOORS + fixed);
        let box_vertices = 24;
        assert!(built.mesh.count_vertices() > box_vertices * (SHOWN_FLOORS + 8 + fixed));
        // Every loose object rests on something solid below its base.
        for p in props.iter().filter(|p| !is_fixed(p)) {
            let [x, y, z] = body_center(p.position, 0.0).to_array();
            assert!(built.solids.iter().any(|(c, s)| (c.x - x).abs() <= s.x * 0.5 && (c.z - z).abs() <= s.z * 0.5 && (c.y - s.y * 0.5 - 0.01..=y + 0.1).contains(&y)));
        }
    }

    #[test]
    fn only_a_hard_stop_is_a_landing() {
        assert!(impact(-3.0, 0.2).is_some_and(|f| f > 0.3 && f < 0.6) && impact(-30.0, 0.0) == Some(1.0));
        // Free fall, setting something down, and rolling.
        assert!(impact(-3.0, -3.2).is_none() && impact(-0.4, 0.0).is_none() && impact(-1.8, -1.2).is_none());
    }

    #[test]
    fn external_models_furnish_rooms() {
        let manifest = AssetManifestV1::from_json_str(include_str!("../../../assets/manifest.json")).unwrap();
        let mut model = crate::props::Model::default();
        model.body.block(Vec3::ZERO, Vec3::ONE, 0.0, 1.0, [0.5, 0.2, 0.1, 1.0]);
        let table = ModelTable::from([("tw_sofa_2seat".to_string(), model.clone())]);
        let (mut own, mut other) = (MeshBuf::default(), MeshBuf::default());
        push_asset(&mut own, &manifest, &table, "tw_sofa_2seat", Vec3::Y).unwrap();
        push_asset(&mut other, &manifest, &table, "tw_bed_single", Vec3::ZERO).unwrap();
        assert!(own.pos.len() == model.body.pos.len() && own.pos.iter().all(|p| p[1] >= 1.0));
        assert!(!other.is_empty() && push_asset(&mut other, &manifest, &table, "unknown", Vec3::ZERO).is_none());
    }

    #[test]
    fn outer_walls_face_inwards_and_leave_the_doorway_open() {
        let outline = vec![[-8.0, -6.0], [8.0, -6.0], [8.0, 6.0], [-8.0, 6.0]];
        // A door in the south wall, 7 to 8 m along it.
        let door = Opening { edge: 0, from: 7.0, to: 8.0, depth: 0.0, plain: true };
        let mut m = MeshBuf::default();
        push_envelope(&mut m, &Envelope { outline, doors: vec![door], arcade: None }, 2, 3.4);
        let triangles: Vec<[Vec3; 3]> = m.idx.chunks(3).map(|t| [t[0], t[1], t[2]].map(|i| Vec3::from_array(m.pos[i as usize]))).collect();
        let (mut walls, mut ceilings) = (0, 0);
        for [a, b, c] in &triangles {
            let (n, mid) = ((*b - *a).cross(*c - *a).normalize(), (*a + *b + *c) / 3.0);
            if n.y.abs() > 0.5 {
                assert!(n.y < 0.0, "ceiling seen from below only");
                ceilings += 1;
            } else {
                assert!(n.x * mid.x + n.z * mid.z < 0.0, "wall at {mid:?} faces {n:?}");
                walls += 1;
            }
        }
        assert!(walls > 20 && ceilings == 4);
        // Whether a triangle of the south wall covers a point `x` meters east at height `y`.
        let covered = |x: f32, y: f32| {
            triangles.iter().filter(|t| t.iter().all(|p| (p.z - 5.97).abs() < 1e-3)).any(|[a, b, c]| {
                let side = |p: &Vec3, q: &Vec3| (q.x - p.x) * (y - p.y) - (q.y - p.y) * (x - p.x);
                let s = [side(a, b), side(b, c), side(c, a)];
                s.iter().all(|v| *v >= 0.0) || s.iter().all(|v| *v <= 0.0)
            })
        };
        assert!(!covered(-0.5, 1.0) && !covered(-0.5, 2.5), "doorway");
        assert!(covered(-0.5, 3.0), "lintel");
    }

    #[test]
    fn stretched_shapes_keep_outward_unit_normals() {
        for shape in [PrimitiveShape::Box, PrimitiveShape::Cylinder, PrimitiveShape::Capsule] {
            let mut m = MeshBuf::default();
            push_shape(&mut m, shape, Vec3::new(3.0, 1.0, -2.0), Quat::from_rotation_y(0.7), Vec3::new(0.4, 2.0, 1.1), [1.0; 4]);
            assert!(!m.is_empty());
            for (p, n) in m.pos.iter().zip(&m.nor) {
                let (p, n) = (Vec3::from_array(*p) - Vec3::new(3.0, 1.0, -2.0), Vec3::from_array(*n));
                assert!((n.length() - 1.0).abs() < 1e-3 && n.dot(p) > 0.0);
            }
        }
    }

    #[test]
    fn objects_keep_their_height_over_repeated_saves() {
        let manifest = AssetManifestV1::from_json_str(include_str!("../../../assets/manifest.json")).unwrap();
        let building = shop();
        let fresh = InteriorLayout::generate(&building, &manifest);
        // (uid, layout position, height) of every door and piece of furniture.
        let objects = |l: &InteriorLayout| -> Vec<(String, [f32; 3], f32)> {
            let f = &l.floors[0];
            let doors = f.doors.iter().map(|d| (d.uid.clone(), d.position, d.height_m));
            doors.chain(f.furniture.iter().map(|p| (p.uid.clone(), p.position, p.aabb_m[1]))).collect()
        };
        let mut store = DeltaStore::new();
        let root = Transform::from_xyz(40.0, 3.0, -7.0).with_rotation(Quat::from_rotation_y(0.7));
        for _ in 0..3 {
            let mut layout = fresh.clone();
            store.apply_to_interior(&mut layout);
            for (uid, base, height_m) in objects(&layout) {
                let prop = PhysicsProp {
                    building_id: layout.building_id.clone(),
                    object_uid: uid,
                    physics_tier: PhysicsTier::Kinematic,
                    interactable: true,
                    grabbable: false,
                    is_open: None,
                    is_lit: None,
                    height_m,
                    turn: root.rotation,
                    mass_kg: 1.0,
                };
                record_prop_delta(&mut store, &prop, &in_building(&root, Transform::from_translation(body_center(base, height_m))).0);
            }
        }
        let mut restored = fresh.clone();
        store.apply_to_interior(&mut restored);
        let (a, b) = (objects(&fresh), objects(&restored));
        assert!(a.len() > 3);
        for (x, y) in a.iter().zip(&b) {
            assert!(x.1.iter().zip(&y.1).all(|(p, q)| (p - q).abs() < 1e-4), "{x:?} {y:?}");
        }
    }

    #[test]
    fn loose_objects_start_in_their_building() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, TransformPlugin, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .add_plugins(RapierPhysicsPlugin::<NoUserData>::default());
        app.finish();
        let root = Transform::from_xyz(228.0, 5.0, -149.0).with_rotation(Quat::from_rotation_y(0.7));
        let mut cup = Entity::PLACEHOLDER;
        let building = app.world_mut().spawn((root, Visibility::default())).id();
        app.world_mut().spawn((ChildOf(building), level(&root), Visibility::Inherited)).with_children(|parent| {
            cup = parent.spawn((in_building(&root, Transform::from_xyz(2.0, 1.0, 0.5)), RigidBody::Dynamic, Collider::cuboid(0.1, 0.1, 0.1), GravityScale(0.0))).id();
        });
        for _ in 0..5 {
            app.update();
        }
        let at = app.world().get::<GlobalTransform>(cup).unwrap().translation();
        assert!(at.distance(root.transform_point(Vec3::new(2.0, 1.0, 0.5))) < 0.01, "{at}");
    }

    #[test]
    fn rooms_stay_inside_rotated_buildings() {
        let (sin, cos) = 0.6f64.sin_cos();
        let outline: Vec<[f64; 2]> = [[0.0, 0.0], [20.0, 0.0], [20.0, 12.0], [0.0, 12.0]]
            .iter()
            .map(|p| [100.0 + p[0] * cos - p[1] * sin, 60.0 + p[0] * sin + p[1] * cos])
            .collect();
        let (angle, center, room) = oriented_room(&outline).expect("large enough");
        assert!(room[1][0] > 9.0 && room[2][1] > 5.0);
        let (s, c) = angle.sin_cos();
        for p in room {
            let q = [center[0] + p[0] * c - p[1] * s, center[1] + p[0] * s + p[1] * c];
            assert!(tw_core::road_graph::point_in_polygon(q, &outline));
        }
        assert!(oriented_room(&[[0.0, 0.0], [3.0, 0.0], [3.0, 3.0], [0.0, 3.0]]).is_none());
    }
}
