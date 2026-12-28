//! `tw_debug` — God Mode developer overlays, console, and live tuning tools.
//!
//! Controls:
//! - `F1` or `` ` `` : Toggle God Mode panel
//! - `F2` : Toggle road graph overlay
//! - `F3` : Toggle traffic signal phase overlay
//! - `F4` : Toggle active PCG interior NavMesh overlay
//! - `F5` : Toggle collider wireframe overlay
//! - `-` / `=` : Adjust `tw_chaos` (0.0..=1.0)
//! - `F6` : Cycle weather override
//! - `F7` : Cycle time speed
//! - `F9`..`F11`, with `Shift` or `Alt`: teleport shortcuts across northern Taiwan
//!   (the travel menu, `N`, covers the whole island)

pub mod hud;

use bevy::prelude::*;
use tw_core::contracts::WeatherState;
use tw_core::world_region::latlon_to_world_region;

use hud::{HudPanels, HudPlugin, HudSlot};

/// Landmark teleport destinations supported by God Mode across 北北基桃宜 (5 counties).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeleportLandmark {
    GongguanMrt,
    NtuMainGate,
    Taipei101Xinyi,
    TamsuiOldStreet,
    BanqiaoStation,
    JiufenOldStreet,
    KeelungHarbor,
    TaoyuanAirport,
    LuodongNightMarket,
}

impl TeleportLandmark {
    /// World meters `[east, north]`.
    pub fn position(self) -> [f64; 2] {
        let (lat, lon) = match self {
            Self::GongguanMrt => (25.0148, 121.5343),
            Self::NtuMainGate => (25.0170, 121.5340),
            Self::Taipei101Xinyi => (25.0352, 121.5650),
            Self::TamsuiOldStreet => (25.1697, 121.4417),
            Self::BanqiaoStation => (25.0143, 121.4637),
            Self::JiufenOldStreet => (25.1099, 121.8452),
            Self::KeelungHarbor => (25.1310, 121.7405),
            Self::TaoyuanAirport => (25.0797, 121.2342),
            Self::LuodongNightMarket => (24.6770, 121.7685),
        };
        latlon_to_world_region(lat, lon)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::GongguanMrt => "台北市・捷運公館站",
            Self::NtuMainGate => "台北市・台大校門口",
            Self::Taipei101Xinyi => "台北市・台北 101 信義區",
            Self::TamsuiOldStreet => "新北市・淡水老街",
            Self::BanqiaoStation => "新北市・板橋新板特區",
            Self::JiufenOldStreet => "新北市・九份山城",
            Self::KeelungHarbor => "基隆市・基隆港廟口",
            Self::TaoyuanAirport => "桃園市・桃園國際機場",
            Self::LuodongNightMarket => "宜蘭縣・羅東夜市",
        }
    }
}

/// Pending teleport request consumed by `tw_render`.
#[derive(Debug, Default, Resource)]
pub struct DebugTeleportRequest(pub Option<TeleportLandmark>);

/// Lightweight geometry snapshot fed by `tw_render` so `tw_debug` draws live Gizmos overlays.
#[derive(Debug, Default, Resource)]
pub struct DebugWorldSnapshot {
    pub road_segments: Vec<([f32; 3], [f32; 3])>,
    pub signal_nodes: Vec<([f32; 3], bool)>, // (position, is_green_ns)
    pub nav_edges: Vec<([f32; 3], [f32; 3])>,
    pub collider_boxes: Vec<([f32; 3], [f32; 3])>, // (center, full_size)
}

/// Resource tracking God Mode overlay toggles and live simulation parameters.
#[derive(Debug, Resource)]
pub struct DebugOverlayState {
    pub panel_open: bool,
    pub show_road_graph: bool,
    pub show_signal_phases: bool,
    pub show_navmesh: bool,
    pub show_colliders: bool,
    pub tw_chaos: f32,
    pub time_speed_multiplier: f32,
    pub weather_override: Option<WeatherState>,
    pub smoothed_fps: f32,
    pub frame_ms: f32,
    /// Streaming statistics supplied by the client.
    pub stats_line: String,
}

impl Default for DebugOverlayState {
    fn default() -> Self {
        Self {
            panel_open: false,
            show_road_graph: false,
            show_signal_phases: false,
            show_navmesh: false,
            show_colliders: false,
            tw_chaos: 0.35,
            time_speed_multiplier: 1.0,
            weather_override: None,
            smoothed_fps: 60.0,
            frame_ms: 16.7,
            stats_line: String::new(),
        }
    }
}

/// Bevy plugin registering Virtual Taiwan God Mode debug state, Gizmos overlays, and HUD.
pub struct TwDebugPlugin;

impl Plugin for TwDebugPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(HudPlugin)
            .init_resource::<DebugOverlayState>()
            .init_resource::<DebugTeleportRequest>()
            .init_resource::<DebugWorldSnapshot>()
            .add_systems(
                Update,
                (
                    handle_god_mode_inputs,
                    draw_debug_gizmos,
                    update_god_mode_hud,
                ),
            );
    }
}

fn next_weather(current: Option<WeatherState>) -> Option<WeatherState> {
    match current {
        None => Some(WeatherState::Sunny),
        Some(WeatherState::Sunny) => Some(WeatherState::AfternoonThunderstorm),
        Some(WeatherState::AfternoonThunderstorm) => Some(WeatherState::PlumRain),
        Some(WeatherState::PlumRain) => Some(WeatherState::Typhoon),
        Some(WeatherState::Typhoon) => None,
    }
}

