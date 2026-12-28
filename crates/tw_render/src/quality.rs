//! Graphics menu (`O`): every setting on its own, stored between sessions, with an automatic mode that gives
//! up detail while frames take too long.

use bevy::prelude::*;
use tw_debug::hud::{HudPanels, HudSlot};

use crate::storage;
use crate::tier_config::{PerformanceTier, TierConfig};
use crate::vehicle_ctrl::VehicleControlState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Knob {
    Scale,
    View,
    Shadow,
    Edges,
    Occlusion,
    Bloom,
    Crowd,
    Fov,
}

const KNOBS: [Knob; 8] = [Knob::Scale, Knob::View, Knob::Shadow, Knob::Edges, Knob::Occlusion, Knob::Bloom, Knob::Crowd, Knob::Fov];

/// Rendered pixels per CSS pixel; screens with fewer physical pixels are not oversampled.
const SCALES: [f32; 6] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0];
/// Haze, textured tiles, plain tiles, traffic tiles, terrain.
const VIEWS: [(f32, i32, i32, i32, f64); 4] = [(8_000.0, 1, 2, 2, 16_000.0), (14_000.0, 1, 3, 2, 32_000.0), (14_000.0, 2, 3, 2, 32_000.0), (24_000.0, 3, 6, 3, 60_000.0)];
/// Map size, cascades, reach.
const SHADOWS: [(usize, usize, f32); 4] = [(512, 0, 70.0), (512, 1, 70.0), (1024, 2, 120.0), (2048, 3, 240.0)];
/// Vehicles and pedestrians.
const CROWDS: [(usize, usize); 4] = [(0, 0), (24, 14), (44, 30), (90, 70)];
const FOVS: [f32; 6] = [45.0, 52.0, 58.44, 66.0, 75.0, 88.0];

impl Knob {
    fn count(self) -> u8 {
        match self {
            Self::Scale | Self::Fov => 6,
            Self::View | Self::Shadow | Self::Crowd => 4,
            Self::Edges => 3,
            Self::Occlusion | Self::Bloom => 2,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Scale => "解析度",
            Self::View => "視距",
            Self::Shadow => "陰影",
            Self::Edges => "抗鋸齒",
            Self::Occlusion => "環境光遮蔽",
            Self::Bloom => "泛光",
            Self::Crowd => "車流人流",
            Self::Fov => "視野角度",
        }
    }

    fn value(self, level: u8) -> String {
        let i = usize::from(level);
        match self {
            // The window system decides about native windows.
            Self::Scale if cfg!(not(target_arch = "wasm32")) => "原生".into(),
            Self::Scale => format!("{:.0}%", SCALES[i] * 100.0),
            Self::View => ["近", "標準", "遠", "很遠"][i].into(),
            Self::Shadow => ["關", "低", "中", "高"][i].into(),
            Self::Edges => ["關", "FXAA", "MSAA 4x"][i].into(),
            Self::Occlusion | Self::Bloom => ["關", "開"][i].into(),
            Self::Crowd => ["無", "少", "中", "多"][i].into(),
            Self::Fov => format!("{:.0}°", FOVS[i]),
        }
    }
}

/// What the automatic mode gives up, in this order: first what costs the processor, which is the bottleneck of
/// the single-threaded web build, together with pixels.
const SACRIFICES: [Knob; 10] = [Knob::View, Knob::Shadow, Knob::Scale, Knob::Crowd, Knob::Shadow, Knob::Bloom, Knob::View, Knob::Scale, Knob::Crowd, Knob::Shadow];

/// The player's choice.
#[derive(Debug, Clone, PartialEq, Resource)]
pub struct Quality {
    base: PerformanceTier,
    auto: bool,
    levels: [u8; KNOBS.len()],
    /// Sacrifices of the automatic mode in effect.
    given_up: u8,
}

impl Quality {
    pub fn of(base: PerformanceTier) -> Self {
        let levels = match base {
            PerformanceTier::Desktop => [5, 3, 3, 2, 0, 1, 3, 2],
            PerformanceTier::WebGpu => [2, 1, 2, 1, 0, 1, 2, 2],
            PerformanceTier::Mobile => [2, 0, 1, 1, 0, 0, 1, 2],
        };
        Self { base, auto: base != PerformanceTier::Desktop, levels, given_up: 0 }
    }

