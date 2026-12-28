//! The small things that make a street look Taiwanese: road lettering, overhead wires, arcade clutter, window
//! grilles, petrol stations. Everything is merged into the meshes of its tile and only exists in full detail.

use bevy::prelude::*;
use tw_core::contracts::{RoadClass, TILE_SIZE_M};
use tw_core::map_chunk::ShopKind;
use tw_core::road_graph::point_in_polygon;
use tw_core::road_surface::{junction_radius, on_carriageway, plate_height, road_lift, sections};
use tw_core::street_layout::{ItemKind, StreetItem};
use tw_core::world_tile::{Junction, RoadStructure, WorldTile};

use crate::decals::{self, stick, Cell};
use crate::mesh_kit::{rgb, shade, MeshBuf};
use crate::props;
use crate::tile_mesh::{v3, RoadCtx, TileGeometry};

const SIZE: f32 = TILE_SIZE_M as f32;
const PAINT_LIFT: f32 = 0.024;

fn white() -> [f32; 4] {
    rgb([232, 232, 226])
}

fn yellow() -> [f32; 4] {
    rgb([240, 184, 40])
}

/// Paint as drivers of one lane see it: `u` to their right, `ahead` in driving direction.
struct Lane<'a> {
    c: &'a RoadCtx<'a>,
    /// Arc length where `ahead` is zero.
    s: f32,
    /// Lane center, meters left of the centerline.
    off: f32,
    /// Driving along the road's own direction.
    fwd: bool,
}

impl Lane<'_> {
    fn at(&self, u: f32, ahead: f32) -> Vec3 {
        let k = if self.fwd { 1.0 } else { -1.0 };
        self.c.point(self.s + ahead * k, self.off - u * k) + Vec3::Y * PAINT_LIFT
    }

    /// Lettering from `near` over `len` meters, cut into pieces that follow the road.
    fn word(&self, m: &mut MeshBuf, cell: Cell, near: f32, len: f32, w: f32, col: [f32; 4]) {
        let n = (len / 1.5).ceil().max(1.0);
        for k in 0..n as usize {
            let (a, b) = (k as f32 / n, (k + 1) as f32 / n);
            let (y0, y1) = (near + len * a, near + len * b);
            stick(m, cell, [self.at(-w * 0.5, y0), self.at(w * 0.5, y0), self.at(w * 0.5, y1), self.at(-w * 0.5, y1)], a, b, col);
        }
    }

    fn rect(&self, m: &mut MeshBuf, u: [f32; 2], ahead: [f32; 2], col: [f32; 4]) {
        let n = ((ahead[1] - ahead[0]) / 3.0).ceil().max(1.0);
        for k in 0..n as usize {
            let y = |k: usize| ahead[0] + (ahead[1] - ahead[0]) * k as f32 / n;
            m.quad([self.at(u[0], y(k)), self.at(u[1], y(k)), self.at(u[1], y(k + 1)), self.at(u[0], y(k + 1))], col);
        }
    }

    /// Lane arrow, 4.2 m long: straight on, and optionally to one side (-1 left, 1 right).
    fn arrow(&self, m: &mut MeshBuf, near: f32, side: f32) {
        let col = white();
        let p = |u: f32, y: f32| self.at(u, near + y);
        let shift = -side * 0.2;
        self.rect(m, [shift - 0.08, shift + 0.08], [near, near + 2.8], col);
        m.flat_tri(p(shift - 0.28, 2.8), p(shift + 0.28, 2.8), p(shift, 4.2), col);
        if side != 0.0 {
            let (x0, x1) = (shift + side * 0.08, shift + side * 0.5);
            let q = [p(x0, 1.2), p(x1, 1.5), p(x1, 1.75), p(x0, 1.5)];
            m.quad(if side > 0.0 { q } else { [q[1], q[0], q[3], q[2]] }, col);
            let (a, b, tip) = (p(x1, 1.15), p(x1, 2.1), p(x1 + side * 0.55, 1.62));
            if side > 0.0 {
                m.flat_tri(a, tip, b, col);
            } else {
                m.flat_tri(tip, a, b, col);
            }
        }
    }
}

