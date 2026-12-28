//! Timetable-driven bus, MRT, and YouBike 2.0 transit simulation.
//!
//! Pure headless implementation with zero rendering, windowing, or audio dependencies.

use crate::contracts::{TransitV1, SECONDS_PER_DAY};

const BUS_CRUISE_SPEED_MPS: f64 = 7.8; // ~28 km/h average urban speed with bus lane

/// Active simulated bus agent traveling along a route polyline.
#[derive(Debug, Clone)]
pub struct BusAgent {
    pub id: usize,
    pub route_idx: usize,
    pub route_name: String,
    pub position: [f64; 2],
    pub heading_rad: f32,
    pub distance_along_m: f64,
    pub next_stop_idx: usize,
    pub dwell_remaining_s: f64,
    pub delay_s: f64,
    pub active: bool,
}

/// Live state of a YouBike 2.0 station.
#[derive(Debug, Clone)]
pub struct YouBikeStationState {
    pub station_id: String,
    pub name: String,
    pub position: [f64; 2],
    pub capacity: u32,
    pub available_bikes: u32,
}

impl YouBikeStationState {
    pub fn rent_bike(&mut self) -> bool {
        if self.available_bikes > 0 {
            self.available_bikes -= 1;
            true
        } else {
            false
        }
    }

    pub fn return_bike(&mut self) -> bool {
        if self.available_bikes < self.capacity {
            self.available_bikes += 1;
            true
        } else {
            false
        }
    }
}

/// Live ETA countdown info for the nearest bus stop.
#[derive(Debug, Clone, PartialEq)]
pub struct StopEtaInfo {
    pub route_name: String,
    pub stop_name: String,
    pub eta_s: f64,
    pub distance_m: f64,
}

#[derive(Debug, Clone)]
struct StopRuntime {
    name: String,
    position: [f64; 2],
    dist_along_m: f64,
    dwell_time_s: f64,
}

#[derive(Debug, Clone)]
struct RouteRuntime {
    route_name: String,
    headway_peak_s: f64,
    headway_offpeak_s: f64,
    service_start_sec: f64,
    service_end_sec: f64,
    polyline: Vec<[f64; 2]>,
    cum_len_m: Vec<f64>,
    total_len_m: f64,
    stops: Vec<StopRuntime>,
    dispatch_timer_s: f64,
}

/// Headless transit simulator for buses, MRT arrivals, and YouBike 2.0 docks.
#[derive(Debug, Clone)]
pub struct TransitSimulator {
    routes: Vec<RouteRuntime>,
    pub buses: Vec<BusAgent>,
    pub youbike_stations: Vec<YouBikeStationState>,
    pub mrt_train_arrivals: u64,
    pub total_bus_arrivals: u64,
    pub on_time_bus_arrivals: u64,
    mrt_timer_s: f64,
    mrt_headway_peak_s: f64,
    mrt_headway_offpeak_s: f64,
    next_bus_id: usize,
}

impl TransitSimulator {
    pub fn from_contract(transit: &TransitV1) -> Self {
        let mut routes = Vec::with_capacity(transit.bus_routes.len());
        for route in &transit.bus_routes {
            let mut cum = Vec::with_capacity(route.polyline.len());
            let mut acc = 0.0;
            cum.push(0.0);
            for seg in route.polyline.windows(2) {
                let d = ((seg[1][0] - seg[0][0]).powi(2) + (seg[1][1] - seg[0][1]).powi(2)).sqrt();
                acc += d;
                cum.push(acc);
            }
            let total_len = acc.max(1.0);
            let mut stops = Vec::with_capacity(route.stops.len());
            for (idx, stop) in route.stops.iter().enumerate() {
                let frac = (idx + 1) as f64 / (route.stops.len() + 1) as f64;
                stops.push(StopRuntime {
                    name: stop.name.clone(),
                    position: stop.position,
                    dist_along_m: frac * total_len,
                    dwell_time_s: f64::from(stop.dwell_time_s),
                });
            }
            routes.push(RouteRuntime {
                route_name: route.route_name.clone(),
                headway_peak_s: f64::from(route.headway_peak_s),
                headway_offpeak_s: f64::from(route.headway_offpeak_s),
                service_start_sec: route.service_start_sec,
                service_end_sec: route.service_end_sec,
                polyline: route.polyline.clone(),
                cum_len_m: cum,
                total_len_m: total_len,
                stops,
                dispatch_timer_s: 0.0,
            });
        }

        let youbike_stations = transit
            .youbike_stations
            .iter()
            .map(|st| YouBikeStationState {
                station_id: st.station_id.clone(),
                name: st.name.clone(),
                position: st.position,
                capacity: st.capacity,
                available_bikes: st.initial_bikes,
            })
            .collect();

        let (mrt_peak, mrt_offpeak) = transit
            .mrt_lines
            .first()
            .map(|l| (f64::from(l.headway_peak_s), f64::from(l.headway_offpeak_s)))
            .unwrap_or((240.0, 420.0));

        Self {
            routes,
            buses: Vec::new(),
            youbike_stations,
            mrt_train_arrivals: 0,
            total_bus_arrivals: 0,
            on_time_bus_arrivals: 0,
            mrt_timer_s: 0.0,
            mrt_headway_peak_s: mrt_peak,
            mrt_headway_offpeak_s: mrt_offpeak,
            next_bus_id: 0,
        }
    }