    fn encode(&self) -> String {
        let base = [PerformanceTier::Desktop, PerformanceTier::WebGpu, PerformanceTier::Mobile].iter().position(|t| *t == self.base).unwrap_or(0);
        let mut v = vec![base as u8, u8::from(self.auto)];
        v.extend(self.levels);
        format!("{v:?}")
    }

    fn decode(text: &str) -> Option<Self> {
        let v: Vec<u8> = serde_json::from_str(text).ok()?;
        let [base, auto, levels @ ..] = v.as_slice() else { return None };
        let levels: [u8; KNOBS.len()] = levels.try_into().ok()?;
        let base = *[PerformanceTier::Desktop, PerformanceTier::WebGpu, PerformanceTier::Mobile].get(usize::from(*base))?;
        KNOBS.iter().zip(levels).all(|(k, l)| l < k.count()).then_some(Self { base, auto: *auto == 1, levels, given_up: 0 })
    }

    pub fn load(default: PerformanceTier) -> Self {
        storage::read("quality").and_then(|t| Self::decode(&t)).unwrap_or_else(|| Self::of(default))
    }

    fn effective(&self) -> [u8; KNOBS.len()] {
        let mut l = self.levels;
        for k in SACRIFICES.iter().take(usize::from(self.given_up)) {
            let v = &mut l[*k as usize];
            // Text on signs stays readable: never below half of the pixels.
            *v = v.saturating_sub(1).max(u8::from(*k == Knob::Scale).min(*v));
        }
        l
    }

    pub fn resolve(&self) -> TierConfig {
        let mut c = TierConfig::for_tier(self.base);
        let l = self.effective().map(usize::from);
        c.render_scale = SCALES[l[Knob::Scale as usize]];
        (c.view_distance_m, c.detail_radius, c.mid_radius, c.traffic_radius, c.terrain_distance_m) = VIEWS[l[Knob::View as usize]];
        (c.shadow_map_size, c.shadow_cascades, c.shadow_distance_m) = SHADOWS[l[Knob::Shadow as usize]];
        (c.fxaa, c.msaa) = (l[Knob::Edges as usize] == 1, l[Knob::Edges as usize] == 2);
        c.ssao = l[Knob::Occlusion as usize] == 1 && self.base == PerformanceTier::Desktop;
        c.bloom = l[Knob::Bloom as usize] == 1;
        (c.traffic_count, c.walker_count) = CROWDS[l[Knob::Crowd as usize]];
        c.fov_rad = FOVS[l[Knob::Fov as usize]].to_radians();
        c
    }

    /// Row 0 is the preset, row 1 the automatic mode, then the knobs.
    fn change(&mut self, row: usize, up: bool) {
        self.given_up = 0;
        match row {
            0 => {
                let next = self.base.next();
                *self = Self::of(if up { next } else { next.next() });
            }
            1 => self.auto = !self.auto,
            _ => {
                let v = &mut self.levels[row - 2];
                *v = if up { (*v + 1).min(KNOBS[row - 2].count() - 1) } else { v.saturating_sub(1) };
            }
        }
    }
}

/// Watches frame times.
#[derive(Debug)]
struct Governor {
    frames: Vec<f32>,
    good_s: f32,
    /// Good time before detail comes back; doubles whenever that was too much.
    patience_s: f32,
    since_up_s: f32,
    /// Sacrifices in a row that did not make frames noticeably shorter, and the frame time before them.
    in_vain: u8,
    before_s: f32,
    /// Frame time the screen or browser does not go below, once it has shown itself; 0 while unknown.
    cap_s: f32,
}

const WINDOW: usize = 80;
/// Slower than about 42 frames per second is too slow, faster than about 57 good.
const SLOW_S: f32 = 0.024;
const GOOD_S: f32 = 0.0175;
/// So many sacrifices without effect mean that the frame rate is capped, if the frames are steady and not slower
/// than about 23 per second (screens capped at 30 or 24).
const IN_VAIN: u8 = 3;
const CAP_MAX_S: f32 = 0.043;