/// Lettering, arrows, stop lines, box junctions and bays.
pub fn road_marks(t: &WorldTile, g: &mut TileGeometry) {
    let ctx: Vec<Option<RoadCtx>> = t
        .tile
        .roads
        .iter()
        .zip(&t.detail.roads)
        .enumerate()
        .map(|(i, (road, ex))| {
            let plain = matches!(road.road_class, RoadClass::Arterial | RoadClass::Secondary | RoadClass::Residential);
            let c = RoadCtx {
                t,
                ex,
                sec: sections(&ex.profile),
                lift: road_lift(road.road_class, i),
            };
            (plain && ex.structure == RoadStructure::Ground && c.sec.len() > 1).then_some(c)
        })
        .collect();
    let busy: Vec<(&Junction, f32)> = t.detail.junctions.iter().filter(|j| j.arms.len() >= 3).map(|j| (j, junction_radius(j))).collect();
    let clear = |c: &RoadCtx, s: f32, from: &Junction, margin: f32| {
        let p = c.point(s, 0.0);
        s > 0.5
            && s < c.length() - 0.5
            && (1.0..SIZE - 1.0).contains(&p.x)
            && (1.0..SIZE - 1.0).contains(&-p.z)
            && !busy.iter().any(|(j, r)| !std::ptr::eq(*j, from) && (j.pos[0] - p.x).hypot(j.pos[1] + p.z) < r + margin)
    };

    for (j, r) in &busy {
        for a in &j.arms {
            let Some(c) = &ctx[a.road] else { continue };
            let road = &t.tile.roads[a.road];
            let (s0, _) = c.nearest(j.pos);
            // Drivers approach against the arm.
            let probe = c.point((s0 + 3.0).min(c.length()), 0.0) - c.point((s0 - 3.0).max(0.0), 0.0);
            let fwd = probe.x * a.dir[0] - probe.z * a.dir[1] < 0.0;
            let lanes = if fwd { road.lanes_forward } else { road.lanes_backward }.max(u32::from(fwd || !road.oneway) as _) as usize;
            if (road.oneway && !fwd) || lanes == 0 {
                continue;
            }
            let half = road.width_m * 0.5;
            let (from, w) = if road.oneway { (-half + 0.3, (road.width_m - 0.6) / lanes as f32) } else { (0.0, (half - 0.4) / lanes as f32) };
            // `back` meters before the junction, driving towards it.
            let lane = |k: usize, back: f32| {
                let right = from + w * (k as f32 + 0.5);
                let sign = if fwd { -1.0 } else { 1.0 };
                Lane { c, s: s0 + sign * back, off: sign * right, fwd }
            };
            let free = |back: f32| clear(c, lane(0, back).s, j, 3.0);
            if j.signal {
                if w * lanes as f32 > 4.6 && free(r + 9.0) {
                    // Waiting box (機車待轉區) with crisp white border frame between both stop lines.
                    let l = Lane { off: if fwd { -(from + w * lanes as f32 * 0.5) } else { from + w * lanes as f32 * 0.5 }, ..lane(0, r + 8.0) };
                    for u in [-1.55, 1.43] {
                        l.rect(&mut g.deco, [u, u + 0.12], [-0.4, 2.3], white());
                    }
                    for y in [-0.4, 2.18] {
                        l.rect(&mut g.deco, [-1.55, 1.55], [y, y + 0.12], white());
                    }
                    l.word(&mut g.decals, decals::SCOOTER_BOX, 0.0, 1.9, 2.4, white());
                }
                if !free(r + 17.0) {
                    continue;
                }
                for k in 0..lanes {
                    let side = if lanes == 1 { 0.0 } else if k == 0 { -1.0 } else if k + 1 == lanes { 1.0 } else { 0.0 };
                    lane(k, r + 15.5).arrow(&mut g.deco, 0.0, side);
                }
                if lanes >= 2 && w > 2.4 && free(r + 28.0) {
                    lane(0, r + 27.0).word(&mut g.decals, decals::NO_SCOOTERS, 0.0, 8.0, 1.3, yellow());
                    if lanes >= 3 {
                        lane(lanes - 1, r + 27.0).word(&mut g.decals, decals::SLOW_LANE, 0.0, 8.0, 1.3, white());
                    }
                }
            } else if road.width_m >= 4.5 && free(r + 7.0) {
                if a.half_width < r - 0.6 || j.arms.len() == 3 && a.half_width <= *r && has_through_street(j, a.dir) {
                    // The minor street stops.
                    let l = lane(lanes - 1, r + 1.3);
                    l.rect(&mut g.deco, [-w * 0.5 + 0.1, w * 0.5 - 0.1], [-0.3, 0.0], white());
                    lane(lanes - 1, r + 4.6).word(&mut g.decals, decals::STOP, 0.0, 3.0, 1.65, white());
                } else if road.road_class != RoadClass::Arterial && free(r + 12.0) {
                    lane(lanes - 1, r + 11.0).word(&mut g.decals, decals::SLOW, 0.0, 3.0, 1.65, white());
                }
            }
        }
        // Box junction (黃網線) on every second signalised crossing.
        if j.signal && (5.0..14.0).contains(r) && (j.pos[0] * 7.0 + j.pos[1] * 13.0) as i32 % 2 == 0 {
            let (d, h) = (j.arms[0].dir, r * 0.72);
            let at = |u: f32, v: f32| {
                let (x, y) = (j.pos[0] + d[0] * u - d[1] * v, j.pos[1] + d[1] * u + d[0] * v);
                v3(x, y, plate_height(&t.detail.ground, j, x, y) + 0.02)
            };
            let mut line = |a: [f32; 2], b: [f32; 2], w: f32| {
                let l = (b[0] - a[0]).hypot(b[1] - a[1]);
                let n = [-(b[1] - a[1]) / l * w * 0.5, (b[0] - a[0]) / l * w * 0.5];
                g.deco.quad([at(a[0] - n[0], a[1] - n[1]), at(b[0] - n[0], b[1] - n[1]), at(b[0] + n[0], b[1] + n[1]), at(a[0] + n[0], a[1] + n[1])], yellow());
            };
            for (a, b) in [([-h, -h], [h, -h]), ([h, -h], [h, h]), ([h, h], [-h, h]), ([-h, h], [-h, -h])] {
                line(a, b, 0.18);
            }
            let n = (h * 2.0 / 1.8) as i32;
            for k in 1 - n..n {
                let c = k as f32 * h * 2.0 / n as f32;
                let (lo, hi) = ((-h).max(-h + c), h.min(h + c));
                line([lo, lo - c], [hi, hi - c], 0.1);
                line([lo, c - lo], [hi, c - hi], 0.1);
            }
        }
    }

    for i in &t.detail.items {
        match i.kind {
            ItemKind::BusStop => bus_bay(i, &ctx, &busy, t, g),
            ItemKind::ParkedCar => parking_bay(i, t, g),
            _ => {}
        }
    }

    // Hatched wedge (槽化線) where a slip road begins and ends.
    for (i, (road, ex)) in t.tile.roads.iter().zip(&t.detail.roads).enumerate() {
        if !ex.is_link || road.width_m < 4.5 || !matches!(road.road_class, RoadClass::Motorway | RoadClass::Arterial) {
            continue;
        }
        let c = RoadCtx { t, ex, sec: sections(&ex.profile), lift: road_lift(road.road_class, i) };
        if c.sec.len() < 2 || c.length() < 50.0 {
            continue;
        }
        for fwd in [true, false] {
            let l = Lane { c: &c, s: if fwd { 1.0 } else { c.length() - 1.0 }, off: if fwd { road.width_m * 0.5 - 0.3 } else { -road.width_m * 0.5 + 0.3 }, fwd };
            for k in 0..8 {
                let (y, w) = (k as f32 * 2.2, 1.5 * (1.0 - k as f32 / 8.0));
                g.deco.quad([l.at(0.0, y), l.at(w, y + w * 0.8), l.at(w, y + w * 0.8 + 0.4), l.at(0.0, y + 0.4)], white());
            }
        }
    }
}

