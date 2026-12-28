//! Soft marks on the road below moving things: contact shadows of vehicles and people, and the pools of light in
//! front of headlights. All of them are instances of one square, moved around by a pool of entities; a tag tells the
//! shader kind and strength, so they share a single draw call. No light source.

use bevy::light::NotShadowCaster;
use bevy::mesh::MeshTag;
use bevy::prelude::*;

use crate::actors::{footprint, Actors, ActorsWritten};
use crate::mesh_kit::MeshBuf;
use crate::shaders::MarkMaterial;
use crate::sky::Atmosphere;
use crate::textures::image_with_mips;
use crate::vehicle_ctrl::VehicleControlState;
use crate::weather::rain_strength;
use crate::world_stream::PlayerExplorer;

const SHADOW_RANGE_M: f32 = 130.0;
const BEAM_RANGE_M: f32 = 240.0;
const TEXTURE: [u32; 2] = [128, 64];
/// Strengths a mark comes in, up to the darkest shadow and the brightest beam.
const STEPS: usize = 16;
const SHADOW_MAX: f32 = 0.62;
const BEAM_MAX: f32 = 0.15;

/// Reads the actors of the frame and lays the marks below them.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct MarksDrawn;

/// Entity of the pool.
#[derive(Component)]
struct Mark;

#[derive(Resource)]
struct MarkAssets {
    square: Handle<Mesh>,
    material: Handle<MarkMaterial>,
}

pub struct GroundMarksPlugin;

impl Plugin for GroundMarksPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn).add_systems(PostUpdate, draw.in_set(MarksDrawn).before(ActorsWritten));
    }
}

