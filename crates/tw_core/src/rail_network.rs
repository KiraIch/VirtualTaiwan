//! Trains running along baked OpenStreetMap track centerlines (`assets/map/rail_lines.json`).
//!
//! Alignments are real; train movements are not a timetable. Each line gets evenly spaced trains in
//! both directions with a typical headway and speed for its kind, computed directly from the clock so
//! every client and every test sees the same trains.

use serde::{Deserialize, Serialize};

use crate::contracts::{ContractError, SCHEMA_VERSION_V1};
use crate::map_chunk::RailKind;

/// On-disk network.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RailNetworkV1 {
    pub schema_version: String,
    pub lines: Vec<RailLineV1>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RailLineV1 {
    pub kind: RailKind,
    pub name: String,
    /// Delta-encoded `east, north` meters.
    pub p: Vec<i32>,
    /// Delta-encoded track elevation in decimeters.
    pub z: Vec<i32>,
}

#[derive(Debug, Clone)]
pub struct RailLine {
    pub kind: RailKind,
    pub name: String,
    pts: Vec<[f64; 3]>,
    /// Arc length at each vertex.
    cum: Vec<f64>,
    bounds: [f64; 4],
}

#[derive(Debug, Clone, Default)]
pub struct RailNetwork {
    pub lines: Vec<RailLine>,
}

/// One car of a running train.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrainCar {
    pub line: usize,
    pub train: u32,
    pub car: u8,
    pub cars: u8,
    pub kind: RailKind,
    /// East, north, rail level.
    pub pos: [f64; 3],
    /// Unit direction of travel including the gradient.
    pub dir: [f64; 3],
}

/// `(speed m/s, headway s, cars, car length m)`.
pub fn service(kind: RailKind) -> (f64, f64, u8, f64) {
    match kind {
        RailKind::HighSpeed => (75.0, 600.0, 12, 25.0),
        RailKind::Mainline => (25.0, 480.0, 8, 20.0),
        RailKind::Metro => (13.0, 210.0, 6, 23.5),
        RailKind::LightRail => (9.0, 420.0, 3, 12.0),
        RailKind::Narrow => (7.0, 1200.0, 5, 11.0),
    }
}

impl RailNetwork {
    pub fn from_json_slice(raw: &[u8]) -> Result<Self, ContractError> {
        let doc: RailNetworkV1 = serde_json::from_slice(raw)?;
        if doc.schema_version != SCHEMA_VERSION_V1 {
            return Err(ContractError::SchemaVersionMismatch {
                expected: SCHEMA_VERSION_V1,
                actual: doc.schema_version,
            });
        }
        let mut lines = Vec::with_capacity(doc.lines.len());
        for (i, l) in doc.lines.iter().enumerate() {
            if l.p.len() < 4 || l.p.len() != l.z.len() * 2 {
                return Err(ContractError::InvalidField {
                    field: format!("lines[{i}]"),
                    message: "needs at least two points and one elevation per point".into(),
                });
            }
            let (mut e, mut n, mut z) = (0i64, 0i64, 0i64);
            let pts = l
                .p
                .as_chunks::<2>().0.iter()
                .zip(&l.z)
                .map(|(d, dz)| {
                    e += i64::from(d[0]);
                    n += i64::from(d[1]);
                    z += i64::from(*dz);
                    [e as f64, n as f64, z as f64 * 0.1]
                })
                .collect();
            lines.push(RailLine::new(l.kind, l.name.clone(), pts));
        }
        Ok(Self { lines })
    }

    /// Cars within `radius_m` of a point at `time_s`.
    pub fn cars_near(&self, east: f64, north: f64, radius_m: f64, time_s: f64, out: &mut Vec<TrainCar>) {
        out.clear();
        for (li, line) in self.lines.iter().enumerate() {
            let b = line.bounds;
            if east < b[0] - radius_m || east > b[2] + radius_m || north < b[1] - radius_m || north > b[3] + radius_m {
                continue;
            }
            let (speed, headway, cars, car_len) = service(line.kind);
            let spacing = speed * headway;
            let len = line.length_m();
            // Each baked line is one track, already oriented along its running direction. The phase differs
            // per line so that parallel tracks do not run in lockstep.
            let travelled = time_s * speed + spacing * ((li as f64 * 0.618_034) % 1.0);
            let first = (travelled / spacing).floor();
            let mut head = travelled - first * spacing;
            let mut id = first as i64;
            while head < len + f64::from(cars) * car_len {
                for car in 0..cars {
                    let s = head - (f64::from(car) + 0.5) * car_len;
                    if s <= 0.0 || s >= len {
                        continue;
                    }
                    let (pos, dir) = line.at(s);
                    // Runs for every car of the line in every frame; `hypot` is slow in browsers.
                    if (pos[0] - east).powi(2) + (pos[1] - north).powi(2) > radius_m * radius_m {
                        continue;
                    }
                    out.push(TrainCar {
                        line: li,
                        train: id.rem_euclid(1 << 20) as u32,
                        car,
                        cars,
                        kind: line.kind,
                        pos,
                        dir,
                    });
                }
                head += spacing;
                id -= 1;
            }
        }
    }
}

