//! First/third-person camera switching, realistic Photo Mode (focal length, aperture f-stop,
//! color grading filters, time-of-day, weather), and one rain mesh wrapped around the camera.

use bevy::light::NotShadowCaster;
use bevy::input::mouse::AccumulatedMouseMotion;
use bevy::post_process::dof::{DepthOfField, DepthOfFieldMode};
use bevy::post_process::effect_stack::Vignette;
use bevy::prelude::*;
use bevy::render::view::window::screenshot::Screenshot;
use bevy::render::view::ColorGrading;
use tw_core::contracts::WeatherState;
use tw_debug::hud::{HudPanels, HudSlot};
use tw_debug::DebugOverlayState;

use crate::mesh_kit::MeshBuf;
use crate::tier_config::{PerformanceTier, TierConfig};
use crate::vehicle_ctrl::VehicleControlState;
use crate::weather::{Shelter, Surroundings};
use crate::world_stream::{OriginShifted, PlayerExplorer, TouchInput, WorldTileStore};

/// Camera perspective mode toggled with `V`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Resource)]
pub enum CameraViewMode {
    #[default]
    FirstPerson,
    ThirdPerson,
}

/// Photo Mode tonal filter presets.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PhotoFilter {
    #[default]
    Natural,
    TaipeiFilm,
    CyberNight,
    Monochrome,
}

impl PhotoFilter {
    pub fn next(self) -> Self {
        match self {
            Self::Natural => Self::TaipeiFilm,
            Self::TaipeiFilm => Self::CyberNight,
            Self::CyberNight => Self::Monochrome,
            Self::Monochrome => Self::Natural,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Natural => "自然",
            Self::TaipeiFilm => "台北底片",
            Self::CyberNight => "霓虹夜景",
            Self::Monochrome => "黑白紀實",
        }
    }
}

const FOCAL_LENGTHS: [f32; 4] = [24.0, 35.0, 50.0, 85.0];
const APERTURES: [f32; 5] = [1.4, 2.8, 5.6, 11.0, 16.0];
/// Seconds the shutter stays open; the first one freezes the moment.
const EXPOSURES_S: [f32; 4] = [0.0, 4.0, 8.0, 15.0];
const RAIN_STREAKS: usize = 900;
const RAIN_BOX: Vec3 = Vec3::new(36.0, 20.0, 36.0);

/// Live Photo Mode configuration toggled with `P`.
#[derive(Debug, Resource)]
pub struct PhotoModeState {
    pub active: bool,
    pub focal_idx: usize,
    pub aperture_idx: usize,
    pub filter: PhotoFilter,
    pub saved_time_scale: f32,
    pub shutter_flash_alpha: f32,
    pub photo_saved_timer: f32,
    pub shot_counter: u32,
    pub free: Option<FreeCam>,
    pub guide: Guide,
    /// Exposure compensation in stops.
    pub ev: f32,
    pub vignette: bool,
    pub grain: bool,
    /// Distance in focus, set by hand.
    pub focus_m: Option<f32>,
    exposure_idx: usize,
    /// Rest of the time the shutter stays open, see [`crate::light_trails`].
    pub open_s: Option<f32>,
    /// Frames until the picture of a long exposure is taken.
    pub shoot_in: Option<u8>,
}

/// The camera has left the photographer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FreeCam {
    /// World position and height of the camera before.
    home: [f64; 3],
    look: [f32; 2],
    follow_m: f32,
    roll: f32,
}

/// Lines that help to compose the picture.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Guide {
    #[default]
    None,
    Thirds,
    Golden,
}

impl Guide {
    fn next(self) -> Self {
        match self {
            Self::None => Self::Thirds,
            Self::Thirds => Self::Golden,
            Self::Golden => Self::None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "關",
            Self::Thirds => "三分法",
            Self::Golden => "黃金比例",
        }
    }

    /// Where the lines divide the picture, as shares of its width and height.
    pub fn lines(self) -> Option<[f32; 2]> {
        match self {
            Self::None => None,
            Self::Thirds => Some([1.0 / 3.0, 2.0 / 3.0]),
            Self::Golden => Some([0.381_966, 0.618_034]),
        }
    }
}

