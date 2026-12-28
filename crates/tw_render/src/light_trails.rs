//! Long exposure in the photo mode (`/`): the world runs on while the shutter is open, the lamps of moving
//! vehicles draw lines of light, and the vehicles themselves smear away. Positions are only noted during the
//! exposure; the lines become one mesh when the shutter closes.

use bevy::light::NotShadowCaster;
use bevy::prelude::*;

use crate::actors::{footprint, Actors, ActorsWritten};
use crate::camera_photo::PhotoModeState;
use crate::ground_marks::MarksDrawn;
use crate::mesh_kit::MeshBuf;
use crate::sky::Atmosphere;
use crate::vehicle_ctrl::VehicleControlState;
use crate::world_stream::{OriginShifted, PlayerExplorer};

const SAMPLE_S: f32 = 0.05;
const RANGE_M: f32 = 450.0;
/// Vehicles get no farther between two notes, neighbours in the same lane are never as close.
const REACH_M: f32 = 2.4;
/// Fastest vehicle followed when slow frames space the notes far apart.
const FASTEST_M_S: f32 = 35.0;
/// Notes closer together than this add nothing to a line.
const SPACING_M: f32 = 0.5;
/// Shorter ways leave the vehicle recognizable.
const MOVED_M: f32 = 1.5;
/// Frames in which the finished lines reach the graphics card before the picture is taken.
const DEVELOP_FRAMES: u8 = 10;

struct Track {
    half: Vec2,
    points: Vec<(Vec3, Vec3)>,
    /// Where the vehicle is now, and the direction it faces.
    last: (Vec3, Vec3),
    length: f32,
    seen: bool,
}

#[derive(Resource, Default)]
struct LightTrails {
    tracks: Vec<Track>,
    since_s: f32,
    open: bool,
    lines: Option<Entity>,
    material: Option<Handle<StandardMaterial>>,
}

pub struct LightTrailsPlugin;

impl Plugin for LightTrailsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<LightTrails>().add_systems(PostUpdate, expose.before(MarksDrawn).before(ActorsWritten));
    }
}

/// Continues the lines with the vehicles of this frame: footprint, position and direction.
fn note(tracks: &mut Vec<Track>, reach: f32, vehicles: impl Iterator<Item = (Vec2, Vec3, Vec3)>) {
    tracks.iter_mut().for_each(|t| t.seen = false);
    for (half, at, ahead) in vehicles {
        let known = tracks.iter_mut().filter(|t| !t.seen && t.half == half).map(|t| (t.last.0.distance(at), t)).filter(|(d, _)| *d < reach).min_by(|a, b| a.0.total_cmp(&b.0));
        let Some((d, t)) = known else {
            tracks.push(Track { half, points: vec![(at, ahead)], last: (at, ahead), length: 0.0, seen: true });
            continue;
        };
        t.seen = true;
        t.length += d;
        t.last = (at, ahead);
        if t.points.last().is_none_or(|p| p.0.distance(at) > SPACING_M) {
            t.points.push((at, ahead));
        }
    }
}

/// Soft ribbon that faces `eye`; colors per point.
fn ribbon(m: &mut MeshBuf, line: &[(Vec3, [f32; 3])], eye: Vec3) {
    let base = m.pos.len() as u32;
    for (i, (p, c)) in line.iter().enumerate() {
        let along = line[(i + 1).min(line.len() - 1)].0 - line[i.saturating_sub(1)].0;
        let sight = eye - *p;
        // Far lines stay at least about a pixel wide.
        let half = 0.045 + sight.length() * 0.0009;
        let side = along.cross(sight).normalize_or(Vec3::Y) * half;
        let [r, g, b] = *c;
        m.vertex(*p - side, Vec3::Y, [0.0; 2], [r, g, b, 0.0]);
        m.vertex(*p, Vec3::Y, [0.0; 2], [r, g, b, 1.0]);
        m.vertex(*p + side, Vec3::Y, [0.0; 2], [r, g, b, 0.0]);
    }
    for i in 0..line.len().saturating_sub(1) as u32 {
        let a = base + i * 3;
        for k in [a, a + 1] {
            m.idx.extend_from_slice(&[k, k + 1, k + 4, k, k + 4, k + 3]);
        }
    }
}

fn develop(tracks: &[Track], eye: Vec3, strength: f32) -> MeshBuf {
    let mut m = MeshBuf::default();
    for t in tracks.iter().filter(|t| t.length > MOVED_M) {
        let mut points = t.points.clone();
        points.push(t.last);
        let wide = t.half.x > 0.6;
        for front in [true, false] {
            for side in if wide { &[-0.78f32, 0.78][..] } else { &[0.0][..] } {
                let line: Vec<_> = points
                    .iter()
                    .map(|(p, ahead)| {
                        let way = if front { *ahead } else { -*ahead };
                        let at = *p + way * t.half.y + ahead.cross(Vec3::Y) * (side * t.half.x) + Vec3::Y * if wide { 0.68 } else { 0.8 };
                        // Lamps shine to one side only.
                        let seen = ((way.dot((eye - at).normalize_or(Vec3::Y)) + 0.35) / 0.9).clamp(0.05, 1.0);
                        let k = strength * seen;
                        (at, if front { [2.6 * k, 2.2 * k, 1.6 * k] } else { [2.4 * k, 0.10 * k, 0.05 * k] })
                    })
                    .collect();
                ribbon(&mut m, &line, eye);
            }
        }
    }
    m
}

