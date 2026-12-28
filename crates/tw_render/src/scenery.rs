//! Prototypes of market stalls, benches, courts, boats and wave breakers. They stand on y = 0 and face -z.

use bevy::prelude::*;
use tw_core::street_layout::{ItemKind, COURT_M};

use crate::cockpit::beam;
use crate::mesh_kit::{rgb, shade, MeshBuf};
use crate::props::Model;

const STEEL: [u8; 3] = [150, 154, 158];
const BULB: [f32; 4] = [1.0, 0.78, 0.42, 1.0];

pub fn item(kind: ItemKind, variant: u8) -> Model {
    let mut m = Model::default();
    match kind {
        ItemKind::Bench => bench(&mut m.body),
        ItemKind::FoodStall => stall(&mut m, variant),
        ItemKind::TempleCourt => temple_court(&mut m),
        ItemKind::Tetrapods => tetrapods(&mut m.body, variant),
        ItemKind::Boat => boat(&mut m, variant),
        ItemKind::Court => court(&mut m.body),
        _ => {}
    }
    m
}

fn bench(m: &mut MeshBuf) {
    let (wood, iron) = (rgb([150, 104, 62]), rgb([70, 74, 76]));
    for z in [-0.12, 0.13] {
        m.block(Vec3::new(0.0, 0.42, z), Vec3::new(1.7, 0.05, 0.23), 0.0, 1.0, wood);
    }
    for y in [0.62, 0.80] {
        m.block(Vec3::new(0.0, y, 0.30), Vec3::new(1.7, 0.13, 0.05), 0.0, 1.0, wood);
    }
    for x in [-0.7, 0.7] {
        m.block(Vec3::new(x, 0.0, 0.02), Vec3::new(0.07, 0.42, 0.44), 0.0, 1.0, iron);
        m.block(Vec3::new(x, 0.42, 0.33), Vec3::new(0.06, 0.52, 0.05), 0.0, 1.0, iron);
    }
}