/// Left half: blob with a soft edge. Right half: fan of light that starts at the bottom.
fn texture() -> Image {
    let [w, h] = TEXTURE;
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    let smooth = |t: f32| {
        let t = t.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    for y in 0..h {
        for x in 0..w {
            let half = w / 2;
            let u = ((x % half) as f32 + 0.5) / half as f32 * 2.0 - 1.0;
            let v = (y as f32 + 0.5) / h as f32;
            let k = if x < half {
                let t = v * 2.0 - 1.0;
                // Between an ellipse and a rounded box.
                smooth((1.0 - (u.abs().powi(3) + t.abs().powi(3)).cbrt()) * 1.7)
            } else {
                let ahead = 1.0 - v;
                let wide = u / (0.22 + 0.62 * ahead);
                (-2.6 * wide * wide).exp() * smooth(ahead * 7.0) * smooth((1.0 - ahead) * 1.15) * smooth((1.0 - u.abs()) * 5.0)
            };
            px.extend_from_slice(&[(k * 255.0) as u8; 4]);
        }
    }
    image_with_mips(px, w, h, false, false)
}

fn spawn(mut commands: Commands, mut meshes: ResMut<Assets<Mesh>>, mut materials: ResMut<Assets<MarkMaterial>>, mut images: ResMut<Assets<Image>>) {
    let material = materials.add(MarkMaterial {
        shapes: images.add(texture()),
        shadow: Vec4::new(0.0, 0.0, 0.0, SHADOW_MAX),
        beam: Vec4::new(1.0, 0.90, 0.70, 0.0) * BEAM_MAX,
        steps: Vec4::splat(STEPS as f32),
    });
    commands.insert_resource(MarkAssets { square: meshes.add(square().build()), material });
}

/// Square of one meter on the ground around the origin with the left half of the texture; beams move on by half of it.
fn square() -> MeshBuf {
    let mut m = MeshBuf::default();
    let u = [0.005, 0.495];
    for (x, z, uv) in [(-0.5, 0.5, [u[0], 1.0]), (0.5, 0.5, [u[1], 1.0]), (0.5, -0.5, [u[1], 0.0]), (-0.5, -0.5, [u[0], 0.0])] {
        m.vertex(Vec3::new(x, 0.0, z), Vec3::Y, uv, [1.0; 4]);
    }
    m.idx.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    m
}

/// Stretches the unit quad over the rectangle `x`, `z` on the ground plane of `at`.
fn place(at: &Transform, x: [f32; 2], z: [f32; 2], lift: f32) -> Transform {
    let middle = Vec3::new((x[0] + x[1]) * 0.5, 0.0, (z[0] + z[1]) * 0.5);
    Transform { translation: at.translation + at.rotation * middle + Vec3::Y * lift, rotation: at.rotation, scale: Vec3::new(x[1] - x[0], 1.0, z[1] - z[0]) }
}

/// Step closest to `strength`, from 0; `None` if too faint to be drawn.
fn step(strength: f32, max: f32) -> Option<usize> {
    let k = (strength / max * STEPS as f32).round() as usize;
    k.min(STEPS).checked_sub(1)
}

/// What `marks.wesl` has to know about a mark.
fn tag(beam: bool, step: usize) -> MeshTag {
    MeshTag::new((step as u32 + 1) | u32::from(beam) << 8)
}

#[allow(clippy::too_many_arguments)]
fn draw(
    mut commands: Commands,
    actors: Res<Actors>,
    atmo: Res<Atmosphere>,
    ctrl: Res<VehicleControlState>,
    debug: Res<tw_debug::DebugOverlayState>,
    assets: Res<MarkAssets>,
    player: Query<&Transform, (With<PlayerExplorer>, Without<Mark>)>,
    mut marks: Query<(&mut Transform, &mut Visibility, &mut MeshTag), With<Mark>>,
    mut pool: Local<Vec<Entity>>,
    mut wanted: Local<Vec<(MeshTag, Transform)>>,
) {
    let Some(eye) = player.iter().next().map(|t| t.translation) else { return };
    let rain = rain_strength(debug.weather_override.unwrap_or(ctrl.weather));
    let dark = atmo.night.max(0.35 * rain);
    wanted.clear();
    for (model, at) in &actors.frame {
        let d = at.translation.distance(eye);
        let Some(f) = footprint(*model).filter(|_| d < BEAM_RANGE_M) else { continue };
        let lift = 0.035 + d * 0.0012;
        if d < SHADOW_RANGE_M {
            // Real shadows end before the blobs do, and under clouds there are none.
            let alpha = f.density * if d > 58.0 { 1.0 } else { 0.72 + 0.28 * dark } * (1.0 - (d / SHADOW_RANGE_M).powi(4));
            let grow = f.half * Vec2::new(1.38, 1.14) + 0.06;
            if let Some(k) = step(alpha, SHADOW_MAX) {
                wanted.push((tag(false, k), place(at, [-grow.x, grow.x], [-grow.y, grow.y], lift)));
            }
        }
        if let Some(beam) = f.beam.filter(|_| dark > 0.2) {
            let strength = beam.strength * dark * (1.0 - (d / BEAM_RANGE_M).powi(3));
            let front = -f.half.y;
            if let Some(k) = step(strength, BEAM_MAX) {
                wanted.push((tag(true, k), place(at, [-beam.half_width, beam.half_width], [front - beam.reach, front + 0.3], lift + 0.01)));
            }
        }
    }
    for (i, e) in pool.iter().enumerate() {
        let Ok((mut tf, mut vis, mut kind)) = marks.get_mut(*e) else { continue };
        let Some(w) = wanted.get(i) else {
            vis.set_if_neq(Visibility::Hidden);
            continue;
        };
        vis.set_if_neq(Visibility::Inherited);
        kind.set_if_neq(w.0.clone());
        tf.set_if_neq(w.1);
    }
    let used = pool.len();
    for w in wanted.iter().skip(used) {
        pool.push(commands.spawn((Mesh3d(assets.square.clone()), MeshMaterial3d(assets.material.clone()), w.0.clone(), w.1, NotShadowCaster, Mark)).id());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_face_upwards_and_beams_lie_in_front() {
        let m = square();
        let at = place(&Transform::default(), [-1.0, 1.0], [-9.0, -2.0], 0.0);
        let p = |i: usize| at.transform_point(Vec3::from_array(m.pos[m.idx[i] as usize]));
        assert!((p(1) - p(0)).cross(p(2) - p(0)).y > 0.0);
        // The fan starts at the vehicle (-z is ahead) with the lower edge of the texture.
        assert!(m.pos.iter().zip(&m.uv).all(|(p, uv)| (at.transform_point(Vec3::from_array(*p)).z > -3.0) == (uv[1] == 1.0)));
    }

    #[test]
    fn strengths_are_rounded_to_steps_that_fit_into_the_tag() {
        assert_eq!(step(0.0, SHADOW_MAX), None);
        assert_eq!(step(SHADOW_MAX, SHADOW_MAX), Some(STEPS - 1));
        assert_eq!(step(2.0 * BEAM_MAX, BEAM_MAX), Some(STEPS - 1));
        assert_eq!(step(BEAM_MAX * 0.5, BEAM_MAX), Some(STEPS / 2 - 1));
        assert_eq!(tag(false, STEPS - 1), MeshTag::new(STEPS as u32));
        assert_eq!(tag(true, 0), MeshTag::new(256 + 1));
    }
}