impl RailLine {
    pub fn new(kind: RailKind, name: String, pts: Vec<[f64; 3]>) -> Self {
        let mut cum = Vec::with_capacity(pts.len());
        let mut acc = 0.0;
        let mut bounds = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for (i, p) in pts.iter().enumerate() {
            if i > 0 {
                acc += (p[0] - pts[i - 1][0]).hypot(p[1] - pts[i - 1][1]);
            }
            cum.push(acc);
            bounds = [bounds[0].min(p[0]), bounds[1].min(p[1]), bounds[2].max(p[0]), bounds[3].max(p[1])];
        }
        Self {
            kind,
            name,
            pts,
            cum,
            bounds,
        }
    }

    pub fn length_m(&self) -> f64 {
        self.cum.last().copied().unwrap_or(0.0)
    }

    /// Position and unit tangent at arc length `s`.
    pub fn at(&self, s: f64) -> ([f64; 3], [f64; 3]) {
        let i = self.cum.partition_point(|c| *c <= s).clamp(1, self.pts.len() - 1);
        let (a, b) = (self.pts[i - 1], self.pts[i]);
        let len = (self.cum[i] - self.cum[i - 1]).max(1e-6);
        let t = ((s - self.cum[i - 1]) / len).clamp(0.0, 1.0);
        let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let n = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-6);
        (
            [a[0] + d[0] * t, a[1] + d[1] * t, a[2] + d[2] * t],
            [d[0] / n, d[1] / n, d[2] / n],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net() -> RailNetwork {
        let raw = r#"{"schema_version":"1.0","lines":[{"kind":"metro","name":"測試線","p":[0,0,10000,0,0,5000],"z":[100,50,0]}]}"#;
        RailNetwork::from_json_slice(raw.as_bytes()).unwrap()
    }

    #[test]
    fn decodes_and_measures_lines() {
        let n = net();
        assert!((n.lines[0].length_m() - 15_000.0).abs() < 1e-6);
        let (p, d) = n.lines[0].at(12_000.0);
        assert_eq!(p, [10_000.0, 2_000.0, 15.0]);
        assert_eq!(d, [0.0, 1.0, 0.0]);
    }

    #[test]
    fn trains_move_continuously_and_keep_their_cars_together() {
        let n = net();
        let (speed, _, cars, car_len) = service(RailKind::Metro);
        let find = |t: f64| {
            let mut out = Vec::new();
            n.cars_near(5_000.0, 0.0, 6_000.0, t, &mut out);
            out
        };
        let (a, b) = (find(1_000.0), find(1_001.0));
        assert!(a.len() >= usize::from(cars));
        for c in &a {
            let Some(d) = b.iter().find(|d| d.train == c.train && d.car == c.car) else { continue };
            let step = (d.pos[0] - c.pos[0]).hypot(d.pos[1] - c.pos[1]);
            assert!((step - speed).abs() < 5.0, "step {step}");
        }
        let lead = a.iter().find(|c| c.car == 0).unwrap();
        if let Some(next) = a.iter().find(|c| c.train == lead.train && c.car == 1) {
            let gap = (next.pos[0] - lead.pos[0]).hypot(next.pos[1] - lead.pos[1]);
            assert!((gap - car_len).abs() < 0.5);
        }
    }

    #[test]
    fn both_directions_run_on_separate_tracks() {
        // Two baked tracks, 40 dm apart, oriented in opposite directions.
        let raw = r#"{"schema_version":"1.0","lines":[
            {"kind":"metro","name":"測試線","p":[0,0,10000,0],"z":[0,0]},
            {"kind":"metro","name":"測試線","p":[10000,4,-10000,0],"z":[0,0]}]}"#;
        let n = RailNetwork::from_json_slice(raw.as_bytes()).unwrap();
        let mut out = Vec::new();
        n.cars_near(5_000.0, 0.0, 20_000.0, 777.0, &mut out);
        for track in 0..2 {
            assert!(out.iter().any(|c| c.line == track));
        }
        for c in &out {
            assert_eq!(c.dir[0], if c.line == 0 { 1.0 } else { -1.0 });
            assert_eq!(c.pos[1], if c.line == 0 { 0.0 } else { 4.0 });
        }
    }
}