    pub fn is_peak_hour(world_time_s: f64) -> bool {
        let t = world_time_s.rem_euclid(SECONDS_PER_DAY);
        let h = t / 3600.0;
        (7.0..=9.0).contains(&h) || (17.0..=19.5).contains(&h)
    }

    pub fn on_time_rate(&self) -> f64 {
        if self.total_bus_arrivals == 0 {
            return 1.0;
        }
        self.on_time_bus_arrivals as f64 / self.total_bus_arrivals as f64
    }

    /// Return live arrival ETA for the closest bus stop within `max_dist_m`.
    pub fn nearest_stop_eta(
        &self,
        east_m: f64,
        north_m: f64,
        max_dist_m: f64,
    ) -> Option<StopEtaInfo> {
        let mut best_stop: Option<(usize, &StopRuntime, f64)> = None;
        for (r_idx, route) in self.routes.iter().enumerate() {
            for stop in &route.stops {
                let d = ((east_m - stop.position[0]).powi(2)
                    + (north_m - stop.position[1]).powi(2))
                .sqrt();
                if d <= max_dist_m && best_stop.is_none_or(|(_, _, bd)| d < bd) {
                    best_stop = Some((r_idx, stop, d));
                }
            }
        }
        let (r_idx, stop, dist) = best_stop?;
        let route = &self.routes[r_idx];
        let mut best_eta = route.headway_offpeak_s;
        for bus in &self.buses {
            if bus.active && bus.route_idx == r_idx && bus.distance_along_m <= stop.dist_along_m {
                let rem_m = stop.dist_along_m - bus.distance_along_m;
                let eta = rem_m / BUS_CRUISE_SPEED_MPS + bus.dwell_remaining_s;
                if eta < best_eta {
                    best_eta = eta;
                }
            }
        }
        Some(StopEtaInfo {
            route_name: route.route_name.clone(),
            stop_name: stop.name.clone(),
            eta_s: best_eta.max(0.0),
            distance_m: dist,
        })
    }

    /// Advance bus dispatching, movement, stop dwelling, and MRT train arrivals.
    pub fn step(&mut self, dt_s: f64, world_time_s: f64, tw_chaos: f32) {
        let t = world_time_s.rem_euclid(SECONDS_PER_DAY);
        let peak = Self::is_peak_hour(t);

        // MRT Line G arrivals (06:00 - 24:00)
        if (21_600.0..=86_400.0).contains(&t) {
            self.mrt_timer_s -= dt_s;
            if self.mrt_timer_s <= 0.0 {
                self.mrt_train_arrivals += 1;
                self.mrt_timer_s += if peak {
                    self.mrt_headway_peak_s
                } else {
                    self.mrt_headway_offpeak_s
                };
            }
        }

        // Dispatch buses along active routes
        for (r_idx, route) in self.routes.iter_mut().enumerate() {
            if t < route.service_start_sec || t > route.service_end_sec {
                route.dispatch_timer_s = 0.0;
                continue;
            }
            route.dispatch_timer_s -= dt_s;
            if route.dispatch_timer_s <= 0.0 {
                let headway = if peak {
                    route.headway_peak_s
                } else {
                    route.headway_offpeak_s
                };
                route.dispatch_timer_s = headway;
                let start = route.polyline[0];
                self.buses.push(BusAgent {
                    id: self.next_bus_id,
                    route_idx: r_idx,
                    route_name: route.route_name.clone(),
                    position: start,
                    heading_rad: 0.0,
                    distance_along_m: 0.0,
                    next_stop_idx: 0,
                    dwell_remaining_s: 0.0,
                    delay_s: 0.0,
                    active: true,
                });
                self.next_bus_id += 1;
            }
        }

        // Update active buses
        let chaos_slowdown = 1.0 - f64::from(tw_chaos.clamp(0.0, 1.0)) * 0.14;
        for bus in &mut self.buses {
            if !bus.active {
                continue;
            }
            let route = &self.routes[bus.route_idx];
            if bus.dwell_remaining_s > 0.0 {
                bus.dwell_remaining_s = (bus.dwell_remaining_s - dt_s).max(0.0);
                continue;
            }

            let speed = BUS_CRUISE_SPEED_MPS * chaos_slowdown;
            bus.distance_along_m += speed * dt_s;
            bus.delay_s += dt_s * (1.0 - chaos_slowdown) * 0.5;

            if bus.next_stop_idx < route.stops.len() {
                let stop = &route.stops[bus.next_stop_idx];
                if bus.distance_along_m >= stop.dist_along_m {
                    bus.dwell_remaining_s = stop.dwell_time_s;
                    bus.next_stop_idx += 1;
                    self.total_bus_arrivals += 1;
                    if bus.delay_s.abs() <= 180.0 {
                        self.on_time_bus_arrivals += 1;
                    }
                }
            }

            if bus.distance_along_m >= route.total_len_m {
                bus.active = false;
                continue;
            }

            let (pos, heading) = sample_polyline(&route.polyline, &route.cum_len_m, bus.distance_along_m);
            bus.position = pos;
            bus.heading_rad = heading;
        }

        self.buses.retain(|b| b.active);
    }
}

