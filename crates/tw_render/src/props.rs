//! Low-poly prototypes for street furniture, vegetation, vehicles, trains, people and landmarks.
//! Models face -z (the direction of travel) and stand on y = 0.

use bevy::prelude::*;
use tw_core::landmarks::{Finish, Landmark, PartShape};
use tw_core::map_chunk::RailKind;
use tw_core::traffic_ai::VehicleKind;

use crate::mesh_kit::{rgb, shade, MeshBuf};

const DARK: [u8; 3] = [34, 36, 40];
const GLASS: [u8; 3] = [38, 50, 60];
const STEEL: [u8; 3] = [150, 154, 158];
const RUBBER: [u8; 3] = [22, 22, 24];

/// Colors of tail lamps and headlamps; other lamps never use them.
const TAIL_LAMP: [f32; 4] = [0.8, 0.03, 0.02, 1.0];
const HEAD_LAMP: [f32; 4] = [1.0, 0.96, 0.84, 1.0];

/// Lit geometry plus self-luminous geometry.
#[derive(Default, Clone, Debug)]
pub struct Model {
    pub body: MeshBuf,
    pub glow: MeshBuf,
}

/// Hexahedral slab between two x/z outlines; used for car bodies and cabins.
fn loft(m: &mut MeshBuf, y0: f32, a: [f32; 3], y1: f32, b: [f32; 3], col: [f32; 4], top: bool) {
    // [half width, front z, back z]
    let p = |o: [f32; 3], y: f32| {
        [
            Vec3::new(-o[0], y, o[2]),
            Vec3::new(o[0], y, o[2]),
            Vec3::new(o[0], y, o[1]),
            Vec3::new(-o[0], y, o[1]),
        ]
    };
    let (lo, hi) = (p(a, y0), p(b, y1));
    for i in 0..4 {
        let j = (i + 1) % 4;
        m.quad([lo[i], lo[j], hi[j], hi[i]], col);
    }
    if top {
        m.quad(hi, col);
    }
}

/// The vertices carry what `motion.wesl` needs to roll them; front wheels steer.
fn wheel(m: &mut MeshBuf, x: f32, z: f32, r: f32, w: f32, seg: usize) {
    let (c, spoke, gap) = (rgb(RUBBER), rgb([196, 200, 204]), rgb([92, 96, 100]));
    let first = m.pos.len();
    for i in 0..seg {
        let p = |k: usize, s: f32| {
            let a = k as f32 / seg as f32 * std::f32::consts::TAU;
            Vec3::new(x + s * w * 0.5, r + a.cos() * r, z + a.sin() * r)
        };
        m.quad([p(i, 1.0), p(i, -1.0), p(i + 1, -1.0), p(i + 1, 1.0)], c);
        for s in [-1.0f32, 1.0] {
            let mid = Vec3::new(x + s * w * 0.5, r, z);
            let (q, t) = (p(i, s), p(i + 1, s));
            let hub = if i % 2 == 0 { spoke } else { gap };
            if s > 0.0 {
                m.flat_tri(mid, q, t, hub);
            } else {
                m.flat_tri(mid, t, q, hub);
            }
        }
    }
    for i in first..m.pos.len() {
        m.uv[i] = [z, r];
        m.col[i][3] = x + if z < 0.0 { 14.0 } else { 4.0 };
    }
}

fn car(color: [u8; 3], taxi: bool) -> Model {
    let mut m = Model::default();
    let c = rgb(color);
    let b = &mut m.body;
    loft(b, 0.22, [0.86, -2.2, 2.2], 0.55, [0.91, -2.28, 2.26], c, false);
    loft(b, 0.55, [0.91, -2.28, 2.26], 0.78, [0.88, -2.16, 2.2], c, false);
    loft(b, 0.78, [0.88, -2.16, 2.2], 0.92, [0.84, -1.0, 1.95], c, true);
    loft(b, 0.90, [0.80, -1.12, 1.72], 1.34, [0.64, -0.36, 1.12], rgb(GLASS), false);
    loft(b, 1.34, [0.65, -0.38, 1.14], 1.44, [0.58, -0.2, 0.96], c, true);
    for s in [-1.0f32, 1.0] {
        // Pillars, mirrors, door seams.
        b.quad(
            if s > 0.0 {
                [Vec3::new(0.795, 0.92, 0.36), Vec3::new(0.795, 0.92, 0.26), Vec3::new(0.655, 1.34, 0.28), Vec3::new(0.655, 1.34, 0.38)]
            } else {
                [Vec3::new(-0.795, 0.92, 0.26), Vec3::new(-0.795, 0.92, 0.36), Vec3::new(-0.655, 1.34, 0.38), Vec3::new(-0.655, 1.34, 0.28)]
            },
            c,
        );
        b.block(Vec3::new(s * 0.98, 0.92, -0.82), Vec3::new(0.2, 0.13, 0.12), 0.0, 1.0, c);
        for z in [-1.36, 1.38] {
            wheel(b, s * 0.80, z, 0.32, 0.22, 10);
        }
        m.glow.block(Vec3::new(s * 0.62, 0.58, -2.24), Vec3::new(0.40, 0.14, 0.10), 0.0, 1.0, [1.0, 0.96, 0.84, 1.0]);
        m.glow.block(Vec3::new(s * 0.66, 0.64, 2.21), Vec3::new(0.32, 0.12, 0.10), 0.0, 1.0, [0.8, 0.03, 0.02, 1.0]);
    }
    b.block(Vec3::new(0.0, 0.36, 2.27), Vec3::new(0.5, 0.14, 0.03), 0.0, 1.0, rgb([235, 235, 235]));
    b.block(Vec3::new(0.0, 0.34, -2.28), Vec3::new(1.1, 0.18, 0.04), 0.0, 1.0, rgb(DARK));
    if taxi {
        m.glow.block(Vec3::new(0.0, 1.44, 0.3), Vec3::new(0.46, 0.16, 0.18), 0.0, 0.8, [1.0, 0.9, 0.55, 1.0]);
    }
    m
}

/// Red lamp behind the windscreen of a taxi looking for passengers (空車).
fn vacant_taxi() -> Model {
    let mut m = car([246, 188, 18], true);
    m.glow.block(Vec3::new(0.32, 0.95, -1.12), Vec3::new(0.34, 0.15, 0.04), 0.0, 1.0, [1.0, 0.05, 0.03, 1.0]);
    m
}

fn police_car() -> Model {
    let mut m = car([236, 238, 240], false);
    for s in [-1.0f32, 1.0] {
        m.body.block(Vec3::new(s * 0.905, 0.56, 0.0), Vec3::new(0.03, 0.2, 3.9), 0.0, 1.0, rgb([28, 74, 168]));
    }
    m.body.block(Vec3::new(0.0, 1.44, 0.3), Vec3::new(1.1, 0.05, 0.28), 0.0, 1.0, rgb(DARK));
    for (x, c) in [(-0.32, [1.0, 0.04, 0.02, 1.0]), (0.32, [0.05, 0.15, 1.0, 1.0])] {
        m.glow.block(Vec3::new(x, 1.49, 0.3), Vec3::new(0.44, 0.12, 0.24), 0.0, 0.9, c);
    }
    m
}

fn ambulance() -> Model {
    let mut m = Model::default();
    let (b, white) = (&mut m.body, rgb([240, 240, 238]));
    loft(b, 0.32, [0.93, -2.6, 2.55], 1.05, [0.95, -2.62, 2.58], white, false);
    loft(b, 1.05, [0.93, -2.6, -1.0], 1.75, [0.84, -1.75, -1.0], rgb(GLASS), false);
    loft(b, 1.75, [0.86, -1.78, -1.0], 1.95, [0.82, -1.5, -1.0], white, true);
    loft(b, 1.05, [0.95, -1.0, 2.58], 2.35, [0.93, -1.0, 2.55], white, true);
    b.quad([Vec3::new(0.93, 1.05, -1.0), Vec3::new(-0.93, 1.05, -1.0), Vec3::new(-0.93, 2.35, -1.0), Vec3::new(0.93, 2.35, -1.0)], white);
    for s in [-1.0f32, 1.0] {
        b.block(Vec3::new(s * 0.955, 0.86, 0.0), Vec3::new(0.03, 0.2, 5.0), 0.0, 1.0, rgb([204, 36, 34]));
        b.block(Vec3::new(s * 0.955, 1.35, 0.6), Vec3::new(0.03, 0.5, 1.1), 0.0, 1.0, rgb(GLASS));
        for z in [-1.7, 1.55] {
            wheel(b, s * 0.80, z, 0.34, 0.24, 10);
        }
        m.glow.block(Vec3::new(s * 0.66, 0.66, -2.6), Vec3::new(0.36, 0.16, 0.08), 0.0, 1.0, [1.0, 0.96, 0.84, 1.0]);
        m.glow.block(Vec3::new(s * 0.78, 0.7, 2.57), Vec3::new(0.2, 0.3, 0.06), 0.0, 1.0, [0.8, 0.03, 0.02, 1.0]);
        m.glow.block(Vec3::new(s * 0.45, 1.95, -1.25), Vec3::new(0.7, 0.16, 0.26), 0.0, 0.9, [1.0, 0.04, 0.02, 1.0]);
    }
    m
}

/// `route` 0 shows an unlit board.
fn bus(color: [u8; 3], route: u32) -> Model {
    let mut m = Model::default();
    let b = &mut m.body;
    let (w, l) = (1.25, 5.9);
    loft(b, 0.30, [w - 0.04, -l, l], 1.15, [w, -l - 0.05, l], rgb(color), false);
    loft(b, 1.15, [w - 0.02, -l - 0.03, l], 2.45, [w - 0.05, -l + 0.06, l - 0.03], rgb(GLASS), false);
    loft(b, 2.45, [w, -l + 0.04, l], 3.05, [w - 0.08, -l + 0.16, l - 0.06], rgb([236, 238, 236]), true);
    for s in [-1.0f32, 1.0] {
        for k in 0..7 {
            let z = -l + 1.6 + k as f32 * 1.55;
            b.block(Vec3::new(s * (w - 0.015), 1.15, z), Vec3::new(0.06, 1.3, 0.12), 0.0, 1.0, rgb([228, 230, 228]));
        }
        for z in [-3.3, 3.0] {
            wheel(b, s * (w - 0.17), z, 0.48, 0.3, 12);
        }
        m.glow.block(Vec3::new(s * 0.95, 0.62, -l - 0.03), Vec3::new(0.34, 0.18, 0.08), 0.0, 1.0, [1.0, 0.96, 0.84, 1.0]);
        m.glow.block(Vec3::new(s * 1.0, 0.8, l), Vec3::new(0.24, 0.3, 0.06), 0.0, 1.0, [0.8, 0.03, 0.02, 1.0]);
    }
    b.block(Vec3::new(0.0, 3.03, 1.0), Vec3::new(1.7, 0.22, 3.0), 0.0, 0.94, rgb([205, 208, 206]));
    // LED boards with the route number: front, rear and beside the door.
    b.block(Vec3::new(0.0, 2.5, -l + 0.03), Vec3::new(1.8, 0.46, 0.12), 0.0, 1.0, rgb(DARK));
    b.block(Vec3::new(0.0, 2.5, l), Vec3::new(1.0, 0.4, 0.06), 0.0, 1.0, rgb(DARK));
    b.block(Vec3::new(w, 2.46, -3.6), Vec3::new(0.05, 0.38, 1.0), 0.0, 1.0, rgb(DARK));
    if route > 0 {
        let mut led = MeshBuf::default();
        crate::cockpit::number(&mut led, route, Vec2::ZERO, 0.34, 0.0, [1.0, 0.42, 0.04, 1.0]);
        for (at, turn, k) in [(Vec3::new(0.0, 2.73, -l - 0.035), std::f32::consts::PI, 1.0), (Vec3::new(0.0, 2.7, l + 0.035), 0.0, 0.85), (Vec3::new(w + 0.03, 2.65, -3.6), std::f32::consts::FRAC_PI_2, 0.8)] {
            m.glow.append(&led, at, turn, k, [1.0; 3]);
        }
    }
    m
}

