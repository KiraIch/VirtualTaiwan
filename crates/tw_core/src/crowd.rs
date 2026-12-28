//! Pedestrians: they follow the kerbs around the blocks of the streamed road network, never the carriageway,
//! and cross only on the zebra crossings of signalised junctions while the crossed traffic has red.

use std::collections::HashMap;

use crate::collision::{TileColliders, PEDESTRIAN};
use crate::contracts::{RoadClass, TILE_SIZE_M};
use crate::pcg_interior::SplitMix64;
use crate::road_graph::RoadGraph;
use crate::signals::{axis_of, heads};
use crate::street_layout::SIDEWALK_M;
use crate::world_tile::{WorldTile, SIGNAL_CYCLE_S};

/// Distance between the edge of the carriageway and the walking line.
const KERB_GAP_M: f64 = 0.55;
const NONE: u32 = u32::MAX;
const CELL_M: f64 = 32.0;

type Key = ([i64; 2], [i64; 2]);

/// Place on the walking network.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Link {
    /// Along the right-hand kerb of a half-edge.
    Kerb(u32),
    /// Across the street that leaves a junction along a half-edge, from its right to its left side.
    Cross(u32),
}

/// One direction of a street between two graph nodes. The walking line runs on its right.
#[derive(Debug, Clone, PartialEq)]
struct Half {
    /// Position of the node it starts from.
    origin: [f64; 2],
    to: usize,
    /// Quantized end points, stable across rebuilds.
    key: Key,
    /// Same street, other direction.
    twin: u32,
    /// Half-edge met at `to` when keeping to the kerb, and its inverse.
    next: u32,
    prev: u32,
    half_width: f64,
    len: f64,
    dir: [f64; 2],
    z: [f32; 2],
    /// Walking distance from the centerline.
    side: f64,
    /// Room for people to spread away from the kerb.
    room: f64,
    walkable: bool,
    /// Walking line, corner to corner.
    line: [[f64; 2]; 2],
    /// Zebra crossing over this street at `from`: distance from the junction, 0 without one.
    zebra: f64,
    /// Offset group of the light at the zebra.
    signal_group: u8,
}

/// Kerbs and crossings around the player.
#[derive(Debug, Clone, Default)]
pub struct WalkNet {
    halves: Vec<Half>,
    keys: HashMap<Key, u32>,
}

fn key(p: [f64; 2]) -> [i64; 2] {
    p.map(|v| (v * 2.0).round() as i64)
}

fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy).max(1e-9)).clamp(0.0, 1.0);
    dist(p, [a[0] + dx * t, a[1] + dy * t])
}

/// Carriageways of the network in a hash grid.
struct Roads<'a> {
    graph: &'a RoadGraph,
    cells: HashMap<[i32; 2], Vec<usize>>,
}

impl<'a> Roads<'a> {
    fn new(graph: &'a RoadGraph) -> Self {
        let mut cells: HashMap<[i32; 2], Vec<usize>> = HashMap::new();
        for e in &graph.edges {
            if e.road_class == RoadClass::Service {
                continue;
            }
            let (a, b) = (graph.nodes[e.from].position, graph.nodes[e.to].position);
            let r = f64::from(e.width_m) * 0.5;
            let c = |v: f64| (v / CELL_M).floor() as i32;
            for y in c(a[1].min(b[1]) - r)..=c(a[1].max(b[1]) + r) {
                for x in c(a[0].min(b[0]) - r)..=c(a[0].max(b[0]) + r) {
                    cells.entry([x, y]).or_default().push(e.id);
                }
            }
        }
        Self { graph, cells }
    }

    /// The point lies on a carriageway at about height `z`.
    fn hit(&self, p: [f64; 2], z: f32) -> bool {
        let c = p.map(|v| (v / CELL_M).floor() as i32);
        self.cells.get(&c).is_some_and(|l| {
            l.iter().any(|i| {
                let e = &self.graph.edges[*i];
                (e.z[0].min(e.z[1]) - z < 2.5 && z - e.z[0].max(e.z[1]) < 2.5)
                    && to_segment(p, self.graph.nodes[e.from].position, self.graph.nodes[e.to].position) < f64::from(e.width_m) * 0.5 - 0.05
            })
        })
    }
}

impl WalkNet {
    /// `tiles` supply buildings and pavements; without them only the roads count.
    pub fn build(graph: &RoadGraph, tiles: &[&WorldTile]) -> Self {
        let mut net = Self::default();
        let mut at: Vec<Vec<u32>> = vec![Vec::new(); graph.nodes.len()];
        for e in &graph.edges {
            let (a, b) = (graph.nodes[e.from].position, graph.nodes[e.to].position);
            // Driveways are walked past, not along.
            if e.road_class == RoadClass::Service || e.length_m < 0.3 || net.keys.contains_key(&(key(a), key(b))) {
                continue;
            }
            let id = net.halves.len() as u32;
            let main = matches!(e.road_class, RoadClass::Arterial | RoadClass::Secondary);
            let half_width = f64::from(e.width_m) * 0.5;
            let one = Half {
                origin: a,
                to: e.to,
                key: (key(a), key(b)),
                twin: id + 1,
                next: NONE,
                prev: NONE,
                half_width,
                len: e.length_m,
                dir: [(b[0] - a[0]) / e.length_m, (b[1] - a[1]) / e.length_m],
                z: e.z,
                side: half_width + KERB_GAP_M,
                room: if main { f64::from(SIDEWALK_M) - KERB_GAP_M - 0.5 } else { 0.35 },
                walkable: !e.graded && e.road_class != RoadClass::Motorway,
                line: [a, b],
                zebra: 0.0,
                signal_group: 0,
            };
            let two = Half {
                origin: b,
                to: e.from,
                key: (key(b), key(a)),
                twin: id,
                dir: one.dir.map(|v| -v),
                z: [e.z[1], e.z[0]],
                line: [b, a],
                ..one.clone()
            };
            net.keys.extend([(one.key, id), (two.key, id + 1)]);
            net.halves.extend([one, two]);
            at[e.from].push(id);
            at[e.to].push(id + 1);
        }
        for (node, arms) in at.iter_mut().enumerate() {
            let angle = |h: &u32| net.halves[*h as usize].dir[1].atan2(net.halves[*h as usize].dir[0]);
            arms.sort_by(|a, b| angle(a).total_cmp(&angle(b)));
            let n = arms.len();
            let radius = arms.iter().map(|h| net.halves[*h as usize].half_width).fold(0.0, f64::max);
            for i in 0..n {
                // Arriving along the twin of arm i and keeping right leads to the next arm counter-clockwise.
                let (arrive, leave) = (net.halves[arms[i] as usize].twin, arms[(i + 1) % n]);
                net.halves[arrive as usize].next = leave;
                net.halves[leave as usize].prev = arrive;
                // The renderer paints the zebra from 1.2 to 4.2 m beyond the junction.
                let g = &mut net.halves[arms[i] as usize];
                if graph.nodes[node].has_traffic_signal && n >= 3 && g.walkable && g.len > radius + 4.5 {
                    g.zebra = radius + 2.7;
                    g.signal_group = graph.nodes[node].signal_group;
                }
            }
        }
        let roads = Roads::new(graph);
        let solids: HashMap<[i32; 2], &TileColliders> = tiles.iter().map(|t| (t.tile.tile_id, &t.solids)).collect();
        net.place_lines(graph);
        // Move the walking line of a street where walls or posts stand in the way, then connect the corners.
        let mut sides: Vec<f64> = Vec::with_capacity(net.halves.len());
        for h in &net.halves {
            let base = h.half_width + KERB_GAP_M;
            let shift = if h.walkable && !solids.is_empty() {
                [0.0, 0.5, 1.0, -0.35]
                    .into_iter()
                    .filter(|s| *s <= h.room.max(0.5))
                    .map(|s| (s, obstacles(h, s, &solids)))
                    .min_by(|a, b| a.1.cmp(&b.1).then(a.0.abs().total_cmp(&b.0.abs())))
                    .map_or(0.0, |s| s.0)
            } else {
                0.0
            };
            sides.push(base + shift);
        }
        for (h, side) in net.halves.iter_mut().zip(sides) {
            h.room = (h.room - (side - h.side).max(0.0)).max(0.0);
            h.side = side;
        }
        net.place_lines(graph);
        for h in &mut net.halves {
            let (a, b) = (h.line[0], h.line[1]);
            let len = dist(a, b);
            // Corners that swapped places mean the block is smaller than its streets are wide.
            let forward = (b[0] - a[0]) * h.dir[0] + (b[1] - a[1]) * h.dir[1] > 0.0;
            let n = (len / 1.5).ceil().max(1.0) as usize;
            let z = (h.z[0] + h.z[1]) * 0.5;
            h.walkable &= forward && !(0..=n).any(|i| {
                let t = i as f64 / n as f64;
                roads.hit([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t], z)
            });
        }
        net
    }