/// Cart with a striped canopy, food on the counter and bulbs along the edge.
fn stall(m: &mut Model, variant: u8) {
    const CLOTH: [[u8; 3]; 6] = [[206, 48, 40], [36, 104, 170], [232, 150, 36], [44, 138, 92], [188, 52, 110], [230, 204, 70]];
    let v = variant as usize;
    let (cloth, pale, steel) = (rgb(CLOTH[v % 6]), rgb([238, 234, 222]), rgb(STEEL));
    let b = &mut m.body;
    b.block(Vec3::new(0.0, 0.12, 0.05), Vec3::new(2.3, 0.8, 0.8), 0.0, 1.0, rgb([[176, 180, 182], [168, 60, 44], [92, 66, 46]][v % 3]));
    b.block(Vec3::new(0.0, 0.92, 0.0), Vec3::new(2.45, 0.05, 1.0), 0.0, 1.0, steel);
    for x in [-1.12, 1.12] {
        for z in [-0.5, 0.55] {
            b.block(Vec3::new(x, 0.0, z), Vec3::new(0.05, 2.35, 0.05), 0.0, 1.0, steel);
        }
    }
    // Canopy in stripes, falling towards the customers.
    for i in 0..6 {
        let (x0, x1) = (-1.3 + i as f32 * 2.6 / 6.0, -1.3 + (i + 1) as f32 * 2.6 / 6.0);
        let c = if i % 2 == 0 { cloth } else { pale };
        let (f, k) = (Vec3::new(0.0, 2.2, -0.95), Vec3::new(0.0, 2.55, 0.7));
        let p = |x: f32, q: Vec3| Vec3::new(x, q.y, q.z);
        b.quad([p(x0, f), p(x1, f), p(x1, k), p(x0, k)].map(|q| q + Vec3::Y * 0.02), c);
        // Seen from below the cloth is lit by the bulbs.
        m.glow.quad([p(x0, k), p(x1, k), p(x1, f), p(x0, f)], [c[0] * 0.5, c[1] * 0.36, c[2] * 0.2, 1.0]);
        let d = Vec3::Y * 0.22;
        b.quad([p(x1, f) - d, p(x0, f) - d, p(x0, f), p(x1, f)], c);
    }
    // Pots, trays and a price board.
    match v % 4 {
        0 => {
            b.column(Vec3::new(-0.6, 0.97, 0.05), [0.55, 0.55], 0.34, 8, 1.0, shade(steel, 1.15));
            b.column(Vec3::new(0.1, 0.97, 0.05), [0.5, 0.5], 0.26, 8, 1.0, shade(steel, 0.9));
        }
        1 => {
            for (i, x) in [-0.8f32, -0.3, 0.2, 0.7].into_iter().enumerate() {
                b.block(Vec3::new(x, 0.97, -0.1), Vec3::new(0.42, 0.12, 0.6), 0.0, 0.9, rgb([[214, 90, 50], [196, 150, 70], [150, 60, 40], [120, 160, 70]][i]));
            }
        }
        2 => {
            b.block(Vec3::new(-0.3, 0.97, 0.05), Vec3::new(1.2, 0.1, 0.6), 0.0, 1.0, rgb([40, 40, 42]));
            for i in 0..5 {
                b.block(Vec3::new(-0.75 + i as f32 * 0.22, 1.07, -0.02), Vec3::new(0.1, 0.06, 0.42), 0.0, 1.0, rgb([176, 96, 48]));
            }
        }
        _ => {
            for i in 0..5 {
                b.column(Vec3::new(-0.85 + i as f32 * 0.42, 0.97, 0.0), [0.24, 0.24], 0.4, 6, 1.1, rgb([[236, 190, 60], [226, 90, 60], [120, 180, 80], [180, 70, 120], [240, 236, 226]][i]));
            }
        }
    }
    m.glow.block(Vec3::new(0.0, 2.34, -0.97), Vec3::new(1.9, 0.34, 0.06), 0.0, 1.0, [[0.9, 0.14, 0.05, 1.0], [0.95, 0.62, 0.1, 1.0], [0.85, 0.8, 0.62, 1.0]][v % 3]);
    for i in 0..5 {
        m.glow.column(Vec3::new(-1.0 + i as f32 * 0.5, 1.84, -0.8), [0.09, 0.09], 0.13, 5, 0.6, BULB);
    }
    if v.is_multiple_of(3) {
        // A string of bulbs over the lane.
        let (a, c) = (Vec3::new(1.2, 2.6, -0.6), Vec3::new(-0.8, 3.9, -7.0));
        for i in 0..9 {
            let t = i as f32 / 8.0;
            let p = a.lerp(c, t) - Vec3::Y * 1.4 * t * (1.0 - t) + Vec3::Y * 1.4 * t.min(0.4);
            m.glow.column(p, [0.1, 0.1], 0.14, 4, 0.6, BULB);
        }
    }
}

/// Bronze burner under a little roof with a guardian lion on either side.
fn temple_court(m: &mut Model) {
    let (b, bronze, stone) = (&mut m.body, rgb([128, 98, 52]), rgb([172, 166, 154]));
    b.column(Vec3::ZERO, [0.7, 0.7], 0.5, 6, 0.7, bronze);
    b.column(Vec3::Y * 0.5, [0.7, 0.7], 0.55, 10, 1.7, bronze);
    b.column(Vec3::Y * 1.05, [1.24, 1.24], 0.08, 10, 1.0, rgb([206, 164, 74]));
    for a in 0..3 {
        let r = Vec3::new((a as f32 * 2.1).sin(), 0.0, (a as f32 * 2.1).cos()) * 0.55;
        b.block(r + Vec3::Y * 1.1, Vec3::new(0.07, 0.9, 0.07), 0.0, 1.0, rgb([176, 44, 34]));
    }
    b.column(Vec3::Y * 2.0, [1.9, 1.9], 0.5, 6, 0.12, rgb([206, 112, 38]));
    // Smouldering incense.
    for i in 0..7 {
        let p = Vec3::new((i as f32 * 1.7).sin() * 0.25, 1.1, (i as f32 * 2.3).cos() * 0.25);
        b.block(p, Vec3::new(0.02, 0.42, 0.02), 0.0, 1.0, rgb([196, 120, 60]));
        m.glow.block(p + Vec3::Y * 0.42, Vec3::splat(0.03), 0.0, 1.0, [1.0, 0.25, 0.04, 1.0]);
    }
    for s in [-1.0f32, 1.0] {
        let c = Vec3::new(s * 2.3, 0.0, -0.4);
        b.block(c, Vec3::new(0.7, 0.7, 1.0), 0.0, 0.94, shade(stone, 0.85));
        b.dome(c + Vec3::new(0.0, 0.7, 0.1), Vec3::new(0.52, 0.62, 0.72), 0.0, 8, stone);
        b.dome(c + Vec3::new(0.0, 1.32, -0.18), Vec3::new(0.5, 0.26, 0.5), -1.0, 8, stone);
        b.block(c + Vec3::new(0.0, 1.16, -0.48), Vec3::new(0.26, 0.16, 0.16), 0.0, 0.9, shade(stone, 0.9));
        for x in [-0.15, 0.15] {
            b.block(c + Vec3::new(x, 0.7, -0.32), Vec3::new(0.13, 0.42, 0.14), 0.0, 1.0, stone);
        }
    }
}

