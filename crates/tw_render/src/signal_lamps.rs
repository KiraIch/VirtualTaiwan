//! Lamps of the traffic lights: vehicle heads, the walking green man and his countdown. All lamps of a tile are
//! one mesh; each vertex names its lamp, and a small uniform switches them, so that junctions with different
//! offsets cost no extra draw calls.

use bevy::prelude::*;
use tw_core::signals::{heads, Head, Lamp, OFFSET_GROUPS, WALK_FLASH_S};
use tw_core::world_tile::SIGNAL_CYCLE_S;

use crate::mesh_kit::MeshBuf;
use crate::shaders::SignalMaterial;
use crate::vehicle_ctrl::VehicleControlState;
use crate::world_stream::SharedVisualPalette;

const GREEN: [f32; 4] = [0.05, 1.0, 0.45, 1.0];
const YELLOW: [f32; 4] = [1.0, 0.62, 0.02, 1.0];
const RED: [f32; 4] = [1.0, 0.06, 0.03, 1.0];

/// Bits of the first word per axis.
const VEHICLES: u32 = 0;
const PEOPLE: u32 = 6;
/// First bit of the countdown of an axis; seven segments per digit, tens first.
const fn countdown(axis: usize) -> u32 {
    32 * (axis as u32 + 1)
}
/// Segments A to G of the digits.
const DIGITS: [u32; 10] = [0x3f, 0x06, 0x5b, 0x4f, 0x66, 0x6d, 0x7d, 0x07, 0x7f, 0x6f];

/// Lit lamps of a junction. `beat` alternates twice per second.
fn lit(heads: [Head; 2], beat: bool) -> UVec4 {
    let mut w = [0u32; 4];
    for (a, h) in heads.iter().enumerate() {
        let lamp = match h.vehicles {
            Lamp::Green => 0,
            Lamp::Yellow => 1,
            Lamp::Red => 2,
        };
        w[0] |= 1 << (VEHICLES + a as u32 * 3 + lamp);
        let people = PEOPLE + a as u32 * 3;
        if h.walk_s <= 0.0 {
            w[0] |= 1 << (people + 2);
            continue;
        }
        if beat {
            w[0] |= 1 << people;
        } else if h.walk_s > WALK_FLASH_S {
            w[0] |= 1 << (people + 1);
        }
        let left = (h.walk_s.ceil() as usize).min(99);
        let tens = if left > 9 { DIGITS[left / 10] } else { 0 };
        w[a + 1] = tens | DIGITS[left % 10] << 7;
    }
    UVec4::from_array(w)
}

/// Flashing-amber fallback pattern used on minor junctions late at night (`01:00–04:59`).
fn flashing_amber(beat: bool) -> UVec4 {
    let bits = if beat { (1 << (VEHICLES + 1)) | (1 << (VEHICLES + 4)) } else { 0 };
    UVec4::new(bits, 0, 0, 0)
}

/// Switches the lamps; the material only changes when one of them does.
pub fn switch(ctrl: Res<VehicleControlState>, palette: Res<SharedVisualPalette>, mut materials: ResMut<Assets<SignalMaterial>>, mut last: Local<[UVec4; 16]>) {
    let half_seconds = (ctrl.world_time_s * 2.0).floor();
    let beat = half_seconds.rem_euclid(2.0) < 1.0;
    let hour = ((ctrl.world_time_s / 3600.0) as u32) % 24;
    let late_night = (1..5).contains(&hour);
    let now: [UVec4; 16] = std::array::from_fn(|g| {
        if late_night && g.is_multiple_of(3) {
            flashing_amber(beat)
        } else {
            lit(heads(SIGNAL_CYCLE_S, g as u8 % OFFSET_GROUPS, half_seconds * 0.5), beat)
        }
    });
    if *last != now {
        if let Some(mut m) = materials.get_mut(&palette.signal_mat) {
            m.lit = now;
            *last = now;
        }
    }
}

/// Rectangle facing -z, in meters to the right and up as its viewer sees it.
fn plate(m: &mut MeshBuf, u: [f32; 2], v: [f32; 2], col: [f32; 4]) {
    m.quad([[u[0], v[0]], [u[1], v[0]], [u[1], v[1]], [u[0], v[1]]].map(|p| Vec3::new(-p[0], p[1], 0.0)), col);
}

fn disc(m: &mut MeshBuf, c: Vec2, r: f32, seg: usize, col: [f32; 4]) {
    let p = |k: usize| {
        let a = k as f32 / seg as f32 * std::f32::consts::TAU;
        Vec3::new(-(c.x + a.cos() * r), c.y + a.sin() * r, 0.0)
    };
    for k in 0..seg {
        m.flat_tri(Vec3::new(-c.x, c.y, 0.0), p(k), p(k + 1), col);
    }
}