    /// Lets the walking lines of every half-edge and its successor meet in a corner.
    fn place_lines(&mut self, graph: &RoadGraph) {
        for i in 0..self.halves.len() {
            let h = &self.halves[i];
            let g = &self.halves[h.next as usize];
            let v = graph.nodes[h.to].position;
            let (rh, rg) = ([h.dir[1], -h.dir[0]], [g.dir[1], -g.dir[0]]);
            let cross = h.dir[0] * g.dir[1] - h.dir[1] * g.dir[0];
            let p = if cross.abs() > 0.12 {
                // Solve v + rh * side_h + dir_h * t on the line of g.
                let t = ((rg[0] * g.side - rh[0] * h.side) * g.dir[1] - (rg[1] * g.side - rh[1] * h.side) * g.dir[0]) / cross;
                let t = t.clamp(-40.0, 12.0);
                [v[0] + rh[0] * h.side + h.dir[0] * t, v[1] + rh[1] * h.side + h.dir[1] * t]
            } else {
                let s = h.side.max(g.side);
                [v[0] + rh[0] * s, v[1] + rh[1] * s]
            };
            let next = h.next as usize;
            self.halves[i].line[1] = p;
            self.halves[next].line[0] = p;
        }
    }

    pub fn is_empty(&self) -> bool {
        self.halves.is_empty()
    }

    fn half(&self, h: u32) -> &Half {
        &self.halves[h as usize]
    }

    /// Kerb corners at both ends of a link, named by the half-edge that ends there.
    fn ends(&self, l: Link) -> [u32; 2] {
        match l {
            Link::Kerb(h) => [self.half(h).prev, h],
            Link::Cross(g) => [self.half(g).prev, self.half(g).twin],
        }
    }

    /// Way over the zebra crossing: kerb corner, both ends of the zebra, kerb corner.
    fn crossing(&self, g: u32) -> [[f64; 2]; 4] {
        let h = self.half(g);
        let twin = self.half(h.twin);
        // Right of the street seen from the junction.
        let at = |side: f64| [h.origin[0] + h.dir[0] * h.zebra + h.dir[1] * side, h.origin[1] + h.dir[1] * h.zebra - h.dir[0] * side];
        [h.line[0], at(h.side), at(-twin.side), twin.line[1]]
    }

    fn path(&self, l: Link) -> Vec<[f64; 2]> {
        match l {
            Link::Kerb(h) => self.half(h).line.to_vec(),
            Link::Cross(g) => self.crossing(g).to_vec(),
        }
    }

    fn length(&self, l: Link) -> f64 {
        match l {
            Link::Kerb(h) => dist(self.half(h).line[0], self.half(h).line[1]),
            Link::Cross(g) => self.crossing(g).windows(2).map(|w| dist(w[0], w[1])).sum(),
        }
    }

    /// Links that start or end at a corner with the walking direction away from it.
    fn onward(&self, corner: u32) -> Vec<(Link, bool)> {
        let h = self.half(corner);
        let mut out = Vec::with_capacity(4);
        if h.walkable {
            out.push((Link::Kerb(corner), false));
        }
        if self.half(h.next).walkable {
            out.push((Link::Kerb(h.next), true));
        }
        if self.half(h.next).zebra > 0.0 {
            out.push((Link::Cross(h.next), true));
        }
        if self.half(h.twin).zebra > 0.0 {
            out.push((Link::Cross(h.twin), false));
        }
        out
    }

    /// Seconds left on the countdown of the zebra; 0 while the red man is lit.
    fn walk_time(&self, g: u32, time_s: f64) -> f64 {
        let h = self.half(g);
        // People cross this street along the other axis.
        heads(SIGNAL_CYCLE_S, h.signal_group, time_s)[1 - axis_of(h.dir)].walk_s
    }
}

