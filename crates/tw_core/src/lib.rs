//! `tw_core` — Pure headless simulation core for Virtual Taiwan (虛擬台灣).
//!
//! # Architectural Invariant
//! This crate MUST NOT depend on any rendering, windowing, or audio crates
//! (no `bevy_render`, `bevy_winit`, `wgpu`, `cpal`, `rodio`).

pub mod birds;
pub mod climate;
pub mod collision;
pub mod contracts;
pub mod crowd;
pub mod delta_save;
pub mod fuel;
pub mod geo;
pub mod landmarks;
pub mod level_crossing;
pub mod lots;
pub mod map_chunk;
pub mod minimap;
pub mod motion;
pub mod navigation;
pub mod npc_utility;
pub mod pcg_interior;
pub mod procedural_fallback;
pub mod rail_network;
pub mod road_graph;
mod road_level;
pub mod road_surface;
pub mod signals;
pub mod street_layout;
pub mod terrain_lod;
pub mod traffic_ai;
pub mod transit_sim;
pub mod waterside;
pub mod world_region;
pub mod world_tile;
