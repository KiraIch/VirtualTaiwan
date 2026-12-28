//! Player avatar (an external body comes from [`crate::external`]) and OpenXR rig abstraction.

use bevy::prelude::*;

use crate::actors::{person_model, turn_model, vehicle_model, wheel_tag, Actors};
use crate::camera_photo::CameraViewMode;
use crate::cockpit::PlayerSignals;
use crate::props::WALK_POSES;
use crate::vehicle_ctrl::VehicleControlState;
use crate::world_stream::PlayerExplorer;

/// OpenXR-ready camera/controller pose abstraction reserved for future VR support.
#[derive(Debug, Default, Resource)]
pub struct XrRigAbstraction {
    pub xr_active: bool,
    pub head_offset: Vec3,
}

/// Plugin managing the player's VRM/glTF avatar slot and 1st/3rd-person visibility.
pub struct AvatarVrmPlugin;

impl Plugin for AvatarVrmPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<XrRigAbstraction>()
            .add_systems(Update, show_avatar.after(crate::vehicle_ctrl::sync_actors));
    }
}

/// Third-person view: the avatar (or the ridden vehicle) stands ahead of the camera.
#[allow(clippy::too_many_arguments)]
fn show_avatar(view: Res<CameraViewMode>, xr: Res<XrRigAbstraction>, ctrl: Res<VehicleControlState>, player: Query<(&Transform, &PlayerExplorer)>, signals: Res<PlayerSignals>, mut actors: ResMut<Actors>) {
    let Some((tf, ex)) = player.iter().next() else { return };
    // Pressed against a wall the camera sits inside the head: hide the body then.
    if *view != CameraViewMode::ThirdPerson || ctrl.riding.is_some() || ex.follow_m < 0.8 || ex.drone_mode {
        return;
    }
    let forward = Vec3::new(-ex.yaw_rad.sin(), 0.0, -ex.yaw_rad.cos());
    let model = match ctrl.active_vehicle {
        None => {
            let pose = (ex.walk_bob_phase / std::f32::consts::TAU * WALK_POSES as f32) as usize;
            actors.avatar.unwrap_or_else(|| person_model(0, pose, false))
        }
        Some(k) => vehicle_model(k, ex.paint_idx as usize),
    };
    let foot = Vec3::new(tf.translation.x, ex.foot_y + ex.floor_offset_m, tf.translation.z);
    // On foot the body turns towards the way it walks; vehicles rock on their springs.
    let rotation = if ctrl.active_vehicle.is_none() { Quat::from_rotation_y(ex.body_yaw) } else { Quat::from_euler(EulerRot::YXZ, ex.yaw_rad, ex.sway.pitch, ex.lean_roll_rad - ex.sway.roll) };
    let foot = foot + Vec3::Y * (ex.sway.heave + ex.crouch_m);
    let offset = if xr.xr_active { xr.head_offset } else { Vec3::ZERO };
    let at = Transform::from_translation(foot + forward * ex.follow_m + offset).with_rotation(rotation);
    let Some(kind) = ctrl.active_vehicle else {
        actors.frame.push((model, at));
        return;
    };
    actors.push_rolling(model, at, wheel_tag(signals.rolled_m, signals.steer * 0.5));
    if kind == tw_core::traffic_ai::VehicleKind::Scooter125cc && ex.tandem_passenger {
        let pass_at = Transform::from_translation(at.translation - forward * 0.48 + Vec3::Y * 0.14).with_rotation(rotation);
        actors.frame.push((crate::actors::sitting_model(3), pass_at));
    }
    if let Some(right) = signals.lit() {
        actors.frame.push((turn_model(kind, right), at));
    }
}