fn handle_god_mode_inputs(
    keys: Res<ButtonInput<KeyCode>>,
    mut state: ResMut<DebugOverlayState>,
    mut teleport: ResMut<DebugTeleportRequest>,
) {
    if keys.just_pressed(KeyCode::F1) || keys.just_pressed(KeyCode::Backquote) {
        state.panel_open = !state.panel_open;
    }
    if keys.just_pressed(KeyCode::F2) {
        state.show_road_graph = !state.show_road_graph;
    }
    if keys.just_pressed(KeyCode::F3) {
        state.show_signal_phases = !state.show_signal_phases;
    }
    if keys.just_pressed(KeyCode::F4) {
        state.show_navmesh = !state.show_navmesh;
    }
    if keys.just_pressed(KeyCode::F5) {
        state.show_colliders = !state.show_colliders;
    }
    if keys.just_pressed(KeyCode::Minus) {
        state.tw_chaos = (state.tw_chaos - 0.1).clamp(0.0, 1.0);
    }
    if keys.just_pressed(KeyCode::Equal) {
        state.tw_chaos = (state.tw_chaos + 0.1).clamp(0.0, 1.0);
    }
    if keys.just_pressed(KeyCode::F6) {
        state.weather_override = next_weather(state.weather_override);
    }
    if keys.just_pressed(KeyCode::F7) {
        state.time_speed_multiplier = match state.time_speed_multiplier as i32 {
            0..=1 => 10.0,
            2..=15 => 60.0,
            _ => 1.0,
        };
    }
    let shift = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    let alt = keys.pressed(KeyCode::AltLeft) || keys.pressed(KeyCode::AltRight);
    if keys.just_pressed(KeyCode::F9) {
        teleport.0 = Some(if alt {
            TeleportLandmark::KeelungHarbor
        } else if shift {
            TeleportLandmark::TamsuiOldStreet
        } else {
            TeleportLandmark::GongguanMrt
        });
    }
    if keys.just_pressed(KeyCode::F10) {
        teleport.0 = Some(if alt {
            TeleportLandmark::TaoyuanAirport
        } else if shift {
            TeleportLandmark::BanqiaoStation
        } else {
            TeleportLandmark::NtuMainGate
        });
    }
    if keys.just_pressed(KeyCode::F11) {
        teleport.0 = Some(if alt {
            TeleportLandmark::LuodongNightMarket
        } else if shift {
            TeleportLandmark::JiufenOldStreet
        } else {
            TeleportLandmark::Taipei101Xinyi
        });
    }
}

fn draw_debug_gizmos(
    state: Res<DebugOverlayState>,
    snap: Res<DebugWorldSnapshot>,
    mut gizmos: Gizmos,
) {
    if state.show_road_graph {
        for &(a, b) in &snap.road_segments {
            gizmos.line(Vec3::from_array(a), Vec3::from_array(b), Color::srgb(0.15, 0.95, 1.0));
        }
    }
    if state.show_signal_phases {
        for &(pos, is_green_ns) in &snap.signal_nodes {
            let color = if is_green_ns {
                Color::srgb(0.1, 0.95, 0.25)
            } else {
                Color::srgb(0.98, 0.2, 0.15)
            };
            gizmos.sphere(Isometry3d::from_translation(Vec3::from_array(pos)), 2.2, color);
        }
    }
    if state.show_navmesh {
        for &(a, b) in &snap.nav_edges {
            gizmos.line(Vec3::from_array(a), Vec3::from_array(b), Color::srgb(1.0, 0.85, 0.15));
        }
    }
    if state.show_colliders {
        for &(center, size) in &snap.collider_boxes {
            let tf = Transform::from_translation(Vec3::from_array(center))
                .with_scale(Vec3::from_array(size));
            gizmos.cube(tf, Color::srgb(0.95, 0.35, 0.95));
        }
    }
}

fn update_god_mode_hud(
    time: Res<Time>,
    mut state: ResMut<DebugOverlayState>,
    mut hud: ResMut<HudPanels>,
) {
    let dt = time.delta_secs();
    if dt > 0.0001 {
        let inst_fps = 1.0 / dt;
        state.smoothed_fps = state.smoothed_fps * 0.9 + inst_fps * 0.1;
        state.frame_ms = state.frame_ms * 0.9 + (dt * 1000.0) * 0.1;
    }
    if !state.panel_open {
        hud.set(HudSlot::GodMode, "");
        return;
    }
    hud.set(
        HudSlot::GodMode,
        format!(
            "[GOD MODE — F1/`]  FPS: {:.0} ({:.1} ms)\n路網(F2): {} | 號誌(F3): {} | NavMesh(F4): {} | 碰撞框(F5): {}\ntw_chaos (-/=): {:.2} | 天氣(F6): {:?} | 時間流速(F7): {:.0}x\n台北傳送: F9 公館 | F10 台大 | F11 101信義\n新北傳送: Shift+F9 淡水 | Shift+F10 板橋 | Shift+F11 九份\n北桃宜傳送: Alt+F9 基隆港 | Alt+F10 桃機 | Alt+F11 羅東\nN 全台旅行選單 | F8 效能分級 | P 街拍 | V 視角 | M 駕駛模式 | Tab 載具{}",
            state.smoothed_fps,
            state.frame_ms,
            on_off(state.show_road_graph),
            on_off(state.show_signal_phases),
            on_off(state.show_navmesh),
            on_off(state.show_colliders),
            state.tw_chaos,
            state.weather_override,
            state.time_speed_multiplier,
            if state.stats_line.is_empty() { String::new() } else { format!("\n{}", state.stats_line) },
        ),
    );
}

fn on_off(flag: bool) -> &'static str {
    if flag { "ON" } else { "OFF" }
}
