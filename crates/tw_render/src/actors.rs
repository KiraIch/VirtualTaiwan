//! Pooled moving actors: vehicles, pedestrians, buses and trains.
//!
//! Systems push instances into [`Actors`] every frame; one system writes them to a pool of entities
//! that share a small set of meshes and two materials, so the renderer batches them.

use bevy::light::NotShadowCaster;
use bevy::mesh::MeshTag;
use bevy::prelude::*;
use tw_core::birds::BirdKind;
use tw_core::map_chunk::RailKind;
use tw_core::traffic_ai::{vehicle_length, vehicle_width, VehicleKind};

use crate::external::{ExternalModels, AVATAR};
use crate::mesh_kit::{rgb, MeshBuf};
use crate::props::{self, Model, PERSON_LOOKS, VEHICLE_VARIANTS, WALK_POSES};
use crate::scenery::Cabin;
use crate::world_stream::{PlayerExplorer, SharedVisualPalette};

const VEHICLES: [VehicleKind; 6] = [
    VehicleKind::Scooter125cc,
    VehicleKind::SedanTaxi,
    VehicleKind::CityBus,
    VehicleKind::YouBike,
    VehicleKind::PrivateCar,
    VehicleKind::Truck,
];
const TRAINS: [RailKind; 5] = [RailKind::HighSpeed, RailKind::Mainline, RailKind::Metro, RailKind::LightRail, RailKind::Narrow];
const PEOPLE_BASE: usize = VEHICLES.len() * VEHICLE_VARIANTS;
const TRAIN_BASE: usize = PEOPLE_BASE + PERSON_LOOKS * WALK_POSES * 2;
/// Blinking hazard lights of a stopped car.
pub const HAZARD_LIGHTS: usize = TRAIN_BASE + TRAINS.len() * 3;
const RAIN_BASE: usize = HAZARD_LIGHTS + 1;
/// The vehicles again with their stop lamps lit: first all kinds, then the rainy scooters.
const BRAKE_BASE: usize = RAIN_BASE + VEHICLE_VARIANTS;
const TURN_BASE: usize = BRAKE_BASE + PEOPLE_BASE + VEHICLE_VARIANTS;
const BIRD_BASE: usize = TURN_BASE + VEHICLES.len() * 2;
const BIRDS: [BirdKind; 3] = [BirdKind::Gull, BirdKind::Egret, BirdKind::Pigeon];
const SITTING_BASE: usize = BIRD_BASE + BIRDS.len() * (props::WING_POSES + 1);
/// Insides of a bus and of every kind of train.
const CABIN_BASE: usize = SITTING_BASE + PERSON_LOOKS;
/// Barrier of a level crossing and its two lamps.
pub const GATE_ARM: usize = CABIN_BASE + 1 + TRAINS.len();
pub const GATE_LAMPS: usize = GATE_ARM + 1;
/// Charred and dented wrecks of exploded vehicles.
const WRECK_BASE: usize = GATE_LAMPS + 2;
const MODELS: usize = WRECK_BASE + VEHICLES.len();

/// Vehicles and people drop their shadows beyond the first distance and get them back within the second.
const SHADOW_RANGE_M: [f32; 2] = [64.0, 56.0];

/// Trains are long enough for their shadow to matter at any distance; cabins are inside of what casts one.
fn casts_shadow(model: usize, distance: f32, casting: bool) -> bool {
    if (CABIN_BASE..GATE_ARM).contains(&model) {
        return false;
    }
    (TRAIN_BASE..HAZARD_LIGHTS).contains(&model) || distance < SHADOW_RANGE_M[usize::from(!casting)]
}

pub fn vehicle_model(kind: VehicleKind, variant: usize) -> usize {
    let k = VEHICLES.iter().position(|v| *v == kind).unwrap_or(0);
    k * VEHICLE_VARIANTS + variant % VEHICLE_VARIANTS
}

/// Charred, dented wreck model for an exploded vehicle.
pub fn wreck_model(kind: VehicleKind) -> usize {
    let k = VEHICLES.iter().position(|v| *v == kind).unwrap_or(0);
    WRECK_BASE + k
}