fn truck(color: [u8; 3]) -> Model {
    let mut m = Model::default();
    let b = &mut m.body;
    loft(b, 0.45, [0.95, -3.1, -1.5], 1.2, [0.95, -3.1, -1.5], rgb(color), false);
    loft(b, 1.2, [0.93, -3.06, -1.5], 1.9, [0.86, -2.7, -1.55], rgb(GLASS), false);
    loft(b, 1.9, [0.88, -2.74, -1.5], 2.05, [0.84, -2.6, -1.55], rgb(color), true);
    b.block(Vec3::new(0.0, 0.62, 0.95), Vec3::new(1.9, 0.12, 4.6), 0.0, 1.0, rgb(DARK));
    b.block(Vec3::new(0.0, 0.74, 0.95), Vec3::new(2.05, 2.0, 4.6), 0.0, 1.0, rgb([214, 218, 216]));
    b.block(Vec3::new(0.0, 0.3, 0.4), Vec3::new(0.8, 0.4, 5.6), 0.0, 1.0, rgb(DARK));
    for s in [-1.0f32, 1.0] {
        for z in [-2.4, 1.7] {
            wheel(b, s * 0.82, z, 0.38, 0.28, 10);
        }
        m.glow.block(Vec3::new(s * 0.68, 0.72, -3.1), Vec3::new(0.34, 0.18, 0.08), 0.0, 1.0, [1.0, 0.96, 0.84, 1.0]);
        m.glow.block(Vec3::new(s * 0.8, 0.5, 3.24), Vec3::new(0.26, 0.14, 0.06), 0.0, 1.0, [0.8, 0.03, 0.02, 1.0]);
    }
    m
}

/// Blue pickup of every market and building site (藍色小貨車).
fn pickup(cargo: bool) -> Model {
    let mut m = Model::default();
    let (b, blue) = (&mut m.body, rgb([36, 82, 160]));
    loft(b, 0.42, [0.86, -2.5, -1.15], 1.05, [0.86, -2.5, -1.15], blue, false);
    loft(b, 1.05, [0.84, -2.46, -1.15], 1.65, [0.76, -2.15, -1.2], rgb(GLASS), false);
    loft(b, 1.65, [0.78, -2.18, -1.15], 1.78, [0.74, -2.05, -1.2], blue, true);
    b.block(Vec3::new(0.0, 0.36, 0.1), Vec3::new(0.7, 0.3, 4.6), 0.0, 1.0, rgb(DARK));
    b.block(Vec3::new(0.0, 0.66, 0.75), Vec3::new(1.72, 0.1, 3.6), 0.0, 1.0, blue);
    // Drop sides and the frame behind the cab.
    for (c, size) in [
        (Vec3::new(-0.84, 0.76, 0.75), Vec3::new(0.05, 0.36, 3.6)),
        (Vec3::new(0.84, 0.76, 0.75), Vec3::new(0.05, 0.36, 3.6)),
        (Vec3::new(0.0, 0.76, 2.53), Vec3::new(1.72, 0.36, 0.05)),
        (Vec3::new(0.0, 0.76, -1.03), Vec3::new(1.72, 1.0, 0.05)),
    ] {
        b.block(c, size, 0.0, 1.0, blue);
    }
    if cargo {
        for (x, z, h, c) in [(-0.35, -0.4, 0.75, [206, 170, 110]), (0.38, -0.3, 0.5, [188, 150, 96]), (0.0, 0.9, 0.62, [66, 110, 84]), (-0.3, 1.9, 0.4, [214, 60, 50])] {
            b.block(Vec3::new(x, 0.76, z), Vec3::new(0.72, h, 0.85), 0.0, 0.97, rgb(c));
        }
    }
    for s in [-1.0f32, 1.0] {
        for z in [-1.75, 1.45] {
            wheel(b, s * 0.74, z, 0.32, 0.22, 10);
        }
        m.glow.block(Vec3::new(s * 0.62, 0.66, -2.5), Vec3::new(0.3, 0.16, 0.08), 0.0, 1.0, [1.0, 0.96, 0.84, 1.0]);
        m.glow.block(Vec3::new(s * 0.68, 0.5, 2.56), Vec3::new(0.24, 0.12, 0.06), 0.0, 1.0, [0.8, 0.03, 0.02, 1.0]);
    }
    m
}

/// Yellow refuse truck with its loading hopper at the back.
fn garbage_truck() -> Model {
    let mut m = Model::default();
    let (b, yellow) = (&mut m.body, rgb([242, 192, 34]));
    loft(b, 0.5, [1.05, -3.4, -1.8], 1.35, [1.05, -3.4, -1.8], yellow, false);
    loft(b, 1.35, [1.03, -3.36, -1.8], 2.1, [0.98, -3.1, -1.85], rgb(GLASS), false);
    loft(b, 2.1, [1.0, -3.15, -1.8], 2.3, [0.95, -3.0, -1.85], yellow, true);
    b.block(Vec3::new(0.0, 0.4, 0.0), Vec3::new(0.9, 0.4, 6.4), 0.0, 1.0, rgb(DARK));
    loft(b, 0.8, [1.1, -1.65, 2.1], 2.55, [1.06, -1.65, 2.0], yellow, true);
    loft(b, 0.62, [1.08, 2.1, 3.3], 2.45, [1.04, 2.0, 2.65], shade(yellow, 0.82), true);
    b.block(Vec3::new(0.0, 0.66, 3.2), Vec3::new(1.8, 0.5, 0.35), 0.0, 1.0, rgb(DARK));
    for s in [-1.0f32, 1.0] {
        b.block(Vec3::new(s * 1.1, 1.5, 0.2), Vec3::new(0.03, 0.3, 3.4), 0.0, 1.0, rgb([40, 120, 72]));
        for z in [-2.5, 1.5] {
            wheel(b, s * 0.88, z, 0.45, 0.3, 10);
        }
        m.glow.block(Vec3::new(s * 0.76, 0.75, -3.4), Vec3::new(0.34, 0.18, 0.08), 0.0, 1.0, [1.0, 0.96, 0.84, 1.0]);
        m.glow.block(Vec3::new(s * 0.9, 1.1, 3.16), Vec3::new(0.18, 0.3, 0.08), 0.0, 1.0, [0.8, 0.03, 0.02, 1.0]);
        m.glow.block(Vec3::new(s * 0.7, 2.3, -2.4), Vec3::new(0.22, 0.2, 0.22), 0.0, 0.8, [1.0, 0.45, 0.02, 1.0]);
    }
    m
}

/// Insulated box on the rack of a delivery rider (外送).
fn delivery_box(m: &mut Model, color: [u8; 3]) {
    m.body.block(Vec3::new(0.0, 0.86, 0.72), Vec3::new(0.46, 0.44, 0.44), 0.0, 1.0, rgb(color));
    m.body.block(Vec3::new(0.0, 1.0, 0.72), Vec3::new(0.47, 0.07, 0.45), 0.0, 1.0, rgb([236, 238, 236]));
}

/// Rain cape over rider and knees.
fn rain_cape(m: &mut Model, color: [u8; 3]) {
    let c = rgb(color);
    loft(&mut m.body, 0.46, [0.34, -0.34, 0.62], 1.0, [0.31, -0.28, 0.52], c, false);
    loft(&mut m.body, 1.0, [0.31, -0.28, 0.52], 1.40, [0.17, 0.12, 0.38], shade(c, 1.08), true);
}

pub fn scooter(color: [u8; 3], rider: Option<[u8; 3]>) -> Model {
    let mut m = Model::default();
    let (c, d) = (rgb(color), rgb(DARK));
    let b = &mut m.body;
    wheel(b, 0.0, -0.62, 0.24, 0.1, 8);
    wheel(b, 0.0, 0.62, 0.24, 0.12, 8);
    // Front shield, floor board, body, seat.
    b.quad([Vec3::new(-0.2, 0.3, -0.36), Vec3::new(0.2, 0.3, -0.36), Vec3::new(0.17, 0.98, -0.5), Vec3::new(-0.17, 0.98, -0.5)], c);
    b.quad([Vec3::new(0.2, 0.3, -0.38), Vec3::new(-0.2, 0.3, -0.38), Vec3::new(-0.17, 0.98, -0.52), Vec3::new(0.17, 0.98, -0.52)], c);
    b.block(Vec3::new(0.0, 0.42, -0.62), Vec3::new(0.18, 0.1, 0.4), 0.0, 0.8, c);
    b.block(Vec3::new(0.0, 0.26, -0.12), Vec3::new(0.34, 0.08, 0.52), 0.0, 1.0, d);
    b.block(Vec3::new(0.0, 0.3, 0.42), Vec3::new(0.34, 0.42, 0.72), 0.0, 0.8, c);
    b.block(Vec3::new(0.0, 0.70, 0.36), Vec3::new(0.3, 0.1, 0.74), 0.0, 0.9, d);
    b.block(Vec3::new(0.0, 0.98, -0.48), Vec3::new(0.62, 0.05, 0.05), 0.0, 1.0, d);
    for s in [-1.0f32, 1.0] {
        b.block(Vec3::new(s * 0.27, 1.02, -0.5), Vec3::new(0.11, 0.08, 0.02), 0.0, 1.0, d);
    }
    m.glow.block(Vec3::new(0.0, 0.80, -0.52), Vec3::new(0.16, 0.1, 0.06), 0.0, 1.0, [1.0, 0.96, 0.84, 1.0]);
    m.glow.block(Vec3::new(0.0, 0.58, 0.77), Vec3::new(0.18, 0.08, 0.04), 0.0, 1.0, [0.8, 0.03, 0.02, 1.0]);
    if let Some(shirt) = rider {
        let (s, trousers) = (rgb(shirt), rgb([44, 48, 60]));
        b.block(Vec3::new(0.0, 0.78, 0.28), Vec3::new(0.36, 0.56, 0.24), 0.0, 0.9, s);
        b.dome(Vec3::new(0.0, 1.46, 0.22), Vec3::new(0.27, 0.17, 0.3), -1.0, 8, rgb(color));
        b.block(Vec3::new(0.0, 1.36, 0.10), Vec3::new(0.18, 0.12, 0.04), 0.0, 1.0, rgb(GLASS));
        for k in [-1.0f32, 1.0] {
            b.block(Vec3::new(k * 0.12, 0.74, 0.02), Vec3::new(0.13, 0.13, 0.46), 0.0, 1.0, trousers);
            b.block(Vec3::new(k * 0.13, 0.32, -0.18), Vec3::new(0.11, 0.44, 0.12), 0.0, 1.0, trousers);
            b.block(Vec3::new(k * 0.23, 1.0, -0.08), Vec3::new(0.08, 0.09, 0.62), 0.0, 1.0, s);
        }
    }
    m
}