/// How far the camera gets from the photographer.
const FREE_RANGE_M: f64 = 80.0;
const MAX_EV: f32 = 3.0;
const FOCUS_M: [f32; 2] = [0.4, 400.0];
/// A single tap turns the focus ring this long.
const TAP_S: f32 = 0.06;

impl Default for PhotoModeState {
    fn default() -> Self {
        Self {
            active: false,
            focal_idx: 1,
            aperture_idx: 1,
            filter: PhotoFilter::Natural,
            saved_time_scale: 1.0,
            shutter_flash_alpha: 0.0,
            photo_saved_timer: 0.0,
            shot_counter: 0,
            free: None,
            guide: Guide::None,
            ev: 0.0,
            vignette: false,
            grain: false,
            focus_m: None,
            exposure_idx: 0,
            open_s: None,
            shoot_in: None,
        }
    }
}

impl PhotoModeState {
    pub fn focal_mm(&self) -> f32 {
        FOCAL_LENGTHS[self.focal_idx]
    }

    /// Turns the focus ring for `seconds`; the same turn covers the same ratio of distances.
    fn pull_focus(&mut self, way: f32, seconds: f32) {
        let d = self.focus_m.unwrap_or_else(|| self.auto_focus_m()) * (way * 1.4 * seconds).exp();
        self.focus_m = Some(d.clamp(FOCUS_M[0], FOCUS_M[1]));
    }

    pub fn aperture_fstop(&self) -> f32 {
        APERTURES[self.aperture_idx]
    }

    fn auto_focus_m(&self) -> f32 {
        12.0 * self.focal_mm() / 35.0
    }

    /// Presses the shutter. With a long exposure the world has to move meanwhile.
    fn press_shutter(&mut self) -> bool {
        let s = EXPOSURES_S[self.exposure_idx];
        if s > 0.0 {
            self.open_s = Some(s);
        } else {
            self.shoot_in = Some(0);
        }
        s > 0.0
    }

    fn is_exposing(&self) -> bool {
        self.open_s.is_some() || self.shoot_in.is_some()
    }

    pub fn vertical_fov_rad(&self) -> f32 {
        2.0 * (12.0 / self.focal_mm()).atan()
    }
}

/// Two stacked copies of the streak box, scrolled downwards.
#[derive(Debug, Component)]
struct Rain(f32);

const RAIN_ALPHA: f32 = 0.28;
/// Time in which the rain fades when the player steps under a roof.
const RAIN_FADE_S: f32 = 0.3;

/// Where the streaks are drawn and how strongly.
#[derive(Debug, Default, PartialEq, Clone, Copy)]
struct Curtain {
    shelter: Shelter,
    amount: f32,
}

impl Curtain {
    /// Fades out below the old roof before it fades in at the new place.
    fn step(&mut self, now: Shelter, dt: f32) {
        let moved = now != self.shelter;
        let want = if moved || now == Shelter::Vault { 0.0 } else { 1.0 };
        let d = dt / RAIN_FADE_S;
        self.amount += (want - self.amount).clamp(-d, d);
        if moved && self.amount <= 0.0 {
            self.shelter = now;
        }
    }

    /// Center and heading of the streak box for a camera at `p`: around it in the open, in front of the facade
    /// for somebody who looks out of a house.
    fn place(&self, p: Vec3) -> (Vec3, Quat) {
        let Shelter::House { front, out, .. } = self.shelter else {
            return (p, Quat::IDENTITY);
        };
        let ahead = (front - p.xz()).dot(out) + RAIN_BOX.z * 0.5 + 0.2;
        (p + Vec3::new(out.x, 0.0, out.y) * ahead, Quat::from_rotation_y(out.x.atan2(out.y)))
    }
}

/// Plugin managing 1st/3rd person view, Photo Mode, and rain.
pub struct CameraPhotoPlugin;

impl Plugin for CameraPhotoPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<CameraViewMode>()
            .init_resource::<PhotoModeState>()
            .add_systems(Startup, spawn_rain)
            .add_systems(
                Update,
                (
                    (handle_camera_photo_inputs, take_picture).chain(),
                    update_lens,
                    update_rain,
                    update_photo_hud,
                ),
            );
    }
}