/// Two other arms run straight through, so this one is the stem of a T.
fn has_through_street(j: &Junction, stem: [f32; 2]) -> bool {
    let others: Vec<[f32; 2]> = j.arms.iter().map(|a| a.dir).filter(|d| *d != stem).collect();
    others.len() == 2 && others[0][0] * others[1][0] + others[0][1] * others[1][1] < -0.9
}

fn bus_bay(i: &StreetItem, ctx: &[Option<RoadCtx>], busy: &[(&Junction, f32)], t: &WorldTile, g: &mut TileGeometry) {
    let at = [i.pos[0], i.pos[1]];
    let best = ctx
        .iter()
        .enumerate()
        .filter_map(|(k, c)| c.as_ref().map(|c| (k, c, c.nearest(at))))
        .min_by(|a, b| a.2 .1.abs().total_cmp(&b.2 .1.abs()));
    let Some((k, c, (s, off))) = best else { return };
    let road = &t.tile.roads[k];
    let half = road.width_m * 0.5;
    let near_crossing = |s: f32| {
        let p = c.point(s, 0.0);
        busy.iter().any(|(j, r)| (j.pos[0] - p.x).hypot(j.pos[1] + p.z) < r + 6.0)
    };
    if off.abs() > half + 5.0 || half < 4.0 || s < 8.0 || s > c.length() - 8.0 || near_crossing(s - 7.0) || near_crossing(s + 7.0) {
        return;
    }
    // Traffic keeps right: the lane next to the left kerb runs backwards.
    let fwd = off < 0.0 || road.oneway;
    let l = Lane { c, s: if fwd { s - 7.0 } else { s + 7.0 }, off: off.signum() * (half - 1.65), fwd };
    let m = &mut g.deco;
    for u in [-1.35, 1.25] {
        l.rect(m, [u, u + 0.1], [0.0, 14.0], white());
    }
    for y in [0.0, 13.9] {
        l.rect(m, [-1.35, 1.35], [y, y + 0.1], white());
    }
    l.word(&mut g.decals, decals::BUS_STOP, 3.0, 8.0, 1.5, white());
}