/// Number of samples of a shifted walking line that touch a wall or a post.
fn obstacles(h: &Half, shift: f64, solids: &HashMap<[i32; 2], &TileColliders>) -> u32 {
    let r = [h.dir[1], -h.dir[0]];
    let n = dist(h.line[0], h.line[1]).ceil().clamp(1.0, 400.0) as usize;
    let mut hits = 0;
    for i in 0..=n {
        let t = i as f64 / n as f64;
        let p: [f64; 2] = std::array::from_fn(|k| h.line[0][k] + (h.line[1][k] - h.line[0][k]) * t + r[k] * shift);
        let tile = p.map(|v| (v / TILE_SIZE_M).floor() as i32);
        let q: [f32; 2] = std::array::from_fn(|k| (p[k] - f64::from(tile[k]) * TILE_SIZE_M) as f32);
        let z = h.z[0] + (h.z[1] - h.z[0]) * t as f32;
        if solids.get(&tile).is_some_and(|s| s.push_out(q, PEDESTRIAN.radius, z, true).is_some()) {
            hits += 1;
        }
    }
    hits
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Walker {
    pub id: usize,
    pub link: Link,
    /// Walking along the link or against it.
    pub forward: bool,
    /// Distance from the start of the link in walking direction.
    pub progress_m: f64,
    pub speed_mps: f32,
    /// 0..=1, spreads people over the width of the pavement.
    pub inset: f32,
    pub look: u32,
    /// Next link, waiting for a green light or a free way.
    waiting: Option<(Link, bool)>,
    /// How long somebody has been standing in the way.
    held_s: f32,
    moving: bool,
    /// Walks side by side with a friend.
    pub paired: bool,
    /// Where the friend is; he follows around corners.
    friend_at: Option<[f64; 2]>,
    /// Current step aside, away from the carriageway.
    aside_m: f32,
    /// Current pace compared to the usual one.
    pace: f32,
    /// Knockback displacement and velocity after being bumped or launched by a vehicle/explosion.
    knock_off: [f64; 2],
    knock_vel: [f64; 2],
    stun_s: f32,
    fly_z: f32,
    fly_vz: f32,
    spin_rad: f32,
    /// `0` healthy, `1` lightly hurt/limping, `2` downed/incapacitated.
    injured: u8,
    downed_s: f32,
}

/// People who left without an umbrella; they run for shelter in the rain.
pub fn without_umbrella(look: u32) -> bool {
    look % 7 >= 5
}

/// Distance between two friends.
const PAIR_GAP_M: f64 = 0.62;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WalkerPose {
    pub id: usize,
    pub pos: [f64; 2],
    pub dir: [f64; 2],
    pub z: f32,
    pub speed_mps: f32,
    pub look: u32,
    pub crossing: bool,
    pub stumbled: bool,
    pub fly_z: f32,
    pub spin_rad: f32,
    pub injured: u8,
    pub gawking: bool,
}

/// Fraction of the daytime crowd that is outside at a given time of day.
pub fn activity_at(world_time_s: f64) -> f32 {
    const CURVE: [(f32, f32); 9] = [
        (0.0, 0.25),
        (4.0, 0.08),
        (6.5, 0.35),
        (8.0, 0.95),
        (10.0, 0.7),
        (12.3, 1.0),
        (18.0, 1.0),
        (21.0, 0.8),
        (24.0, 0.25),
    ];
    on_curve(&CURVE, world_time_s)
}

/// Daily curve through `(hour, value)` points.
pub(crate) fn on_curve(curve: &[(f32, f32)], world_time_s: f64) -> f32 {
    let h = ((world_time_s / 3600.0).rem_euclid(24.0)) as f32;
    curve
        .windows(2)
        .find(|w| h <= w[1].0)
        .map_or(curve[0].1, |w| w[0].1 + (w[1].1 - w[0].1) * (h - w[0].0) / (w[1].0 - w[0].0))
}

/// Vehicles on the streets as a fraction of the busiest hours: rush hours, a slower noon, empty nights.
pub fn traffic_at(world_time_s: f64) -> f32 {
    const CURVE: [(f32, f32); 12] = [
        (0.0, 0.30),
        (2.0, 0.16),
        (4.5, 0.14),
        (6.0, 0.35),
        (7.5, 1.0),
        (9.0, 1.0),
        (10.5, 0.72),
        (16.5, 0.78),
        (17.5, 1.0),
        (19.5, 1.0),
        (22.0, 0.55),
        (24.0, 0.30),
    ];
    on_curve(&CURVE, world_time_s)
}

/// Pace of the traffic compared to the daytime: dense in the rush hours, fast on empty roads at night.
pub fn cruise_at(world_time_s: f64) -> f32 {
    const CURVE: [(f32, f32); 10] = [(0.0, 1.22), (4.0, 1.25), (6.0, 1.1), (7.5, 0.86), (9.0, 0.9), (10.5, 1.0), (17.0, 0.9), (19.0, 0.86), (21.0, 1.0), (24.0, 1.22)];
    on_curve(&CURVE, world_time_s)
}

/// Fraction of the rooms occupied in the evening that still have their lights on: flats go dark around
/// midnight, offices empty after work.
pub fn windows_lit_at(world_time_s: f64, office: bool) -> f32 {
    const HOME: [(f32, f32); 10] = [(0.0, 0.30), (1.0, 0.14), (3.0, 0.05), (5.0, 0.08), (6.5, 0.35), (8.0, 0.25), (17.0, 0.5), (19.5, 1.0), (22.0, 0.9), (24.0, 0.30)];
    const OFFICE: [(f32, f32); 8] = [(0.0, 0.08), (6.0, 0.05), (8.5, 0.9), (18.0, 1.0), (20.0, 0.6), (22.0, 0.25), (23.0, 0.12), (24.0, 0.08)];
    on_curve(if office { &OFFICE } else { &HOME }, world_time_s)
}

/// Fraction of the shop signs that are switched on after dark.
pub fn shop_lights_at(world_time_s: f64) -> f32 {
    const OPEN: [(f32, f32); 7] = [(0.0, 0.35), (2.0, 0.2), (5.0, 0.2), (7.0, 0.6), (11.0, 1.0), (21.5, 1.0), (24.0, 0.35)];
    on_curve(&OPEN, world_time_s)
}

/// What a line of people waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueFor {
    Bus,
    /// Shops with a counter to the street; busy at meal times.
    Food,
}

/// Somebody standing in a line: distance behind its head, sideways offset, turn against the line in radians.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QueuePlace {
    pub behind_m: f32,
    pub aside_m: f32,
    pub turn_rad: f32,
    pub look: u32,
}

/// People waiting at one stop or shop. The same `seed` keeps the same people in place; the line only grows
/// and shrinks at its end with the time of day.
pub fn queue_places(what: QueueFor, seed: u64, world_time_s: f64) -> impl Iterator<Item = QueuePlace> {
    let mut rng = SplitMix64::new(seed ^ 0x51f1_5eed);
    let busy = match what {
        QueueFor::Bus => activity_at(world_time_s) * 7.0,
        QueueFor::Food => {
            const MEALS: [(f32, f32); 11] = [(0.0, 0.0), (6.5, 0.0), (7.5, 0.5), (9.5, 0.1), (11.5, 0.6), (12.3, 1.0), (13.5, 0.2), (17.0, 0.3), (18.5, 1.0), (21.0, 0.3), (24.0, 0.0)];
            on_curve(&MEALS, world_time_s) * 7.0
        }
    };
    let count = (busy * rng.next_f32()).round() as usize;
    let mut behind_m = 0.0;
    (0..count).map(move |_| {
        let place = QueuePlace {
            behind_m,
            aside_m: (rng.next_f32() - 0.5) * 0.3,
            turn_rad: (rng.next_f32() - 0.5) * 0.9,
            look: (rng.next_u64() >> 32) as u32,
        };
        behind_m += 0.62 + rng.next_f32() * 0.35;
        place
    })
}

#[derive(Debug, Clone)]
pub struct Crowd {
    pub walkers: Vec<Walker>,
    /// Somebody the walkers stop for (the player on foot or in a vehicle).
    pub yield_to: Option<[f64; 2]>,
    /// It rains: those without an umbrella run close to the houses.
    pub raining: bool,
    /// Active incident (burning/exploded car or downed pedestrian) attracting bystander gawkers.
    pub gawk_at: Option<[f64; 2]>,
    net: WalkNet,
    rng: SplitMix64,
}