fn bicycle(rider: bool) -> Model {
    let mut m = Model::default();
    let (y, b) = (rgb([250, 196, 20]), &mut m.body);
    for z in [-0.52, 0.52] {
        wheel(b, 0.0, z, 0.33, 0.04, 12);
    }
    b.block(Vec3::new(0.0, 0.42, 0.0), Vec3::new(0.06, 0.08, 0.86), 0.0, 1.0, y);
    b.block(Vec3::new(0.0, 0.44, 0.22), Vec3::new(0.05, 0.46, 0.05), 0.0, 1.0, y);
    b.block(Vec3::new(0.0, 0.90, 0.24), Vec3::new(0.16, 0.06, 0.26), 0.0, 1.0, rgb(DARK));
    b.block(Vec3::new(0.0, 0.44, -0.44), Vec3::new(0.05, 0.6, 0.05), 0.0, 1.0, y);
    b.block(Vec3::new(0.0, 1.02, -0.44), Vec3::new(0.54, 0.04, 0.04), 0.0, 1.0, rgb(DARK));
    b.block(Vec3::new(0.0, 0.72, -0.72), Vec3::new(0.32, 0.22, 0.24), 0.0, 1.1, rgb(DARK));
    if rider {
        b.block(Vec3::new(0.0, 0.94, 0.16), Vec3::new(0.34, 0.54, 0.22), 0.0, 0.9, rgb([90, 140, 180]));
        b.dome(Vec3::new(0.0, 1.62, 0.08), Vec3::new(0.2, 0.13, 0.22), -1.0, 8, rgb([224, 180, 150]));
    }
    m
}

/// Center and size of the lamps of one color in a model.
fn lamps_of(glow: &MeshBuf, color: [f32; 4]) -> Vec<(Vec3, Vec3)> {
    const BLOCK: usize = 20;
    let mut out = Vec::new();
    let mut i = 0;
    while i + BLOCK <= glow.col.len() {
        if glow.col[i..i + BLOCK].iter().any(|c| *c != color) {
            i += 1;
            continue;
        }
        let points = || glow.pos[i..i + BLOCK].iter().map(|p| Vec3::from_array(*p));
        let (lo, hi) = (points().fold(Vec3::MAX, Vec3::min), points().fold(Vec3::MIN, Vec3::max));
        out.push(((lo + hi) * 0.5, hi - lo));
        i += BLOCK;
    }
    out
}

/// The lamps of a vehicle while its driver brakes.
pub fn braking_glow(glow: &MeshBuf) -> MeshBuf {
    let mut m = glow.clone();
    for (c, size) in lamps_of(glow, TAIL_LAMP) {
        let size = size * Vec3::new(1.25, 1.25, 1.3);
        m.block(c - Vec3::Y * size.y * 0.5, size, 0.0, 1.0, [3.6, 0.10, 0.06, 1.0]);
    }
    m
}

/// Turn signals of one side (`-1.0` left, `1.0` right) beside the lamps of a vehicle.
pub fn turn_signals(glow: &MeshBuf, side: f32) -> MeshBuf {
    let mut m = MeshBuf::default();
    for (c, size) in lamps_of(glow, TAIL_LAMP).into_iter().chain(lamps_of(glow, HEAD_LAMP)) {
        // Two-wheelers have a single lamp in the middle.
        if c.x * side >= -0.05 {
            let at = c + Vec3::X * side * (size.x * 0.5 + 0.03);
            m.block(at - Vec3::Y * 0.06, Vec3::new(0.15, 0.12, size.z + 0.05), 0.0, 1.0, [1.6, 0.62, 0.04, 1.0]);
        }
    }
    m
}

pub const VEHICLE_VARIANTS: usize = 12;
/// Route numbers on the LED boards per bus variant; 0 stands for lines that have a name instead.
pub const BUS_ROUTES: [u32; VEHICLE_VARIANTS] = [236, 606, 251, 74, 0, 284, 0, 278, 299, 15, 262, 52];

/// Two-wheeler and rider as seen on a rainy day.
pub fn rainy_scooter(variant: usize) -> Model {
    let mut m = vehicle(VehicleKind::Scooter125cc, variant);
    rain_cape(&mut m, [[240, 200, 40], [60, 110, 180], [196, 60, 110], [90, 96, 100], [70, 150, 110], [214, 90, 40]][(variant / 2) % 6]);
    m
}

pub fn vehicle(kind: VehicleKind, variant: usize) -> Model {
    const PAINT: [[u8; 3]; 6] = [[232, 232, 230], [40, 42, 46], [150, 154, 158], [120, 24, 28], [32, 58, 104], [196, 192, 182]];
    const SCOOTER: [[u8; 3]; 6] = [[222, 224, 224], [30, 32, 36], [190, 36, 40], [40, 96, 160], [236, 190, 60], [96, 150, 120]];
    const SHIRT: [[u8; 3]; 6] = [[60, 90, 140], [200, 196, 188], [54, 56, 60], [150, 60, 60], [90, 120, 90], [214, 150, 70]];
    let v = variant % VEHICLE_VARIANTS;
    let paint = v % PAINT.len();
    match kind {
        VehicleKind::SedanTaxi if !v.is_multiple_of(3) => vacant_taxi(),
        VehicleKind::SedanTaxi => car([246, 188, 18], true),
        VehicleKind::PrivateCar if v == 7 => police_car(),
        VehicleKind::PrivateCar if v == 10 => ambulance(),
        VehicleKind::PrivateCar => car(PAINT[paint], false),
        // Trucks of the ambient traffic carry the variants 0, 4 and 8.
        VehicleKind::Truck => match v / 4 {
            0 => truck([[232, 232, 230], [40, 80, 150], [30, 120, 80]][v % 3]),
            1 => pickup(v.is_multiple_of(2)),
            _ => garbage_truck(),
        },
        VehicleKind::CityBus => bus([[30, 122, 84], [34, 90, 168], [214, 96, 34]][v % 3], BUS_ROUTES[v]),
        VehicleKind::Scooter125cc => {
            let mut m = scooter(SCOOTER[paint], Some(SHIRT[paint]));
            match v {
                3 | 11 => delivery_box(&mut m, [70, 172, 92]),
                8 => delivery_box(&mut m, [222, 92, 40]),
                _ => {}
            }
            m
        }
        VehicleKind::YouBike => bicycle(true),
    }
}

/// One rail car centered on its own origin; `end` 1 = leading cab, 2 = trailing cab.
pub fn train_car(kind: RailKind, end: u8) -> Model {
    let mut m = Model::default();
    let (l, w, h, body, band): (f32, f32, f32, [u8; 3], [u8; 3]) = match kind {
        RailKind::HighSpeed => (24.6, 1.69, 3.6, [240, 240, 238], [226, 88, 28]),
        RailKind::Mainline => (19.6, 1.45, 3.8, [226, 228, 230], [32, 88, 160]),
        RailKind::Metro => (23.0, 1.59, 3.6, [208, 212, 216], [32, 92, 170]),
        RailKind::LightRail => (11.6, 1.32, 3.4, [238, 238, 234], [64, 160, 120]),
        RailKind::Narrow => (10.6, 1.05, 3.0, [170, 40, 34], [236, 226, 200]),
    };
    let z = l * 0.5;
    let nose = match (kind, end) {
        (_, 0) => 0.0,
        (RailKind::HighSpeed, _) => 6.5,
        _ => 0.7,
    };
    let (nf, nb) = (if end == 1 { nose } else { 0.0 }, if end == 2 { nose } else { 0.0 });
    let b = &mut m.body;
    b.block(Vec3::new(0.0, 0.25, 0.0), Vec3::new(w * 1.5, 0.75, l * 0.86), 0.0, 1.0, rgb(DARK));
    loft(b, 0.9, [w * 0.96, -z, z], 1.7, [w, -z + nf * 0.12, z - nb * 0.12], rgb(body), false);
    loft(b, 1.7, [w, -z + nf * 0.12, z - nb * 0.12], 1.86, [w, -z + nf * 0.2, z - nb * 0.2], rgb(band), false);
    loft(b, 1.86, [w * 0.995, -z + nf * 0.2, z - nb * 0.2], 2.75, [w * 0.98, -z + nf * 0.62, z - nb * 0.62], rgb(GLASS), false);
    loft(b, 2.75, [w, -z + nf * 0.6, z - nb * 0.6], h * 0.94, [w * 0.86, -z + nf * 0.86, z - nb * 0.86], rgb(body), false);
    loft(b, h * 0.94, [w * 0.86, -z + nf * 0.86, z - nb * 0.86], h + 0.2, [w * 0.5, -z + nf, z - nb], rgb(body), true);
    let posts = (l / 2.4) as i32;
    for k in 0..=posts {
        let pz = -z + nf + (l - nf - nb) * k as f32 / posts as f32;
        for s in [-1.0f32, 1.0] {
            b.block(Vec3::new(s * w * 0.99, 1.86, pz), Vec3::new(0.05, 0.9, 0.5), 0.0, 1.0, rgb(body));
        }
    }
    if end == 0 && matches!(kind, RailKind::HighSpeed | RailKind::Mainline) {
        // Pantograph up to the contact wire.
        let (roof, wire) = (h + 0.2, 5.3);
        for s in [-1.0f32, 1.0] {
            crate::cockpit::beam(b, Vec3::new(s * 0.45, roof, z * 0.6), Vec3::new(s * 0.3, (roof + wire) * 0.5, z * 0.6 + 1.1), 0.05, 0.05, rgb([90, 94, 98]));
            crate::cockpit::beam(b, Vec3::new(s * 0.3, (roof + wire) * 0.5, z * 0.6 + 1.1), Vec3::new(s * 0.4, wire, z * 0.6), 0.04, 0.04, rgb([90, 94, 98]));
        }
        b.block(Vec3::new(0.0, wire, z * 0.6), Vec3::new(1.7, 0.05, 0.26), 0.0, 1.0, rgb([70, 72, 76]));
    }
    if end > 0 {
        let (pz, c) = if end == 1 { (-z + nf * 0.15, [1.0, 0.96, 0.84, 1.0]) } else { (z - nb * 0.15, [0.9, 0.04, 0.02, 1.0]) };
        for s in [-1.0f32, 1.0] {
            m.glow.block(Vec3::new(s * w * 0.6, 1.3, pz), Vec3::new(0.3, 0.16, 0.3), 0.0, 1.0, c);
        }
    }
    m
}

pub const WING_POSES: usize = 6;