/// A person about 0.3 m tall: standing with 0, else in one of two strides.
fn person(m: &mut MeshBuf, stride: f32, col: [f32; 4]) {
    disc(m, Vec2::new(0.0, 0.265), 0.034, 6, col);
    plate(m, [-0.035, 0.035], [0.115, 0.225], col);
    let mut limb = |from: Vec2, to: Vec2, w: f32| {
        let side = Vec2::new(w, 0.0);
        m.quad([from - side, to - side, to + side, from + side].map(|p| Vec3::new(-p.x, p.y, 0.0)), col);
    };
    let spread = if stride == 0.0 { 0.022 } else { 0.07 * stride.abs() };
    for s in [-1.0f32, 1.0] {
        limb(Vec2::new(s * 0.016, 0.12), Vec2::new(s * spread + stride * 0.012, 0.0), 0.014);
        limb(Vec2::new(s * 0.04, 0.22), Vec2::new(s * (0.05 + spread * 0.55), 0.13), 0.011);
    }
}

/// All lamps of a mast at the junction group `group`, for traffic along `axis`, in the space of its model.
pub fn mast(group: u8, axis: usize) -> MeshBuf {
    let mut out = MeshBuf::default();
    let mut add = |bit: u32, at: Vec3, part: MeshBuf| {
        let mut part = part;
        part.uv.fill([f32::from(group), bit as f32]);
        out.append(&part, at, 0.0, 1.0, [1.0; 3]);
    };
    let build = |f: &dyn Fn(&mut MeshBuf)| {
        let mut m = MeshBuf::default();
        f(&mut m);
        m
    };
    let a = axis as u32 * 3;
    // Drivers see red on the left and green on the right.
    for (k, x, col) in [(0, -4.58, GREEN), (1, -4.10, YELLOW), (2, -3.62, RED)] {
        add(VEHICLES + a + k, Vec3::new(x, 5.98, -0.17), build(&|m| disc(m, Vec2::ZERO, 0.21, 12, col)));
    }
    // People who walk towards the mast move along the same axis as the traffic beside them.
    let (lower, upper) = (Vec3::new(0.0, 2.34, -0.35), Vec3::new(0.0, 2.82, -0.35));
    add(PEOPLE + a, lower, build(&|m| person(m, 1.0, GREEN)));
    add(PEOPLE + a + 1, lower, build(&|m| person(m, -0.45, GREEN)));
    add(PEOPLE + a + 2, upper, build(&|m| person(m, 0.0, RED)));
    const W: f32 = 0.065;
    const T: f32 = 0.016;
    for (digit, x) in [(0, -0.095), (1, 0.095)] {
        let bars = [
            ([-W, W], [0.29, 0.29]),
            ([W, W], [0.16, 0.28]),
            ([W, W], [0.03, 0.15]),
            ([-W, W], [0.02, 0.02]),
            ([-W, -W], [0.03, 0.15]),
            ([-W, -W], [0.16, 0.28]),
            ([-W, W], [0.155, 0.155]),
        ];
        for (seg, (u, v)) in bars.into_iter().enumerate() {
            let bit = countdown(axis) + digit * 7 + seg as u32;
            add(bit, upper, build(&|m| plate(m, [x + u[0] - T, x + u[1] + T], [v[0] - T, v[1] + T], GREEN)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exactly_the_lamps_of_the_phase_are_lit() {
        let head = |vehicles, walk_s| Head { vehicles, walk_s };
        let w = lit([head(Lamp::Green, 27.4), head(Lamp::Red, 0.0)], true);
        assert_eq!(w.x, 1 | 1 << 5 | 1 << 6 | 1 << 11);
        // 28 seconds.
        assert_eq!((w.y, w.z), (0x5b | 0x7f << 7, 0));
        // The man blinks at the end, the countdown stays and loses its leading digit.
        let w = lit([head(Lamp::Green, 6.5), head(Lamp::Red, 0.0)], false);
        assert_eq!(w.x, 1 | 1 << 5 | 1 << 11);
        assert_eq!(w.y, 0x07 << 7);
        let w = lit([head(Lamp::Red, 0.0), head(Lamp::Yellow, 0.0)], true);
        assert_eq!(w.x, 1 << 2 | 1 << 4 | 1 << 8 | 1 << 11);
    }

    #[test]
    fn lamps_face_the_people_in_front_of_the_mast() {
        for axis in 0..2 {
            let m = mast(9, axis);
            assert!(m.nor.iter().all(|n| n[2] < -0.99));
            assert!(m.uv.iter().all(|uv| uv[0] == 9.0));
            let bits: std::collections::HashSet<u32> = m.uv.iter().map(|uv| uv[1] as u32).collect();
            assert_eq!(bits.len(), 3 + 3 + 14);
        }
    }

    #[test]
    fn flashing_amber_blinks_both_yellow_lamps() {
        assert_eq!(flashing_amber(true), UVec4::new((1 << 1) | (1 << 4), 0, 0, 0));
        assert_eq!(flashing_amber(false), UVec4::ZERO);
    }
}
