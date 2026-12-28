//! Virtual Taiwan (`tw_render`) — Bevy 0.20 + Rapier3D client entrypoint.

mod actors;
mod ambience;
mod avatar_vrm;
mod big_map;
mod camera_photo;
#[cfg(not(target_arch = "wasm32"))]
mod capture;
mod cockpit;
mod decals;
mod external;
mod frame_gate;
mod gamepad;
mod ground_marks;
mod headlight;
mod landscape;
mod mesh_kit;
mod light_trails;
mod lod_fade;
mod minimap_ui;
mod photo_overlay;
mod physics_bridge;
mod props;
mod quality;
mod rail_detail;
mod scenery;
mod shaders;
mod sign_atlas;
mod signal_lamps;
mod sky;
mod sound;
mod storage;
mod street_detail;
mod street_life;
mod temple;
mod textures;
mod tier_config;
mod tile_mesh;
mod travel;
mod vehicle_ctrl;
mod weather;
mod world_stream;

#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
use std::sync::Arc;

use bevy::asset::AssetMetaCheck;
use bevy::prelude::*;
use tw_core::contracts::AssetManifestV1;
use tw_core::contracts::TILE_SIZE_M;
use tw_core::road_graph::SignalPhaseState;
use tw_debug::{DebugOverlayState, DebugTeleportRequest, DebugWorldSnapshot, TwDebugPlugin};

/// Loaded asset manifest resource shared across client systems.
#[derive(Debug, Resource)]
pub struct LoadedManifest(pub Arc<AssetManifestV1>);