/// The same scooters with their riders in rain capes.
pub fn rainy_scooter_model(variant: usize) -> usize {
    RAIN_BASE + variant % VEHICLE_VARIANTS
}

/// The same vehicle with its stop lamps lit.
pub fn braking(model: usize) -> usize {
    match model {
        m if m < PEOPLE_BASE => BRAKE_BASE + m,
        m if (RAIN_BASE..BRAKE_BASE).contains(&m) => BRAKE_BASE + PEOPLE_BASE + m - RAIN_BASE,
        m => m,
    }
}

/// Lit turn signals, drawn over the vehicle.
pub fn turn_model(kind: VehicleKind, right: bool) -> usize {
    TURN_BASE + VEHICLES.iter().position(|v| *v == kind).unwrap_or(0) * 2 + usize::from(right)
}

/// Bird with folded wings, or in one phase (0..1) of the wing beat.
pub fn bird_model(kind: BirdKind, wing: Option<f32>) -> usize {
    let k = BIRDS.iter().position(|b| *b == kind).unwrap_or(0);
    let pose = wing.map_or(props::WING_POSES, |w| (w * props::WING_POSES as f32) as usize % props::WING_POSES);
    BIRD_BASE + k * (props::WING_POSES + 1) + pose
}

/// Pool of light in front of a vehicle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Beam {
    pub half_width: f32,
    pub reach: f32,
    pub strength: f32,
}

/// What a model leaves on the ground below it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Footprint {
    /// Half width and half length.
    pub half: Vec2,
    /// Darkness of the contact shadow.
    pub density: f32,
    pub beam: Option<Beam>,
}

pub fn footprint(model: usize) -> Option<Footprint> {
    let vehicle = match model {
        m if m < PEOPLE_BASE => VEHICLES[m / VEHICLE_VARIANTS],
        m if (PEOPLE_BASE..TRAIN_BASE).contains(&m) || m >= MODELS => return Some(Footprint { half: Vec2::new(0.27, 0.27), density: 0.42, beam: None }),
        m if (RAIN_BASE..BRAKE_BASE).contains(&m) || (BRAKE_BASE + PEOPLE_BASE..TURN_BASE).contains(&m) => VehicleKind::Scooter125cc,
        m if (BRAKE_BASE..BRAKE_BASE + PEOPLE_BASE).contains(&m) => VEHICLES[(m - BRAKE_BASE) / VEHICLE_VARIANTS],
        _ => return None,
    };
    let beam = |half_width, reach, strength| Some(Beam { half_width, reach, strength });
    Some(Footprint {
        half: Vec2::new(vehicle_width(vehicle) as f32, vehicle_length(vehicle) as f32) * 0.5,
        density: if matches!(vehicle, VehicleKind::Scooter125cc | VehicleKind::YouBike) { 0.45 } else { 0.62 },
        beam: match vehicle {
            VehicleKind::Scooter125cc => beam(1.7, 9.0, 0.10),
            VehicleKind::YouBike => beam(0.9, 4.0, 0.05),
            VehicleKind::SedanTaxi | VehicleKind::PrivateCar => beam(2.9, 14.0, 0.15),
            VehicleKind::Truck | VehicleKind::CityBus => beam(3.2, 13.0, 0.15),
        },
    })
}

/// Variant whose LED board shows the route; named lines get the empty board.
pub fn bus_variant(route_name: &str) -> usize {
    let number = route_name.parse().unwrap_or(0);
    props::BUS_ROUTES.iter().position(|r| *r == number).unwrap_or(4)
}

pub fn person_model(look: usize, pose: usize, umbrella: bool) -> usize {
    PEOPLE_BASE + ((look % PERSON_LOOKS) * WALK_POSES + pose % WALK_POSES) * 2 + usize::from(umbrella)
}

/// Somebody on a bench.
pub fn sitting_model(look: usize) -> usize {
    SITTING_BASE + look % PERSON_LOOKS
}

/// What passengers see around them; `None` is a bus.
pub fn cabin_model(kind: Option<RailKind>) -> usize {
    CABIN_BASE + kind.and_then(|k| TRAINS.iter().position(|v| *v == k)).map_or(0, |k| k + 1)
}

