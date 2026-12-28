//! Way to a chosen place along the loaded road network.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::contracts::RoadClass;
use crate::road_graph::RoadGraph;

/// Beyond this distance between the end of the route and the destination, the network does not reach it yet.
const ARRIVAL_M: f64 = 60.0;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Route {
    /// World meters from the start to the last reachable point.
    pub points: Vec<[f64; 2]>,
    /// Straight distance that is left behind the last point.
    pub beyond_m: f64,
}

/// Where somebody is along a route.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Progress {
    /// Index of the next point, and the closest place on the route.
    pub next: usize,
    pub at: [f64; 2],
    pub off_m: f64,
    /// Length of the rest including the part beyond the network.
    pub left_m: f64,
}

fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Closest point of a segment and its share of the way.
fn closest(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> ([f64; 2], f64) {
    let d = [b[0] - a[0], b[1] - a[1]];
    let t = (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / (d[0] * d[0] + d[1] * d[1]).max(1e-9)).clamp(0.0, 1.0);
    ([a[0] + d[0] * t, a[1] + d[1] * t], t)
}

impl Route {
    pub fn reaches(&self) -> bool {
        self.beyond_m < ARRIVAL_M
    }

    pub fn progress(&self, p: [f64; 2]) -> Option<Progress> {
        let (i, at, off_m) = self
            .points
            .windows(2)
            .enumerate()
            .map(|(i, s)| {
                let (q, _) = closest(p, s[0], s[1]);
                (i, q, dist(p, q))
            })
            .min_by(|a, b| a.2.total_cmp(&b.2))?;
        let rest: f64 = self.points[i + 1..].windows(2).map(|s| dist(s[0], s[1])).sum();
        Some(Progress { next: i + 1, at, off_m, left_m: dist(at, self.points[i + 1]) + rest + self.beyond_m })
    }
}

/// Shortest way for drivers (who obey one-way streets) or walkers (who avoid motorways). Where the network
/// ends or is torn, the route leads to the reachable place closest to the destination.
pub fn plan(graph: &RoadGraph, from: [f64; 2], to: [f64; 2], drives: bool) -> Option<Route> {
    let usable = |c: RoadClass| drives || c != RoadClass::Motorway;
    let nearest = |p: [f64; 2]| {
        graph
            .edges
            .iter()
            .filter(|e| usable(e.road_class))
            .map(|e| {
                let (q, _) = closest(p, graph.nodes[e.from].position, graph.nodes[e.to].position);
                (e.id, q, dist(p, q))
            })
            .min_by(|a, b| a.2.total_cmp(&b.2))
    };
    let (start, start_at, _) = nearest(from)?;
    let (end, end_at, beyond_m) = nearest(to)?;

    let mut links: Vec<Vec<(usize, f64)>> = vec![Vec::new(); graph.nodes.len()];
    for e in graph.edges.iter().filter(|e| usable(e.road_class)) {
        links[e.from].push((e.to, e.length_m));
        if !drives {
            links[e.to].push((e.from, e.length_m));
        }
    }
    let both_ways = |id: usize| {
        let e = &graph.edges[id];
        links[e.to].iter().any(|l| l.0 == e.from)
    };
    let (s, t) = (&graph.edges[start], &graph.edges[end]);
    if (s.from, s.to) == (t.from, t.to) || (s.from, s.to) == (t.to, t.from) {
        let ahead = |p| dist(graph.nodes[s.from].position, p);
        if both_ways(start) || ahead(start_at) <= ahead(end_at) {
            return Some(Route { points: vec![start_at, end_at], beyond_m });
        }
    }

    // A* over millimeters: integers order without surprises.
    let guess = |n: usize| (dist(graph.nodes[n].position, end_at) * 1e3) as u64;
    let mut cost = vec![u64::MAX; graph.nodes.len()];
    let mut before = vec![usize::MAX; graph.nodes.len()];
    let mut heap = BinaryHeap::new();
    let begin = [Some(s.to), both_ways(start).then_some(s.from)];
    for n in begin.into_iter().flatten() {
        let c = (dist(start_at, graph.nodes[n].position) * 1e3) as u64;
        cost[n] = c;
        heap.push(Reverse((c + guess(n), n)));
    }
    // The last stretch begins at either end of the destination's street, if the direction allows it.
    let goals = [Some(t.from), both_ways(end).then_some(t.to)];
    let mut best: Option<(u64, usize)> = None;
    let mut found = None;
    while let Some(Reverse((f, n))) = heap.pop() {
        let c = cost[n];
        if f > c.saturating_add(guess(n)) {
            continue;
        }
        if goals.contains(&Some(n)) {
            found = Some(n);
            break;
        }
        if best.is_none_or(|b| guess(n) < b.0) {
            best = Some((guess(n), n));
        }
        for &(m, len) in &links[n] {
            let d = c + (len * 1e3) as u64;
            if d < cost[m] {
                (cost[m], before[m]) = (d, n);
                heap.push(Reverse((d + guess(m), m)));
            }
        }
    }
    let last = found.or(best.map(|b| b.1))?;
    let mut points = if found.is_some() { vec![end_at] } else { Vec::new() };
    let mut n = last;
    while n != usize::MAX {
        points.push(graph.nodes[n].position);
        n = before[n];
    }
    points.push(start_at);
    points.reverse();
    points.dedup_by(|a, b| dist(*a, *b) < 0.05);
    let beyond_m = if found.is_some() { beyond_m } else { dist(graph.nodes[last].position, to) };
    (points.len() > 1).then_some(Route { points, beyond_m })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::TILE_SIZE_M;
    use crate::map_chunk::{tests::sample_city_chunk, MapChunk};
    use crate::road_graph::{RoadEdge, RoadNode};
    use crate::world_tile::build_world_tile;

    /// A block of 100 m with a one-way street along its south side.
    fn block() -> RoadGraph {
        let mut g = RoadGraph::default();
        for (id, position) in [[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]].into_iter().enumerate() {
            g.nodes.push(RoadNode { id, position, has_traffic_signal: false, signal_cycle_s: 0.0, signal_group: 0, has_scooter_two_stage_box: false });
            g.outgoing.push(Vec::new());
        }
        for (from, to) in [(0, 1), (1, 2), (2, 1), (2, 3), (3, 2), (3, 0), (0, 3)] {
            let id = g.edges.len();
            g.edges.push(RoadEdge {
                id,
                road_id: String::new(),
                name: String::new(),
                road_class: RoadClass::Residential,
                from,
                to,
                length_m: 100.0,
                lanes: 1,
                speed_limit_kph: 30.0,
                width_m: 6.0,
                has_bus_lane: false,
                has_scooter_waiting_box: false,
                oneway: (from, to) == (0, 1),
                z: [0.0; 2],
                graded: false,
            });
            g.outgoing[from].push(id);
        }
        g
    }

    #[test]
    fn drivers_obey_one_way_streets_and_walkers_do_not() {
        let g = block();
        let (east, west) = ([80.0, -3.0], [20.0, 4.0]);
        let walk = plan(&g, east, west, false).unwrap();
        assert_eq!(walk.points, [[80.0, 0.0], [20.0, 0.0]]);
        let with_traffic = plan(&g, west, east, true).unwrap();
        assert_eq!(with_traffic.points.len(), 2);
        let around = plan(&g, east, west, true).unwrap().progress(east).unwrap();
        assert!((around.left_m - around.off_m - 340.0).abs() < 5.0, "{around:?}");
    }

    #[test]
    fn progress_counts_the_rest_of_the_way() {
        let r = plan(&block(), [100.0, 90.0], [0.0, 60.0], true).unwrap();
        let p = r.progress([50.0, 102.0]).unwrap();
        assert!((p.off_m - 2.0).abs() < 1e-6 && (p.left_m - 90.0).abs() < 0.1, "{p:?}");
        assert!(r.reaches());
    }

    #[test]
    fn a_far_destination_leads_to_the_edge_of_the_map() {
        let chunk = MapChunk::decode(&sample_city_chunk());
        let tile = build_world_tile([40, 80], None, Some(&chunk));
        let g = RoadGraph::from_world_tiles([&tile]);
        let o = [40.0 * TILE_SIZE_M, 80.0 * TILE_SIZE_M];
        let r = plan(&g, [o[0] + 20.0, o[1] + 128.0], [o[0] + 5_000.0, o[1] + 128.0], true).unwrap();
        assert!(!r.reaches() && r.beyond_m > 4_000.0);
        assert!(plan(&RoadGraph::default(), o, o, true).is_none());
    }
}