impl Default for Governor {
    fn default() -> Self {
        Self { frames: Vec::with_capacity(WINDOW), good_s: 0.0, patience_s: 20.0, since_up_s: f32::MAX, in_vain: 0, before_s: 0.0, cap_s: 0.0 }
    }
}

impl Governor {
    /// `1` to give up another detail, negative to restore that many.
    fn feed(&mut self, dt: f32) -> i8 {
        self.since_up_s += dt;
        // A hidden page or a journey says nothing about the scene.
        if dt > 1.0 {
            return 0;
        }
        self.frames.push(dt);
        if self.frames.len() < WINDOW {
            return 0;
        }
        self.frames.sort_by(f32::total_cmp);
        let median = self.frames[WINDOW / 2];
        let spread = self.frames[WINDOW * 3 / 4] - self.frames[WINDOW / 4];
        self.frames.clear();
        if median < self.cap_s * 0.8 {
            self.cap_s = 0.0;
        }
        if median > SLOW_S.max(self.cap_s * 1.2) {
            self.good_s = 0.0;
            if self.in_vain == 0 || median < self.before_s * 0.9 {
                (self.in_vain, self.before_s) = (0, median);
            } else if self.in_vain >= IN_VAIN && median <= CAP_MAX_S && spread < 0.08 * median {
                // Nothing helps: this is how fast the screen goes. Take the useless sacrifices back.
                self.cap_s = median;
                self.since_up_s = f32::MAX;
                return -i8::try_from(std::mem::take(&mut self.in_vain)).unwrap_or(i8::MAX);
            }
            self.in_vain = self.in_vain.saturating_add(1);
            if self.since_up_s < 12.0 {
                self.patience_s = (self.patience_s * 2.0).min(600.0);
                self.since_up_s = f32::MAX;
            }
            return 1;
        }
        self.in_vain = 0;
        self.good_s = if median < GOOD_S.max(self.cap_s * 1.05) { self.good_s + median * WINDOW as f32 } else { 0.0 };
        if self.good_s > self.patience_s {
            (self.good_s, self.since_up_s) = (0.0, 0.0);
            return -1;
        }
        0
    }
}

#[derive(Debug, Default, Resource)]
struct Menu {
    open: bool,
    row: usize,
}

pub struct QualityPlugin;

impl Plugin for QualityPlugin {
    fn build(&self, app: &mut App) {
        let q = Quality::load(PerformanceTier::detect());
        let cfg = q.resolve();
        info!("Quality: {q:?} (view {} m, shadows {} px)", cfg.view_distance_m, cfg.shadow_map_size);
        app.insert_resource(cfg).insert_resource(q).init_resource::<Menu>().add_systems(Update, (shortcuts, menu, govern, apply).chain());
        #[cfg(target_arch = "wasm32")]
        app.add_systems(Update, fit_canvas.after(apply));
    }
}

fn shortcuts(keys: Res<ButtonInput<KeyCode>>, mut q: ResMut<Quality>) {
    if !keys.just_pressed(KeyCode::F8) {
        return;
    }
    let knob = |k: Knob| k as usize;
    if keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]) {
        q.levels[knob(Knob::Occlusion)] ^= 1;
    } else if keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]) {
        let v = &mut q.levels[knob(Knob::Edges)];
        *v = if *v == 2 { 1 } else { 2 };
    } else {
        q.change(0, true);
    }
    info!("Quality: {:?}", *q);
}