fn load_default_manifest() -> AssetManifestV1 {
    #[cfg(target_arch = "wasm32")]
    {
        let raw = include_str!("../../../assets/manifest.json");
        AssetManifestV1::from_json_str(raw).expect("embedded manifest.json must be valid")
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let manifest_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("assets")
            .join("manifest.json");
        let raw = std::fs::read_to_string(&manifest_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", manifest_path.display()));
        AssetManifestV1::from_json_str(&raw)
            .unwrap_or_else(|e| panic!("invalid asset manifest {}: {e}", manifest_path.display()))
    }
}

/// A frame consists of several hundred tiny systems, and handing each to a worker thread costs more than it
/// saves (measured: about 10 % more processor time and longer frames on a busy machine). Rendering still runs
/// beside the simulation on its own thread, and heavy work uses the task pools directly.
#[cfg(not(target_arch = "wasm32"))]
fn run_systems_in_sequence(app: &mut App) {
    use bevy::ecs::schedule::{Schedules, SingleThreadedExecutor};
    let sequential = |world: &mut World| {
        for (_, schedule) in world.resource_mut::<Schedules>().iter_mut() {
            schedule.set_executor(SingleThreadedExecutor::new());
        }
    };
    sequential(app.world_mut());
    if let Some(render_app) = app.get_sub_app_mut(bevy::render::RenderApp) {
        sequential(render_app.world_mut());
    }
}

/// Runs the static constructors of the module, once.
///
/// Bevy's reflection registers its types in several hundred of them. If nothing mentions this function, the linker
/// assumes that nobody else runs the constructors and does so in *every* call from JavaScript, even in the tiny
/// helper that stores a reference to an object: more than half of each frame went there.
#[cfg(target_arch = "wasm32")]
fn run_constructors_once() {
    unsafe extern "C" {
        fn __wasm_call_ctors();
    }
    // SAFETY: made by the linker, takes nothing and returns nothing. It runs before anything else, and the
    // constructors of `inventory`, the only ones here, tolerate being run again.
    unsafe { __wasm_call_ctors() }
}

fn main() {
    #[cfg(target_arch = "wasm32")]
    run_constructors_once();
    let manifest = load_default_manifest();
    info!(
        "Virtual Taiwan starting with {} manifest assets",
        manifest.assets.len()
    );

    // Relative on the web so that the game works from any sub-path.
    #[cfg(target_arch = "wasm32")]
    let asset_root = "assets".to_string();
    #[cfg(not(target_arch = "wasm32"))]
    let asset_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("assets").display().to_string();

    let plugins = DefaultPlugins
        .set(WindowPlugin {
            primary_window: Some(Window {
                title: "Virtual Taiwan — 虛擬台灣".to_string(),
                canvas: Some("#bevy-canvas".to_string()),
                fit_canvas_to_parent: true,
                ..default()
            }),
            ..default()
        })
        .set(AssetPlugin {
            file_path: asset_root.clone(),
            meta_check: AssetMetaCheck::Never,
            ..default()
        });
    let mut app = App::new();
    #[cfg(not(target_arch = "wasm32"))]
    let capture = capture::requested();
    #[cfg(not(target_arch = "wasm32"))]
    let plugins = if capture.is_some() {
        app.add_plugins(bevy::app::ScheduleRunnerPlugin::run_loop(std::time::Duration::ZERO));
        plugins.disable::<bevy::winit::WinitPlugin>().set(WindowPlugin {
            primary_window: None,
            exit_condition: bevy::window::ExitCondition::DontExit,
            ..default()
        })
    } else {
        plugins
    };
    app.add_plugins(plugins)
        .add_plugins(shaders::ShadersPlugin)
        .add_plugins(quality::QualityPlugin)
        .add_plugins(physics_bridge::TwPhysicsPlugin)
        .add_plugins(TwDebugPlugin)
        .insert_resource(LoadedManifest(manifest.into()))
        .add_plugins(external::ExternalModelsPlugin(asset_root))
        .add_plugins(world_stream::WorldStreamPlugin)
        .add_plugins(weather::WeatherPlugin)
        .add_plugins(sky::SkyPlugin)
        .add_plugins(headlight::HeadlightPlugin)
        .add_plugins(sound::SoundPlugin)
        .add_plugins(actors::ActorsPlugin)
        .add_plugins(ground_marks::GroundMarksPlugin)
        .add_plugins(ambience::AmbiencePlugin)
        .add_plugins(street_life::StreetLifePlugin)
        .add_plugins(vehicle_ctrl::VehicleControlPlugin)
        .add_plugins(cockpit::CockpitPlugin)
        .add_plugins(minimap_ui::MiniMapPlugin)
        .add_plugins(big_map::BigMapPlugin)
        .add_plugins(gamepad::GamepadPlugin)
        .add_plugins(travel::TravelPlugin)
        .add_plugins(camera_photo::CameraPhotoPlugin)
        .add_plugins(light_trails::LightTrailsPlugin)
        .add_plugins(photo_overlay::PhotoOverlayPlugin)
        .add_plugins(avatar_vrm::AvatarVrmPlugin)
        .add_systems(Update, (handle_debug_teleport, read_touches, sync_debug_world_snapshot));
    #[cfg(not(target_arch = "wasm32"))]
    if let Some((dir, args)) = capture {
        capture::install(&mut app, dir, &args);
    }
    #[cfg(not(target_arch = "wasm32"))]
    run_systems_in_sequence(&mut app);
    app.run();
}

fn handle_debug_teleport(mut req: ResMut<DebugTeleportRequest>, mut travel: ResMut<world_stream::TravelRequest>) {
    if let Some(landmark) = req.0.take() {
        info!("Teleporting to {}", landmark.label());
        travel.0 = Some((landmark.position(), 0.0));
    }
}

/// One-finger drag looks around; walking uses the on-screen buttons, which send key events, or a stick.
fn read_touches(touches: Res<Touches>, pad: Res<gamepad::PadInput>, mut input: ResMut<world_stream::TouchInput>) {
    let look = touches.iter().map(|t| t.delta()).sum::<Vec2>() + pad.look;
    if (input.look, input.walk) != (look, pad.walk) {
        (input.look, input.walk) = (look, pad.walk);
    }
}

#[allow(clippy::too_many_arguments)]
fn sync_debug_world_snapshot(
    debug: Res<DebugOverlayState>,
    store: Res<world_stream::WorldTileStore>,
    ctrl: Res<vehicle_ctrl::VehicleControlState>,
    interiors: Res<physics_bridge::StreamedInteriors>,
    mut snap: ResMut<DebugWorldSnapshot>,
    player_q: Query<&Transform, With<world_stream::PlayerExplorer>>,
    props_q: Query<(&GlobalTransform, &physics_bridge::PhysicsProp)>,
) {
    let need_any = debug.show_road_graph
        || debug.show_signal_phases
        || debug.show_navmesh
        || debug.show_colliders;
    if !need_any {
        return;
    }

    let Some(at) = player_q.iter().next().map(|tf| tf.translation) else { return };
    let [cx, cy] = store.tile_of(at.x, at.z);

    if debug.show_road_graph {
        snap.road_segments.clear();
        for dy in -1..=1 {
            for dx in -1..=1 {
                let Some(tile) = store.get_tile(&[cx + dx, cy + dy]) else {
                    continue;
                };
                let corner = store.tile_corner(tile.tile_id);
                let (ox, oz) = (corner.x, corner.z);
                for road in &tile.roads {
                    for seg in road.centerline.windows(2) {
                        let ax = ox + seg[0][0] as f32;
                        let az = oz - seg[0][1] as f32;
                        let bx = ox + seg[1][0] as f32;
                        let bz = oz - seg[1][1] as f32;
                        snap.road_segments.push((
                            [ax, store.sample_elevation(ax, az) + 1.4, az],
                            [bx, store.sample_elevation(bx, bz) + 1.4, bz],
                        ));
                    }
                }
            }
        }
    }

    if debug.show_signal_phases {
        snap.signal_nodes.clear();
        for dy in -1..=1 {
            for dx in -1..=1 {
                let Some(tile) = store.get_tile(&[cx + dx, cy + dy]) else {
                    continue;
                };
                let corner = store.tile_corner(tile.tile_id);
                let (ox, oz) = (corner.x, corner.z);
                for isec in &tile.intersections {
                    if !isec.has_traffic_signal {
                        continue;
                    }
                    let x = ox + isec.position[0] as f32;
                    let z = oz - isec.position[1] as f32;
                    let y = store.sample_elevation(x, z) + 6.5;
                    let green_ns = matches!(
                        tw_core::signals::phase(
                            isec.signal_cycle_s,
                            tw_core::signals::offset_group([
                                f64::from(tile.tile_id[0]) * TILE_SIZE_M + isec.position[0],
                                f64::from(tile.tile_id[1]) * TILE_SIZE_M + isec.position[1],
                            ]),
                            ctrl.world_time_s
                        ),
                        SignalPhaseState::GreenNs
                    );
                    snap.signal_nodes.push(([x, y, z], green_ns));
                }
            }
        }
    }

    if debug.show_navmesh {
        snap.nav_edges.clone_from(&interiors.cached_nav_edges);
    }

    if debug.show_colliders {
        snap.collider_boxes.clear();
        for (gtf, _prop) in &props_q {
            snap.collider_boxes
                .push((gtf.translation().to_array(), [1.0, 1.0, 1.0]));
        }
    }
}