/// Marked bay with a parking meter around a parked car.
fn parking_bay(i: &StreetItem, t: &WorldTile, g: &mut TileGeometry) {
    let n = [-i.dir[1], i.dir[0]];
    let at = |u: f32, v: f32| {
        let (x, y) = (i.pos[0] + i.dir[0] * u + n[0] * v, i.pos[1] + i.dir[1] * u + n[1] * v);
        v3(x, y, t.detail.ground.height(x.clamp(0.0, SIZE), y.clamp(0.0, SIZE)) + 0.05)
    };
    let disabled = i.variant.is_multiple_of(7);
    let loading = i.variant % 7 == 1;
    let border = if disabled {
        rgb([34, 118, 224])
    } else if loading {
        yellow()
    } else {
        white()
    };
    let mut line = |u0: f32, u1: f32, v0: f32, v1: f32| g.deco.quad([at(u0, v0), at(u1, v0), at(u1, v1), at(u0, v1)], border);
    for v in [-1.05, 0.97] {
        line(-2.8, 0.0, v, v + 0.08);
        line(0.0, 2.8, v, v + 0.08);
    }
    for u in [-2.8, 2.72] {
        line(u, u + 0.08, -1.05, 1.05);
    }
    if disabled {
        // Blue pad inside accessible parking bays.
        g.deco.quad([at(-0.9, -0.55), at(0.9, -0.55), at(0.9, 0.55), at(-0.9, 0.55)], rgb([34, 118, 224]));
    }
    // Bay number tick strip on the kerbside corner.
    let strip = white();
    g.deco.quad([at(1.9, -0.92), at(2.55, -0.92), at(2.55, -0.68), at(1.9, -0.68)], strip);
    // Meter post at the kerb.
    let (post, steel) = (at(2.55, -1.3), rgb([150, 154, 158]));
    g.deco.column(post, [0.08, 0.08], 1.1, 4, 1.0, steel);
    g.deco.block(post + Vec3::Y * 1.1, Vec3::new(0.24, 0.34, 0.2), i.dir[1].atan2(i.dir[0]), 0.8, rgb([52, 96, 140]));
}

/// Hanging wire as a three-sided tube.
fn wire(m: &mut MeshBuf, a: Vec3, b: Vec3, sag: f32, r: f32, col: [f32; 4]) {
    const SEG: usize = 5;
    let side = (b - a).cross(Vec3::Y).normalize_or(Vec3::X) * r;
    let ring = |k: usize| {
        let t = k as f32 / SEG as f32;
        let p = a.lerp(b, t) - Vec3::Y * sag * 4.0 * t * (1.0 - t);
        [p + side + Vec3::Y * r * 0.6, p - side + Vec3::Y * r * 0.6, p - Vec3::Y * r]
    };
    for k in 0..SEG {
        let (p, q) = (ring(k), ring(k + 1));
        for i in 0..3 {
            let j = (i + 1) % 3;
            m.quad([p[i], p[j], q[j], q[i]], col);
        }
    }
}

/// Power lines and telephone cables between neighbouring poles, with service drops to the houses behind.
pub fn wires(t: &WorldTile, g: &mut TileGeometry) {
    let (black, grey) = (rgb([26, 26, 28]), rgb([52, 52, 56]));
    let poles: Vec<&StreetItem> = t.detail.items.iter().filter(|i| i.kind == ItemKind::UtilityPole).collect();
    let attach = |p: &StreetItem, reach: f32, y: f32| v3(p.pos[0] + p.dir[0] * reach, p.pos[1] + p.dir[1] * reach, p.pos[2] + y);
    for w in poles.windows(2) {
        let (a, b) = (w[0], w[1]);
        let d = (a.pos[0] - b.pos[0]).hypot(a.pos[1] - b.pos[1]);
        let facing = a.dir[0] * b.dir[0] + a.dir[1] * b.dir[1];
        if !(12.0..46.0).contains(&d) || facing < 0.3 {
            continue;
        }
        for (reach, y) in [(-0.9, 9.42), (0.0, 9.42), (0.9, 9.42), (-0.6, 8.62), (0.6, 8.62)] {
            wire(&mut g.deco, attach(a, reach, y), attach(b, reach, y), 0.55 + d * 0.006, 0.017, black);
        }
        // Bundles of cable television and telephone lines sag lower.
        wire(&mut g.deco, attach(a, 0.2, 6.3), attach(b, 0.2, 6.2), 0.8, 0.05, grey);
        wire(&mut g.deco, attach(a, 0.24, 5.9), attach(b, 0.24, 6.0), 1.0, 0.03, black);
    }
    for (k, p) in poles.iter().enumerate() {
        // First wall behind the pole, a little along the street.
        let along = [-p.dir[1], p.dir[0]];
        for slant in [-0.8f32, 0.9] {
            let hit = (1..14).map(|i| i as f32 * 0.6).find(|d| {
                let q = [p.pos[0] - p.dir[0] * d + along[0] * d * slant, p.pos[1] - p.dir[1] * d + along[1] * d * slant];
                t.tile.buildings.iter().zip(&t.detail.buildings).any(|(b, ex)| ex.height_m > 6.0 && point_in_polygon([f64::from(q[0]), f64::from(q[1])], &b.footprint))
            });
            if let Some(d) = hit {
                let q = v3(p.pos[0] - p.dir[0] * d + along[0] * d * slant, p.pos[1] - p.dir[1] * d + along[1] * d * slant, p.pos[2] + 5.0 + (k % 3) as f32 * 0.35);
                wire(&mut g.deco, attach(p, 0.0, 6.1), q, 0.25, 0.025, black);
            }
        }
    }
}