fn menu(keys: Res<ButtonInput<KeyCode>>, mut menu: ResMut<Menu>, mut q: ResMut<Quality>, mut ctrl: ResMut<VehicleControlState>, mut hud: ResMut<HudPanels>, mut shown: Local<Option<(usize, Quality)>>) {
    if menu.open {
        if keys.any_just_pressed([KeyCode::KeyO, KeyCode::Escape]) {
            (menu.open, ctrl.menu_open) = (false, false);
            *shown = None;
            hud.set(HudSlot::Menu, "");
            if let Err(e) = storage::write("quality", &q.encode()) {
                warn!("Quality settings were not saved: {e}");
            }
            return;
        }
    } else if keys.just_pressed(KeyCode::KeyO) && !ctrl.menu_open {
        (menu.open, ctrl.menu_open) = (true, true);
    } else {
        return;
    }
    let rows = KNOBS.len() + 2;
    if keys.any_just_pressed([KeyCode::ArrowDown, KeyCode::KeyS]) {
        menu.row = (menu.row + 1) % rows;
    } else if keys.any_just_pressed([KeyCode::ArrowUp, KeyCode::KeyW]) {
        menu.row = (menu.row + rows - 1) % rows;
    } else if keys.any_just_pressed([KeyCode::ArrowRight, KeyCode::KeyD, KeyCode::Enter]) {
        q.change(menu.row, true);
    } else if keys.any_just_pressed([KeyCode::ArrowLeft, KeyCode::KeyA]) {
        q.change(menu.row, false);
    }
    if shown.as_ref().is_some_and(|s| s.0 == menu.row && s.1 == *q) {
        return;
    }
    *shown = Some((menu.row, q.clone()));
    let preset = match q.base {
        PerformanceTier::Desktop => "桌面",
        PerformanceTier::WebGpu => "網頁",
        PerformanceTier::Mobile => "行動裝置",
    };
    let mut text = String::from("畫質設定  上下選擇・左右調整・O 儲存並關閉\n");
    let now = q.effective();
    let lines = [("預設組合", preset.to_string()), ("自動調整", if q.auto { format!("開（已降 {} 級）", q.given_up) } else { "關".into() })]
        .into_iter()
        .chain(KNOBS.iter().enumerate().map(|(i, k)| {
            let mut v = k.value(q.levels[i]);
            if now[i] != q.levels[i] {
                v = format!("{v} → 目前 {}", k.value(now[i]));
            }
            if *k == Knob::Occlusion && q.base != PerformanceTier::Desktop {
                v = "僅桌面".into();
            }
            (k.name(), v)
        }));
    for (i, (name, value)) in lines.enumerate() {
        text.push_str(&format!("\n{}{name}：{value}", if i == menu.row { "> " } else { "   " }));
    }
    hud.set(HudSlot::Menu, text);
}

fn govern(time: Res<Time<Real>>, journey: Res<crate::world_stream::Journey>, mut watch: Local<Governor>, mut q: ResMut<Quality>) {
    if !q.auto || journey.darkness() > 0.0 {
        return;
    }
    let step = watch.feed(time.delta_secs());
    let given_up = q.given_up.saturating_add_signed(step).min(SACRIFICES.len() as u8);
    if given_up == q.given_up {
        return;
    }
    q.given_up = given_up;
    info!("Automatic quality: {} steps below the choice", q.given_up);
}

fn apply(q: Res<Quality>, mut tier: ResMut<TierConfig>) {
    if q.is_changed() && !q.is_added() {
        *tier = q.resolve();
    }
}