#[allow(clippy::too_many_arguments)]
fn expose(
    mut commands: Commands,
    time: Res<Time>,
    atmo: Res<Atmosphere>,
    mut photo: ResMut<PhotoModeState>,
    mut ctrl: ResMut<VehicleControlState>,
    mut trails: ResMut<LightTrails>,
    mut actors: ResMut<Actors>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut shifted: MessageReader<OriginShifted>,
    player: Query<&Transform, With<PlayerExplorer>>,
) {
    let moved = shifted.read().count() > 0;
    let trails = &mut *trails;
    let opens = photo.open_s.is_some() && !trails.open;
    if !photo.active || moved || opens {
        if let Some(e) = trails.lines.take() {
            commands.entity(e).despawn();
        }
        trails.tracks.clear();
        trails.open = false;
        if moved && photo.open_s.take().is_some() {
            ctrl.time_scale = 0.0;
        }
    }
    let Some(eye) = player.iter().next().map(|t| t.translation) else { return };
    let Some(left) = photo.open_s else {
        if trails.lines.is_some() {
            // What moved is not in the picture any more, only its light.
            for (_, at) in &mut actors.frame {
                if trails.tracks.iter().any(|t| t.length > MOVED_M && t.last.0.distance_squared(at.translation) < 0.4) {
                    at.translation.y -= 500.0;
                }
            }
        }
        return;
    };
    if opens {
        (trails.open, trails.since_s) = (true, SAMPLE_S);
    }
    let dt = time.delta_secs();
    let left = left - dt;
    trails.since_s += dt;
    if trails.since_s >= SAMPLE_S || left <= 0.0 {
        let reach = REACH_M.max(FASTEST_M_S * trails.since_s.min(0.1));
        trails.since_s = 0.0;
        let vehicles = actors.frame.iter().filter(|(_, at)| at.translation.distance(eye) < RANGE_M);
        note(&mut trails.tracks, reach, vehicles.filter_map(|(m, at)| Some((footprint(*m).filter(|f| f.beam.is_some())?.half, at.translation, at.forward().as_vec3()))));
    }
    let photo = photo.bypass_change_detection();
    if left > 0.0 {
        photo.open_s = Some(left);
        return;
    }
    photo.open_s = None;
    photo.shoot_in = Some(DEVELOP_FRAMES);
    ctrl.time_scale = 0.0;
    trails.open = false;
    let lines = develop(&trails.tracks, eye, 0.12 + 0.88 * atmo.night);
    if lines.is_empty() {
        return;
    }
    let material = trails.material.get_or_insert_with(|| materials.add(StandardMaterial { unlit: true, alpha_mode: AlphaMode::Add, cull_mode: None, fog_enabled: false, ..default() }));
    trails.lines = Some(commands.spawn((Mesh3d(meshes.add(lines.build())), MeshMaterial3d(material.clone()), Transform::default(), NotShadowCaster)).id());
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAR: Vec2 = Vec2::new(0.9, 2.3);

    #[test]
    fn vehicles_are_followed_even_when_the_list_changes_its_order() {
        let mut tracks = Vec::new();
        for k in 0..60 {
            let x = k as f32 * 0.8;
            let mut cars = vec![(CAR, Vec3::new(x, 0.0, 0.0), Vec3::X), (CAR, Vec3::new(-x, 0.0, 3.2), Vec3::NEG_X), (CAR, Vec3::new(5.0, 0.0, 9.0), Vec3::X)];
            if k % 2 == 1 {
                cars.reverse();
            }
            note(&mut tracks, REACH_M, cars.into_iter());
        }
        assert_eq!(tracks.len(), 3);
        let mut ways: Vec<f32> = tracks.iter().map(|t| t.length).collect();
        ways.sort_by(f32::total_cmp);
        assert!(ways[0] == 0.0 && (ways[1] - 47.2).abs() < 0.01 && (ways[2] - 47.2).abs() < 0.01, "{ways:?}");
    }

    #[test]
    fn moving_cars_leave_four_lines_and_parked_ones_none() {
        let mut tracks = Vec::new();
        for k in 0..20 {
            note(&mut tracks, REACH_M, [(CAR, Vec3::new(k as f32, 0.0, 0.0), Vec3::X), (CAR, Vec3::new(0.0, 0.0, 20.0), Vec3::X)].into_iter());
        }
        let eye = Vec3::new(40.0, 1.6, 6.0);
        let m = develop(&tracks, eye, 1.0);
        // Twenty places and the end, three vertices across.
        assert_eq!(m.pos.len(), 4 * 21 * 3);
        assert!(m.idx.iter().all(|i| (*i as usize) < m.pos.len()) && m.pos.iter().flatten().all(|v| v.is_finite()));
        // The car comes closer: its white lamps outshine the red ones.
        let light = |red: bool| m.col.iter().filter(|c| (c[1] < c[0] * 0.2) == red).map(|c| c[0]).fold(0.0, f32::max);
        assert!(light(false) > 4.0 * light(true), "{} {}", light(false), light(true));
    }
}