type Wall<'a> = &'a dyn Fn(f32, f32, f32) -> Vec3;

/// Shop unit between `a` and `b` meters along a storefront.
pub struct Unit {
    pub kind: ShopKind,
    pub code: u64,
    pub a: f32,
    pub b: f32,
    /// Depth of the arcade, 0 without one.
    pub depth: f32,
    pub storey: f32,
    pub y0: f32,
    pub shut: bool,
    /// Pavement in front has room for flags.
    pub front: bool,
}

/// Rotation that turns the front (-z) of a model towards `d`.
fn facing(d: Vec3) -> f32 {
    (-d.x).atan2(-d.z)
}

/// Lamps, flags, boards, tables and parked scooters in front of a shop. `p` maps along, outwards and height.
pub fn shop_front(g: &mut TileGeometry, u: &Unit, p: Wall) {
    let (a, b, back, y0, fh) = (u.a, u.b, -u.depth, u.y0, u.storey);
    let mid = (a + b) * 0.5;
    let k = u.code.rotate_left(23).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let bit = |i: u32| k >> i & 1 == 1;
    let out = p(0.0, 1.0, 0.0) - p(0.0, 0.0, 0.0);
    let yaw = facing(out);
    let floor = y0 + if u.depth > 0.0 { 0.12 } else { 0.0 };
    let face = |x0: f32, x1: f32, lo: f32, hi: f32, o: f32| [p(x0, o, y0 + lo), p(x1, o, y0 + lo), p(x1, o, y0 + hi), p(x0, o, y0 + hi)];

    if u.depth > 0.0 {
        // Bare fluorescent tubes under the arcade ceiling.
        let (o, y) = (back * 0.5, y0 + fh - 0.16);
        let tube = [0.62, 0.74, 0.70, 1.0];
        g.shops.quad([p(mid - 0.6, o + 0.06, y), p(mid - 0.6, o - 0.06, y), p(mid + 0.6, o - 0.06, y), p(mid + 0.6, o + 0.06, y)], tube);
        g.shops.quad([p(mid - 0.6, o + 0.06, y), p(mid + 0.6, o + 0.06, y), p(mid + 0.6, o + 0.06, y + 0.08), p(mid - 0.6, o + 0.06, y + 0.08)], tube);
        // Notices stuck to the pillar.
        if k >> 6 & 7 == 0 {
            let x = a.max(0.3);
            stick(&mut g.decals, decals::NOTICES[usize::from(bit(9))], face(x - 0.16, x + 0.16, 1.35, 1.83, 0.015), 0.0, 1.0, [1.0; 4]);
        }
        // Letter boxes and an intercom beside the stairs to the flats.
        if bit(10) {
            g.deco.block(p(a + 0.12, back + 0.1, floor + 1.15), Vec3::new(0.2, 0.42, 0.14), yaw, 1.0, rgb([176, 180, 182]));
            g.deco.quad(face(a + 0.06, a + 0.18, 1.72, 1.9, back + 0.08), rgb([48, 50, 54]));
        }
        if k >> 12 & 3 == 0 {
            // A scooter left at an angle.
            let model = props::scooter([[222, 224, 224], [30, 32, 36], [190, 36, 40], [40, 96, 160]][(k >> 14) as usize & 3], None);
            g.deco.append(&model.body, p(b - 0.75, -0.95, floor), yaw + 0.55, 1.0, [1.0; 3]);
        }
    }
    if u.shut {
        if k >> 20 & 3 == 0 {
            stick(&mut g.decals, decals::NOTICES[0], face(mid - 0.3, mid + 0.3, 1.1, 2.0, back + 0.06), 0.0, 1.0, [1.0; 4]);
        }
        return;
    }
    let food = matches!(u.kind, ShopKind::Restaurant | ShopKind::Breakfast);
    match u.kind {
        ShopKind::Convenience => {
            // Bright shop with a striped fascia.
            g.glow.quad(face(a + 0.3, b - 0.3, 0.5, fh - 0.85, back + 0.045), [0.62, 0.68, 0.66, 1.0]);
            for (i, c) in [[0.02, 0.42, 0.20, 1.0], [0.85, 0.85, 0.80, 1.0], [0.85, 0.22, 0.03, 1.0]].into_iter().enumerate() {
                let y = fh - 0.42 - i as f32 * 0.13;
                g.glow.quad(face(a, b, y, y + 0.13, back + 0.075), shade(c, 0.55));
            }
        }
        ShopKind::BetelNut => {
            // Colored tubes around the glass booth.
            for (i, c) in [[0.9, 0.05, 0.15, 1.0], [0.05, 0.8, 0.2, 1.0], [0.9, 0.7, 0.05, 1.0]].into_iter().enumerate() {
                let r = 0.12 * i as f32 + 0.1;
                g.shops.quad(face(a + r, a + r + 0.05, 0.2, fh - 0.5 - r, back + 0.09), c);
                g.shops.quad(face(b - r - 0.05, b - r, 0.2, fh - 0.5 - r, back + 0.09), c);
                g.shops.quad(face(a + r, b - r, fh - 0.5 - r, fh - 0.45 - r, back + 0.09), c);
            }
        }
        ShopKind::BubbleTea => {
            // Counter and lit menu.
            g.deco.block(p(a + 1.0, back + 0.3, floor), Vec3::new(1.5, 1.05, 0.5), yaw, 1.0, rgb([214, 196, 164]));
            g.shops.quad(face(a + 0.3, a + 1.8, 1.9, 2.4, back + 0.08), [0.66, 0.58, 0.40, 1.0]);
        }
        _ => {}
    }
    if food && k >> 32 & 3 != 3 {
        // Extractor hood over the kitchen, blowing out above the pavement.
        let at = p(b - 0.55, 0.2, y0 + fh - 0.42);
        g.deco.block(at, Vec3::new(0.46, 0.34, 0.42), yaw, 0.86, rgb([176, 180, 182]));
        g.deco.block(at + out * 0.2 + Vec3::Y * 0.05, Vec3::new(0.34, 0.22, 0.06), yaw, 1.0, rgb([58, 54, 50]));
        g.vents.push(at + out * 0.3 + Vec3::Y * 0.16);
    }
    let flag = match u.kind {
        ShopKind::Restaurant => Some(if bit(21) { 0 } else { 2 }),
        ShopKind::BubbleTea => Some(1),
        ShopKind::Cafe => Some(3),
        ShopKind::Breakfast => Some(4),
        ShopKind::Clothes | ShopKind::Supermarket | ShopKind::Optician | ShopKind::Electronics => Some(5),
        _ => None,
    };
    if let Some(f) = flag.filter(|_| u.front && bit(22)) {
        // Banner on a pole (關東旗), readable along the street.
        let (x, o) = (a + 0.55, 0.22);
        g.deco.block(p(x, o, y0 - 0.1), Vec3::new(0.03, 2.5, 0.03), yaw, 1.0, rgb([226, 226, 222]));
        g.deco.block(p(x, o, y0 - 0.05), Vec3::new(0.34, 0.14, 0.34), yaw, 0.8, rgb([60, 64, 70]));
        let q = |s: f32| [p(x + s, o + 0.5, y0 + 0.75), p(x + s, o, y0 + 0.75), p(x + s, o, y0 + 2.3), p(x + s, o + 0.5, y0 + 2.3)];
        let (right, left) = (q(0.02), q(-0.02));
        decals::flag(&mut g.decals, decals::FLAGS[f], right, true);
        decals::flag(&mut g.decals, decals::FLAGS[f], [left[1], left[0], left[3], left[2]], false);
    }
    if u.depth <= 0.0 {
        return;
    }
    if (food || u.kind == ShopKind::Cafe) && bit(24) {
        // Folding table with plastic stools.
        let (x, o) = (a + 1.1, back + 1.0);
        g.deco.block(p(x, o, floor + 0.70), Vec3::new(0.85, 0.04, 0.6), yaw, 1.0, rgb([206, 208, 206]));
        g.deco.block(p(x, o, floor), Vec3::new(0.5, 0.7, 0.05), yaw, 1.0, rgb([130, 134, 138]));
        let c = [rgb([196, 36, 34]), rgb([36, 92, 170]), rgb([212, 120, 150])][(k >> 25) as usize % 3];
        for (dx, dz) in [(-0.68, 0.0), (0.68, 0.1), (0.05, 0.62)] {
            g.deco.block(p(x + dx, o + dz, floor), Vec3::new(0.34, 0.43, 0.34), yaw, 0.8, c);
        }
    } else if bit(28) {
        // Folding board beside the pillar.
        let (x, o) = (a + 0.85, -0.45);
        let q = |f: f32, d: f32| p(x + f * 0.24, o + d, floor);
        let up = |f: f32| p(x + f * 0.24, o, floor + 0.95);
        let col = rgb([92, 66, 44]);
        g.deco.quad([q(-1.1, 0.24), q(1.1, 0.24), up(1.1), up(-1.1)], col);
        g.deco.quad([q(1.1, -0.24), q(-1.1, -0.24), up(-1.1), up(1.1)], col);
        let lift = out * 0.012;
        stick(&mut g.decals, decals::BOARDS[usize::from(bit(29))], [q(-1.0, 0.23), q(1.0, 0.23), up(1.0), up(-1.0)].map(|v| v + lift), 0.0, 1.0, [1.0; 4]);
    }
}