impl Crowd {
    pub fn new(seed: u64) -> Self {
        Self {
            walkers: Vec::new(),
            yield_to: None,
            raining: false,
            gawk_at: None,
            net: WalkNet::default(),
            rng: SplitMix64::new(seed),
        }
    }

    /// Moves to a rebuilt network: walkers keep their street, those whose street is gone leave.
    pub fn rebind(&mut self, new: WalkNet) {
        let old = std::mem::take(&mut self.net);
        let map = |h: u32| new.keys.get(&old.half(h).key).copied();
        self.walkers.retain_mut(|w| {
            let moved = |l: Link| match l {
                Link::Kerb(h) => map(h).filter(|h| new.half(*h).walkable).map(Link::Kerb),
                Link::Cross(h) => map(h).filter(|h| new.half(*h).zebra > 0.0).map(Link::Cross),
            };
            let Some(l) = moved(w.link) else { return false };
            w.link = l;
            w.waiting = None;
            w.progress_m = w.progress_m.min(new.length(l));
            true
        });
        self.net = new;
    }

    fn place(&self, w: &Walker) -> ([f64; 2], [f64; 2]) {
        let Link::Kerb(h) = w.link else { return self.place_at(w, 0.0) };
        self.place_at(w, self.offset(w, h))
    }

    /// Distance of a walker from the walking line, away from the carriageway.
    fn offset(&self, w: &Walker, h: u32) -> f64 {
        let room = self.net.half(h).room;
        (f64::from(w.inset) * room + f64::from(w.aside_m)).clamp(0.0, room)
    }

    /// Place and direction of the friend of a walker: beside him towards the houses or the kerb, and as far
    /// behind as the pavement is too narrow.
    fn friend(&self, w: &Walker) -> ([f64; 2], [f64; 2]) {
        let (out, beside) = match w.link {
            Link::Kerb(h) => {
                let (own, room) = (self.offset(w, h), self.net.half(h).room);
                let out = if room - own >= own { (own + PAIR_GAP_M).min(room) } else { (own - PAIR_GAP_M).max(0.0) };
                // Both walking lines meet at the corners.
                let len = self.net.length(w.link);
                let ends = w.progress_m.min(len - w.progress_m).max(0.0);
                (out, (out - own).abs() * (ends / 3.0).min(1.0))
            }
            Link::Cross(_) => (0.0, 0.0),
        };
        let back = (PAIR_GAP_M * PAIR_GAP_M - beside * beside).max(0.0).sqrt();
        let progress_m = if w.progress_m >= back { w.progress_m - back } else { w.progress_m + back };
        self.place_at(&Walker { progress_m, ..*w }, out)
    }

    fn place_at(&self, w: &Walker, out: f64) -> ([f64; 2], [f64; 2]) {
        let mut path = self.net.path(w.link);
        if !w.forward {
            path.reverse();
        }
        let mut left = w.progress_m;
        let last = path.len() - 2;
        for (i, s) in path.windows(2).enumerate() {
            let len = dist(s[0], s[1]);
            if left <= len || i == last {
                let t = if len > 1e-6 { (left / len).clamp(0.0, 1.0) } else { 1.0 };
                let dir = if len > 1e-6 { [(s[1][0] - s[0][0]) / len, (s[1][1] - s[0][1]) / len] } else { [1.0, 0.0] };
                let mut p = [s[0][0] + (s[1][0] - s[0][0]) * t, s[0][1] + (s[1][1] - s[0][1]) * t];
                if let Link::Kerb(h) = w.link {
                    // Spread away from the carriageway, tapering off towards the corners.
                    let h = self.net.half(h);
                    let ends = left.min(len - left).max(0.0);
                    let out = out * (ends / 3.0).min(1.0);
                    p[0] += h.dir[1] * out;
                    p[1] -= h.dir[0] * out;
                }
                return (p, dir);
            }
            left -= len;
        }
        (path[0], [1.0, 0.0])
    }

    /// Drop walkers farther than `radius_m` and refill up to `count` at distances over `clear_m`
    /// (anywhere when nobody is left, that is after spawning and long-distance travel).
    pub fn repopulate(&mut self, viewer: [f64; 2], count: usize, clear_m: f64, radius_m: f64) {
        let mut walkers = std::mem::take(&mut self.walkers);
        walkers.retain(|w| dist(self.place(w).0, viewer) < radius_m);
        let mut people = 0;
        walkers.retain(|w| {
            people += 1 + usize::from(w.paired);
            people <= count
        });
        let mut people = walkers.iter().map(|w| 1 + usize::from(w.paired)).sum::<usize>();
        self.walkers = walkers;
        if people >= count {
            return;
        }
        let min = if self.walkers.is_empty() { 0.0 } else { clear_m };
        // Streets in reach, picked in proportion to their length.
        let mut total = 0.0;
        let near: Vec<(u32, f64)> = self
            .net
            .halves
            .iter()
            .enumerate()
            .filter(|(_, h)| h.walkable && to_segment(viewer, h.line[0], h.line[1]) < radius_m)
            .map(|(i, h)| {
                total += dist(h.line[0], h.line[1]);
                (i as u32, total)
            })
            .collect();
        if near.is_empty() {
            return;
        }
        let mut budget = count * 8;
        let mut next_id = self.walkers.iter().map(|w| w.id + 1).max().unwrap_or(0);
        while people < count && budget > 0 {
            budget -= 1;
            let pick = f64::from(self.rng.next_f32()) * total;
            let i = near.partition_point(|n| n.1 < pick).min(near.len() - 1);
            let link = Link::Kerb(near[i].0);
            let w = Walker {
                id: next_id,
                link,
                forward: self.rng.next_f32() < 0.5,
                progress_m: f64::from(self.rng.next_f32()) * self.net.length(link),
                speed_mps: 0.9 + self.rng.next_f32() * 0.8,
                inset: self.rng.next_f32(),
                look: (self.rng.next_u64() >> 32) as u32,
                waiting: None,
                held_s: 0.0,
                moving: true,
                paired: false,
                friend_at: None,
                aside_m: 0.0,
                pace: 1.0,
                knock_off: [0.0, 0.0],
                knock_vel: [0.0, 0.0],
                stun_s: 0.0,
                fly_z: 0.0,
                fly_vz: 0.0,
                spin_rad: 0.0,
                injured: 0,
                downed_s: 0.0,
            };
            // Friends need a pavement on which two fit beside each other.
            let paired = people + 1 < count && w.look % 9 < 2 && self.net.half(near[i].0).room > PAIR_GAP_M;
            let d = dist(self.place(&w).0, viewer);
            if d < radius_m && d >= min {
                people += 1 + usize::from(paired);
                self.walkers.push(Walker { paired, ..w });
                next_id += 1;
            }
        }
    }