/// The browser gives the canvas one buffer pixel per physical pixel of its box. A smaller box that the page
/// enlarges again is the way to fewer pixels.
#[cfg(target_arch = "wasm32")]
fn fit_canvas(tier: Res<TierConfig>, mut shown: Local<f64>) {
    let Some(w) = web_sys::window() else { return };
    let k = (f64::from(tier.render_scale) / w.device_pixel_ratio().max(0.1)).min(1.0);
    if (*shown - k).abs() < 1e-3 {
        return;
    }
    *shown = k;
    if let Some(e) = w.document().and_then(|d| d.get_element_by_id("stage")) {
        let _ = e.set_attribute("style", &format!("width:{:.3}%;height:{:.3}%;transform:scale({:.5})", 100.0 * k, 100.0 * k, 1.0 / k));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIERS: [PerformanceTier; 3] = [PerformanceTier::Desktop, PerformanceTier::WebGpu, PerformanceTier::Mobile];

    #[test]
    fn presets_match_their_tier() {
        for t in TIERS {
            let (a, b) = (Quality::of(t).resolve(), TierConfig::for_tier(t));
            assert_eq!(format!("{a:?}"), format!("{b:?}"));
        }
    }

    #[test]
    fn settings_survive_a_round_trip_and_reject_nonsense() {
        let mut q = Quality::of(PerformanceTier::WebGpu);
        q.change(3, true);
        q.change(4, false);
        q.change(1, true);
        assert_eq!(Quality::decode(&q.encode()), Some(q));
        for bad in ["", "[]", "[1,0,9,9,9,9,9,9,9,9]", "[7,0,0,0,0,0,0,0,0,0]", "[1,1,2]", "{\"a\":1}"] {
            assert_eq!(Quality::decode(bad), None, "{bad}");
        }
    }

    #[test]
    fn every_row_reaches_both_ends() {
        for row in 2..KNOBS.len() + 2 {
            let mut q = Quality::of(PerformanceTier::Desktop);
            (0..9).for_each(|_| q.change(row, false));
            assert_eq!(q.levels[row - 2], 0);
            (0..9).for_each(|_| q.change(row, true));
            assert_eq!(q.levels[row - 2], KNOBS[row - 2].count() - 1);
            q.resolve();
        }
    }

    #[test]
    fn each_sacrifice_costs_less_and_never_more() {
        for t in TIERS {
            let mut q = Quality::of(t);
            let mut last = q.resolve();
            for n in 1..=SACRIFICES.len() as u8 {
                q.given_up = n;
                let c = q.resolve();
                assert!(c.render_scale <= last.render_scale && c.render_scale >= 0.75);
                assert!(c.detail_radius <= last.detail_radius && c.shadow_cascades <= last.shadow_cascades && c.traffic_count <= last.traffic_count);
                last = c;
            }
        }
    }

    #[test]
    fn the_automatic_mode_reacts_to_slow_frames_and_learns() {
        let run = |g: &mut Governor, dt: f32, secs: f32| (0..(secs / dt) as usize).map(|_| i32::from(g.feed(dt))).sum::<i32>();
        let mut g = Governor::default();
        assert_eq!(run(&mut g, 0.0167, 15.0), 0);
        // One long frame does not matter, lasting slowness does.
        g.feed(1.0);
        assert!(run(&mut g, 0.045, 4.0) >= 1);
        let before = g.patience_s;
        assert_eq!(run(&mut g, 0.0167, 23.0), -1);
        assert!(run(&mut g, 0.045, 8.0) >= 1);
        assert!(g.patience_s > before);
        // In between the setting stays.
        assert_eq!(run(&mut Governor::default(), 0.020, 60.0), 0);
    }

    /// Runs the governor for `secs` with frame times that depend on the steps given up: `(now, most)`.
    fn drive(g: &mut Governor, given: &mut i32, secs: f32, dt: impl Fn(i32) -> f32) -> (i32, i32) {
        let (mut t, mut most) = (0.0, *given);
        while t < secs {
            let d = dt(*given);
            t += d;
            *given = (*given + i32::from(g.feed(d))).clamp(0, SACRIFICES.len() as i32);
            most = most.max(*given);
        }
        (*given, most)
    }

    #[test]
    fn a_capped_screen_is_not_mistaken_for_a_slow_one() {
        let (mut g, mut given) = (Governor::default(), 0);
        assert_eq!(drive(&mut g, &mut given, 300.0, |_| 1.0 / 30.0), (0, 3));
        // Real load on the same screen still costs detail, and it comes back afterwards.
        let (now, _) = drive(&mut g, &mut given, 20.0, |n| if n < 2 { 0.066 } else { 1.0 / 30.0 });
        assert_eq!(now, 2);
        assert_eq!(drive(&mut g, &mut given, 300.0, |_| 1.0 / 30.0).0, 0);
        // The cap is forgotten when frames get faster again.
        drive(&mut g, &mut given, 5.0, |_| 1.0 / 60.0);
        assert_eq!(g.cap_s, 0.0);
    }

    #[test]
    fn detail_keeps_going_while_it_helps_and_very_slow_frames_count() {
        let (mut g, mut given) = (Governor::default(), 0);
        let (now, _) = drive(&mut g, &mut given, 120.0, |n| 0.060 * 0.85f32.powi(n));
        assert_eq!(now, 6);
        let (mut g, mut given) = (Governor::default(), 0);
        assert_eq!(drive(&mut g, &mut given, 400.0, |_| 0.5).0, SACRIFICES.len() as i32);
    }
}