fn spawn_rain(mut commands: Commands, mut meshes: ResMut<Assets<Mesh>>, mut materials: ResMut<Assets<StandardMaterial>>) {
    let mut m = MeshBuf::default();
    let frac = |i: usize, k: f32| (i as f32 * k).fract();
    for i in 0..RAIN_STREAKS {
        let p = (Vec3::new(frac(i, 0.754_877_7), frac(i, 0.569_840_3), frac(i, 0.618_034)) - 0.5) * RAIN_BOX;
        let (w, h) = (0.008, 0.35 + 0.4 * frac(i, 0.31));
        // Crossed strips are visible from every side.
        for side in [Vec3::X * w, Vec3::Z * w] {
            m.quad([p - side, p + side, p + side + Vec3::Y * h, p - side + Vec3::Y * h], [0.7, 0.8, 0.95, RAIN_ALPHA]);
        }
    }
    let mesh = meshes.add(m.build());
    let mat = materials.add(StandardMaterial {
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        cull_mode: None,
        ..default()
    });
    for k in [0.0, 1.0] {
        commands.spawn((Mesh3d(mesh.clone()), MeshMaterial3d(mat.clone()), Transform::default(), Visibility::Hidden, NotShadowCaster, Rain(k)));
    }
}

fn cycle_weather(w: WeatherState) -> WeatherState {
    match w {
        WeatherState::Sunny => WeatherState::AfternoonThunderstorm,
        WeatherState::AfternoonThunderstorm => WeatherState::PlumRain,
        WeatherState::PlumRain => WeatherState::Typhoon,
        WeatherState::Typhoon => WeatherState::Sunny,
    }
}

fn handle_camera_photo_inputs(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mut view_mode: ResMut<CameraViewMode>,
    mut photo: ResMut<PhotoModeState>,
    mut ctrl: ResMut<VehicleControlState>,
    mut debug: ResMut<DebugOverlayState>,
) {
    if keys.just_pressed(KeyCode::KeyV) {
        *view_mode = match *view_mode {
            CameraViewMode::FirstPerson => CameraViewMode::ThirdPerson,
            CameraViewMode::ThirdPerson => CameraViewMode::FirstPerson,
        };
        info!("CameraViewMode switched to {:?}", *view_mode);
    }

    if keys.just_pressed(KeyCode::KeyP) && !ctrl.menu_open {
        photo.active = !photo.active;
        (photo.open_s, photo.shoot_in) = (None, None);
        if photo.active {
            photo.saved_time_scale = ctrl.time_scale;
            ctrl.time_scale = 0.0;
        } else {
            ctrl.time_scale = photo.saved_time_scale;
        }
        info!("PhotoMode active={}", photo.active);
    }

    if !photo.active || ctrl.menu_open || photo.is_exposing() {
        return;
    }

    if keys.just_pressed(KeyCode::Slash) {
        photo.exposure_idx = (photo.exposure_idx + 1) % EXPOSURES_S.len();
    }

    if keys.just_pressed(KeyCode::Digit6) {
        photo.guide = photo.guide.next();
    }
    if keys.just_pressed(KeyCode::Digit7) {
        photo.vignette = !photo.vignette;
    }
    if keys.just_pressed(KeyCode::Digit8) {
        photo.grain = !photo.grain;
    }
    let ev = f32::from(keys.just_pressed(KeyCode::Digit0)) - f32::from(keys.just_pressed(KeyCode::Digit9));
    if ev != 0.0 {
        photo.ev = (photo.ev + ev / 3.0).clamp(-MAX_EV, MAX_EV);
    }
    for (key, way) in [(KeyCode::Quote, 1.0), (KeyCode::Semicolon, -1.0)] {
        // A quick tap can be over before this frame starts, `pressed` alone would miss it.
        let tapped = keys.just_pressed(key);
        if tapped || keys.pressed(key) {
            photo.pull_focus(way, if tapped { TAP_S } else { time.delta_secs().min(0.1) });
        }
    }
    if keys.just_pressed(KeyCode::Backslash) {
        photo.focus_m = None;
    }

    if keys.just_pressed(KeyCode::Digit1) {
        photo.focal_idx = 0;
    } else if keys.just_pressed(KeyCode::Digit2) {
        photo.focal_idx = 1;
    } else if keys.just_pressed(KeyCode::Digit3) {
        photo.focal_idx = 2;
    } else if keys.just_pressed(KeyCode::Digit4) {
        photo.focal_idx = 3;
    }

    if keys.just_pressed(KeyCode::BracketLeft) && photo.aperture_idx > 0 {
        photo.aperture_idx -= 1;
    }
    if keys.just_pressed(KeyCode::BracketRight) && photo.aperture_idx + 1 < APERTURES.len() {
        photo.aperture_idx += 1;
    }
    if keys.just_pressed(KeyCode::KeyC) {
        photo.filter = photo.filter.next();
    }
    if keys.just_pressed(KeyCode::KeyT) {
        ctrl.world_time_s = (ctrl.world_time_s + 2.0 * 3600.0).rem_euclid(86_400.0);
    }
    if keys.just_pressed(KeyCode::KeyY) {
        let current = debug.weather_override.unwrap_or(ctrl.weather);
        let next = cycle_weather(current);
        ctrl.weather = next;
        debug.weather_override = Some(next);
    }
    if (keys.just_pressed(KeyCode::Space) || keys.just_pressed(KeyCode::F12)) && photo.press_shutter() {
        ctrl.time_scale = 1.0;
    }
}