/// State of the wheels for `motion.wesl`: distance rolled, and steering angle (positive to the left).
pub fn wheel_tag(rolled_m: f64, steer_rad: f32) -> u32 {
    let cm = (rolled_m * 100.0).rem_euclid(65_536.0) as u32 & 0xffff;
    let steer = (steer_rad / 0.005).round().clamp(-127.0, 127.0) as i8;
    cm | u32::from(steer.cast_unsigned()) << 16
}

/// `end`: 0 middle car, 1 leading cab, 2 trailing cab.
pub fn train_model(kind: RailKind, end: usize) -> usize {
    let k = TRAINS.iter().position(|v| *v == kind).unwrap_or(0);
    TRAIN_BASE + k * 3 + end.min(2)
}

#[derive(Resource, Default)]
pub struct Actors {
    models: Vec<(Handle<Mesh>, Option<Handle<Mesh>>)>,
    /// External body of the player.
    pub avatar: Option<usize>,
    /// Instances of the current frame.
    pub frame: Vec<(usize, Transform)>,
    /// Wheel states of some instances: index into `frame` in ascending order, and [`wheel_tag`].
    wheels: Vec<(usize, u32)>,
    /// Body and lamps for shadow-casting near actors (within `SHADOW_RANGE_M`) and non-shadow far actors.
    near_pool: Vec<(Entity, Entity)>,
    far_pool: Vec<(Entity, Entity)>,
}

impl Actors {
    /// Vehicle whose wheels turn.
    pub fn push_rolling(&mut self, model: usize, at: Transform, tag: u32) {
        self.wheels.push((self.frame.len(), tag));
        self.frame.push((model, at));
    }
}

/// Hands the instances of the frame to the entities and empties the list.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct ActorsWritten;

#[derive(Component)]
struct ActorBody;
#[derive(Component)]
struct ActorGlow;

pub struct ActorsPlugin;

impl Plugin for ActorsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Actors>().add_systems(PostStartup, build_models).add_systems(Update, take_over_external.run_if(not(resource_exists::<TakenOver>)))
            .add_systems(PostUpdate, write_pool.in_set(ActorsWritten).before(TransformSystems::Propagate));
    }
}

/// External models have been considered.
#[derive(Resource)]
struct TakenOver;

/// Files replace the bodies of buses and taxis, lamps stay where drivers expect them. Scooters and bicycles keep
/// their models, because riders belong to them.
fn take_over_external(mut commands: Commands, external: Res<ExternalModels>, mut actors: ResMut<Actors>, mut meshes: ResMut<Assets<Mesh>>) {
    if !external.settled || actors.models.is_empty() {
        return;
    }
    commands.insert_resource(TakenOver);
    for (kind, id) in [(VehicleKind::CityBus, "tw_city_bus"), (VehicleKind::SedanTaxi, "tw_sedan_taxi")] {
        let Some(m) = external.table.get(id) else { continue };
        let mut body = m.body.clone();
        body.append(&m.glow, Vec3::ZERO, 0.0, 1.0, [1.0; 3]);
        body.ground_occlusion(0.6, 0.55);
        let body = meshes.add(body.build());
        for v in 0..VEHICLE_VARIANTS {
            let i = vehicle_model(kind, v);
            for i in [i, braking(i)] {
                actors.models[i].0 = body.clone();
            }
        }
    }
    if let Some(m) = external.table.get(AVATAR) {
        actors.avatar = Some(actors.models.len());
        let glow = (!m.glow.is_empty()).then(|| meshes.add(m.glow.clone().build()));
        // Without a body there is nothing to hang the glowing parts on.
        let body = if m.body.is_empty() { &m.glow } else { &m.body }.clone().build();
        let body = meshes.add(body);
        actors.models.push((body, glow));
    }
}