    /// Knock a pedestrian back (or launch them airborne and leave them injured/downed on hard hits).
    pub fn knock_walker(&mut self, id: usize, dir: [f64; 2], speed_mps: f64) {
        let len = dir[0].hypot(dir[1]);
        if len < 1e-4 {
            return;
        }
        let ux = dir[0] / len;
        let uy = dir[1] / len;
        let impulse = speed_mps.clamp(2.0, 14.0);
        for w in &mut self.walkers {
            if w.id == id || (w.paired && w.id + 100_003 == id) {
                let launch = impulse > 4.5;
                let h_mul = if launch { 1.15 } else { 1.0 };
                w.knock_vel = [ux * impulse * h_mul, uy * impulse * h_mul];
                w.stun_s = if launch { 3.2 } else { (0.7 + impulse as f32 * 0.16).clamp(0.7, 2.4) };
                if launch {
                    w.fly_vz = (impulse as f32 * 0.65).clamp(2.8, 11.0);
                    w.injured = 2;
                    w.downed_s = if impulse > 9.5 { 120.0 } else { 35.0 };
                } else {
                    w.injured = w.injured.max(1);
                    w.pace = 0.55;
                }
                w.moving = false;
                break;
            }
        }
    }

    /// Launch all pedestrians within `radius_m` radially outward and skyward from an explosion.
    pub fn blast(&mut self, center: [f64; 2], radius_m: f64, strength: f64) {
        let mut hits: Vec<(usize, [f64; 2], f64)> = Vec::new();
        for w in &self.walkers {
            let (pos, _) = self.place(w);
            let dx = pos[0] + w.knock_off[0] - center[0];
            let dy = pos[1] + w.knock_off[1] - center[1];
            let d = dx.hypot(dy);
            if d < radius_m {
                let falloff = (1.0 - d / radius_m).max(0.25);
                let dir = if d > 0.05 { [dx / d, dy / d] } else { [1.0, 0.0] };
                hits.push((w.id, dir, strength * falloff));
            }
        }
        for (id, dir, speed) in hits {
            self.knock_walker(id, dir, speed.max(5.0));
        }
    }

    /// Rescue downed (`injured == 2`) pedestrians within `radius_m` of `center`, clearing them from the road.
    pub fn rescue_near(&mut self, center: [f64; 2], radius_m: f64) -> usize {
        let hits: Vec<usize> = self
            .walkers
            .iter()
            .enumerate()
            .filter_map(|(i, w)| {
                if w.injured != 2 {
                    return None;
                }
                let (pos, _) = self.place(w);
                ((pos[0] + w.knock_off[0] - center[0]).hypot(pos[1] + w.knock_off[1] - center[1]) < radius_m).then_some(i)
            })
            .collect();
        for &i in &hits {
            let w = &mut self.walkers[i];
            w.injured = 0;
            w.downed_s = 0.0;
            w.stun_s = 0.0;
            w.fly_z = 0.0;
            w.fly_vz = 0.0;
            w.spin_rad = 0.0;
            w.knock_off = [0.0, 0.0];
            w.knock_vel = [0.0, 0.0];
            w.pace = 1.0;
        }
        hits.len()
    }

    pub fn step(&mut self, dt_s: f64, world_time_s: f64) {
        let mut walkers = std::mem::take(&mut self.walkers);
        self.step_aside(&mut walkers, dt_s as f32);
        let drag = (-4.8 * dt_s).exp();
        let air_drag = (-0.85 * dt_s).exp();
        let recover = (-2.8 * dt_s).exp();
        for w in &mut walkers {
            w.moving = false;
            if w.fly_z > 0.0 || w.fly_vz > 0.0 {
                w.fly_z += w.fly_vz * dt_s as f32;
                w.fly_vz -= 12.5 * dt_s as f32;
                w.spin_rad += 7.5 * dt_s as f32;
                if w.fly_z <= 0.0 {
                    w.fly_z = 0.0;
                    if w.fly_vz < -2.6 {
                        w.fly_vz = -w.fly_vz * 0.35;
                    } else {
                        w.fly_vz = 0.0;
                    }
                }
            } else {
                w.spin_rad *= recover as f32;
            }
            if w.downed_s > 0.0 && w.fly_z <= 0.01 && w.fly_vz == 0.0 {
                w.downed_s = (w.downed_s - dt_s as f32).max(0.0);
                w.knock_vel[0] *= drag;
                w.knock_vel[1] *= drag;
                w.stun_s = w.stun_s.max(0.2);
                if w.downed_s == 0.0 {
                    w.injured = 1;
                    w.pace = 0.55;
                }
                continue;
            }
            if w.stun_s > 0.0 || w.knock_vel[0].hypot(w.knock_vel[1]) > 0.05 || w.fly_z > 0.0 {
                let max_off = if w.fly_z > 0.0 || w.stun_s > 1.5 { 14.0 } else { 3.2 };
                w.knock_off[0] = (w.knock_off[0] + w.knock_vel[0] * dt_s).clamp(-max_off, max_off);
                w.knock_off[1] = (w.knock_off[1] + w.knock_vel[1] * dt_s).clamp(-max_off, max_off);
                let d_k = if w.fly_z > 0.0 { air_drag } else { drag };
                w.knock_vel[0] *= d_k;
                w.knock_vel[1] *= d_k;
                w.stun_s = (w.stun_s - dt_s as f32).max(0.0);
                continue;
            }
            if let Some(gawk) = self.gawk_at.filter(|_| w.injured == 0) {
                let (pos, _) = self.place(w);
                let d = dist(pos, gawk);
                if (5.0..26.0).contains(&d) {
                    continue;
                }
            }
            if w.knock_off[0].hypot(w.knock_off[1]) > 0.01 {
                w.knock_off[0] *= recover;
                w.knock_off[1] *= recover;
            } else {
                w.knock_off = [0.0, 0.0];
            }
            if let Some((link, forward)) = w.waiting {
                if let Link::Cross(g) = link {
                    let end = self.net.length(w.link);
                    let stride = f64::from(w.speed_mps) * dt_s;
                    // Start only with enough time left to reach the other side.
                    let need = (self.net.length(link) + end - w.progress_m) / f64::from(w.speed_mps);
                    if self.net.walk_time(g, world_time_s) < need.min(34.0) {
                        // Meanwhile people gather behind the corner instead of standing inside each other.
                        let room = match w.link {
                            Link::Kerb(_) => end * 0.5,
                            // Only the last bit after a zebra lies on the pavement.
                            Link::Cross(h) => {
                                let way = self.net.crossing(h);
                                if w.forward { dist(way[2], way[3]) } else { dist(way[0], way[1]) }
                            }
                        };
                        let place = end - ((w.id % 6) as f64 * 0.55).min(room);
                        w.moving = w.progress_m - place > 0.05;
                        w.progress_m = (w.progress_m - stride * 0.6).max(place.min(w.progress_m));
                        continue;
                    }
                    if w.progress_m + stride < end {
                        w.progress_m += stride;
                        w.moving = true;
                        continue;
                    }
                }
                (w.link, w.forward, w.progress_m, w.waiting) = (link, forward, 0.0, None);
            }
            if let Some(p) = self.yield_to {
                let (at, dir) = self.place(w);
                let d = [p[0] - at[0], p[1] - at[1]];
                let (ahead, aside) = (d[0] * dir[0] + d[1] * dir[1], (d[0] * dir[1] - d[1] * dir[0]).abs());
                if ahead > 0.0 && ahead < 1.1 && aside < 0.7 && w.held_s < 4.0 {
                    w.held_s += dt_s as f32;
                    continue;
                }
                if ahead.hypot(aside) > 2.0 {
                    w.held_s = 0.0;
                }
            }
            w.moving = true;
            // People hurry on the crossing when the time is short.
            w.pace = match w.link {
                Link::Cross(g) => {
                    let left = (self.net.length(w.link) - w.progress_m) / f64::from(w.speed_mps);
                    if self.net.walk_time(g, world_time_s) < left { 1.8 } else { 1.25 }
                }
                _ if self.raining && without_umbrella(w.look) => 2.1,
                _ => 1.0,
            };
            w.progress_m += f64::from(w.speed_mps * w.pace) * dt_s;
            for _ in 0..8 {
                let len = self.net.length(w.link);
                if w.progress_m < len {
                    break;
                }
                let corner = self.net.ends(w.link)[usize::from(w.forward)];
                let options: Vec<(Link, bool)> = self.net.onward(corner).into_iter().filter(|o| o.0 != w.link).collect();
                w.progress_m -= len;
                let Some(&(link, forward)) = (!options.is_empty()).then(|| &options[self.rng.gen_range_usize(options.len())]) else {
                    // Nowhere to go without stepping onto the road: walk back.
                    w.forward = !w.forward;
                    continue;
                };
                if matches!(link, Link::Cross(_)) {
                    w.progress_m = len;
                    w.waiting = Some((link, forward));
                    break;
                }
                (w.link, w.forward) = (link, forward);
            }
            w.progress_m = w.progress_m.min(self.net.length(w.link));
        }
        for w in walkers.iter_mut().filter(|w| w.paired) {
            let goal = self.friend(w).0;
            let from = w.friend_at.unwrap_or(goal);
            let stride = (f64::from(w.speed_mps * w.pace) + 1.2) * dt_s;
            let k = (stride / dist(from, goal).max(1e-9)).min(1.0);
            w.friend_at = Some(std::array::from_fn(|i| from[i] + (goal[i] - from[i]) * k));
        }
        self.walkers = walkers;
    }

