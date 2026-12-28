//! Island-wide travel menu (`N`) and startup deep links.

use bevy::prelude::*;
use tw_core::landmarks;
use tw_core::contracts::WeatherState;
use tw_core::world_region::{county_and_district_at, is_in_region, latlon_to_world_region, tile_at, DISTRICT_HUBS};
use tw_debug::hud::{HudPanels, HudSlot};
use tw_debug::DebugOverlayState;

use crate::storage;
use crate::vehicle_ctrl::VehicleControlState;
use crate::world_stream::{body_position, PlayerExplorer, TravelRequest, WorldTileStore};

const PAGE: usize = 14;

/// Where to stand and look: `(label, world position, heading in radians)`.
pub struct Destination {
    pub label: String,
    pub pos: [f64; 2],
    pub heading_rad: f32,
}

/// Landmarks first (viewed from the front), then district centers.
pub fn destinations() -> Vec<Destination> {
    let mut out: Vec<Destination> = landmarks::all()
        .iter()
        .map(|l| {
            let h = f64::from(l.heading_deg).to_radians();
            let d = l.clear_radius_m + f64::from(l.height_m()).min(260.0) * 0.9 + 12.0;
            Destination {
                label: format!("{} {}", l.name, l.name_en),
                pos: [l.pos[0] + h.sin() * d, l.pos[1] + h.cos() * d],
                heading_rad: (h + std::f64::consts::PI) as f32,
            }
        })
        .collect();
    out.extend(DISTRICT_HUBS.iter().map(|h| Destination {
        label: format!("{}・{} {}", h.county.label(), h.name, h.name_en),
        pos: latlon_to_world_region(h.lat, h.lon),
        heading_rad: 0.4,
    }));
    out
}

/// A view the player wants to come back to.
#[derive(Debug, Clone, PartialEq)]
struct Bookmark {
    label: String,
    pos: [f64; 2],
    heading_rad: f32,
    pitch_rad: f32,
    height_m: f32,
    time_s: f64,
    weather: WeatherState,
}

const WEATHERS: [(WeatherState, &str); 4] = [
    (WeatherState::Sunny, "晴"),
    (WeatherState::AfternoonThunderstorm, "雷陣雨"),
    (WeatherState::PlumRain, "梅雨"),
    (WeatherState::Typhoon, "颱風"),
];

fn encode(marks: &[Bookmark]) -> String {
    let weather = |w| WEATHERS.iter().position(|x| x.0 == w).unwrap_or(0);
    serde_json::Value::from_iter(marks.iter().map(|b| serde_json::json!({ "label": b.label, "view": [b.pos[0], b.pos[1], f64::from(b.heading_rad), f64::from(b.pitch_rad), f64::from(b.height_m), b.time_s, weather(b.weather) as f64] }))).to_string()
}

/// Entries that make no sense are left out.
fn decode(text: &str) -> Vec<Bookmark> {
    let list = serde_json::from_str::<serde_json::Value>(text).unwrap_or_default();
    let one = |v: &serde_json::Value| {
        let n: Vec<f64> = v["view"].as_array()?.iter().map(|x| x.as_f64()).collect::<Option<_>>()?;
        let &[e, north, heading, pitch, height, time_s, weather] = n.as_slice() else { return None };
        let t = tile_at(e, north);
        (is_in_region(t[0], t[1]) && (heading as f32).is_finite() && (0.0..86_400.0).contains(&time_s)).then_some(Bookmark {
            label: v["label"].as_str()?.to_string(),
            pos: [e, north],
            heading_rad: heading as f32,
            pitch_rad: (pitch as f32).clamp(-1.35, 1.35),
            height_m: (height as f32).clamp(0.0, 1_500.0),
            time_s,
            weather: WEATHERS.get(weather as usize)?.0,
        })
    };
    list.as_array().into_iter().flatten().filter_map(one).collect()
}

#[derive(Resource)]
struct TravelMenu {
    open: bool,
    /// Bookmarks come before the destinations.
    marks: Vec<Bookmark>,
    list: Vec<Destination>,
    selected: usize,
}