/// Brick arches between the pillars of an old street's arcade (老街牌樓厝).
pub fn brick_arches(m: &mut MeshBuf, len: f32, units: usize, y0: f32, fh: f32, tint: [f32; 4], p: Wall) {
    const SEG: usize = 6;
    let (w, stone) = (len / units as f32, rgb([206, 196, 178]));
    let (spring, crown) = (fh - 1.25, fh - 0.5);
    for i in 0..units {
        let (a, b) = ((i as f32 * w).max(0.3) + 0.28, ((i + 1) as f32 * w).min(len - 0.3) - 0.28);
        let at = |k: usize, dy: f32, o: f32| {
            let f = std::f32::consts::PI * k as f32 / SEG as f32;
            p((a + b) * 0.5 - f.cos() * (b - a) * 0.5, o, y0 + spring + (crown - spring) * f.sin() + dy)
        };
        for k in 0..SEG {
            let top = |k: usize| {
                let f = std::f32::consts::PI * k as f32 / SEG as f32;
                p((a + b) * 0.5 - f.cos() * (b - a) * 0.5, 0.0, y0 + crown + 0.02)
            };
            m.quad([at(k, 0.0, 0.0), at(k + 1, 0.0, 0.0), top(k + 1), top(k)], tint);
            m.quad([at(k, 0.0, 0.03), at(k + 1, 0.0, 0.03), at(k + 1, 0.12, 0.03), at(k, 0.12, 0.03)], stone);
            m.quad([at(k, 0.0, -0.3), at(k + 1, 0.0, -0.3), at(k + 1, 0.0, 0.03), at(k, 0.0, 0.03)], shade(tint, 0.6));
        }
    }
    for k in 0..=units {
        let u = (k as f32 * w).clamp(0.3, len - 0.3);
        for y in [0.5, 1.3, spring - 0.12] {
            m.quad([p(u - 0.29, 0.02, y0 + y), p(u + 0.29, 0.02, y0 + y), p(u + 0.29, 0.02, y0 + y + 0.12), p(u - 0.29, 0.02, y0 + y + 0.12)], stone);
        }
    }
}