    /// People make room for the player and for each other before they meet.
    fn step_aside(&self, walkers: &mut [Walker], dt_s: f32) {
        let on_kerb: Vec<(u32, bool, f64)> = walkers
            .iter()
            .map(|w| match w.link {
                Link::Kerb(h) => (h, w.forward, if w.forward { w.progress_m } else { self.net.length(w.link) - w.progress_m }),
                Link::Cross(_) => (NONE, w.forward, 0.0),
            })
            .collect();
        for (i, w) in walkers.iter_mut().enumerate() {
            let mut want = 0.0;
            let (h, forward, at) = on_kerb[i];
            if h != NONE {
                let half = self.net.half(h);
                if let Some(p) = self.yield_to {
                    let (pos, dir) = self.place(w);
                    let d = [p[0] - pos[0], p[1] - pos[1]];
                    let ahead = d[0] * dir[0] + d[1] * dir[1];
                    // Positive: the player is farther from the carriageway.
                    let beside = d[0] * half.dir[1] - d[1] * half.dir[0];
                    // Taken by surprise they stop first and walk around the player a moment later.
                    let surprised = ahead < 1.1 && w.aside_m.abs() < 0.05 && w.held_s < 2.2;
                    if (-0.6..3.6).contains(&ahead) && beside.abs() < 0.9 && !surprised {
                        want = if beside > 0.0 && f64::from(w.inset) * half.room > 0.5 { -0.8 } else { 0.8 };
                    }
                }
                let meets = |o: &(u32, bool, f64)| o.0 == h && o.1 != forward && (0.0..2.8).contains(&(if forward { o.2 - at } else { at - o.2 }));
                if want == 0.0 && on_kerb.iter().any(meets) {
                    want = if forward { 0.35 } else { -0.35 };
                }
                if self.raining && without_umbrella(w.look) {
                    want += half.room as f32;
                }
            }
            w.aside_m += (want - w.aside_m).clamp(-1.1 * dt_s, 1.1 * dt_s);
        }
    }