/// One tetrapod: four stubby legs around the origin.
fn tetrapod(col: [f32; 4]) -> MeshBuf {
    let mut leg = MeshBuf::default();
    leg.column(Vec3::ZERO, [0.95, 0.95], 1.15, 5, 0.62, col);
    let mut m = MeshBuf::default();
    let dirs = [Vec3::Y, Vec3::new(0.94, -0.33, 0.0), Vec3::new(-0.47, -0.33, 0.82), Vec3::new(-0.47, -0.33, -0.82)];
    for d in dirs {
        let q = Quat::from_rotation_arc(Vec3::Y, d.normalize());
        let base = m.pos.len() as u32;
        m.pos.extend(leg.pos.iter().map(|p| (q * Vec3::from_array(*p)).to_array()));
        m.nor.extend(leg.nor.iter().map(|p| (q * Vec3::from_array(*p)).to_array()));
        m.uv.extend_from_slice(&leg.uv);
        m.col.extend_from_slice(&leg.col);
        m.idx.extend(leg.idx.iter().map(|i| i + base));
    }
    m
}

fn tetrapods(m: &mut MeshBuf, variant: u8) {
    let one = tetrapod(rgb([158, 156, 148]));
    let v = f32::from(variant % 4);
    // Two rows along the shore and one on top, 8 m wide.
    for (i, (x, y, z)) in [(-3.0, 0.45, -1.2), (-0.9, 0.35, -1.6), (1.3, 0.5, -1.1), (3.3, 0.4, -1.5), (-2.0, 0.8, 0.7), (0.4, 0.9, 0.9), (2.5, 0.8, 0.6), (0.3, 1.7, -0.3)].into_iter().enumerate() {
        let turn = i as f32 * 1.9 + v * 0.8;
        let k = 0.9 + 0.1 * (i as f32 * 2.3).sin();
        // Wet and dark at the foot.
        m.append(&one, Vec3::new(x, y, z), turn, 1.0, [k * (0.75 + y * 0.2); 3]);
    }
}