/// Steel cage in front of a window (外推鐵窗), 0.45 m deep, `u` meters along the wall and `y` its lower edge.
pub fn window_cage(g: &mut TileGeometry, u: [f32; 2], y: [f32; 2], plants: bool, p: Wall) {
    const D: f32 = 0.45;
    let cell = decals::GRILLES[usize::from(!plants)];
    let ([a, b], [lo, hi]) = (u, y);
    let one = [1.0; 4];
    stick(&mut g.decals, cell, [p(a, D, lo), p(b, D, lo), p(b, D, hi), p(a, D, hi)], 0.0, 1.0, one);
    let bare = decals::GRILLES[1];
    stick(&mut g.decals, bare, [p(a, 0.0, lo), p(a, D, lo), p(a, D, hi), p(a, 0.0, hi)], 0.0, 1.0, one);
    stick(&mut g.decals, bare, [p(b, D, lo), p(b, 0.0, lo), p(b, 0.0, hi), p(b, D, hi)], 0.0, 1.0, one);
    let steel = rgb([168, 172, 174]);
    // Sheet on top, floor plate seen from the street.
    g.deco.quad([p(a - 0.05, D + 0.1, hi), p(b + 0.05, D + 0.1, hi), p(b + 0.05, 0.0, hi + 0.12), p(a - 0.05, 0.0, hi + 0.12)], steel);
    g.deco.quad([p(a, 0.0, lo), p(b, 0.0, lo), p(b, D, lo), p(a, D, lo)], shade(steel, 0.5));
}