/// Copies the picture on the screen into a file once the shutter has closed.
fn take_picture(mut commands: Commands, mut photo: ResMut<PhotoModeState>) {
    match photo.shoot_in {
        None => return,
        Some(0) => photo.shoot_in = None,
        Some(n) => {
            photo.bypass_change_detection().shoot_in = Some(n - 1);
            return;
        }
    }
    photo.shutter_flash_alpha = 0.85;
    photo.photo_saved_timer = 2.0;
    photo.shot_counter += 1;
    let name = format!("vt_{:03}_{:.0}mm.png", photo.shot_counter, photo.focal_mm());
    info!("Street photo -> {name}");
    let mut picture = commands.spawn(Screenshot::primary_window());
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = std::fs::create_dir_all("screenshots");
        picture.observe(bevy::render::view::window::screenshot::save_to_disk(format!("screenshots/{name}")));
    }
    #[cfg(target_arch = "wasm32")]
    picture.observe(move |shot: On<bevy::render::view::window::screenshot::ScreenshotCaptured>| {
        if let Err(e) = download(&name, shot.image.clone()) {
            error!("cannot save {name}: {e}");
        }
    });
}

/// Hands the pixels to the page, which encodes them and starts a download.
#[cfg(target_arch = "wasm32")]
fn download(name: &str, image: Image) -> Result<(), String> {
    use wasm_bindgen::{JsCast, JsValue};
    let picture = image.try_into_dynamic().map_err(|e| e.to_string())?.to_rgba8();
    let (width, height) = picture.dimensions();
    let window = web_sys::window().ok_or("no window")?;
    let save = js_sys::Reflect::get(&window, &"vtSavePhoto".into()).ok().and_then(|f| f.dyn_into::<js_sys::Function>().ok()).ok_or("the page has no vtSavePhoto")?;
    let args = [JsValue::from_str(name), width.into(), height.into(), js_sys::Uint8Array::from(&picture.into_raw()[..]).into()];
    save.apply(&JsValue::NULL, &args.iter().collect::<js_sys::Array>()).map(|_| ()).map_err(|e| format!("{e:?}"))
}