/// Fishing boat with squid lamps, or a sampan with an outboard motor.
fn boat(m: &mut Model, variant: u8) {
    const HULL: [[u8; 3]; 4] = [[42, 98, 160], [226, 226, 220], [40, 130, 110], [190, 60, 48]];
    let col = rgb(HULL[variant as usize % 4]);
    let big = variant % 2 == 1;
    let (l, w, h) = if big { (5.6, 1.6, 1.15) } else { (2.7, 0.72, 0.42) };
    let b = &mut m.body;
    // Hull between deck line and keel, bow at -z.
    let deck = [(-l, 0.0), (-l * 0.55, w * 0.72), (0.0, w), (l * 0.9, w * 0.86)];
    for s in [-1.0f32, 1.0] {
        for q in deck.windows(2) {
            let top = |p: (f32, f32)| Vec3::new(s * p.1, h + 0.12 * (p.0 / l).powi(2) * h * 3.0, p.0);
            let keel = |p: (f32, f32)| Vec3::new(s * p.1 * 0.55, -0.45, p.0 * 0.9);
            let f = [top(q[0]), top(q[1]), keel(q[1]), keel(q[0])];
            b.quad(if s > 0.0 { f } else { [f[3], f[2], f[1], f[0]] }, col);
            let (r0, r1) = (top(q[0]) + Vec3::Y * 0.02, top(q[1]) + Vec3::Y * 0.02);
            beam(b, r0, r1, 0.12, 0.1, rgb([236, 236, 230]));
            let mid = |p: (f32, f32)| Vec3::new(0.0, h * 0.72, p.0);
            let d = [mid(q[0]), mid(q[1]), Vec3::new(s * q[1].1 * 0.8, h * 0.72, q[1].0), Vec3::new(s * q[0].1 * 0.8, h * 0.72, q[0].0)];
            b.quad(if s > 0.0 { d } else { [d[3], d[2], d[1], d[0]] }, rgb([150, 128, 96]));
        }
    }
    let (z, tw) = (l * 0.9, w * 0.86);
    b.quad([Vec3::new(-tw * 0.55, -0.45, z * 0.9), Vec3::new(tw * 0.55, -0.45, z * 0.9), Vec3::new(tw, h * 1.3, z), Vec3::new(-tw, h * 1.3, z)], shade(col, 0.85));
    if big {
        b.block(Vec3::new(0.0, h * 0.7, 1.6), Vec3::new(1.9, 2.0, 2.4), 0.0, 0.94, rgb([234, 234, 228]));
        b.block(Vec3::new(0.0, h * 0.7 + 1.1, 1.55), Vec3::new(1.96, 0.55, 2.45), 0.0, 1.0, rgb([44, 56, 66]));
        b.block(Vec3::new(0.0, h * 0.7 + 2.0, 1.6), Vec3::new(2.2, 0.1, 2.7), 0.0, 1.0, col);
        b.column(Vec3::new(0.0, h, -2.2), [0.14, 0.14], 4.2, 5, 0.7, rgb(STEEL));
        b.column(Vec3::new(0.0, h + 2.7, 1.8), [0.1, 0.1], 2.2, 5, 0.7, rgb(STEEL));
        beam(b, Vec3::new(0.0, h + 3.8, -2.2), Vec3::new(0.0, h + 3.8, 1.8), 0.05, 0.05, rgb(STEEL));
        for i in 0..7 {
            m.glow.dome(Vec3::new(0.0, h + 3.6, -1.9 + i as f32 * 0.58), Vec3::new(0.26, 0.16, 0.26), -1.0, 5, [0.92, 0.96, 0.86, 1.0]);
        }
    } else {
        for z in [-0.9, 0.7] {
            b.block(Vec3::new(0.0, h * 0.72, z), Vec3::new(w * 1.6, 0.14, 0.3), 0.0, 1.0, rgb([168, 132, 88]));
        }
        b.block(Vec3::new(0.0, 0.1, l * 0.95), Vec3::new(0.3, 0.75, 0.34), 0.0, 0.9, rgb([40, 42, 46]));
    }
}