    pub fn poses(&self, out: &mut Vec<WalkerPose>) {
        out.clear();
        for w in &self.walkers {
            let (pos, mut dir) = self.place(w);
            let (Link::Kerb(h) | Link::Cross(h)) = w.link;
            let crossing = matches!(w.link, Link::Cross(_));
            if let Some((Link::Cross(g), forward)) = w.waiting {
                // Face the crossing while waiting.
                let d = self.net.half(g).dir;
                dir = if forward { [-d[1], d[0]] } else { [d[1], -d[0]] };
            }
            let mut gawking = false;
            if let (Some(gawk), true) = (self.gawk_at, w.injured == 0 && !w.moving) {
                let d = dist(gawk, pos);
                if (4.5..26.0).contains(&d) {
                    dir = [(gawk[0] - pos[0]) / d, (gawk[1] - pos[1]) / d];
                    gawking = true;
                }
            }
            if let (Some(p), true) = (self.yield_to, w.held_s > 0.0 && !w.moving && !gawking) {
                // Look at whoever stands in the way.
                let d = dist(p, pos).max(1e-6);
                dir = [(p[0] - pos[0]) / d, (p[1] - pos[1]) / d];
            }
            let h = self.net.half(h);
            let t = if crossing { 0.0 } else { (((pos[0] - h.origin[0]) * h.dir[0] + (pos[1] - h.origin[1]) * h.dir[1]) / h.len.max(1.0)).clamp(0.0, 1.0) };
            let one = WalkerPose {
                id: w.id,
                pos: [pos[0] + w.knock_off[0], pos[1] + w.knock_off[1]],
                dir,
                z: h.z[0] + (h.z[1] - h.z[0]) * t as f32,
                speed_mps: if w.moving { w.speed_mps * w.pace } else { 0.0 },
                look: w.look,
                crossing,
                stumbled: w.stun_s > 0.15,
                fly_z: w.fly_z,
                spin_rad: w.spin_rad,
                injured: w.injured,
                gawking,
            };
            out.push(one);
            if w.paired {
                let (goal, heading) = self.friend(w);
                let at = w.friend_at.unwrap_or(goal);
                // Friends turn a little towards each other.
                let between = [at[0] - pos[0], at[1] - pos[1]];
                let turned = |dir: [f64; 2], s: f64| {
                    let d = [dir[0] + s * between[0], dir[1] + s * between[1]];
                    let n = d[0].hypot(d[1]).max(1e-6);
                    [d[0] / n, d[1] / n]
                };
                let beside = (between[0] * dir[0] + between[1] * dir[1]).abs() < 0.3;
                if let Some(first) = out.last_mut().filter(|_| beside && !crossing) {
                    first.dir = turned(dir, 0.35);
                }
                let dir = if beside && !crossing { turned(heading, -0.35) } else { heading };
                out.push(WalkerPose { id: w.id + 100_003, pos: at, dir, look: w.look / 9 + 1, ..one });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_chunk::{tests::sample_city_chunk, MapChunk};
    use crate::world_tile::build_world_tile;

    const VIEWER: [f64; 2] = [41.0 * 256.0, 80.0 * 256.0 + 128.0];

    fn tiles() -> Vec<WorldTile> {
        let chunk = MapChunk::decode(&sample_city_chunk());
        (80..82).flat_map(|y| (40..44).map(move |x| [x, y])).map(|t| build_world_tile(t, None, Some(&chunk))).collect()
    }

    fn net<'a>(tiles: impl IntoIterator<Item = &'a WorldTile>) -> (RoadGraph, WalkNet) {
        let tiles: Vec<&WorldTile> = tiles.into_iter().collect();
        let graph = RoadGraph::from_world_tiles(tiles.iter().copied());
        let net = WalkNet::build(&graph, &tiles);
        (graph, net)
    }

    fn crowd(net: WalkNet, count: usize) -> Crowd {
        let mut c = Crowd::new(1);
        c.rebind(net);
        c.repopulate(VIEWER, count, 30.0, 400.0);
        c
    }

    fn poses(c: &Crowd) -> Vec<WalkerPose> {
        let mut out = Vec::new();
        c.poses(&mut out);
        out
    }

    #[test]
    fn walkers_stay_off_the_carriageway_and_near_the_viewer() {
        let t = tiles();
        let (g, n) = net(&t);
        let mut c = crowd(n, 60);
        assert!(c.walkers.len() > 40);
        assert!(poses(&c).iter().all(|p| dist(p.pos, VIEWER) < 400.0));
        let on_road = |p: [f64; 2]| {
            g.edges
                .iter()
                .any(|e| !e.graded && e.road_class != RoadClass::Service && to_segment(p, g.nodes[e.from].position, g.nodes[e.to].position) < f64::from(e.width_m) * 0.5)
        };
        let mut before = poses(&c);
        for i in 0..6_000 {
            let time = 9.0 * 3600.0 + f64::from(i) * 0.1;
            c.step(0.1, time);
            let now = poses(&c);
            for (p, q) in now.iter().zip(&before) {
                assert!(p.crossing || !on_road(p.pos), "walker {} on the road at {:?}", p.id, p.pos);
                // Nobody jumps from one side of a street to the other.
                assert!(dist(p.pos, q.pos) < 0.6, "walker {} jumped {} m", p.id, dist(p.pos, q.pos));
            }
            before = now;
        }
    }

    #[test]
    fn streets_are_crossed_on_zebras_and_only_while_traffic_has_red() {
        let t = tiles();
        let (g, n) = net(&t);
        let mut c = crowd(n, 120);
        let mut crossings = 0;
        for i in 0..12_000 {
            let time = f64::from(i) * 0.1;
            c.step(0.1, time);
            // Friends follow half a step behind.
            let first: Vec<WalkerPose> = poses(&c).into_iter().filter(|p| p.id < 100_003).collect();
            assert_eq!(first.len(), c.walkers.len());
            for (p, w) in first.iter().zip(&c.walkers) {
                let Link::Cross(h) = w.link else { continue };
                crossings += 1;
                let h = c.net.half(h);
                let d = [p.pos[0] - h.origin[0], p.pos[1] - h.origin[1]];
                let (along, aside) = (d[0] * h.dir[0] + d[1] * h.dir[1], (d[0] * h.dir[1] - d[1] * h.dir[0]).abs());
                if aside > h.half_width {
                    continue;
                }
                // Between the painted edges of the zebra.
                assert!((along - h.zebra).abs() < 1.5);
                assert!(g.nodes.iter().any(|n| n.has_traffic_signal && dist(n.position, h.origin) < 0.6));
                let node = g.nodes.iter().find(|n| n.has_traffic_signal && dist(n.position, h.origin) < 0.6).unwrap();
                assert_eq!(node.signal_group, h.signal_group);
                let crossed = heads(SIGNAL_CYCLE_S, node.signal_group, time)[axis_of(h.dir)];
                assert_ne!(crossed.vehicles, crate::signals::Lamp::Green);
            }
        }
        assert!(crossings > 500, "{crossings}");
    }

    #[test]
    fn walkers_do_not_walk_through_buildings() {
        let t = tiles();
        let (_, n) = net(&t);
        let mut c = crowd(n, 80);
        let (mut inside, mut all) = (0, 0);
        for i in 0..3_000 {
            c.step(0.2, f64::from(i) * 0.2);
            if i % 10 > 0 {
                continue;
            }
            for p in poses(&c) {
                all += 1;
                let tid = p.pos.map(|v| (v / TILE_SIZE_M).floor() as i32);
                if let Some(t) = t.iter().find(|t| t.tile.tile_id == tid) {
                    let q = [p.pos[0] - f64::from(tid[0]) * TILE_SIZE_M, p.pos[1] - f64::from(tid[1]) * TILE_SIZE_M];
                    inside += u32::from(t.tile.buildings.iter().any(|b| crate::road_graph::point_in_polygon(q, &b.footprint)));
                }
            }
        }
        assert!(inside * 100 < all, "{inside} of {all}");
    }

    #[test]
    fn walkers_stop_in_front_of_the_player() {
        let t = tiles();
        let (_, n) = net(&t);
        let mut c = crowd(n, 1);
        let p = poses(&c)[0];
        c.yield_to = Some([p.pos[0] + p.dir[0] * 0.9, p.pos[1] + p.dir[1] * 0.9]);
        for _ in 0..20 {
            c.step(0.1, 0.0);
        }
        let q = poses(&c)[0];
        assert!(dist(p.pos, q.pos) < 0.2 && q.speed_mps == 0.0);
    }

    #[test]
    fn walkers_survive_a_rebuilt_road_graph() {
        let t = tiles();
        let mut c = crowd(net(&t).1, 40);
        // The same streets in another order: everybody stays in place.
        let before = poses(&c);
        c.rebind(net(t.iter().rev()).1);
        let after = poses(&c);
        assert_eq!(before.len(), after.len());
        for (a, b) in before.iter().zip(&after) {
            assert_eq!(a.id, b.id);
            assert!((a.pos[0] - b.pos[0]).hypot(a.pos[1] - b.pos[1]) < 1.0);
        }
        // Only walkers of the dropped tiles leave.
        let part = net(&t[..1]).1;
        c.rebind(part.clone());
        assert!(!c.walkers.is_empty() && c.walkers.len() < after.len());
        assert!(c.walkers.iter().all(|w| {
            let (Link::Kerb(h) | Link::Cross(h)) = w.link;
            (h as usize) < part.halves.len()
        }));
    }

    #[test]
    fn people_at_a_red_light_do_not_share_one_spot() {
        let t = tiles();
        let mut c = crowd(net(&t).1, 160);
        let (mut pairs, mut apart) = (0, 0);
        for i in 0..6_000 {
            c.step(0.1, f64::from(i) * 0.1);
            if i % 50 > 0 {
                continue;
            }
            let p = poses(&c);
            for (a, w) in c.walkers.iter().enumerate().filter(|(_, w)| w.waiting.is_some() && !w.moving) {
                for (b, v) in c.walkers.iter().enumerate().skip(a + 1) {
                    if v.waiting.is_some() && !v.moving && v.link == w.link && v.forward == w.forward && v.id % 6 != w.id % 6 {
                        pairs += 1;
                        apart += u32::from(dist(p[a].pos, p[b].pos) > 0.4);
                    }
                }
            }
        }
        assert!(pairs > 0 && apart * 10 >= pairs * 9, "{apart} of {pairs}");
    }

    #[test]
    fn lines_grow_with_the_hour_and_keep_their_people() {
        let len = |what, h: f64| (0..200).map(|s| queue_places(what, s, h * 3600.0).count()).sum::<usize>();
        assert!(len(QueueFor::Food, 12.3) > 3 * len(QueueFor::Food, 15.0));
        assert_eq!(len(QueueFor::Food, 3.0), 0);
        assert!(len(QueueFor::Bus, 8.0) > 4 * len(QueueFor::Bus, 4.0));
        let (noon, later): (Vec<_>, Vec<_>) = (queue_places(QueueFor::Bus, 5, 43_200.0).collect(), queue_places(QueueFor::Bus, 5, 50_000.0).collect());
        assert!(noon.iter().zip(&later).all(|(a, b)| a == b));
        assert!(noon.windows(2).all(|w| w[1].behind_m - w[0].behind_m > 0.6));
    }

    #[test]
    fn homes_go_dark_after_offices() {
        let at = |h: f64, office| windows_lit_at(h * 3600.0, office);
        assert!(at(21.5, false) > 0.9 && at(21.5, true) < 0.4);
        assert!(at(2.0, false) < 0.15 && at(19.0, true) > 0.6);
        assert!(shop_lights_at(3.0 * 3600.0) < 0.3 && shop_lights_at(20.0 * 3600.0) == 1.0);
    }

    #[test]
    fn rush_hours_are_dense_and_slow() {
        let at = |h: f64| (traffic_at(h * 3600.0), cruise_at(h * 3600.0));
        for rush in [8.0, 18.5] {
            assert!(at(rush).0 > 0.95 && at(rush).1 < 0.92);
        }
        assert!(at(3.0).0 < 0.2 && at(3.0).1 > 1.2 && at(13.0).0 < at(8.0).0);
        assert!((at(24.0).0 - at(0.0).0).abs() < 1e-6);
    }

    #[test]
    fn some_people_walk_in_pairs_beside_each_other() {
        let tiles = tiles();
        let mut c = crowd(net(&tiles).1, 80);
        assert!(c.walkers.iter().any(|w| w.paired));
        for i in 0..400 {
            c.step(0.1, 9.0 * 3600.0 + f64::from(i) * 0.1);
        }
        let poses = poses(&c);
        assert_eq!(poses.len(), c.walkers.iter().map(|w| 1 + usize::from(w.paired)).sum::<usize>());
        for w in poses.windows(2).filter(|w| w[1].id == w[0].id + 100_003) {
            assert!((0.3..0.9).contains(&dist(w[0].pos, w[1].pos)), "{w:?}");
        }
    }

    #[test]
    fn people_without_umbrella_run_in_the_rain() {
        let tiles = tiles();
        let mut c = crowd(net(&tiles).1, 80);
        c.raining = true;
        c.step(0.1, 9.0 * 3600.0);
        let fastest = |bare: bool| c.walkers.iter().filter(|w| without_umbrella(w.look) == bare && matches!(w.link, Link::Kerb(_))).map(|w| w.pace).fold(0.0, f32::max);
        assert!(fastest(true) > 2.0 && fastest(false) <= 1.25);
    }

    #[test]
    fn walkers_make_room_for_the_player() {
        let tiles = tiles();
        let mut c = crowd(net(&tiles).1, 60);
        let i = c.walkers.iter().position(|w| matches!(w.link, Link::Kerb(h) if c.net.half(h).room > 1.0 && c.net.length(w.link) > 30.0)).unwrap();
        let end = c.net.length(c.walkers[i].link);
        c.walkers = vec![Walker { progress_m: end * 0.5, inset: 0.2, paired: false, ..c.walkers[i] }];
        let (at, dir) = c.place(&c.walkers[0]);
        c.yield_to = Some([at[0] + dir[0] * 3.0, at[1] + dir[1] * 3.0]);
        for _ in 0..60 {
            c.step(0.1, 9.0 * 3600.0);
        }
        // He walked around instead of standing in front of the player.
        let gone = c.walkers[0].progress_m - end * 0.5;
        assert!(gone > 3.0 || !matches!(c.walkers[0].link, Link::Kerb(_)), "{gone}");
    }

    #[test]
    fn streets_empty_out_at_night() {
        assert!(activity_at(12.5 * 3600.0) > 0.9);
        assert!(activity_at(3.5 * 3600.0) < 0.2);
        assert!((0..48).all(|i| (0.0..=1.0).contains(&activity_at(f64::from(i) * 1800.0))));
    }

    #[test]
    fn knocked_walker_stumbles_and_recovers() {
        let tiles = tiles();
        let mut c = crowd(net(&tiles).1, 20);
        let id = c.walkers[0].id;
        let mut before = Vec::new();
        c.poses(&mut before);
        let p0 = before.iter().find(|p| p.id == id).unwrap().pos;
        c.knock_walker(id, [1.0, 0.0], 3.5);
        c.step(0.15, 9.0 * 3600.0);
        let mut mid = Vec::new();
        c.poses(&mut mid);
        let pm = mid.iter().find(|p| p.id == id).unwrap();
        assert!(pm.stumbled);
        assert!(pm.pos[0] > p0[0] + 0.25, "walker should be knocked along +x: {:?} vs {:?}", pm.pos, p0);
        for _ in 0..40 {
            c.step(0.1, 9.0 * 3600.0);
        }
        let mut after = Vec::new();
        c.poses(&mut after);
        assert!(!after.iter().find(|p| p.id == id).unwrap().stumbled);
    }

    #[test]
    fn hard_hit_launches_walker_airborne_and_lands() {
        let tiles = tiles();
        let mut c = crowd(net(&tiles).1, 20);
        let id = c.walkers[0].id;
        c.knock_walker(id, [1.0, 0.0], 8.5);
        assert!(c.walkers[0].fly_vz > 3.0);
        let mut peak_z = 0.0f32;
        for _ in 0..120 {
            c.step(0.05, 36_000.0);
            peak_z = peak_z.max(c.walkers[0].fly_z);
        }
        assert!(peak_z > 0.8, "walker should fly airborne: peak_z={peak_z}");
        assert_eq!(c.walkers[0].fly_z, 0.0, "walker should land back on ground");
        assert_eq!(c.walkers[0].injured, 2, "hard hit leaves walker downed");
        assert!(c.walkers[0].downed_s > 20.0, "downed walker stays on ground: {}", c.walkers[0].downed_s);
    }
}