/// Canopy and pumps in front of a building with a petrol station.
pub fn petrol_station(t: &WorldTile, k: usize, g: &mut TileGeometry) {
    let (b, ex) = (&t.tile.buildings[k], &t.detail.buildings[k]);
    let n = b.footprint.len();
    let [a, c] = [0, 1].map(|i| b.footprint[(ex.front_edge + i) % n].map(|v| v as f32));
    let len = (c[0] - a[0]).hypot(c[1] - a[1]);
    let along = [(c[0] - a[0]) / len, (c[1] - a[1]) / len];
    let out = [along[1], -along[0]];
    let mid = [(a[0] + c[0]) * 0.5, (a[1] + c[1]) * 0.5];
    for (hw, hd) in [(8.0f32, 5.0f32), (6.0, 4.0), (4.5, 3.0)] {
        let at = |u: f32, o: f32| [mid[0] + along[0] * u + out[0] * (o + hd + 1.0), mid[1] + along[1] * u + out[1] * (o + hd + 1.0)];
        let spots = [(0.0, 0.0), (-hw, -hd), (hw, -hd), (hw, hd), (-hw, hd), (0.0, hd), (0.0, -hd)].map(|(u, o)| at(u, o));
        let free = spots.iter().all(|q| {
            (0.0..SIZE).contains(&q[0])
                && (0.0..SIZE).contains(&q[1])
                && !on_carriageway(&t.tile.roads, &t.detail.roads, None, q[0], q[1], 0.5)
                && !t.tile.buildings.iter().any(|b| point_in_polygon([f64::from(q[0]), f64::from(q[1])], &b.footprint))
        });
        if !free {
            continue;
        }
        let ground = |u: f32, o: f32| {
            let q = at(u, o);
            v3(q[0], q[1], t.detail.ground.height(q[0], q[1]))
        };
        let dir = v3(out[0], out[1], 0.0);
        let yaw = facing(dir);
        let roof = ground(0.0, 0.0) + Vec3::Y * 5.0;
        g.props.block(roof, Vec3::new(hw * 2.0, 0.9, hd * 2.0), yaw, 1.0, rgb([238, 238, 234]));
        for (y, h, c) in [(0.12, 0.3, [0.75, 0.05, 0.04, 1.0]), (0.46, 0.22, [0.02, 0.16, 0.55, 1.0])] {
            g.glow.block(roof + Vec3::Y * y, Vec3::new(hw * 2.0 + 0.06, h, hd * 2.0 + 0.06), yaw, 1.0, shade(c, 0.6));
        }
        // Underside with light panels.
        let turn = Quat::from_rotation_y(yaw);
        let flat = |x: f32, z: f32, w: f32, d: f32, y: f32| [(-w, -d), (w, -d), (w, d), (-w, d)].map(|(a, b)| roof + turn * Vec3::new(x + a, y, z + b));
        g.props.quad(flat(0.0, 0.0, hw, hd, 0.0), rgb([200, 202, 200]));
        for x in [-0.5, 0.5] {
            for z in [-0.45, 0.45] {
                g.glow.quad(flat(x * hw, z * hd, 0.9, 0.35, -0.02), [0.9, 0.95, 1.0, 1.0]);
            }
        }
        for s in [-1.0f32, 1.0] {
            let island = ground(s * hw * 0.5, 0.0);
            g.props.block(island, Vec3::new(1.1, 0.16, hd * 1.3), yaw, 1.0, rgb([190, 188, 180]));
            for z in [-1.0f32, 1.0] {
                let q = island + turn * Vec3::new(0.0, 0.0, z * hd * 0.55);
                g.props.block(q, Vec3::new(0.35, 5.0, 0.35), yaw, 1.0, rgb([220, 222, 220]));
                let pump = island + turn * Vec3::new(0.0, 0.16, z * hd * 0.22);
                g.props.block(pump, Vec3::new(0.55, 1.55, 0.9), yaw, 1.0, rgb([232, 232, 228]));
                g.deco.block(pump + Vec3::Y * 0.2, Vec3::new(0.6, 0.45, 0.92), yaw, 1.0, rgb([190, 40, 34]));
                g.glow.block(pump + Vec3::Y * 1.1, Vec3::new(0.58, 0.28, 0.6), yaw, 1.0, [0.25, 0.35, 0.30, 1.0]);
            }
        }
        return;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tile_mesh::{build_step, TileLod};
    use tw_core::world_region::{latlon_to_world_region, tile_at};
    use tw_core::world_tile::build_world_tile;

    fn tile() -> WorldTile {
        let [e, n] = latlon_to_world_region(25.0330, 121.5628);
        build_world_tile(tile_at(e, n), None, None)
    }

    #[test]
    fn lettering_lies_face_up_on_the_carriageway() {
        let (t, mut g) = (tile(), TileGeometry::default());
        road_marks(&t, &mut g);
        assert!(!g.decals.is_empty() && !g.deco.is_empty());
        for m in [&g.decals, &g.deco] {
            // Triangles wind upwards, not only their normals.
            for i in m.idx.as_chunks::<3>().0 {
                let [a, b, c] = i.map(|i| Vec3::from_array(m.pos[i as usize]));
                assert!((b - a).cross(c - a).y > 0.0);
            }
        }
        for p in g.decals.pos.iter().step_by(4) {
            assert!(on_carriageway(&t.tile.roads, &t.detail.roads, None, p[0], -p[2], 0.2), "{p:?}");
        }
    }

    #[test]
    fn marks_are_painted_on_both_ends_of_a_street() {
        // Streets that end at a junction and streets that begin there both have approaching drivers.
        let (t, mut g) = (tile(), TileGeometry::default());
        road_marks(&t, &mut g);
        let c = |i: usize| RoadCtx { t: &t, ex: &t.detail.roads[i], sec: sections(&t.detail.roads[i].profile), lift: 0.0 };
        let (mut near_start, mut near_end) = (0, 0);
        for p in g.decals.pos.iter().step_by(4) {
            for i in 0..t.tile.roads.len() {
                let c = c(i);
                let (s, off) = c.nearest([p[0], -p[2]]);
                if off.abs() < 6.0 {
                    near_start += u32::from(s < c.length() * 0.5);
                    near_end += u32::from(s > c.length() * 0.5);
                }
            }
        }
        assert!(near_start > 0 && near_end > 0, "{near_start} {near_end}");
    }

    #[test]
    fn small_details_stay_a_minor_part_of_the_tile() {
        let (t, mut g) = (tile(), TileGeometry::default());
        for step in 0..crate::tile_mesh::BUILD_STEPS {
            build_step(&t, TileLod::Full, 256, &mut g, step);
        }
        let mut extra = TileGeometry::default();
        road_marks(&t, &mut extra);
        wires(&t, &mut extra);
        assert!(extra.triangles() * 5 < g.triangles(), "{} of {}", extra.triangles(), g.triangles());
    }
}