/// Bird that looks along -z; `pose` is a phase of the wing beat, `None` folds the wings.
pub fn bird(kind: tw_core::birds::BirdKind, pose: Option<usize>) -> MeshBuf {
    use tw_core::birds::BirdKind;
    // Length of the body, span and chord of one wing, then body, wing and beak colors.
    let (len, span, chord, body, wing, beak) = match kind {
        BirdKind::Gull => (0.42, 0.58, 0.17, [240, 240, 238], [168, 176, 184], [228, 176, 60]),
        BirdKind::Egret => (0.50, 0.52, 0.22, [248, 248, 244], [244, 244, 240], [214, 180, 70]),
        BirdKind::Pigeon => (0.30, 0.31, 0.13, [98, 104, 116], [138, 144, 154], [70, 66, 62]),
    };
    let (body, wing, beak) = (rgb(body), rgb(wing), rgb(beak));
    let mut m = MeshBuf::default();
    let y = if pose.is_none() { 0.07 } else { 0.0 };
    m.dome(Vec3::new(0.0, y + 0.06, 0.0), Vec3::new(len * 0.36, len * 0.18, len), -1.0, 6, body);
    m.dome(Vec3::new(0.0, y + 0.06 + len * 0.22, -len * 0.5), Vec3::new(len * 0.22, len * 0.13, len * 0.28), -1.0, 6, body);
    m.block(Vec3::new(0.0, y + 0.055 + len * 0.22, -len * 0.72), Vec3::new(0.02, 0.02, len * 0.2), 0.0, 1.0, beak);
    m.block(Vec3::new(0.0, y + 0.05, len * 0.56), Vec3::new(len * 0.2, 0.02, len * 0.34), 0.0, 1.0, wing);
    let mut both = |q: [Vec3; 4], col: [f32; 4]| {
        m.quad(q, col);
        m.quad([q[3], q[2], q[1], q[0]], shade(col, 0.8));
    };
    if kind == BirdKind::Egret && pose.is_some() {
        // Legs stretched out behind.
        both([Vec3::new(-0.02, 0.03, len * 0.4), Vec3::new(0.02, 0.03, len * 0.4), Vec3::new(0.02, 0.03, len * 1.1), Vec3::new(-0.02, 0.03, len * 1.1)], rgb([40, 40, 38]));
    }
    let Some(pose) = pose else {
        for s in [-1.0f32, 1.0] {
            both([Vec3::new(s * len * 0.19, y + 0.02, -len * 0.25), Vec3::new(s * len * 0.12, y + 0.05, len * 0.6), Vec3::new(s * len * 0.06, y + 0.1, len * 0.5), Vec3::new(s * len * 0.12, y + 0.12, -len * 0.2)], wing);
            both([Vec3::new(s * 0.03, 0.0, 0.0), Vec3::new(s * 0.045, 0.0, 0.0), Vec3::new(s * 0.045, y + 0.03, 0.0), Vec3::new(s * 0.03, y + 0.03, 0.0)], rgb([190, 80, 70]));
        }
        return m;
    };
    // The outer half follows the inner one.
    let beat = pose as f32 / WING_POSES as f32 * std::f32::consts::TAU;
    let (inner, outer) = (beat.sin() * 0.55 + 0.1, (beat - 0.9).sin() * 0.75);
    for s in [-1.0f32, 1.0] {
        let root = Vec3::new(s * len * 0.12, 0.09, 0.0);
        let elbow = root + Vec3::new(s * inner.cos(), inner.sin(), 0.0) * span * 0.5;
        let tip = elbow + Vec3::new(s * outer.cos(), outer.sin(), 0.0) * span * 0.5;
        let z = Vec3::Z * chord * 0.5;
        both([root - z, elbow - z * 1.2, elbow + z * 0.8, root + z], wing);
        both([elbow - z * 1.2, tip + z * 0.3, tip + z * 0.6, elbow + z * 0.8], if kind == BirdKind::Gull { shade(wing, 0.6) } else { wing });
    }
    m
}

pub const WALK_POSES: usize = 8;
/// Six plain ones, then a pupil, somebody with a phone, a shopper with bubble tea, and a dog on a walk.
pub const PERSON_LOOKS: usize = 10;

/// Pedestrian frozen at one phase of the walk cycle.
pub fn person(look: usize, pose: usize, umbrella: bool) -> Model {
    const TOPS: [[u8; 3]; 6] = [[62, 92, 140], [214, 210, 200], [168, 58, 58], [66, 72, 78], [104, 140, 104], [222, 170, 96]];
    const LEGS: [[u8; 3]; 6] = [[40, 44, 58], [60, 66, 84], [36, 36, 38], [110, 100, 84], [44, 60, 96], [90, 90, 92]];
    const HAIR: [[u8; 3]; 3] = [[24, 20, 18], [46, 32, 24], [90, 88, 86]];
    let skin = rgb([226, 182, 150]);
    let (pupil, phone, shopper, walks_dog) = (look == 6, look == 7, look == 8, look == 9);
    let (top, leg) = if pupil { (rgb([240, 240, 234]), rgb([38, 50, 92])) } else { (rgb(TOPS[look % 6]), rgb(LEGS[look % 6])) };
    let hair = rgb(HAIR[look % 3]);
    let swing = (pose as f32 / WALK_POSES as f32 * std::f32::consts::TAU).sin();
    let lift = (pose as f32 / WALK_POSES as f32 * std::f32::consts::TAU * 2.0).cos().abs() * 0.025;
    let mut m = Model::default();
    let b = &mut m.body;
    // Limbs as skewed boxes: hip/shoulder fixed, foot/hand swung.
    let mut limb = |x: f32, y0: f32, y1: f32, z: f32, w: f32, col: [f32; 4]| {
        let (t, l) = (w * 0.5, w * 0.5);
        let q = [
            Vec3::new(x - t, y0, z + l),
            Vec3::new(x + t, y0, z + l),
            Vec3::new(x + t, y0, z - l),
            Vec3::new(x - t, y0, z - l),
        ];
        let r = [
            Vec3::new(x - t, y1, l),
            Vec3::new(x + t, y1, l),
            Vec3::new(x + t, y1, -l),
            Vec3::new(x - t, y1, -l),
        ];
        for i in 0..4 {
            let j = (i + 1) % 4;
            b.quad([q[i], q[j], r[j], r[i]], col);
        }
    };
    let female = look % 2 == 1;
    limb(-0.10, 0.02, 0.82, -swing * 0.30, 0.13, leg);
    limb(0.10, 0.02, 0.82, swing * 0.30, 0.13, leg);
    limb(-0.24, 0.86, 1.38, swing * 0.24, 0.085, top);
    let holds = umbrella || phone;
    limb(0.24, if holds { 1.12 } else { 0.86 }, 1.38, if holds { -0.26 } else { -swing * 0.24 }, 0.085, top);
    b.block(Vec3::new(0.0, 0.80 + lift, 0.0), Vec3::new(if female { 0.32 } else { 0.38 }, 0.60, 0.22), 0.0, 1.08, top);
    b.block(Vec3::new(0.0, 1.40 + lift, 0.0), Vec3::new(0.10, 0.09, 0.10), 0.0, 1.0, skin);
    b.dome(Vec3::new(0.0, 1.59 + lift, 0.0), Vec3::new(0.19, 0.125, 0.21), -1.0, 8, skin);
    b.dome(Vec3::new(0.0, 1.605 + lift, 0.015), Vec3::new(0.215, 0.13, 0.235), if female { -0.45 } else { 0.05 }, 8, hair);
    if look.is_multiple_of(3) {
        b.block(Vec3::new(0.0, 0.95 + lift, 0.16), Vec3::new(0.28, 0.38, 0.14), 0.0, 0.9, rgb(if pupil { [236, 176, 40] } else { [60, 50, 44] }));
    }
    if phone && !umbrella {
        b.block(Vec3::new(0.2, 1.12, -0.33), Vec3::new(0.08, 0.15, 0.015), 0.0, 1.0, rgb(DARK));
        m.glow.quad([Vec3::new(0.165, 1.13, -0.32), Vec3::new(0.235, 1.13, -0.32), Vec3::new(0.235, 1.26, -0.32), Vec3::new(0.165, 1.26, -0.32)], [0.55, 0.68, 0.85, 1.0]);
    }
    if shopper {
        // Cup in a sling on one side, thin red-and-white bag on the other hand.
        let z = -swing * 0.24;
        b.column(Vec3::new(-0.24, 0.62, -z), [0.085, 0.085], 0.15, 6, 1.12, rgb([176, 122, 78]));
        b.block(Vec3::new(-0.24, 0.77, -z), Vec3::new(0.012, 0.12, 0.012), 0.0, 1.0, rgb([226, 120, 150]));
        if !umbrella {
            b.block(Vec3::new(0.25, 0.5, z), Vec3::new(0.12, 0.3, 0.24), 0.0, 0.7, rgb([234, 226, 220]));
            b.block(Vec3::new(0.25, 0.58, z), Vec3::new(0.125, 0.06, 0.245), 0.0, 1.0, rgb([206, 60, 54]));
        }
    }
    if walks_dog {
        // Shiba ahead on the left with a red leash.
        let (fur, o) = (rgb([200, 138, 78]), Vec3::new(-0.45, 0.0, -0.95));
        b.block(o + Vec3::new(0.0, 0.22, 0.0), Vec3::new(0.17, 0.2, 0.46), 0.0, 0.9, fur);
        b.block(o + Vec3::new(0.0, 0.36, -0.27), Vec3::new(0.16, 0.17, 0.17), 0.0, 0.85, fur);
        b.block(o + Vec3::new(0.0, 0.38, -0.39), Vec3::new(0.08, 0.08, 0.1), 0.0, 1.0, rgb([236, 224, 204]));
        b.block(o + Vec3::new(0.0, 0.38, 0.25), Vec3::new(0.06, 0.16, 0.07), 0.0, 0.8, fur);
        for (k, (x, z)) in [(-0.06, -0.17), (0.06, -0.17), (-0.06, 0.17), (0.06, 0.17)].into_iter().enumerate() {
            let step = swing * 0.07 * if k == 0 || k == 3 { 1.0 } else { -1.0 };
            b.block(o + Vec3::new(x, 0.0, z + step), Vec3::new(0.05, 0.24, 0.055), 0.0, 1.0, shade(fur, 0.9));
        }
        crate::cockpit::beam(b, Vec3::new(-0.24, 0.88, swing * -0.2), o + Vec3::new(0.0, 0.46, -0.16), 0.014, 0.014, rgb([190, 40, 40]));
    }
    if umbrella {
        b.block(Vec3::new(0.2, 1.1, -0.24), Vec3::new(0.02, 1.0, 0.02), 0.0, 1.0, rgb(STEEL));
        let c = Vec3::new(0.12, 1.98, -0.12);
        if look.is_multiple_of(3) {
            // The see-through umbrella of the convenience store: ribs, seams and a bright hem, but no cloth.
            let pale = rgb([226, 236, 240]);
            let rim = |i: usize, r: f32, y: f32| {
                let a = (i as f32 + 0.5) / 8.0 * std::f32::consts::TAU;
                c + Vec3::new(a.sin() * r, y, a.cos() * r)
            };
            let mut both = |q: [Vec3; 4], k: f32| {
                b.quad(q, shade(pale, k));
                b.quad([q[3], q[2], q[1], q[0]], shade(pale, k * 0.85));
            };
            for i in 0..8 {
                let (edge, side) = (rim(i, 0.55, 0.0), (rim(i + 1, 0.55, 0.0) - rim(i + 7, 0.55, 0.0)).normalize_or(Vec3::X) * 0.008);
                both([edge - side, edge + side, c + Vec3::Y * 0.24 + side, c + Vec3::Y * 0.24 - side], 0.9);
                both([edge, rim(i + 1, 0.55, 0.0), rim(i + 1, 0.51, 0.018), rim(i, 0.51, 0.018)], 1.0);
            }
            return m;
        }
        b.column(c, [1.1, 1.1], 0.24, 8, 0.05, rgb([[214, 226, 230], [40, 80, 150], [36, 36, 40], [214, 226, 230], [170, 40, 50], [232, 190, 80]][look % 6]));
    }
    m
}

/// Somebody on a bench whose seat is 0.45 m high.
pub fn sitting_person(look: usize) -> Model {
    let mut m = person(look, 0, false);
    // The upper body comes down onto the seat; the legs are new.
    const HIP: f32 = 0.80;
    let b = &mut m.body;
    let mut keep = MeshBuf::default();
    for t in b.idx.as_chunks::<3>().0 {
        if t.iter().all(|i| b.pos[*i as usize][1] > HIP - 0.02) && t.iter().all(|i| b.pos[*i as usize][2] > -0.5) {
            let first = keep.pos.len() as u32;
            for i in t.map(|i| i as usize) {
                let p = b.pos[i];
                keep.vertex(Vec3::new(p[0], p[1] - HIP + 0.47, p[2]), Vec3::from_array(b.nor[i]), b.uv[i], b.col[i]);
            }
            keep.tri(first, first + 1, first + 2);
        }
    }
    let leg = b.col[0];
    for s in [-0.1f32, 0.1] {
        keep.block(Vec3::new(s, 0.44, -0.2), Vec3::new(0.14, 0.13, 0.48), 0.0, 1.0, leg);
        keep.block(Vec3::new(s, 0.0, -0.4), Vec3::new(0.12, 0.45, 0.13), 0.0, 1.0, leg);
    }
    for p in &mut m.glow.pos {
        p[1] -= HIP - 0.47;
    }
    m.body = keep;
    m
}