fn sample_polyline(pts: &[[f64; 2]], cum: &[f64], dist: f64) -> ([f64; 2], f32) {
    for i in 0..pts.len().saturating_sub(1) {
        if dist >= cum[i] && dist <= cum[i + 1] {
            let span = (cum[i + 1] - cum[i]).max(1e-6);
            let f = (dist - cum[i]) / span;
            let x = pts[i][0] + (pts[i + 1][0] - pts[i][0]) * f;
            let y = pts[i][1] + (pts[i + 1][1] - pts[i][1]) * f;
            let heading = (pts[i + 1][0] - pts[i][0]).atan2(pts[i + 1][1] - pts[i][1]) as f32;
            return ([x, y], heading);
        }
    }
    (*pts.last().unwrap_or(&[0.0, 0.0]), 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::{BusRoute, BusStop, MrtEntrance, MrtLine, MrtStation, YouBikeStation, SCHEMA_VERSION_V1};

    fn sample_transit() -> TransitV1 {
        TransitV1 {
            schema_version: SCHEMA_VERSION_V1.to_string(),
            region: "gongguan_ntu".to_string(),
            bus_routes: vec![BusRoute {
                route_id: "236_f".to_string(),
                route_name: "236".to_string(),
                operator: "欣欣客運".to_string(),
                direction: 0,
                headway_peak_s: 300.0,
                headway_offpeak_s: 600.0,
                service_start_sec: 19_800.0,
                service_end_sec: 82_800.0,
                stops: vec![
                    BusStop {
                        stop_id: "s0".to_string(),
                        name: "捷運公館站".to_string(),
                        position: [384.0, 640.0],
                        dwell_time_s: 15.0,
                    },
                    BusStop {
                        stop_id: "s1".to_string(),
                        name: "台大".to_string(),
                        position: [384.0, 896.0],
                        dwell_time_s: 15.0,
                    },
                ],
                polyline: vec![[384.0, 400.0], [384.0, 1100.0]],
            }],
            mrt_lines: vec![MrtLine {
                line_id: "G".to_string(),
                line_name: "松山新店線".to_string(),
                color_hex: "#008659".to_string(),
                headway_peak_s: 240.0,
                headway_offpeak_s: 420.0,
                stations: vec![MrtStation {
                    station_id: "G07".to_string(),
                    name: "公館".to_string(),
                    entrances: vec![MrtEntrance {
                        id: "e1".to_string(),
                        name: "1號出口".to_string(),
                        position: [362.0, 598.0],
                    }],
                }],
            }],
            youbike_stations: vec![YouBikeStation {
                station_id: "YB_1".to_string(),
                name: "公館2號出口".to_string(),
                position: [412.0, 626.0],
                capacity: 2,
                initial_bikes: 1,
            }],
        }
    }

    #[test]
    fn youbike_rent_return_respects_capacity_bounds() {
        let mut sim = TransitSimulator::from_contract(&sample_transit());
        let st = &mut sim.youbike_stations[0];
        assert!(st.rent_bike());
        assert_eq!(st.available_bikes, 0);
        assert!(!st.rent_bike(), "cannot rent when empty");
        assert!(st.return_bike());
        assert!(st.return_bike());
        assert_eq!(st.available_bikes, 2);
        assert!(!st.return_bike(), "cannot return beyond capacity");
    }

    #[test]
    fn peak_hours_and_bus_dispatch_work_correctly() {
        assert!(TransitSimulator::is_peak_hour(8.0 * 3600.0));
        assert!(TransitSimulator::is_peak_hour(18.0 * 3600.0));
        assert!(!TransitSimulator::is_peak_hour(14.0 * 3600.0));
        assert!(!TransitSimulator::is_peak_hour(2.0 * 3600.0));

        let mut sim = TransitSimulator::from_contract(&sample_transit());
        // Outside service window: no buses dispatched
        sim.step(10.0, 3.0 * 3600.0, 0.0);
        assert!(sim.buses.is_empty());
        // Inside peak window: dispatches bus immediately
        sim.step(10.0, 8.0 * 3600.0, 0.0);
        assert_eq!(sim.buses.len(), 1);
    }

    #[test]
    fn nearest_stop_eta_returns_approaching_bus_countdown() {
        let mut sim = TransitSimulator::from_contract(&sample_transit());
        sim.step(1.0, 8.0 * 3600.0, 0.0);
        let eta = sim
            .nearest_stop_eta(384.0, 640.0, 30.0)
            .expect("stop should be within 30m");
        assert_eq!(eta.route_name, "236");
        assert_eq!(eta.stop_name, "捷運公館站");
        assert!(eta.eta_s.is_finite() && eta.eta_s > 0.0 && eta.eta_s < 120.0);
        assert!(sim.nearest_stop_eta(0.0, 0.0, 30.0).is_none());
    }
}