/// Moves the camera apart from the photographer (`5`), who waits where he stands. Runs with the systems that
/// move the player, before the origin follows.
#[allow(clippy::too_many_arguments)]
pub fn fly_camera(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    mouse_motion: Res<AccumulatedMouseMotion>,
    touch: Res<TouchInput>,
    store: Res<WorldTileStore>,
    ctrl: Res<VehicleControlState>,
    mut photo: ResMut<PhotoModeState>,
    mut shifted: MessageReader<OriginShifted>,
    mut player: Query<(&mut Transform, &mut PlayerExplorer)>,
) {
    let shifted = shifted.read().count() > 0;
    let Some((mut tf, mut ex)) = player.iter_mut().next() else { return };
    let toggled = photo.active && !ctrl.menu_open && keys.just_pressed(KeyCode::Digit5);
    let Some(mut cam) = photo.free else {
        if toggled && ctrl.riding.is_none() {
            let [e, n] = store.to_world(tf.translation.x, tf.translation.z);
            photo.free = Some(FreeCam { home: [e, n, f64::from(tf.translation.y)], look: [ex.yaw_rad, ex.pitch_rad], follow_m: ex.follow_m, roll: 0.0 });
            ex.follow_m = 0.0;
        }
        return;
    };
    // The world moved under the camera: back to the photographer. A journey has ended it before.
    if toggled || !photo.active || shifted {
        photo.free = None;
        let p = store.to_local(cam.home[0], cam.home[1]);
        tf.translation = Vec3::new(p.x, cam.home[2] as f32, p.y);
        ([ex.yaw_rad, ex.pitch_rad], ex.follow_m) = (cam.look, cam.follow_m);
        return;
    }
    // The camera stands on a tripod while the shutter is open.
    if ctrl.menu_open || photo.is_exposing() {
        return;
    }
    let dt = time.delta_secs().min(0.1);
    let held = |k: KeyCode| f32::from(u8::from(keys.pressed(k)));
    let mut look = touch.look;
    if mouse_buttons.any_pressed([MouseButton::Left, MouseButton::Right]) {
        look += mouse_motion.delta;
    }
    // A long lens needs a steady hand.
    let gain = 0.0045 * (35.0 / photo.focal_mm()).min(1.0);
    ex.yaw_rad += -look.x * gain + (held(KeyCode::ArrowLeft) - held(KeyCode::ArrowRight)) * dt;
    ex.pitch_rad = (ex.pitch_rad - look.y * gain + (held(KeyCode::ArrowUp) - held(KeyCode::ArrowDown)) * dt).clamp(-1.5, 1.5);
    let roll = (held(KeyCode::KeyQ) - held(KeyCode::KeyE)) * 0.6 * dt;
    if roll != 0.0 {
        cam.roll = (cam.roll + roll).clamp(-0.8, 0.8);
        photo.bypass_change_detection().free = Some(cam);
    }
    let level = Quat::from_euler(EulerRot::YXZ, ex.yaw_rad, ex.pitch_rad, 0.0);
    let sideways = held(KeyCode::KeyD) - held(KeyCode::KeyA) + touch.walk.x;
    let ahead = held(KeyCode::KeyW) - held(KeyCode::KeyS) + touch.walk.y;
    let up = held(KeyCode::PageUp) - held(KeyCode::PageDown).max(held(KeyCode::KeyZ));
    let speed = if keys.pressed(KeyCode::ShiftLeft) { 14.0 } else { 3.5 };
    let step = (level * Vec3::new(sideways, 0.0, -ahead) + Vec3::Y * up).clamp_length_max(1.0) * speed * dt;
    let mut p = tf.translation + step;
    let home = store.to_local(cam.home[0], cam.home[1]);
    let off = (p - Vec3::new(home.x, cam.home[2] as f32, home.y)).clamp_length_max(FREE_RANGE_M as f32);
    p = Vec3::new(home.x, cam.home[2] as f32, home.y) + off;
    p.y = p.y.max(store.surface(p.x, p.z, Some(p.y)) + 0.25);
    tf.translation = p;
    tf.rotation = level * Quat::from_rotation_z(cam.roll);
}