/// Striped barrier of a level crossing, 1 m long towards -x.
pub fn gate_arm() -> MeshBuf {
    let mut m = MeshBuf::default();
    for i in 0..10 {
        m.block(Vec3::new(-0.05 - i as f32 * 0.1, -0.06, 0.0), Vec3::new(0.1, 0.12, 0.05), 0.0, 1.0, rgb(if i % 2 == 0 { [236, 186, 30] } else { [26, 26, 28] }));
    }
    m
}

pub fn tree(kind: tw_core::street_layout::ItemKind, variant: u8, low: bool) -> MeshBuf {
    use tw_core::street_layout::ItemKind as K;
    let mut m = MeshBuf::default();
    let trunk = rgb([96, 78, 60]);
    let v = f32::from(variant % 4);
    let blob = |m: &mut MeshBuf, c: Vec3, s: Vec3, col: [f32; 4], seg: usize| {
        let base = m.pos.len();
        m.dome(c, s, -0.75, seg, col);
        // Break the silhouette and fake self-shadowing.
        for i in base..m.pos.len() {
            let p = Vec3::from_array(m.pos[i]);
            let j = ((p.x * 12.9 + p.y * 78.2 + p.z * 37.7).sin() * 43_758.5).fract();
            let q = c + (p - c) * (0.86 + 0.26 * j.abs());
            m.pos[i] = q.to_array();
            let k = 0.62 + 0.45 * ((p.y - c.y) / s.y * 0.5 + 0.5) + 0.12 * j;
            m.col[i] = shade(col, k);
        }
    };
    match kind {
        K::Palm | K::BetelPalm => {
            // The areca palm is a thin pole with a small dense crown.
            let slim = kind == K::BetelPalm;
            let (d, bend) = if slim { (0.17, 0.03) } else { (0.34, 0.12) };
            for k in 0..3 {
                m.column(Vec3::new(k as f32 * bend, k as f32 * 2.3, 0.0), [d, d], 2.35, if slim && low { 3 } else if slim { 5 } else { 6 }, 0.92, rgb(if slim { [150, 150, 128] } else { [140, 128, 108] }));
            }
            if slim && !low {
                m.column(Vec3::new(0.06, 6.5, 0.0), [0.2, 0.2], 0.8, 5, 0.7, rgb([96, 136, 66]));
            }
            let n = if low || slim { 6 } else { 11 };
            let (o0, reach) = if slim { (Vec3::new(0.06, 0.35, 0.0), 0.62) } else { (Vec3::new(0.3, 0.0, 0.0), 1.0) };
            for i in 0..n {
                let a = i as f32 / n as f32 * std::f32::consts::TAU;
                let d = Vec3::new(a.sin(), 0.0, a.cos());
                let side = Vec3::new(d.z, 0.0, -d.x) * 0.34;
                let (o, mid, tip) = (o0 + Vec3::Y * 6.9, o0 + Vec3::Y * 7.5 + d * 1.5 * reach, o0 + Vec3::Y * 6.3 + d * 2.8 * reach);
                let g = rgb([74, 116, 50]);
                for f in [1.0f32, -1.0] {
                    let s = side * f;
                    m.flat_tri(o, mid + s, mid - s, g);
                    m.flat_tri(mid - s, mid + s, tip, shade(g, 1.15));
                }
            }
        }
        K::Conifer => {
            m.column(Vec3::ZERO, [0.42, 0.42], 2.6, 5, 0.8, trunk);
            for k in 0..if low { 2 } else { 4 } {
                let (r, y) = (4.2 - k as f32 * 0.85, 1.8 + k as f32 * 2.0);
                m.column(Vec3::Y * y, [r, r], if low { 6.0 } else { 3.4 }, 6, 0.02, shade(rgb([40, 74, 48]), 0.85 + k as f32 * 0.1));
            }
        }
        K::Shrub => blob(&mut m, Vec3::Y * 0.4, Vec3::new(1.6, 0.8, 1.5), rgb([88, 118, 58]), 6),
        K::Bamboo => {
            // A clump of culms that lean outwards under their own leaves.
            let green = [rgb([118, 140, 58]), rgb([96, 128, 54])];
            for i in 0..if low { 4 } else { 11 } {
                let a = i as f32 * 2.4;
                let r = 0.2 + 0.1 * (i % 4) as f32;
                let d = Vec3::new(a.sin(), 0.0, a.cos());
                let (p, q) = (d * r, d * (r + 1.0 + 0.25 * (i % 3) as f32) + Vec3::Y * (6.4 + 0.5 * (i % 4) as f32));
                let side = Vec3::new(d.z, 0.0, -d.x) * 0.05;
                for s in [side, -side] {
                    m.quad([p - s, p + s, q + s * 0.5, q - s * 0.5], green[i % 2]);
                }
            }
            for (i, (x, y, z)) in [(0.0, 6.3, 0.0), (1.1, 5.4, 0.5), (-0.9, 5.7, -0.8), (0.2, 4.7, -1.1)].into_iter().enumerate().take(if low { 1 } else { 4 }) {
                blob(&mut m, Vec3::new(x, y, z), if low { Vec3::new(3.4, 2.2, 3.4) } else { Vec3::new(2.4, 1.3, 2.3) }, shade(rgb([122, 148, 62]), 1.0 - 0.06 * i as f32), if low { 5 } else { 6 });
            }
        }
        K::Banyan => {
            let bark = rgb([118, 104, 88]);
            let g = [rgb([48, 84, 40]), rgb([58, 96, 44]), rgb([44, 78, 42]), rgb([66, 102, 48])][variant as usize % 4];
            m.column(Vec3::ZERO, [1.0, 0.85], 2.8, if low { 4 } else { 7 }, 0.75, bark);
            if low {
                blob(&mut m, Vec3::Y * 4.0, Vec3::new(7.2, 1.9, 7.0), g, 5);
            } else {
                for (x, z, d) in [(0.45, 0.2, 0.5), (-0.4, 0.32, 0.42), (0.05, -0.45, 0.46)] {
                    m.column(Vec3::new(x, 0.0, z), [d, d], 3.0, 5, 0.8, shade(bark, 0.9));
                }
                blob(&mut m, Vec3::Y * 4.3, Vec3::new(5.4, 1.7, 5.2), g, 7);
                for i in 0..4 {
                    let a = i as f32 * 1.571 + v;
                    blob(&mut m, Vec3::new(a.sin() * 2.1, 3.8 + 0.2 * (i % 2) as f32, a.cos() * 2.1), Vec3::new(3.3, 1.2, 3.1), shade(g, 0.88 + 0.05 * i as f32), 5);
                }
                // Aerial roots hang from the crown; some have reached the ground.
                for i in 0..10 {
                    let a = i as f32 * 2.4;
                    let r = 0.8 + 0.18 * i as f32;
                    let (x, z) = (a.sin() * r, a.cos() * r);
                    let foot = if i % 3 == 0 { 0.0 } else { 1.5 + 0.12 * (i % 5) as f32 };
                    let side = Vec3::new(a.cos(), 0.0, -a.sin()) * if i % 3 == 0 { 0.05 } else { 0.022 };
                    let (p, q) = (Vec3::new(x, foot, z), Vec3::new(x, 3.5, z));
                    for s in [side, -side] {
                        m.quad([p - s, p + s, q + s, q - s], shade(bark, 0.8));
                    }
                }
            }
        }
        _ => {
            m.column(Vec3::ZERO, [0.42, 0.42], 2.7, if low { 4 } else { 7 }, 0.7, trunk);
            let green = [rgb([64, 104, 46]), rgb([78, 118, 52]), rgb([56, 94, 50]), rgb([92, 124, 56])][variant as usize % 4];
            // Golden shower, flame tree and cherry carry their flowers over or instead of the leaves.
            let bloom = [rgb([222, 186, 56]), rgb([190, 64, 38]), rgb([236, 186, 200]), rgb([200, 78, 40])][variant as usize % 4];
            let mix = |k: f32| [0, 1, 2, 3].map(|i| green[i] + (bloom[i] - green[i]) * k);
            let (g, low_g) = match (kind == K::Blossom, variant % 4) {
                (false, _) => (green, green),
                (true, 2) => (bloom, shade(bloom, 0.92)),
                _ => (mix(if low { 0.7 } else { 0.86 }), mix(0.08)),
            };
            let flat = if kind == K::Blossom && variant % 2 == 1 { 0.75 } else { 1.0 };
            if low {
                blob(&mut m, Vec3::Y * 4.1, Vec3::new(4.6, 2.2 * flat, 4.6), g, 5);
            } else {
                blob(&mut m, Vec3::new(0.0, 4.4, 0.0), Vec3::new(4.0 / flat, 2.0 * flat, 3.8 / flat), g, 7);
                blob(&mut m, Vec3::new(1.2, 3.7 + v * 0.1, 0.7), Vec3::new(2.8, 1.4 * flat, 2.7), shade(low_g, 0.9), 6);
                blob(&mut m, Vec3::new(-1.1, 3.9, -0.8), Vec3::new(2.9, 1.5 * flat, 2.8), if kind == K::Blossom && variant % 4 != 2 { mix(0.3) } else { shade(g, 0.95) }, 6);
                if kind == K::Blossom && variant.is_multiple_of(4) {
                    // Hanging clusters.
                    for i in 0..8 {
                        let a = i as f32 * 2.4;
                        let p = Vec3::new(a.sin() * (0.7 + 0.13 * i as f32), 3.1, a.cos() * (0.7 + 0.13 * i as f32));
                        m.column(p, [0.05, 0.05], 0.75, 3, 4.0, bloom);
                    }
                }
            }
        }
    }
    // Crowns move with the wind, the trunk hardly; see `motion.wesl`.
    let (still, full) = if kind == K::Shrub { (0.1, 3.0) } else { (2.2, 6.5) };
    for (p, c) in m.pos.iter().zip(&mut m.col) {
        c[3] = 1.0 - 0.55 * ((p[1] - still) / (full - still)).clamp(0.0, 1.0);
    }
    m
}