pub struct TravelPlugin;

impl Plugin for TravelPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(TravelMenu {
            open: false,
            marks: storage::read("bookmarks").map(|t| decode(&t)).unwrap_or_default(),
            list: destinations(),
            selected: 0,
        })
        .add_systems(Startup, open_deep_link)
        .add_systems(Update, travel_menu);
    }
}

/// `#lat,lon[,heading_deg[,hour]]` in the page address starts the visit there.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn parse_link(hash: &str) -> Option<([f64; 2], f32, Option<f64>)> {
    let v: Vec<f64> = hash.trim_start_matches('#').split(',').map(|s| s.trim().parse().ok()).collect::<Option<_>>()?;
    let (&lat, &lon) = (v.first()?, v.get(1)?);
    if !(21.0..=26.0).contains(&lat) || !(118.0..=123.0).contains(&lon) {
        return None;
    }
    let hour = v.get(3).copied().filter(|h| (0.0..24.0).contains(h));
    Some((latlon_to_world_region(lat, lon), v.get(2).copied().unwrap_or(0.0).to_radians() as f32, hour))
}

fn open_deep_link(mut travel: ResMut<TravelRequest>, mut ctrl: ResMut<VehicleControlState>) {
    #[cfg(target_arch = "wasm32")]
    if let Some((pos, heading, hour)) = web_sys::window().and_then(|w| w.location().hash().ok()).and_then(|h| parse_link(&h)) {
        travel.0 = Some((pos, heading));
        if let Some(h) = hour {
            ctrl.world_time_s = h * 3600.0;
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (&mut travel, &mut ctrl);
}

#[allow(clippy::too_many_arguments)]
fn travel_menu(
    keys: Res<ButtonInput<KeyCode>>,
    mut menu: ResMut<TravelMenu>,
    mut ctrl: ResMut<VehicleControlState>,
    mut debug: ResMut<DebugOverlayState>,
    mut travel: ResMut<TravelRequest>,
    mut hud: ResMut<HudPanels>,
    store: Res<WorldTileStore>,
    player: Query<(&Transform, &PlayerExplorer)>,
) {
    let menu = &mut *menu;
    if menu.open && keys.any_just_pressed([KeyCode::KeyN, KeyCode::Escape]) {
        menu.open = false;
    } else if !menu.open {
        if !keys.just_pressed(KeyCode::KeyN) || ctrl.menu_open {
            return;
        }
        menu.open = true;
    } else if keys.get_just_pressed().next().is_none() {
        return;
    }
    let n = menu.list.len() + menu.marks.len();
    if keys.any_just_pressed([KeyCode::ArrowDown, KeyCode::KeyS]) {
        menu.selected = (menu.selected + 1) % n;
    } else if keys.any_just_pressed([KeyCode::ArrowUp, KeyCode::KeyW]) {
        menu.selected = (menu.selected + n - 1) % n;
    } else if keys.any_just_pressed([KeyCode::ArrowRight, KeyCode::PageDown]) {
        menu.selected = (menu.selected + PAGE).min(n - 1);
    } else if keys.any_just_pressed([KeyCode::ArrowLeft, KeyCode::PageUp]) {
        menu.selected = menu.selected.saturating_sub(PAGE);
    } else if keys.just_pressed(KeyCode::KeyB) {
        let Some((tf, ex)) = player.iter().next() else { return };
        let body = body_position(tf, ex);
        let pos = store.to_world(body.x, body.z);
        let place = store.world_tile(store.tile_of(body.x, body.z)).and_then(|t| t.detail.place.clone()).unwrap_or_else(|| county_and_district_at(pos[0], pos[1]).1.to_string());
        let weather = debug.weather_override.unwrap_or(ctrl.weather);
        let sky = WEATHERS.iter().find(|w| w.0 == weather).map_or("", |w| w.1);
        menu.marks.insert(
            0,
            Bookmark {
                label: format!("{place} {:02}:{:02} {sky}", (ctrl.world_time_s / 3600.0) as u32, (ctrl.world_time_s % 3600.0 / 60.0) as u32),
                pos,
                heading_rad: -ex.yaw_rad,
                pitch_rad: ex.pitch_rad,
                height_m: ex.floor_offset_m,
                time_s: ctrl.world_time_s,
                weather,
            },
        );
        menu.selected = 0;
        save(&menu.marks);
    } else if keys.any_just_pressed([KeyCode::Delete, KeyCode::Backspace]) && menu.selected < menu.marks.len() {
        menu.marks.remove(menu.selected);
        save(&menu.marks);
    } else if menu.open && keys.just_pressed(KeyCode::Enter) {
        if let Some(b) = menu.marks.get(menu.selected) {
            *travel = TravelRequest(Some((b.pos, b.heading_rad)), Some([b.pitch_rad, b.height_m]));
            ctrl.world_time_s = b.time_s;
            ctrl.weather = b.weather;
            debug.weather_override = Some(b.weather);
        } else {
            let d = &menu.list[menu.selected - menu.marks.len()];
            info!("Travelling to {}", d.label);
            travel.0 = Some((d.pos, d.heading_rad));
        }
        ctrl.active_vehicle = None;
        menu.open = false;
    }
    ctrl.menu_open = menu.open;
    if !menu.open {
        hud.set(HudSlot::Menu, "");
        return;
    }
    let n = menu.list.len() + menu.marks.len();
    let first = menu.selected / PAGE * PAGE;
    let mut text = format!("全台旅行選單 ({}/{n})  上下選擇・左右翻頁・Enter 前往・N 關閉\nB 把目前視角、時間與天氣存成書籤・Delete 刪除書籤\n", menu.selected + 1);
    let labels = menu.marks.iter().map(|b| ("★ ", &b.label)).chain(menu.list.iter().map(|d| ("", &d.label)));
    for (i, (sign, label)) in labels.enumerate().skip(first).take(PAGE) {
        text.push_str(if i == menu.selected { "\n> " } else { "\n   " });
        text.push_str(sign);
        text.push_str(label);
    }
    hud.set(HudSlot::Menu, text);
}

fn save(marks: &[Bookmark]) {
    if let Err(e) = storage::write("bookmarks", &encode(marks)) {
        warn!("Bookmarks were not saved: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookmarks_keep_the_whole_view() {
        let b = Bookmark { label: "九份 \"夜\"".into(), pos: latlon_to_world_region(25.109, 121.845), heading_rad: 1.25, pitch_rad: -0.5, height_m: 12.5, time_s: 66_600.0, weather: WeatherState::PlumRain };
        assert_eq!(decode(&encode(&[b.clone(), b.clone()])), [b.clone(), b.clone()]);
        let spun = "[{\"label\":\"x\",\"view\":[V,1e39,0,0,100,0]}]".replace('V', &format!("{},{}", b.pos[0], b.pos[1]));
        assert!(decode(&spun).is_empty() && decode(&spun.replace("1e39", "1")).len() == 1);
        let lost = Bookmark { pos: [-9e9, 0.0], ..b };
        assert!(decode(&encode(&[lost])).is_empty() && decode("nonsense").is_empty() && decode("[{\"label\":1}]").is_empty());
    }

    #[test]
    fn every_destination_is_on_the_map() {
        let d = destinations();
        assert!(d.len() > 60);
        for x in d {
            let t = tile_at(x.pos[0], x.pos[1]);
            assert!(is_in_region(t[0], t[1]), "{}", x.label);
        }
    }

    #[test]
    fn deep_links_are_validated() {
        let (pos, h, hour) = parse_link("#25.0339,121.5645,90,18.5").expect("valid link");
        assert!((h - std::f32::consts::FRAC_PI_2).abs() < 1e-6 && hour == Some(18.5));
        assert_eq!(pos, latlon_to_world_region(25.0339, 121.5645));
        assert!(parse_link("#1,2").is_none() && parse_link("").is_none() && parse_link("#x,y").is_none());
    }
}
