//! Text panels shared by every client system.
//!
//! Native builds render them with `bevy_ui` and an installed CJK system font; web builds write into DOM
//! elements (`#hud-<slot>`) so the browser supplies the font and the UI crates stay out of the wasm.

use bevy::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudSlot {
    Status,
    GodMode,
    Prompt,
    Photo,
    Menu,
    Credit,
}

pub const HUD_SLOTS: [HudSlot; 6] = [
    HudSlot::Status,
    HudSlot::GodMode,
    HudSlot::Prompt,
    HudSlot::Photo,
    HudSlot::Menu,
    HudSlot::Credit,
];

/// Panel contents; an empty string hides the panel.
#[derive(Debug, Default, Resource)]
pub struct HudPanels {
    texts: [String; 6],
    dirty: [bool; 6],
    flash: f32,
    fade: f32,
}

impl HudPanels {
    pub fn set(&mut self, slot: HudSlot, text: impl Into<String>) {
        let (i, text) = (slot as usize, text.into());
        if self.texts[i] != text {
            self.texts[i] = text;
            self.dirty[i] = true;
        }
    }

    pub fn get(&self, slot: HudSlot) -> &str {
        &self.texts[slot as usize]
    }

    /// White shutter flash, 0..=1.
    pub fn set_flash(&mut self, alpha: f32) {
        self.flash = alpha;
    }

    /// Black curtain behind the panels, 0..=1.
    pub fn set_fade(&mut self, alpha: f32) {
        if self.fade != alpha {
            self.fade = alpha;
        }
    }
}

pub struct HudPlugin;

impl Plugin for HudPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<HudPanels>();
        #[cfg(not(target_arch = "wasm32"))]
        app.add_systems(Startup, native::spawn).add_systems(PostUpdate, native::sync);
        #[cfg(target_arch = "wasm32")]
        app.add_systems(PostUpdate, web::sync);
    }
}

/// First installed font covering Traditional Chinese (`assets/fonts/ui.ttf` overrides it).
#[cfg(not(target_arch = "wasm32"))]
pub fn system_font_bytes() -> Option<Vec<u8>> {
    const CANDIDATES: [&str; 9] = [
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/fonts/ui.ttf"),
        "/System/Library/Fonts/STHeiti Medium.ttc",
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
        "C:\\Windows\\Fonts\\msjhbd.ttc",
        "C:\\Windows\\Fonts\\msjh.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Bold.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
    ];
    CANDIDATES.iter().find_map(|p| std::fs::read(p).ok())
}