/// Everything else that lines the street.
pub fn street_item(kind: tw_core::street_layout::ItemKind, variant: u8) -> Model {
    use tw_core::street_layout::ItemKind as K;
    let mut m = Model::default();
    let steel = rgb(STEEL);
    let b = &mut m.body;
    // Items face -z: towards the street.
    match kind {
        K::StreetLamp => {
            b.column(Vec3::ZERO, [0.2, 0.2], 7.4, 6, 0.6, rgb([104, 112, 112]));
            b.column(Vec3::ZERO, [0.42, 0.42], 0.6, 6, 0.8, rgb([84, 92, 92]));
            b.block(Vec3::new(0.0, 7.3, -0.95), Vec3::new(0.09, 0.09, 2.0), 0.0, 1.0, rgb([104, 112, 112]));
            b.block(Vec3::new(0.0, 7.26, -2.05), Vec3::new(0.3, 0.14, 0.8), 0.0, 0.8, rgb([190, 192, 190]));
            m.glow.quad([Vec3::new(-0.13, 7.25, -2.4), Vec3::new(0.13, 7.25, -2.4), Vec3::new(0.13, 7.25, -1.7), Vec3::new(-0.13, 7.25, -1.7)], [1.0, 0.80, 0.52, 1.0]);
        }
        K::HighwayLamp => {
            b.column(Vec3::ZERO, [0.26, 0.26], 10.5, 6, 0.6, steel);
            b.block(Vec3::new(0.0, 10.4, -1.2), Vec3::new(0.1, 0.1, 2.6), 0.0, 1.0, steel);
            m.glow.quad([Vec3::new(-0.16, 10.38, -2.6), Vec3::new(0.16, 10.38, -2.6), Vec3::new(0.16, 10.38, -1.7), Vec3::new(-0.16, 10.38, -1.7)], [1.0, 0.80, 0.52, 1.0]);
        }
        K::UtilityPole => {
            b.column(Vec3::ZERO, [0.34, 0.34], 9.6, 7, 0.62, rgb([168, 166, 160]));
            for k in 0..3 {
                // Yellow/black warning wrap.
                b.column(Vec3::Y * (0.5 + k as f32 * 0.5), [0.36, 0.36], 0.24, 7, 1.0, rgb([238, 190, 30]));
            }
            for y in [8.3, 9.1] {
                // Cross arms at right angles to the street, whose wires they carry.
                b.block(Vec3::new(0.0, y, 0.0), Vec3::new(0.1, 0.1, 2.0), 0.0, 1.0, steel);
                for z in if y < 9.0 { [-0.6, 0.6, 0.6] } else { [-0.9, 0.0, 0.9] }.into_iter().take(if y < 9.0 { 2 } else { 3 }) {
                    b.column(Vec3::new(0.0, y + 0.1, z), [0.09, 0.09], 0.2, 5, 0.7, rgb([120, 74, 52]));
                }
            }
            if variant.is_multiple_of(3) {
                b.column(Vec3::new(0.42, 6.6, 0.0), [0.56, 0.56], 0.95, 9, 1.0, rgb([146, 150, 150]));
            }
        }
        K::TrafficSignal => {
            b.column(Vec3::ZERO, [0.26, 0.26], 6.2, 7, 0.75, rgb([98, 104, 104]));
            b.block(Vec3::new(-2.4, 6.0, 0.0), Vec3::new(4.9, 0.16, 0.16), 0.0, 1.0, rgb([98, 104, 104]));
            // High-contrast backboard + dark housing + top sun-visors for each vehicle lamp.
            b.block(Vec3::new(-4.1, 5.66, 0.06), Vec3::new(1.76, 0.68, 0.06), 0.0, 1.0, rgb([232, 234, 230]));
            b.block(Vec3::new(-4.1, 5.68, -0.02), Vec3::new(1.66, 0.58, 0.28), 0.0, 1.0, rgb([22, 26, 26]));
            for x in [-4.58f32, -4.10, -3.62] {
                b.block(Vec3::new(x, 6.17, -0.24), Vec3::new(0.42, 0.06, 0.24), 0.0, 1.0, rgb([20, 22, 24]));
            }
            // Larger pedestrian signal housing with top visor.
            b.block(Vec3::new(0.0, 2.34, -0.21), Vec3::new(0.38, 0.80, 0.24), 0.0, 1.0, rgb([22, 26, 26]));
            b.block(Vec3::new(0.0, 3.12, -0.34), Vec3::new(0.38, 0.05, 0.16), 0.0, 1.0, rgb([20, 22, 24]));
        }
        K::BusStop => {
            for x in [-1.8, 1.8] {
                b.block(Vec3::new(x, 0.0, 0.5), Vec3::new(0.1, 2.5, 0.1), 0.0, 1.0, steel);
            }
            b.block(Vec3::new(0.0, 2.5, 0.1), Vec3::new(4.2, 0.12, 1.5), 0.0, 1.0, rgb([60, 98, 92]));
            b.block(Vec3::new(0.0, 0.4, 0.55), Vec3::new(3.5, 1.9, 0.04), 0.0, 1.0, rgb([96, 118, 124]));
            b.block(Vec3::new(0.0, 0.42, 0.28), Vec3::new(2.6, 0.08, 0.36), 0.0, 1.0, rgb([170, 130, 88]));
            b.column(Vec3::new(-2.4, 0.0, -0.2), [0.09, 0.09], 2.9, 6, 1.0, steel);
            m.glow.block(Vec3::new(1.2, 1.75, 0.48), Vec3::new(0.7, 0.34, 0.06), 0.0, 1.0, [1.0, 0.45, 0.05, 1.0]);
        }
        K::BikeDock => {
            b.block(Vec3::new(4.6, 0.0, 0.0), Vec3::new(0.5, 1.7, 0.3), 0.0, 1.0, rgb([250, 196, 20]));
            let bike = bicycle(false).body;
            for k in 0..8 {
                let x = -3.8 + k as f32 * 0.98;
                b.block(Vec3::new(x, 0.0, -0.6), Vec3::new(0.2, 0.8, 0.24), 0.0, 0.8, rgb([224, 226, 226]));
                if (variant >> (k % 8)) & 1 == 0 || k < 3 {
                    b.append(&bike, Vec3::new(x, 0.0, 0.35), 0.0, 1.0, [1.0; 3]);
                }
            }
        }
        K::MetroExit => {
            let g = rgb([110, 134, 142]);
            for s in [-1.0f32, 1.0] {
                b.block(Vec3::new(s * 2.0, 0.0, 1.2), Vec3::new(0.3, 3.0, 6.6), 0.0, 1.0, rgb([206, 206, 200]));
            }
            b.block(Vec3::new(0.0, 3.0, 1.0), Vec3::new(4.8, 0.3, 7.6), 0.0, 1.0, g);
            b.block(Vec3::new(0.0, 0.0, 4.4), Vec3::new(4.2, 3.0, 0.3), 0.0, 1.0, rgb([206, 206, 200]));
            for k in 0..6 {
                b.block(Vec3::new(0.0, 0.0, -1.6 + k as f32 * 0.7), Vec3::new(3.6, 0.06, 0.4), 0.0, 1.0, rgb([90, 90, 92]));
            }
            m.glow.block(Vec3::new(0.0, 2.7, 1.0), Vec3::new(3.0, 0.08, 5.0), 0.0, 1.0, [0.9, 0.95, 1.0, 1.0]);
        }
        K::Scooter => {
            const C: [[u8; 3]; 6] = [[222, 224, 224], [30, 32, 36], [190, 36, 40], [40, 96, 160], [236, 190, 60], [96, 150, 120]];
            m.body = scooter(C[variant as usize % 6], None).body;
        }
        K::ParkedCar => m.body = vehicle(VehicleKind::PrivateCar, variant as usize).body,
        K::VendingMachine => {
            b.block(Vec3::ZERO, Vec3::new(1.05, 1.85, 0.75), 0.0, 1.0, rgb([[206, 40, 40], [40, 90, 180], [236, 236, 232]][variant as usize % 3]));
            m.glow.block(Vec3::new(0.0, 0.85, -0.37), Vec3::new(0.88, 0.85, 0.03), 0.0, 1.0, [0.75, 0.85, 0.95, 1.0]);
        }
        K::Hydrant => {
            b.column(Vec3::ZERO, [0.26, 0.26], 0.62, 8, 0.9, rgb([196, 40, 36]));
            b.dome(Vec3::Y * 0.62, Vec3::new(0.26, 0.13, 0.26), 0.0, 8, rgb([196, 40, 36]));
            b.block(Vec3::Y * 0.36, Vec3::new(0.46, 0.14, 0.14), 0.0, 1.0, rgb([214, 186, 70]));
        }
        K::TransformerBox => {
            b.block(Vec3::ZERO, Vec3::new(1.5, 1.3, 0.8), 0.0, 1.0, rgb([[88, 128, 110], [150, 160, 150], [96, 140, 172], [120, 148, 96]][variant as usize % 4]));
            // Yellow and black hazard stripes around the foot.
            let y = rgb([240, 190, 30]);
            for x in 0..8 {
                let (x0, col) = (-0.75 + x as f32 * 0.1875, if x % 2 == 0 { y } else { rgb([26, 26, 28]) });
                b.quad([Vec3::new(x0 + 0.1875, 0.02, -0.41), Vec3::new(x0, 0.02, -0.41), Vec3::new(x0, 0.3, -0.41), Vec3::new(x0 + 0.1875, 0.3, -0.41)], col);
            }
            // Painted landscape as on many street cabinets.
            if variant & 4 == 0 {
                for (x0, x1, h, col) in [(-0.7, 0.0, 0.42, [86, 142, 92]), (-0.25, 0.7, 0.32, [58, 112, 84]), (-0.72, 0.72, 0.12, [226, 196, 120])] {
                    let (lo, z) = (0.36, -0.408 - h * 0.004);
                    b.flat_tri(Vec3::new(x1, lo, z), Vec3::new(x0, lo, z), Vec3::new((x0 + x1) * 0.5, lo + h, z), rgb(col));
                }
            }
        }
        K::TrashBin => {
            // Blue recycling bin beside a general one.
            b.column(Vec3::new(-0.3, 0.0, 0.0), [0.5, 0.5], 0.9, 8, 1.06, rgb([34, 96, 176]));
            b.column(Vec3::new(0.3, 0.0, 0.0), [0.5, 0.5], 0.9, 8, 1.06, rgb([70, 104, 84]));
        }
        K::PostBox => {
            for (x, c) in [(-0.36, [20, 104, 62]), (0.36, [190, 32, 34])] {
                b.block(Vec3::new(x, 0.0, 0.0), Vec3::new(0.12, 0.45, 0.12), 0.0, 1.0, rgb([90, 94, 96]));
                b.block(Vec3::new(x, 0.42, 0.0), Vec3::new(0.52, 0.86, 0.44), 0.0, 1.0, rgb(c));
                b.block(Vec3::new(x, 1.28, 0.0), Vec3::new(0.56, 0.1, 0.48), 0.0, 0.7, rgb(c));
                b.quad([Vec3::new(x + 0.17, 1.05, -0.225), Vec3::new(x - 0.17, 1.05, -0.225), Vec3::new(x - 0.17, 1.1, -0.225), Vec3::new(x + 0.17, 1.1, -0.225)], rgb(DARK));
                b.quad([Vec3::new(x + 0.14, 0.66, -0.225), Vec3::new(x - 0.14, 0.66, -0.225), Vec3::new(x - 0.14, 0.86, -0.225), Vec3::new(x + 0.14, 0.86, -0.225)], rgb([238, 236, 226]));
            }
        }
        K::RoadWorks => {
            for x in [-0.95, 0.0, 0.95] {
                b.block(Vec3::new(x, 0.15, 0.5), Vec3::new(0.9, 0.85, 0.05), 0.0, 1.0, rgb([232, 168, 30]));
                b.quad([Vec3::new(x + 0.3, 0.45, 0.47), Vec3::new(x - 0.3, 0.45, 0.47), Vec3::new(x - 0.3, 0.65, 0.47), Vec3::new(x + 0.3, 0.65, 0.47)], rgb(DARK));
            }
            for x in [-1.3, -0.1, 1.2] {
                b.block(Vec3::new(x, 0.0, -0.1), Vec3::new(0.38, 0.04, 0.38), 0.0, 1.0, rgb([200, 74, 24]));
                b.column(Vec3::new(x, 0.04, -0.1), [0.26, 0.26], 0.3, 6, 0.65, rgb([226, 84, 26]));
                b.column(Vec3::new(x, 0.34, -0.1), [0.17, 0.17], 0.12, 6, 0.75, rgb([240, 240, 236]));
                b.column(Vec3::new(x, 0.46, -0.1), [0.125, 0.125], 0.2, 6, 0.4, rgb([226, 84, 26]));
            }
            m.glow.block(Vec3::new(0.95, 1.0, 0.5), Vec3::new(0.12, 0.14, 0.1), 0.0, 1.0, [0.9, 0.12, 0.02, 1.0]);
        }
        K::Bollard => {
            b.column(Vec3::ZERO, [0.13, 0.13], 0.85, 6, 1.0, rgb([224, 170, 32]));
            b.column(Vec3::Y * 0.5, [0.14, 0.14], 0.14, 6, 1.0, rgb([32, 32, 34]));
        }
        K::TreePit => {
            // Kerbstones 1.3 m square; the pavement lies about 0.25 m above the ground they stand on.
            for (x, z, w, d) in [(0.0, -0.62, 1.36, 0.12), (0.0, 0.62, 1.36, 0.12), (-0.62, 0.0, 0.12, 1.12), (0.62, 0.0, 0.12, 1.12)] {
                b.block(Vec3::new(x, 0.0, z), Vec3::new(w, 0.38, d), 0.0, 1.0, rgb([168, 164, 156]));
            }
            b.quad([Vec3::new(-0.56, 0.34, 0.56), Vec3::new(0.56, 0.34, 0.56), Vec3::new(0.56, 0.34, -0.56), Vec3::new(-0.56, 0.34, -0.56)], rgb([92, 74, 54]));
        }
        K::ConvexMirror => {
            b.column(Vec3::ZERO, [0.09, 0.09], 2.7, 6, 1.0, rgb([232, 120, 30]));
            b.block(Vec3::new(0.0, 2.3, -0.06), Vec3::new(0.76, 0.76, 0.08), 0.0, 1.0, rgb([232, 120, 30]));
            b.block(Vec3::new(0.0, 2.38, -0.11), Vec3::new(0.6, 0.6, 0.04), 0.0, 1.0, rgb([150, 176, 190]));
        }
        K::EtagGantry => {
            let blue = rgb([36, 98, 168]);
            b.column(Vec3::ZERO, [0.34, 0.34], 6.8, 6, 0.85, blue);
            b.block(Vec3::new(0.0, 6.45, -4.6), Vec3::new(0.36, 0.48, 9.4), 0.0, 1.0, steel);
            for z in [-2.6, -5.2, -7.8] {
                b.block(Vec3::new(0.0, 6.1, z), Vec3::new(0.42, 0.32, 0.34), 0.0, 1.0, rgb([220, 224, 228]));
                m.glow.block(Vec3::new(0.0, 5.9, z), Vec3::new(0.3, 0.06, 0.22), 0.0, 1.0, [0.25, 0.95, 1.0, 1.0]);
            }
        }
        K::CmsBoard => {
            b.column(Vec3::ZERO, [0.32, 0.32], 6.6, 6, 0.85, steel);
            b.block(Vec3::new(0.0, 6.2, -4.2), Vec3::new(0.28, 0.28, 8.6), 0.0, 1.0, steel);
            b.block(Vec3::new(0.0, 5.5, -5.4), Vec3::new(0.42, 1.55, 5.2), 0.0, 1.0, rgb([24, 28, 30]));
            for y in [5.85, 5.45, 5.05] {
                m.glow.block(Vec3::new(0.23, y, -5.4), Vec3::new(0.04, 0.14, 4.1), 0.0, 1.0, [1.0, 0.62, 0.08, 1.0]);
                m.glow.block(Vec3::new(-0.23, y, -5.4), Vec3::new(0.04, 0.14, 4.1), 0.0, 1.0, [0.22, 0.96, 0.38, 1.0]);
            }
        }
        K::KmPost => {
            b.block(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.1, 0.9, 0.1), 0.0, 1.0, steel);
            b.block(Vec3::new(0.0, 0.82, 0.0), Vec3::new(0.46, 0.56, 0.06), 0.0, 1.0, rgb([12, 122, 72]));
            b.block(Vec3::new(0.0, 0.84, 0.04), Vec3::new(0.36, 0.24, 0.02), 0.0, 1.0, rgb([244, 246, 244]));
        }
        K::CrashBarrel => {
            for (x, z) in [(0.0, 0.0), (-0.42, -0.78), (0.42, -0.78)] {
                b.column(Vec3::new(x, 0.0, z), [0.58, 0.58], 0.95, 8, 1.0, rgb([238, 186, 22]));
                b.column(Vec3::new(x, 0.34, z), [0.60, 0.60], 0.18, 8, 1.0, rgb([24, 24, 26]));
                b.column(Vec3::new(x, 0.68, z), [0.60, 0.60], 0.16, 8, 1.0, rgb([24, 24, 26]));
            }
        }
        K::HeightBar => {
            let yel = rgb([236, 186, 24]);
            b.column(Vec3::ZERO, [0.22, 0.22], 4.5, 6, 1.0, yel);
            b.block(Vec3::new(0.0, 4.2, -3.4), Vec3::new(0.24, 0.34, 7.0), 0.0, 1.0, yel);
            for z in [-1.2, -2.8, -4.4, -6.0] {
                b.block(Vec3::new(0.0, 4.2, z), Vec3::new(0.27, 0.34, 0.55), 0.0, 1.0, rgb([24, 24, 26]));
            }
            // Overhead clearance caption plate ("4.2M") and twin amber portal warning beacons.
            b.block(Vec3::new(0.16, 4.2, -3.4), Vec3::new(0.08, 0.56, 2.2), 0.0, 1.0, rgb([244, 246, 242]));
            b.block(Vec3::new(0.21, 4.2, -3.4), Vec3::new(0.03, 0.42, 1.9), 0.0, 1.0, rgb([206, 36, 32]));
            m.glow.block(Vec3::new(0.24, 4.2, -3.4), Vec3::new(0.02, 0.22, 1.4), 0.0, 1.0, [1.0, 0.94, 0.72, 1.0]);
            for z in [-0.45, -6.35] {
                m.glow.column(Vec3::new(0.0, 4.58, z), [0.26, 0.26], 0.28, 8, 1.0, [1.0, 0.68, 0.10, 1.0]);
            }
        }
        K::TunnelLamp => {
            b.block(Vec3::new(0.0, 4.25, -0.2), Vec3::new(0.18, 0.14, 0.55), 0.0, 1.0, steel);
            m.glow.block(Vec3::new(0.0, 4.18, -0.25), Vec3::new(0.16, 0.06, 0.5), 0.0, 1.0, [1.0, 0.72, 0.22, 1.0]);
        }
        K::EmergencyBox => {
            b.block(Vec3::new(0.0, 1.05, 0.0), Vec3::new(0.28, 0.92, 0.58), 0.0, 1.0, rgb([230, 118, 22]));
            m.glow.block(Vec3::new(0.0, 1.98, 0.0), Vec3::new(0.12, 0.34, 0.44), 0.0, 1.0, [0.16, 0.98, 0.42, 1.0]);
        }
        K::RampMeter => {
            b.column(Vec3::ZERO, [0.14, 0.14], 3.1, 6, 0.9, steel);
            b.block(Vec3::new(0.0, 2.55, 0.0), Vec3::new(0.32, 0.62, 0.24), 0.0, 1.0, rgb([24, 26, 28]));
            m.glow.block(Vec3::new(0.0, 2.72, -0.14), Vec3::new(0.18, 0.18, 0.04), 0.0, 1.0, [1.0, 0.18, 0.14, 1.0]);
            m.glow.block(Vec3::new(0.0, 2.40, -0.14), Vec3::new(0.18, 0.18, 0.04), 0.0, 1.0, [0.18, 0.98, 0.32, 1.0]);
        }
        K::SpeedCam => {
            b.column(Vec3::ZERO, [0.16, 0.16], 3.2, 6, 0.9, rgb([198, 202, 204]));
            b.block(Vec3::new(0.0, 2.85, 0.0), Vec3::new(0.46, 0.64, 0.36), 0.0, 1.0, rgb([230, 232, 230]));
            b.block(Vec3::new(0.0, 3.0, -0.20), Vec3::new(0.18, 0.18, 0.04), 0.0, 1.0, rgb([24, 26, 30]));
            b.block(Vec3::new(0.0, 1.55, -0.1), Vec3::new(0.44, 0.44, 0.06), 0.0, 1.0, rgb([236, 186, 24]));
        }
        K::SteelPlate => {
            b.block(Vec3::new(0.0, 0.0, 0.0), Vec3::new(2.2, 0.03, 1.5), 0.0, 1.0, rgb([76, 80, 84]));
            for z in [-0.55, 0.0, 0.55] {
                b.block(Vec3::new(0.0, 0.03, z), Vec3::new(2.1, 0.015, 0.08), 0.0, 1.0, rgb([104, 108, 112]));
            }
        }
        K::FuelPump => {
            // Concrete pump island, twin CPC-style red/blue/white dispensers, canopy, and 92/95/98 price pylon.
            let (concrete, red, blue, white) = (rgb([162, 162, 158]), rgb([206, 40, 36]), rgb([28, 86, 178]), rgb([238, 240, 242]));
            b.block(Vec3::new(0.0, 0.0, 0.0), Vec3::new(5.6, 0.22, 1.35), 0.0, 1.0, concrete);
            for x in [-1.45, 1.45] {
                b.block(Vec3::new(x, 0.22, 0.0), Vec3::new(0.76, 1.75, 0.54), 0.0, 1.0, white);
                b.block(Vec3::new(x, 1.52, 0.0), Vec3::new(0.79, 0.34, 0.57), 0.0, 1.0, if x < 0.0 { red } else { blue });
                b.block(Vec3::new(x, 0.22, 0.0), Vec3::new(0.8, 0.28, 0.58), 0.0, 1.0, rgb(DARK));
                m.glow.block(Vec3::new(x, 1.24, -0.28), Vec3::new(0.46, 0.22, 0.04), 0.0, 1.0, [0.95, 0.98, 0.85, 1.0]);
                // Nozzle hose side loop.
                b.block(Vec3::new(x + 0.44, 0.88, 0.0), Vec3::new(0.08, 0.72, 0.08), 0.0, 1.0, rgb(RUBBER));
            }
            // Twin canopy columns and illuminated roof fascia.
            for x in [-2.35, 2.35] {
                b.column(Vec3::new(x, 0.22, 0.0), [0.34, 0.34], 4.25, 6, 1.0, white);
            }
            b.block(Vec3::new(0.0, 4.45, 0.0), Vec3::new(7.4, 0.72, 4.4), 0.0, 1.0, white);
            m.glow.block(Vec3::new(0.0, 4.62, -2.23), Vec3::new(7.2, 0.24, 0.05), 0.0, 1.0, [1.0, 0.22, 0.16, 1.0]);
            m.glow.block(Vec3::new(0.0, 4.86, -2.23), Vec3::new(7.2, 0.16, 0.05), 0.0, 1.0, [0.16, 0.48, 1.0, 1.0]);
            // Price totem pylon (92 / 95 / 98).
            b.block(Vec3::new(3.9, 0.0, -0.8), Vec3::new(0.92, 4.1, 0.24), 0.0, 1.0, blue);
            for (k, c) in [[0.2, 0.96, 0.36, 1.0], [1.0, 0.78, 0.16, 1.0], [1.0, 0.22, 0.18, 1.0]].into_iter().enumerate() {
                m.glow.block(Vec3::new(3.9, 1.85 + k as f32 * 0.65, -0.94), Vec3::new(0.68, 0.36, 0.04), 0.0, 1.0, c);
            }
        }
        K::BatterySwap => {
            // GoStation-style dark charcoal cabinet with glowing green battery slot grid.
            b.block(Vec3::new(0.0, 0.0, 0.0), Vec3::new(1.55, 1.85, 0.62), 0.0, 1.0, rgb([36, 40, 42]));
            m.glow.block(Vec3::new(0.0, 1.66, -0.32), Vec3::new(1.36, 0.18, 0.04), 0.0, 1.0, [0.22, 0.96, 0.38, 1.0]);
            for row in 0..3 {
                for col in 0..4 {
                    let x = -0.46 + col as f32 * 0.31;
                    let y = 0.46 + row as f32 * 0.34;
                    let lit = if (row + col + usize::from(variant)) % 5 == 0 {
                        [0.98, 0.72, 0.14, 1.0]
                    } else {
                        [0.24, 0.96, 0.36, 1.0]
                    };
                    m.glow.block(Vec3::new(x, y, -0.32), Vec3::new(0.18, 0.12, 0.04), 0.0, 1.0, lit);
                }
            }
        }
        K::EmergencyBay => {
            b.column(Vec3::ZERO, [0.12, 0.12], 2.5, 6, 1.0, rgb([236, 186, 24]));
            b.block(Vec3::new(0.0, 2.35, 0.0), Vec3::new(0.12, 0.62, 0.88), 0.0, 1.0, rgb([12, 128, 72]));
            m.glow.block(Vec3::new(-0.07, 2.35, 0.0), Vec3::new(0.04, 0.44, 0.68), 0.0, 1.0, [0.18, 0.98, 0.48, 1.0]);
        }
        K::ParkingMeter => {
            // Smart solar roadside parking pillar with status LED.
            b.column(Vec3::ZERO, [0.14, 0.14], 1.55, 6, 0.95, rgb([46, 50, 56]));
            b.block(Vec3::new(0.0, 1.55, 0.0), Vec3::new(0.28, 0.08, 0.28), 0.0, 1.0, rgb([26, 36, 60]));
            let led = if variant.is_multiple_of(2) { [0.18, 0.96, 0.42, 1.0] } else { [1.0, 0.62, 0.12, 1.0] };
            m.glow.block(Vec3::new(0.0, 1.38, -0.09), Vec3::new(0.14, 0.08, 0.04), 0.0, 1.0, led);
        }
        K::SpeedBump => {
            for k in -2..=2 {
                let col = if k % 2 == 0 { rgb([238, 190, 24]) } else { rgb([28, 30, 32]) };
                b.block(Vec3::new(k as f32 * 0.65, 0.0, 0.0), Vec3::new(0.64, 0.08, 0.42), 0.0, 0.72, col);
            }
        }
        K::Pothole => {
            b.block(Vec3::new(0.0, 0.01, 0.0), Vec3::new(0.85, 0.02, 0.62), 0.2, 1.0, rgb([30, 30, 34]));
            b.block(Vec3::new(0.08, 0.015, 0.05), Vec3::new(0.55, 0.018, 0.42), -0.3, 1.0, rgb([18, 18, 22]));
        }
        _ => return crate::scenery::item(kind, variant),
    }
    m
}