fn build_models(mut actors: ResMut<Actors>, mut meshes: ResMut<Assets<Mesh>>) {
    let mut models: Vec<Model> = Vec::with_capacity(MODELS);
    for k in VEHICLES {
        models.extend((0..VEHICLE_VARIANTS).map(|v| props::vehicle(k, v)));
    }
    for look in 0..PERSON_LOOKS {
        for pose in 0..WALK_POSES {
            models.extend([false, true].map(|u| props::person(look, pose, u)));
        }
    }
    for k in TRAINS {
        models.extend((0..3).map(|e| props::train_car(k, e)));
    }
    let mut glow = MeshBuf::default();
    for (x, z) in [(-0.75, -2.2), (0.75, -2.2), (-0.75, 2.2), (0.75, 2.2)] {
        glow.block(Vec3::new(x, 0.62, z), Vec3::new(0.24, 0.12, 0.1), 0.0, 1.0, rgb([255, 150, 20]));
    }
    // Lamps only; the body is a speck inside the car because meshes must not be empty.
    let mut body = MeshBuf::default();
    body.block(Vec3::Y * 0.5, Vec3::splat(0.01), 0.0, 1.0, rgb([20, 20, 20]));
    let speck = body.clone();
    models.push(Model { body, glow });
    models.extend((0..VEHICLE_VARIANTS).map(props::rainy_scooter));
    let vehicles = || (0..PEOPLE_BASE).chain(RAIN_BASE..BRAKE_BASE);
    let stops: Vec<MeshBuf> = vehicles().map(|i| props::braking_glow(&models[i].glow)).collect();
    let turns: Vec<MeshBuf> = (0..VEHICLES.len()).flat_map(|k| [-1.0, 1.0].map(|side| props::turn_signals(&models[k * VEHICLE_VARIANTS].glow, side))).collect();
    let shaded = |mut m: Model, height: f32, k: f32| {
        m.body.ground_occlusion(height, k);
        m
    };
    actors.models = models
        .into_iter()
        .enumerate()
        .map(|(i, m)| if (TRAIN_BASE..RAIN_BASE).contains(&i) { m } else { shaded(m, 0.6, 0.55) })
        .map(|m| (meshes.add(m.body.build()), (!m.glow.is_empty()).then(|| meshes.add(m.glow.build()))))
        .collect();
    let mut lamps = |m: MeshBuf| (!m.is_empty()).then(|| meshes.add(m.build()));
    for (i, glow) in vehicles().zip(stops) {
        let body = actors.models[i].0.clone();
        actors.models.push((body, lamps(glow)));
    }
    let turns: Vec<_> = turns.into_iter().map(&mut lamps).collect();
    let speck = meshes.add(speck.build());
    actors.models.extend(turns.into_iter().map(|t| (speck.clone(), t)));
    for k in BIRDS {
        actors.models.extend((0..props::WING_POSES).map(Some).chain([None]).map(|pose| (meshes.add(props::bird(k, pose).build()), None)));
    }
    let mut add = |m: Model| (meshes.add(m.body.build()), (!m.glow.is_empty()).then(|| meshes.add(m.glow.build())));
    actors.models.extend((0..PERSON_LOOKS).map(|l| add(props::sitting_person(l))));
    actors.models.push(add(Cabin::bus().model()));
    actors.models.extend(TRAINS.map(|k| add(Cabin::rail(k).model())));
    actors.models.push(add(Model { body: props::gate_arm(), glow: MeshBuf::default() }));
    for x in [-0.34, 0.34] {
        let mut glow = MeshBuf::default();
        glow.block(Vec3::new(x, 2.14, -0.18), Vec3::new(0.22, 0.22, 0.03), 0.0, 1.0, [1.0, 0.03, 0.02, 1.0]);
        let mut body = MeshBuf::default();
        body.block(Vec3::new(x, 2.2, -0.12), Vec3::splat(0.01), 0.0, 1.0, rgb([20, 20, 20]));
        actors.models.push(add(Model { body, glow }));
    }
    // Charred and dented wrecks for each vehicle category.
    for k in VEHICLES {
        let mut m = props::vehicle(k, 0);
        for (p, c) in m.body.pos.iter_mut().zip(m.body.col.iter_mut()) {
            if p[1] > 0.9 {
                p[1] *= 0.86;
                p[0] *= 0.94;
            }
            c[0] *= 0.16;
            c[1] *= 0.14;
            c[2] *= 0.14;
        }
        m.body.ground_occlusion(0.5, 0.6);
        actors.models.push((meshes.add(m.body.build()), None));
    }
}