/// The font loaded by [`system_font_bytes`], shared by every native text.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Resource)]
pub struct UiFont(pub Handle<Font>);

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;

    #[derive(Component)]
    pub struct Panel(usize);

    #[derive(Component)]
    pub struct Flash;

    #[derive(Component)]
    pub struct Fade;

    pub fn spawn(mut commands: Commands, mut fonts: ResMut<Assets<Font>>) {
        let font = system_font_bytes().map(|b| fonts.add(Font::from_bytes(b)));
        if let Some(f) = &font {
            commands.insert_resource(UiFont(f.clone()));
        }
        let curtain = || Node {
            position_type: PositionType::Absolute,
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            ..default()
        };
        commands.spawn((curtain(), BackgroundColor(Color::NONE), Visibility::Hidden, Fade));
        for slot in HUD_SLOTS {
            let mut node = Node {
                position_type: PositionType::Absolute,
                padding: UiRect::axes(Val::Px(10.0), Val::Px(6.0)),
                ..default()
            };
            let (color, size) = match slot {
                HudSlot::Status => {
                    (node.top, node.left) = (Val::Px(12.0), Val::Px(12.0));
                    (Color::srgb(0.95, 0.97, 1.0), 15.0)
                }
                HudSlot::GodMode => {
                    (node.top, node.right) = (Val::Px(12.0), Val::Px(12.0));
                    (Color::srgb(0.5, 1.0, 0.68), 14.0)
                }
                HudSlot::Prompt => {
                    (node.bottom, node.left) = (Val::Px(84.0), Val::Percent(38.0));
                    (Color::srgb(1.0, 0.96, 0.72), 17.0)
                }
                HudSlot::Photo => {
                    (node.bottom, node.left) = (Val::Px(24.0), Val::Px(12.0));
                    (Color::srgb(0.96, 0.96, 0.94), 15.0)
                }
                HudSlot::Menu => {
                    (node.top, node.left) = (Val::Percent(12.0), Val::Percent(32.0));
                    (Color::srgb(1.0, 1.0, 1.0), 17.0)
                }
                HudSlot::Credit => {
                    (node.bottom, node.right) = (Val::Px(4.0), Val::Px(6.0));
                    (Color::srgb(0.86, 0.88, 0.9), 11.0)
                }
            };
            let mut text_font = TextFont::from_font_size(size);
            if let Some(f) = &font {
                text_font.font = f.clone().into();
            }
            commands.spawn((
                Text::new(""),
                text_font,
                TextColor(color),
                node,
                BackgroundColor(Color::srgba(0.03, 0.05, 0.08, 0.55)),
                Visibility::Hidden,
                Panel(slot as usize),
            ));
        }
        commands.spawn((curtain(), BackgroundColor(Color::NONE), Visibility::Hidden, Flash));
    }

    #[allow(clippy::type_complexity)]
    pub fn sync(
        mut hud: ResMut<HudPanels>,
        mut panels: Query<(&Panel, &mut Text, &mut Visibility), (Without<Flash>, Without<Fade>)>,
        mut flash: Query<(&mut BackgroundColor, &mut Visibility), (With<Flash>, Without<Fade>)>,
        mut fade: Query<(&mut BackgroundColor, &mut Visibility), With<Fade>>,
    ) {
        for (mut bg, mut vis) in &mut fade {
            vis.set_if_neq(if hud.fade > 0.0 { Visibility::Visible } else { Visibility::Hidden });
            bg.set_if_neq(BackgroundColor(Color::srgba(0.0, 0.0, 0.0, hud.fade)));
        }
        for (p, mut text, mut vis) in &mut panels {
            if std::mem::take(&mut hud.bypass_change_detection().dirty[p.0]) {
                text.0.clone_from(&hud.texts[p.0]);
                *vis = if text.0.is_empty() { Visibility::Hidden } else { Visibility::Visible };
            }
        }
        for (mut bg, mut vis) in &mut flash {
            let want = if hud.flash > 0.01 { Visibility::Visible } else { Visibility::Hidden };
            if *vis != want {
                *vis = want;
            }
            if hud.flash > 0.01 {
                bg.0 = Color::srgba(1.0, 1.0, 1.0, hud.flash);
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod web {
    use super::*;

    pub fn sync(mut hud: ResMut<HudPanels>, mut shown: Local<f32>, mut faded: Local<f32>) {
        let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
            return;
        };
        const IDS: [&str; 6] = ["hud-status", "hud-god", "hud-prompt", "hud-photo", "hud-menu", "hud-credit"];
        for (i, id) in IDS.iter().enumerate() {
            if std::mem::take(&mut hud.bypass_change_detection().dirty[i]) {
                if let Some(el) = doc.get_element_by_id(id) {
                    el.set_text_content(Some(&hud.texts[i]));
                    let _ = el.toggle_attribute_with_force("hidden", hud.texts[i].is_empty());
                }
            }
        }
        if *faded != hud.fade {
            *faded = hud.fade;
            if let Some(el) = doc.get_element_by_id("hud-fade") {
                let _ = el.set_attribute("style", &format!("opacity:{:.2}", hud.fade));
            }
        }
        if (*shown - hud.flash).abs() > 0.01 {
            *shown = hud.flash;
            if let Some(el) = doc.get_element_by_id("hud-flash") {
                let _ = el.set_attribute("style", &format!("opacity:{:.2}", hud.flash));
            }
        }
    }
}