/// Hipped roof with a sagging slope and lifted corners.
pub fn swallowtail_roof(m: &mut MeshBuf, c: Vec3, s: Vec3, ridge: f32, col: [f32; 4]) {
    let (hx, hz) = (s.x * 0.5, s.z * 0.5);
    let levels = [(1.0f32, 0.0f32), (0.72, 0.24), (0.42, 0.56), (0.0, 1.0)];
    let at = |k: f32, y: f32, sx: f32, sz: f32, lift: f32| c + Vec3::new(sx * (hx * ridge * (1.0 - k) + hx * k), y * s.y + lift, sz * hz * k);
    let up = (s.y * 0.16).min(1.6);
    for w in levels.windows(2) {
        let ((k0, y0), (k1, y1)) = (w[0], w[1]);
        let e = |k: f32| if k >= 1.0 { up } else { 0.0 };
        let lo = [at(k0, y0, -1.0, 1.0, e(k0)), at(k0, y0, 1.0, 1.0, e(k0)), at(k0, y0, 1.0, -1.0, e(k0)), at(k0, y0, -1.0, -1.0, e(k0))];
        let hi = [at(k1, y1, -1.0, 1.0, 0.0), at(k1, y1, 1.0, 1.0, 0.0), at(k1, y1, 1.0, -1.0, 0.0), at(k1, y1, -1.0, -1.0, 0.0)];
        for i in 0..4 {
            let j = (i + 1) % 4;
            if k0 >= 1.0 {
                // Eaves dip between the corners.
                let mid = (lo[i] + lo[j]) * 0.5 - Vec3::Y * up;
                let hm = (hi[i] + hi[j]) * 0.5;
                m.quad([lo[i], mid, hm, hi[i]], col);
                m.quad([mid, lo[j], hi[j], hm], col);
                m.quad([mid, lo[i], hi[i] - Vec3::Y * s.y * 0.2, hm - Vec3::Y * s.y * 0.2], shade(col, 0.4));
                m.quad([lo[j], mid, hm - Vec3::Y * s.y * 0.2, hi[j] - Vec3::Y * s.y * 0.2], shade(col, 0.4));
            } else {
                m.quad([lo[i], lo[j], hi[j], hi[i]], col);
            }
        }
    }
    m.block(c + Vec3::Y * (s.y * 0.97), Vec3::new(s.x * ridge * 1.04, s.y * 0.10, s.z * 0.03 + 0.3), 0.0, 1.0, shade(col, 0.72));
}