/// Green and red surface with white lines and a basket at both ends.
fn court(m: &mut MeshBuf) {
    let (white, green, red) = (rgb([232, 232, 226]), rgb([64, 124, 92]), rgb([168, 82, 62]));
    let [l, w] = COURT_M;
    m.block(Vec3::new(0.0, -0.9, 0.0), Vec3::new((w + 1.5) * 2.0, 0.94, (l + 2.0) * 2.0), 0.0, 1.0, green);
    let mut flat = |x: [f32; 2], z: [f32; 2], y: f32, c: [f32; 4]| m.quad([Vec3::new(x[0], y, z[1]), Vec3::new(x[1], y, z[1]), Vec3::new(x[1], y, z[0]), Vec3::new(x[0], y, z[0])], c);
    flat([-w, w], [-l, l], 0.05, red);
    let t = 0.06;
    for x in [-w, w] {
        flat([x - t, x + t], [-l, l], 0.06, white);
    }
    for z in [-l, 0.0, l] {
        flat([-w, w], [z - t, z + t], 0.06, white);
    }
    for s in [-1.0f32, 1.0] {
        let z = |a: f32, b: f32| [(s * a).min(s * b), (s * a).max(s * b)];
        flat([-2.45, 2.45], z(l - 5.8, l), 0.055, green);
        flat([-2.45, 2.45], z(l - 5.86, l - 5.74), 0.06, white);
        for x in [-2.45, 2.45] {
            flat([x - t, x + t], z(l - 5.8, l), 0.06, white);
        }
    }
    let mut arc = |c: Vec3, r: f32, from: f32, to: f32, n: usize| {
        for i in 0..n {
            let a = |i: usize| from + (to - from) * i as f32 / n as f32;
            let p = |i: usize, r: f32| c + Vec3::new(a(i).sin() * r, 0.06, a(i).cos() * r);
            let q = [p(i, r - t), p(i, r + t), p(i + 1, r + t), p(i + 1, r - t)];
            m.quad(if to > from { q } else { [q[3], q[2], q[1], q[0]] }, white);
        }
    };
    let pi = std::f32::consts::PI;
    arc(Vec3::ZERO, 1.8, 0.0, pi * 2.0, 16);
    for s in [-1.0f32, 1.0] {
        let front = if s > 0.0 { pi } else { 0.0 };
        arc(Vec3::new(0.0, 0.0, s * (l - 1.6)), 6.6, front - 1.45, front + 1.45, 14);
    }
    for s in [-1.0f32, 1.0] {
        let steel = rgb([70, 88, 110]);
        m.column(Vec3::new(0.0, 0.0, s * (l + 0.6)), [0.24, 0.24], 3.3, 6, 0.9, steel);
        beam(m, Vec3::new(0.0, 3.2, s * (l + 0.6)), Vec3::new(0.0, 3.3, s * (l - 1.0)), 0.14, 0.14, steel);
        m.block(Vec3::new(0.0, 2.9, s * (l - 1.1)), Vec3::new(1.8, 1.05, 0.05), 0.0, 1.0, white);
        m.block(Vec3::new(0.0, 3.05, s * (l - 1.14)), Vec3::new(0.6, 0.45, 0.05), 0.0, 1.0, rgb([190, 60, 40]));
        for i in 0..8 {
            let a = |i: usize| i as f32 * pi / 4.0;
            let c = Vec3::new(0.0, 3.05, s * (l - 1.42));
            let p = |i: usize| c + Vec3::new(a(i).sin(), 0.0, a(i).cos()) * 0.23;
            beam(m, p(i), p(i + 1), 0.03, 0.03, rgb([222, 92, 40]));
        }
    }
}

/// Inside of a bus or rail car of the given half width and length.
pub struct Cabin {
    pub half_width: f32,
    pub length: f32,
    pub floor: f32,
    pub ceiling: f32,
    /// Lower and upper edge of the windows.
    pub glass: [f32; 2],
    pub seat: [u8; 3],
    /// Seats along the walls instead of in rows.
    pub benches: bool,
}

impl Cabin {
    pub fn bus() -> Self {
        Self { half_width: 1.18, length: 11.2, floor: 0.72, ceiling: 2.82, glass: [1.5, 2.42], seat: [46, 110, 160], benches: false }
    }

    pub fn rail(kind: tw_core::map_chunk::RailKind) -> Self {
        use tw_core::map_chunk::RailKind as R;
        let (half_width, length, top, seat, benches) = match kind {
            R::HighSpeed => (1.60, 22.0, 3.2, [186, 84, 46], false),
            R::Mainline => (1.36, 19.0, 3.4, [52, 96, 140], false),
            R::Metro => (1.50, 22.4, 3.2, [48, 104, 172], true),
            R::LightRail => (1.24, 11.2, 3.05, [70, 150, 116], true),
            R::Narrow => (0.98, 10.2, 2.75, [92, 116, 70], true),
        };
        Self { half_width, length, floor: 1.02, ceiling: top, glass: [1.86, 2.74], seat, benches }
    }

    /// Eyes of a passenger beside a window on the right.
    pub fn eye(&self) -> Vec3 {
        Vec3::new(self.half_width - 0.62, self.floor + if self.benches { 1.42 } else { 1.24 }, self.length * 0.12)
    }