type BodyQuery<'w, 's> = Query<'w, 's, (&'static mut Transform, &'static mut Visibility, &'static mut Mesh3d, &'static mut MeshTag), (With<ActorBody>, Without<ActorGlow>, Without<PlayerExplorer>)>;
type GlowQuery<'w, 's> = Query<'w, 's, (&'static mut Visibility, &'static mut Mesh3d), With<ActorGlow>>;

fn write_pool(mut commands: Commands, mut actors: ResMut<Actors>, palette: Res<SharedVisualPalette>, player: Query<&Transform, With<PlayerExplorer>>, mut bodies: BodyQuery, mut glows: GlowQuery) {
    let actors = &mut *actors;
    let eye = player.iter().next().map_or(Vec3::ZERO, |t| t.translation);
    let mut wheels = actors.wheels.iter().peekable();
    let mut near_items: Vec<(usize, Transform, u32)> = Vec::new();
    let mut far_items: Vec<(usize, Transform, u32)> = Vec::new();
    for (i, &(model, at)) in actors.frame.iter().enumerate() {
        let tag = wheels.next_if(|w| w.0 == i).map_or(0, |w| w.1);
        if casts_shadow(model, at.translation.distance(eye), false) {
            near_items.push((model, at, tag));
        } else {
            far_items.push((model, at, tag));
        }
    }

    let spawn_slot = |commands: &mut Commands, cast_shadow: bool| {
        let mesh = actors.models[0].0.clone();
        let glow = commands
            .spawn((Mesh3d(mesh.clone()), MeshMaterial3d(palette.glow_mat.clone()), Transform::default(), Visibility::Hidden, NotShadowCaster, ActorGlow))
            .id();
        let body = if cast_shadow {
            commands
                .spawn((Mesh3d(mesh), MeshMaterial3d(palette.props_mat.clone()), Transform::default(), Visibility::Hidden, MeshTag::new(0), ActorBody))
                .add_child(glow)
                .id()
        } else {
            commands
                .spawn((Mesh3d(mesh), MeshMaterial3d(palette.props_mat.clone()), Transform::default(), Visibility::Hidden, MeshTag::new(0), NotShadowCaster, ActorBody))
                .add_child(glow)
                .id()
        };
        (body, glow)
    };

    while actors.near_pool.len() < near_items.len() {
        actors.near_pool.push(spawn_slot(&mut commands, true));
    }
    while actors.far_pool.len() < far_items.len() {
        actors.far_pool.push(spawn_slot(&mut commands, false));
    }

    let mut apply_pool = |pool: &[(Entity, Entity)], items: &[(usize, Transform, u32)]| {
        for (i, &(body, glow)) in pool.iter().enumerate() {
            let Ok((mut tf, mut vis, mut mesh, mut wheel)) = bodies.get_mut(body) else { continue };
            let Some(&(model, at, tag)) = items.get(i) else {
                vis.set_if_neq(Visibility::Hidden);
                continue;
            };
            vis.set_if_neq(Visibility::Visible);
            *tf = at;
            wheel.set_if_neq(MeshTag::new(tag));
            let (m, g) = &actors.models[model];
            if mesh.0 != *m {
                mesh.0 = m.clone();
            }
            if let Ok((mut gv, mut gm)) = glows.get_mut(glow) {
                gv.set_if_neq(if g.is_some() { Visibility::Inherited } else { Visibility::Hidden });
                if let Some(g) = g {
                    if gm.0 != *g {
                        gm.0 = g.clone();
                    }
                }
            }
        }
    };
    apply_pool(&actors.near_pool, &near_items);
    apply_pool(&actors.far_pool, &far_items);
    actors.frame.clear();
    actors.wheels.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_near_road_users_and_trains_cast_shadows() {
        let car = vehicle_model(VehicleKind::PrivateCar, 0);
        assert!(casts_shadow(car, 20.0, false) && !casts_shadow(car, 90.0, true));
        // In between nothing changes, so a car at the limit does not flicker.
        assert!(casts_shadow(car, 60.0, true) && !casts_shadow(car, 60.0, false));
        assert!(!casts_shadow(person_model(1, 0, false), 90.0, true));
        assert!(casts_shadow(train_model(RailKind::Metro, 1), 200.0, false));
    }

    #[test]
    fn model_indices_do_not_collide() {
        let mut seen = std::collections::HashSet::new();
        for k in VEHICLES {
            assert!((0..VEHICLE_VARIANTS).all(|v| seen.insert(vehicle_model(k, v))));
        }
        for look in 0..PERSON_LOOKS {
            for pose in 0..WALK_POSES {
                assert!(seen.insert(person_model(look, pose, false)) && seen.insert(person_model(look, pose, true)));
            }
        }
        for k in TRAINS {
            assert!((0..3).all(|e| seen.insert(train_model(k, e))));
        }
        assert!(seen.insert(HAZARD_LIGHTS));
        assert!((0..VEHICLE_VARIANTS).all(|v| seen.insert(rainy_scooter_model(v))));
        for k in VEHICLES {
            assert!((0..VEHICLE_VARIANTS).all(|v| seen.insert(braking(vehicle_model(k, v)))));
            assert!(seen.insert(turn_model(k, false)) && seen.insert(turn_model(k, true)));
        }
        assert!((0..VEHICLE_VARIANTS).all(|v| seen.insert(braking(rainy_scooter_model(v)))));
        assert_eq!(braking(HAZARD_LIGHTS), HAZARD_LIGHTS);
        for k in BIRDS {
            assert!((0..props::WING_POSES).all(|w| seen.insert(bird_model(k, Some((w as f32 + 0.5) / props::WING_POSES as f32)))) && seen.insert(bird_model(k, None)));
        }
        assert!((0..PERSON_LOOKS).all(|l| seen.insert(sitting_model(l))));
        assert!([None].into_iter().chain(TRAINS.map(Some)).all(|k| seen.insert(cabin_model(k))));
        assert!([GATE_ARM, GATE_LAMPS, GATE_LAMPS + 1].into_iter().all(|m| seen.insert(m)));
        assert!(VEHICLES.into_iter().all(|k| seen.insert(wreck_model(k))));
        assert_eq!(seen.len(), MODELS);
        assert_eq!(seen.iter().max(), Some(&(MODELS - 1)));
    }

    #[test]
    fn wheel_tags_hold_distance_and_steering() {
        assert_eq!(wheel_tag(0.0, 0.0), 0);
        assert_eq!(wheel_tag(12.34, 0.05), 1234 | 10 << 16);
        assert_eq!(wheel_tag(655.36, -0.005), 0xff << 16);
        assert!(!casts_shadow(cabin_model(None), 0.0, true));
    }

    #[test]
    fn every_motor_vehicle_has_stop_lamps_and_turn_signals() {
        for k in VEHICLES.into_iter().filter(|k| *k != VehicleKind::YouBike) {
            for v in 0..VEHICLE_VARIANTS {
                let glow = props::vehicle(k, v).glow;
                assert!(props::braking_glow(&glow).triangles() > glow.triangles(), "{k:?} {v}");
                let left = props::turn_signals(&glow, -1.0);
                assert!(!left.is_empty() && left.pos.iter().all(|p| p[0] < 0.2), "{k:?} {v}");
            }
        }
    }

    #[test]
    fn road_users_leave_a_footprint_in_every_variant() {
        for k in VEHICLES {
            let m = vehicle_model(k, 3);
            let f = footprint(m).unwrap();
            assert!(f.half.y >= f.half.x && f.beam.is_some());
            assert_eq!(footprint(braking(m)), Some(f));
        }
        let scooter = footprint(vehicle_model(VehicleKind::Scooter125cc, 0));
        assert!(footprint(rainy_scooter_model(2)) == scooter && footprint(braking(rainy_scooter_model(2))) == scooter);
        assert!(footprint(person_model(2, 3, true)).unwrap().beam.is_none());
        for m in [train_model(RailKind::Metro, 1), HAZARD_LIGHTS, turn_model(VehicleKind::CityBus, true), bird_model(BirdKind::Gull, None)] {
            assert_eq!(footprint(m), None);
        }
    }

    #[test]
    fn buses_show_their_route_number() {
        assert_eq!(props::BUS_ROUTES[bus_variant("251")], 251);
        assert_eq!(props::BUS_ROUTES[bus_variant("和平幹線")], 0);
    }
}