/// `(solid, glass with facade UVs, glow)` geometry of a landmark, front towards +z.
pub fn landmark(l: &Landmark) -> (MeshBuf, MeshBuf, MeshBuf) {
    let (mut solid, mut glass, mut glow) = (MeshBuf::default(), MeshBuf::default(), MeshBuf::default());
    for p in &l.parts {
        let c = Vec3::from_array(p.at);
        let s = Vec3::from_array(p.size);
        let col = rgb(p.color);
        let rot = p.yaw_deg.to_radians();
        if p.finish == Finish::Glass {
            let (sides, top) = match p.shape {
                PartShape::Block { top } => (4, top),
                PartShape::Column { sides, top } => (sides as usize, top),
                _ => (4, 1.0),
            };
            let ring = |k: f32, y: f32, i: usize| {
                let a = (i as f32 - 0.5) / sides as f32 * std::f32::consts::TAU;
                // A square prism inscribed so its faces match `size`.
                let q = if sides == 4 { std::f32::consts::SQRT_2 } else { 1.0 };
                c + Quat::from_rotation_y(rot) * Vec3::new(a.sin() * s.x * 0.5 * k * q, y, a.cos() * s.z * 0.5 * k * q)
            };
            let v = (s.y / 4.0).round().max(1.0) / crate::textures::FACADE_FLOORS;
            let tint = [col[0] * 1.5 + 0.35, col[1] * 1.5 + 0.35, col[2] * 1.5 + 0.35, 1.0];
            for i in 0..sides {
                let q = [ring(1.0, 0.0, i), ring(1.0, 0.0, i + 1), ring(top, s.y, i + 1), ring(top, s.y, i)];
                let u = ((q[1] - q[0]).length() / 3.6).round().max(1.0) / crate::textures::FACADE_BAYS;
                glass.quad_uv(q, [[0.0, 0.0], [u, 0.0], [u, -v], [0.0, -v]], [tint; 4]);
                solid.flat_tri(c + Vec3::Y * s.y, ring(top, s.y, i), ring(top, s.y, i + 1), rgb([120, 124, 126]));
            }
            continue;
        }
        let m = if p.finish == Finish::Lit { &mut glow } else { &mut solid };
        match p.shape {
            PartShape::Block { top } => m.block(c, s, rot, top, col),
            PartShape::Column { sides, top } => m.column(c, [s.x, s.z], s.y, sides as usize, top, col),
            PartShape::Dome => m.dome(c, s, 0.0, 16, col),
            PartShape::Beam { to } => crate::cockpit::beam(m, c, Vec3::from_array(to), s.x, s.y, col),
            PartShape::Roof { ridge } => swallowtail_roof(m, c, s, ridge, col),
            PartShape::Ring => {
                let seg = 40;
                let (r, w) = (s.x * 0.5, s.x * 0.022 + 0.15);
                for i in 0..seg {
                    let a = |k: usize| k as f32 / seg as f32 * std::f32::consts::TAU;
                    let p = |k: usize, rr: f32, z: f32| c + Vec3::new(a(k).sin() * rr, r - a(k).cos() * rr, z);
                    let z = s.z * 0.5;
                    m.quad([p(i, r - w, z), p(i, r, z), p(i + 1, r, z), p(i + 1, r - w, z)], col);
                    m.quad([p(i, r, -z), p(i, r - w, -z), p(i + 1, r - w, -z), p(i + 1, r, -z)], col);
                    m.quad([p(i, r, z), p(i, r, -z), p(i + 1, r, -z), p(i + 1, r, z)], col);
                    m.quad([p(i, r - w, -z), p(i, r - w, z), p(i + 1, r - w, z), p(i + 1, r - w, -z)], col);
                }
            }
        }
    }
    (solid, glass, glow)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crowns_sway_and_trunks_and_vehicles_do_not() {
        use tw_core::street_layout::ItemKind as K;
        for kind in [K::Tree, K::Palm, K::Banyan, K::Blossom, K::Bamboo, K::BetelPalm, K::Conifer] {
            for low in [false, true] {
                let m = tree(kind, 0, low);
                assert!(m.triangles() < if low { 80 } else { 480 }, "{kind:?} {low}: {}", m.triangles());
                assert!(m.pos.iter().zip(&m.col).all(|(p, c)| if p[1] < 2.0 { c[3] == 1.0 } else { c[3] > 0.4 }));
                assert!(m.col.iter().any(|c| c[3] < 0.8), "{kind:?}");
            }
        }
        // Wheels know their axle: every vertex lies one radius from it at most.
        let m = vehicle(VehicleKind::PrivateCar, 0).body;
        let mut wheels = 0;
        for i in 0..m.pos.len() {
            let (code, [z, r]) = (m.col[i][3], m.uv[i]);
            assert!(code >= 1.0);
            if code > 1.0 {
                wheels += 1;
                assert!((m.pos[i][1] - r).hypot(m.pos[i][2] - z) < r + 1e-3);
                assert!((m.pos[i][0] - (code - if z < 0.0 { 14.0 } else { 4.0 })).abs() < 0.12);
            }
        }
        assert!(wheels > 100);
    }

    #[test]
    fn prototypes_stay_within_their_polygon_budgets() {
        let tris = |m: &Model| m.body.triangles() + m.glow.triangles();
        assert!(tris(&vehicle(VehicleKind::PrivateCar, 0)) < 500);
        assert!(tris(&vehicle(VehicleKind::Scooter125cc, 1)) < 500);
        for v in 0..VEHICLE_VARIANTS {
            for k in [VehicleKind::PrivateCar, VehicleKind::Truck, VehicleKind::SedanTaxi, VehicleKind::CityBus] {
                assert!(tris(&vehicle(k, v)) < 620, "{k:?} {v}: {}", tris(&vehicle(k, v)));
            }
            assert!(tris(&rainy_scooter(v)) < 500);
        }
        for look in 0..PERSON_LOOKS {
            assert!(tris(&person(look, 3, true)) < 480 && tris(&sitting_person(look)) < 420);
        }
        assert!(tree(tw_core::street_layout::ItemKind::Tree, 0, true).triangles() < 60);
        for l in tw_core::landmarks::all() {
            let (a, b, c) = landmark(l);
            let n = a.triangles() + b.triangles() + c.triangles();
            assert!(n > 20 && n < 9_000, "{} has {n} triangles", l.name);
        }
    }
}