    pub fn model(&self) -> Model {
        let mut m = Model::default();
        let (w, l, f, c) = (self.half_width, self.length * 0.5, self.floor, self.ceiling);
        let (wall, trim, floor) = (rgb([222, 222, 214]), rgb([176, 180, 182]), rgb([104, 108, 112]));
        let (steel, seat) = (rgb([196, 200, 204]), rgb(self.seat));
        let b = &mut m.body;
        b.quad([Vec3::new(-w, f, l), Vec3::new(w, f, l), Vec3::new(w, f, -l), Vec3::new(-w, f, -l)], floor);
        b.quad([Vec3::new(-0.32, f + 0.01, l), Vec3::new(0.32, f + 0.01, l), Vec3::new(0.32, f + 0.01, -l), Vec3::new(-0.32, f + 0.01, -l)], shade(floor, 1.3));
        b.quad([Vec3::new(-w, c, -l), Vec3::new(w, c, -l), Vec3::new(w, c, l), Vec3::new(-w, c, l)], wall);
        for s in [-1.0f32, 1.0] {
            let mut side = |y0: f32, y1: f32, col: [f32; 4]| {
                let q = [Vec3::new(s * w, y0, l), Vec3::new(s * w, y0, -l), Vec3::new(s * w, y1, -l), Vec3::new(s * w, y1, l)];
                b.quad(if s < 0.0 { q } else { [q[1], q[0], q[3], q[2]] }, col);
            };
            side(f, self.glass[0], wall);
            side(self.glass[1], c, wall);
            b.block(Vec3::new(s * (w - 0.03), self.glass[0] - 0.04, 0.0), Vec3::new(0.08, 0.05, l * 2.0), 0.0, 1.0, trim);
            // Partition with the door to the next car.
            let z = s * l;
            for (x0, x1, y0, y1) in [(-w, -0.45, f, c), (0.45, w, f, c), (-0.45, 0.45, f + 2.0, c)] {
                let q = [Vec3::new(x0, y0, z), Vec3::new(x1, y0, z), Vec3::new(x1, y1, z), Vec3::new(x0, y1, z)];
                b.quad(if s < 0.0 { q } else { [q[1], q[0], q[3], q[2]] }, shade(wall, 0.92));
            }
            m.glow.quad([Vec3::new(s * w * 0.45 - 0.12, c - 0.015, -l * 0.94), Vec3::new(s * w * 0.45 + 0.12, c - 0.015, -l * 0.94), Vec3::new(s * w * 0.45 + 0.12, c - 0.015, l * 0.94), Vec3::new(s * w * 0.45 - 0.12, c - 0.015, l * 0.94)], [0.86, 0.90, 0.92, 1.0]);
        }
        if self.benches {
            let bays = (self.length / 5.6).floor().max(1.0) as i32;
            for s in [-1.0f32, 1.0] {
                for k in 0..bays {
                    let z = (k as f32 + 0.5) * self.length / bays as f32 - l;
                    b.block(Vec3::new(s * (w - 0.24), f + 0.36, z), Vec3::new(0.46, 0.08, 2.9), 0.0, 1.0, seat);
                    b.block(Vec3::new(s * (w - 0.05), f + 0.42, z), Vec3::new(0.08, 0.42, 2.9), 0.0, 1.0, shade(seat, 0.85));
                    for e in [-1.5, 1.5] {
                        b.block(Vec3::new(s * (w - 0.46), f, z + e), Vec3::new(0.035, c - f, 0.035), 0.0, 1.0, steel);
                    }
                    // Straps.
                    for i in 0..5 {
                        let p = Vec3::new(s * (w - 0.62), c - 0.36, z - 1.2 + i as f32 * 0.6);
                        b.block(p, Vec3::new(0.02, 0.34, 0.035), 0.0, 1.0, rgb([70, 72, 76]));
                        b.block(p - Vec3::Y * 0.11, Vec3::new(0.025, 0.12, 0.14), 0.0, 0.7, rgb([232, 232, 226]));
                    }
                }
                b.block(Vec3::new(s * (w - 0.62), c - 0.05, 0.0), Vec3::new(0.035, 0.035, l * 1.9), 0.0, 1.0, steel);
            }
        } else {
            let rows = ((self.length - 2.6) / 1.02) as i32;
            for k in 0..rows {
                let z = -l + 1.9 + k as f32 * 1.02;
                for s in [-1.0f32, 1.0] {
                    // Two by two; the backs leave the windows free for the eyes above them.
                    let x = s * (w - 0.44);
                    b.block(Vec3::new(x, f + 0.32, z), Vec3::new(0.82, 0.13, 0.46), 0.0, 1.0, seat);
                    b.block(Vec3::new(x, f + 0.4, z + 0.27), Vec3::new(0.82, 0.62, 0.1), 0.0, 0.96, shade(seat, 0.9));
                    b.block(Vec3::new(x, f + 0.98, z + 0.27), Vec3::new(0.7, 0.13, 0.08), 0.0, 0.9, rgb([230, 230, 222]));
                    b.block(Vec3::new(x, f, z), Vec3::new(0.5, 0.32, 0.1), 0.0, 1.0, rgb([80, 84, 88]));
                }
                if k % 3 == 1 {
                    for s in [-1.0f32, 1.0] {
                        b.block(Vec3::new(s * 0.36, f, z + 0.3), Vec3::new(0.035, c - f, 0.035), 0.0, 1.0, rgb([232, 180, 50]));
                    }
                }
            }
            for s in [-1.0f32, 1.0] {
                // Luggage rack or handrail below the ceiling.
                b.block(Vec3::new(s * (w - 0.3), c - 0.32, 0.0), Vec3::new(0.42, 0.03, l * 1.86), 0.0, 1.0, steel);
            }
        }
        // Display above the front partition.
        b.block(Vec3::new(0.0, c - 0.3, -l + 0.06), Vec3::new(1.1, 0.24, 0.08), 0.0, 1.0, rgb([20, 20, 22]));
        for i in 0..7 {
            m.glow.block(Vec3::new(-0.42 + i as f32 * 0.14, c - 0.24, -l + 0.105), Vec3::new(0.1, 0.12, 0.01), 0.0, 1.0, [1.0, 0.36, 0.04, 1.0]);
        }
        m
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tw_core::map_chunk::RailKind;

    #[test]
    fn scenery_stays_light() {
        let limits = [(ItemKind::Bench, 100), (ItemKind::FoodStall, 420), (ItemKind::TempleCourt, 700), (ItemKind::Tetrapods, 520), (ItemKind::Boat, 700), (ItemKind::Court, 600)];
        for (kind, limit) in limits {
            for v in 0..12 {
                let m = item(kind, v);
                let n = m.body.triangles() + m.glow.triangles();
                assert!(n > 40 && n <= limit, "{kind:?} {v}: {n}");
                assert!(m.body.pos.iter().chain(&m.glow.pos).flatten().all(|v| v.is_finite()));
            }
        }
    }

    #[test]
    fn hulls_face_the_water() {
        for v in 0..2 {
            let m = item(ItemKind::Boat, v).body;
            // The hull below the water line.
            let hull: Vec<usize> = (0..m.pos.len()).filter(|i| m.pos[*i][1] < -0.4 && m.nor[*i][0].abs() > 0.3).collect();
            assert!(hull.len() >= 12 && hull.iter().all(|i| m.pos[*i][0] * m.nor[*i][0] >= 0.0));
        }
    }

    #[test]
    fn floors_and_ceilings_face_the_passengers() {
        for c in [Cabin::bus(), Cabin::rail(RailKind::Metro), Cabin::rail(RailKind::HighSpeed), Cabin::rail(RailKind::Narrow)] {
            let m = c.model();
            assert!(m.body.triangles() < 5_000, "{}", m.body.triangles());
            assert!(m.body.nor[0][1] > 0.9 && m.body.nor[8][1] < -0.9);
            // Every wall can be seen from the seat.
            let walls = (0..m.body.pos.len()).filter(|i| m.body.pos[*i][0].abs() == c.half_width && m.body.nor[*i][0].abs() > 0.9);
            assert!(walls.clone().count() >= 16 && walls.into_iter().all(|i| m.body.nor[i][0] * m.body.pos[i][0] < 0.0));
            let e = c.eye();
            assert!(e.y > c.glass[0] && e.y < c.glass[1] && e.x < c.half_width, "{e}");
        }
    }
}
