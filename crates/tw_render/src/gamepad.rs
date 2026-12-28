//! Xbox and PlayStation controllers. Sticks and triggers are analog; buttons press the keys of the keyboard, so
//! that menus and actions exist only once.

use std::collections::HashMap;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

use bevy::input::InputSystems;
use bevy::prelude::*;

use crate::camera_photo::PhotoModeState;
use crate::vehicle_ctrl::VehicleControlState;

/// What the sticks want, added to the touch controls.
#[derive(Debug, Default, Resource)]
pub struct PadInput {
    pub walk: Vec2,
    pub look: Vec2,
}

/// Look speed at full deflection, in mouse pixels per second.
const LOOK_SPEED: f32 = 620.0;

pub struct GamepadPlugin;

impl Plugin for GamepadPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PadInput>().add_systems(PreUpdate, read_gamepads.after(InputSystems));
        // Browsers offer no vibration through this library.
        #[cfg(not(target_arch = "wasm32"))]
        app.add_systems(Update, rumble.after(crate::world_stream::OriginSet));
    }
}

/// Meaning of a button on the street, in the photo mode and in menus.
fn key_of(b: GamepadButton, menu: bool, photo: bool) -> Option<KeyCode> {
    Some(match b {
        GamepadButton::South if menu => KeyCode::Enter,
        GamepadButton::South if photo => KeyCode::Space,
        GamepadButton::South => KeyCode::KeyR,
        GamepadButton::East if menu => KeyCode::Escape,
        GamepadButton::East => KeyCode::KeyB,
        GamepadButton::West if menu => KeyCode::KeyG,
        GamepadButton::West if photo => KeyCode::Digit5,
        GamepadButton::West => KeyCode::Tab,
        GamepadButton::North if photo => KeyCode::KeyC,
        GamepadButton::North => KeyCode::KeyV,
        GamepadButton::Start => KeyCode::KeyN,
        GamepadButton::Select => KeyCode::KeyI,
        GamepadButton::LeftTrigger => KeyCode::KeyQ,
        GamepadButton::RightTrigger if menu || photo => KeyCode::KeyE,
        GamepadButton::RightTrigger => KeyCode::ShiftLeft,
        GamepadButton::LeftThumb => KeyCode::KeyH,
        GamepadButton::RightThumb => KeyCode::KeyF,
        GamepadButton::DPadUp if menu => KeyCode::ArrowUp,
        GamepadButton::DPadDown if menu => KeyCode::ArrowDown,
        GamepadButton::DPadLeft if menu => KeyCode::ArrowLeft,
        GamepadButton::DPadRight if menu => KeyCode::ArrowRight,
        GamepadButton::DPadUp => KeyCode::KeyP,
        GamepadButton::DPadDown => KeyCode::KeyJ,
        GamepadButton::DPadLeft => KeyCode::KeyM,
        GamepadButton::DPadRight => KeyCode::KeyO,
        _ => return None,
    })
}

fn read_gamepads(
    time: Res<Time>,
    pads: Query<&Gamepad>,
    ctrl: Res<VehicleControlState>,
    photo: Res<PhotoModeState>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut input: ResMut<PadInput>,
    // The key a button pressed, even if its meaning changes while it is held.
    mut held: Local<HashMap<GamepadButton, KeyCode>>,
) {
    let (mut walk, mut look) = (Vec2::ZERO, Vec2::ZERO);
    held.retain(|b, k| {
        let down = pads.iter().any(|p| p.pressed(*b));
        if !down {
            keys.release(*k);
        }
        down
    });
    for p in &pads {
        for b in p.get_just_pressed() {
            if let Some(k) = key_of(*b, ctrl.menu_open, photo.active) {
                keys.press(k);
                held.insert(*b, k);
            }
        }
        walk += p.left_stick();
        // Finer near the middle.
        let r = p.right_stick();
        look += Vec2::new(r.x * r.x.abs(), -r.y * r.y.abs());
        if ctrl.active_vehicle.is_some() {
            let pull = |b| p.get(b).unwrap_or(0.0);
            // The stick only steers.
            walk.y = pull(GamepadButton::RightTrigger2) - pull(GamepadButton::LeftTrigger2);
        }
    }
    let now = PadInput { walk: walk.clamp_length_max(1.0), look: look * LOOK_SPEED * time.delta_secs().min(0.1) };
    if (now.walk, now.look) != (input.walk, input.look) {
        *input = now;
    }
}