/// Field of view, depth of field and film look.
fn update_lens(mut commands: Commands, photo: Res<PhotoModeState>, tier: Res<TierConfig>, mut cam: Query<(Entity, &mut Projection, &mut ColorGrading), With<PlayerExplorer>>) {
    if !photo.is_changed() && !tier.is_changed() {
        return;
    }
    for (e, mut proj, mut grade) in &mut cam {
        if let Projection::Perspective(ref mut p) = *proj {
            p.fov = if photo.active { photo.vertical_fov_rad() } else { tier.fov_rad };
            p.near = 0.08;
            p.far = 200_000.0;
        }
        let g = &mut grade.global;
        (g.temperature, g.tint, g.post_saturation) = match photo.filter {
            _ if !photo.active => (0.0, 0.0, 1.06),
            PhotoFilter::Natural => (0.0, 0.0, 1.06),
            PhotoFilter::TaipeiFilm => (0.06, 0.01, 0.86),
            PhotoFilter::CyberNight => (-0.09, 0.05, 1.45),
            PhotoFilter::Monochrome => (0.0, 0.0, 0.0),
        };
        g.exposure = if photo.active { photo.ev } else { 0.0 };
        if photo.active && photo.vignette {
            commands.entity(e).insert(Vignette { intensity: 0.55, radius: 0.95, smoothness: 2.2, ..default() });
        } else {
            commands.entity(e).remove::<Vignette>();
        }
        // Blur costs too much elsewhere, unless somebody asks for it.
        if photo.active && (tier.tier == PerformanceTier::Desktop || photo.focus_m.is_some()) {
            commands.entity(e).insert(DepthOfField {
                mode: DepthOfFieldMode::Gaussian,
                focal_distance: photo.focus_m.unwrap_or_else(|| photo.auto_focus_m()),
                aperture_f_stops: photo.aperture_fstop() / 12.0,
                ..default()
            });
        } else {
            commands.entity(e).remove::<DepthOfField>();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn update_rain(
    time: Res<Time>,
    ctrl: Res<VehicleControlState>,
    debug: Res<DebugOverlayState>,
    around: Res<Surroundings>,
    player: Query<&Transform, With<PlayerExplorer>>,
    mut rain: Query<(&mut Transform, &mut Visibility, &MeshMaterial3d<StandardMaterial>, &Rain), Without<PlayerExplorer>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    (mut fall, mut curtain): (Local<f32>, Local<Curtain>),
) {
    let Some(p) = player.iter().next().map(|t| t.translation) else { return };
    let (speed, slant) = match debug.weather_override.unwrap_or(ctrl.weather) {
        WeatherState::Sunny => {
            for (_, mut vis, ..) in &mut rain {
                vis.set_if_neq(Visibility::Hidden);
            }
            return;
        }
        WeatherState::PlumRain => (11.0, 0.04),
        WeatherState::AfternoonThunderstorm => (17.0, 0.12),
        WeatherState::Typhoon => (24.0, 0.45),
    };
    let before = curtain.amount;
    // Passengers sit in the dry.
    let shelter = if ctrl.riding.is_some() { Shelter::Vault } else { around.shelter };
    curtain.step(shelter, time.delta_secs());
    if curtain.amount != before {
        if let Some(mut m) = rain.iter().next().and_then(|r| materials.get_mut(&r.2 .0)) {
            m.base_color = Color::WHITE.with_alpha(curtain.amount);
        }
    }
    *fall = (*fall + speed * time.delta_secs()).rem_euclid(RAIN_BOX.y);
    let (center, heading) = curtain.place(p);
    // The wind blows along the facade, so that nothing slants into the house.
    let tilt = heading * Quat::from_rotation_z(-slant);
    for (mut tf, mut vis, _, r) in &mut rain {
        vis.set_if_neq(if curtain.amount > 0.0 { Visibility::Visible } else { Visibility::Hidden });
        // World-anchored in y so streaks do not stick to the camera.
        let y = (r.0 * RAIN_BOX.y - *fall - p.y).rem_euclid(2.0 * RAIN_BOX.y) - RAIN_BOX.y;
        tf.translation = center + tilt * Vec3::new(0.0, y, 0.0);
        tf.rotation = tilt;
    }
}

fn update_photo_hud(time: Res<Time>, mut photo: ResMut<PhotoModeState>, ctrl: Res<VehicleControlState>, debug: Res<DebugOverlayState>, mut hud: ResMut<HudPanels>) {
    if photo.shutter_flash_alpha > 0.0 || photo.photo_saved_timer > 0.0 {
        let dt = time.delta_secs();
        let p = photo.bypass_change_detection();
        p.shutter_flash_alpha = (p.shutter_flash_alpha - dt * 4.5).max(0.0);
        p.photo_saved_timer = (p.photo_saved_timer - dt).max(0.0);
        hud.set_flash(p.shutter_flash_alpha);
    }
    if !photo.active {
        hud.set(HudSlot::Photo, "");
        return;
    }
    let on = |b: bool| if b { "開" } else { "關" };
    let (h, m) = ((ctrl.world_time_s / 3600.0) as u32, ((ctrl.world_time_s % 3600.0) / 60.0) as u32);
    hud.set(
        HudSlot::Photo,
        format!(
            "[街拍模式 PHOTO MODE]{}\n焦段: {:.0}mm (1-4) | 光圈: f/{:.1} ([/]) | 濾鏡: {} (C)\n時間: {h:02}:{m:02} (T +2h) | 天氣: {:?} (Y) | Space 拍照截圖 | P 結束\n5 自由攝影機: {}（WASD・PgUp/PgDn・Q/E 傾斜） | 6 構圖線: {} | 7 暗角: {} | 8 顆粒: {}\n9/0 曝光補償: {:+.1} EV | ; ' 手動對焦: {} (\\ 恢復自動)\n/ 長曝光車軌: {}{}",
            if photo.photo_saved_timer > 0.0 { "  |  已拍攝" } else { "" },
            photo.focal_mm(),
            photo.aperture_fstop(),
            photo.filter.label(),
            debug.weather_override.unwrap_or(ctrl.weather),
            on(photo.free.is_some()),
            photo.guide.label(),
            on(photo.vignette),
            on(photo.grain),
            photo.ev,
            photo.focus_m.map_or("自動".to_string(), |d| format!("{d:.1} m")),
            if photo.exposure_idx == 0 { "關".to_string() } else { format!("{:.0} 秒", EXPOSURES_S[photo.exposure_idx]) },
            photo.open_s.map_or(String::new(), |s| format!("  |  曝光中，剩 {:.0} 秒", s.max(0.0).ceil())),
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tap_on_the_focus_ring_leaves_autofocus() {
        let mut photo = PhotoModeState::default();
        let auto = photo.auto_focus_m();
        photo.pull_focus(-1.0, TAP_S);
        let d = photo.focus_m.expect("manual focus");
        assert!(d < auto * 0.95 && d > auto * 0.85, "{auto} -> {d}");
        photo.pull_focus(1.0, 60.0);
        assert_eq!(photo.focus_m, Some(FOCUS_M[1]));
    }

    #[test]
    fn a_long_exposure_opens_the_shutter_first() {
        let mut photo = PhotoModeState::default();
        assert!(!photo.press_shutter() && photo.shoot_in == Some(0));
        photo = PhotoModeState { exposure_idx: 1, ..default() };
        assert!(photo.press_shutter() && photo.is_exposing());
        assert_eq!((photo.open_s, photo.shoot_in), (Some(EXPOSURES_S[1]), None));
    }

    #[test]
    fn guides_cycle_and_are_symmetric() {
        let mut g = Guide::None;
        for _ in 0..3 {
            g = g.next();
            if let Some([a, b]) = g.lines() {
                assert!((a + b - 1.0).abs() < 1e-5 && a < b);
            }
        }
        assert_eq!(g, Guide::None);
    }

    #[test]
    fn rain_stays_outside_and_fades_when_the_roof_changes() {
        let house = Shelter::House { front: Vec2::new(10.0, 4.0), out: Vec2::new(1.0, 0.0), arcade: false };
        let mut c = Curtain { shelter: Shelter::None, amount: 1.0 };
        c.step(house, 0.1);
        assert!(c.shelter == Shelter::None && c.amount < 1.0);
        for _ in 0..12 {
            c.step(house, 0.1);
        }
        assert!(c.shelter == house && c.amount == 1.0);
        // The box begins in front of the facade, wherever the player stands inside.
        for x in [2.0, 9.0] {
            let (at, turn) = c.place(Vec3::new(x, 1.6, 4.5));
            for (dx, dz) in [(-0.5, -0.5), (0.5, -0.5), (-0.5, 0.5), (0.5, 0.5)] {
                let corner = at + turn * Vec3::new(dx * RAIN_BOX.x, 0.0, dz * RAIN_BOX.z);
                assert!(corner.x > 10.0, "{corner:?}");
            }
        }
        for _ in 0..12 {
            c.step(Shelter::Vault, 0.1);
        }
        assert_eq!(c.amount, 0.0);
    }
}