/// A knock for every crash or collision, as strong as the lost speed or impact.
#[cfg(not(target_arch = "wasm32"))]
fn rumble(
    pads: Query<Entity, With<Gamepad>>,
    player: Query<&crate::world_stream::PlayerExplorer>,
    ctrl: Res<VehicleControlState>,
    time: Res<Time>,
    mut impacts: MessageReader<crate::world_stream::PlayerImpact>,
    mut last: Local<f32>,
    mut out: MessageWriter<bevy::input::gamepad::GamepadRumbleRequest>,
) {
    use bevy::input::gamepad::{GamepadRumbleIntensity, GamepadRumbleRequest};
    use tw_core::collision::MoverKind;
    let Some(speed) = player.iter().next().map(|e| e.current_speed_mps.abs()) else { return };
    let lost = std::mem::replace(&mut *last, speed) - speed;
    // Brakes manage about 12 m/s².
    let mut best: Option<(f32, u64)> = if ctrl.active_vehicle.is_some() && lost >= 1.0 + 14.0 * time.delta_secs() {
        let k = (lost / 9.0).clamp(0.25, 1.0);
        Some((k, 120 + (k * 220.0) as u64))
    } else {
        None
    };
    for ev in impacts.read() {
        let (k, ms) = match ev.hit.kind {
            MoverKind::Vehicle | MoverKind::Train => {
                let k = (ev.speed_mps / 10.0).clamp(0.3, 1.0);
                (k, 120 + (k * 220.0) as u64)
            }
            MoverKind::Pedestrian => {
                let k = (ev.speed_mps / 12.0).clamp(0.18, 0.55);
                (k, 90 + (k * 90.0) as u64)
            }
        };
        if best.is_none_or(|(bk, _)| k > bk) {
            best = Some((k, ms));
        }
    }
    let Some((k, ms)) = best else { return };
    for gamepad in &pads {
        out.write(GamepadRumbleRequest::Add { duration: Duration::from_millis(ms), intensity: GamepadRumbleIntensity { strong_motor: k, weak_motor: k * 0.6 }, gamepad });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_has_one_button_per_situation() {
        use GamepadButton::*;
        let buttons = [South, East, West, North, Start, Select, LeftTrigger, RightTrigger, LeftThumb, RightThumb, DPadUp, DPadDown, DPadLeft, DPadRight];
        for (menu, photo) in [(false, false), (true, false), (false, true)] {
            let keys: std::collections::HashSet<KeyCode> = buttons.iter().map(|b| key_of(*b, menu, photo).unwrap()).collect();
            assert_eq!(keys.len(), buttons.len(), "menu {menu}, photo {photo}");
        }
    }

    #[test]
    fn a_held_button_releases_the_key_it_pressed() {
        let mut app = App::new();
        app.add_plugins(bevy::time::TimePlugin)
            .init_resource::<PadInput>()
            .init_resource::<VehicleControlState>()
            .init_resource::<PhotoModeState>()
            .init_resource::<ButtonInput<KeyCode>>()
            .add_systems(Update, read_gamepads);
        let pad = app.world_mut().spawn(Gamepad::default()).id();
        app.world_mut().get_mut::<Gamepad>(pad).unwrap().digital_mut().press(GamepadButton::South);
        app.update();
        let keys = |app: &App, k| app.world().resource::<ButtonInput<KeyCode>>().pressed(k);
        assert!(keys(&app, KeyCode::KeyR));
        // The next frame has no new press; a menu opens meanwhile.
        app.world_mut().get_mut::<Gamepad>(pad).unwrap().digital_mut().clear();
        app.world_mut().resource_mut::<VehicleControlState>().menu_open = true;
        app.world_mut().get_mut::<Gamepad>(pad).unwrap().digital_mut().release(GamepadButton::South);
        app.update();
        assert!(!keys(&app, KeyCode::KeyR) && !keys(&app, KeyCode::Enter));
    }
}
