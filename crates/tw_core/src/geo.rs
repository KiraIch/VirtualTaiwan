//! TWD97 / TM2 zone 121 (EPSG:3826) projection used by every baked dataset and the whole world frame.
//!
//! World coordinates are `[east_m, north_m]` measured from [`WORLD_ORIGIN_TM2`], so one world meter
//! is one real (projected) meter anywhere in Taiwan. The Krüger series below is accurate to well
//! under a millimeter for this zone. `tools/bake_tw/twgeo.py` mirrors the same formulas.

/// TWD97 TM2 easting / northing of the world origin (both multiples of the 256 m tile size).
pub const WORLD_ORIGIN_TM2: [f64; 2] = [76_800.0, 2_411_520.0];

const A: f64 = 6_378_137.0;
const F: f64 = 1.0 / 298.257_222_101;
const K0: f64 = 0.9999;
const FALSE_EASTING: f64 = 250_000.0;
const LON0_DEG: f64 = 121.0;
const N: f64 = F / (2.0 - F);
const N2: f64 = N * N;
const N3: f64 = N2 * N;
const RECT_A: f64 = A / (1.0 + N) * (1.0 + N2 / 4.0 + N2 * N2 / 64.0);
const ALPHA: [f64; 3] = [
    N / 2.0 - 2.0 * N2 / 3.0 + 5.0 * N3 / 16.0,
    13.0 * N2 / 48.0 - 3.0 * N3 / 5.0,
    61.0 * N3 / 240.0,
];
const BETA: [f64; 3] = [
    N / 2.0 - 2.0 * N2 / 3.0 + 37.0 * N3 / 96.0,
    N2 / 48.0 + N3 / 15.0,
    17.0 * N3 / 480.0,
];
const DELTA: [f64; 3] = [
    2.0 * N - 2.0 * N2 / 3.0 - 2.0 * N3,
    7.0 * N2 / 3.0 - 8.0 * N3 / 5.0,
    56.0 * N3 / 15.0,
];

/// WGS-84/TWD97 latitude and longitude (degrees) to TM2 easting / northing.
pub fn latlon_to_tm2(lat_deg: f64, lon_deg: f64) -> [f64; 2] {
    let phi = lat_deg.to_radians();
    let dlon = (lon_deg - LON0_DEG).to_radians();
    let c = 2.0 * N.sqrt() / (1.0 + N);
    let s = phi.sin();
    let t = (s.atanh() - c * (c * s).atanh()).sinh();
    let xi = t.atan2(dlon.cos());
    let eta = (dlon.sin() / (1.0 + t * t).sqrt()).atanh();
    let mut e = eta;
    let mut n = xi;
    for (j, alpha) in ALPHA.iter().enumerate() {
        let k = 2.0 * (j as f64 + 1.0);
        e += alpha * (k * xi).cos() * (k * eta).sinh();
        n += alpha * (k * xi).sin() * (k * eta).cosh();
    }
    [FALSE_EASTING + K0 * RECT_A * e, K0 * RECT_A * n]
}

/// TM2 easting / northing back to latitude and longitude in degrees.
pub fn tm2_to_latlon(easting: f64, northing: f64) -> [f64; 2] {
    let xi = northing / (K0 * RECT_A);
    let eta = (easting - FALSE_EASTING) / (K0 * RECT_A);
    let mut xi_p = xi;
    let mut eta_p = eta;
    for (j, beta) in BETA.iter().enumerate() {
        let k = 2.0 * (j as f64 + 1.0);
        xi_p -= beta * (k * xi).sin() * (k * eta).cosh();
        eta_p -= beta * (k * xi).cos() * (k * eta).sinh();
    }
    let chi = (xi_p.sin() / eta_p.cosh()).asin();
    let mut phi = chi;
    for (j, delta) in DELTA.iter().enumerate() {
        phi += delta * (2.0 * (j as f64 + 1.0) * chi).sin();
    }
    let lon = LON0_DEG + eta_p.sinh().atan2(xi_p.cos()).to_degrees();
    [phi.to_degrees(), lon]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tm2_round_trips_below_a_millimeter() {
        for (lat, lon) in [(25.0339, 121.5645), (21.9022, 120.8527), (23.5690, 119.5660), (24.0, 121.0)] {
            let [e, n] = latlon_to_tm2(lat, lon);
            let [lat2, lon2] = tm2_to_latlon(e, n);
            assert!((lat - lat2).abs() < 1e-8 && (lon - lon2).abs() < 1e-8, "{lat},{lon} -> {lat2},{lon2}");
        }
    }

    #[test]
    fn tm2_matches_published_control_values() {
        // Central meridian maps to the false easting.
        let [e, _] = latlon_to_tm2(23.5, 121.0);
        assert!((e - 250_000.0).abs() < 1e-6);
        // Taipei 101 in EPSG:3826 is about (306_963, 2_769_621).
        let [e, n] = latlon_to_tm2(25.0339, 121.5645);
        assert!((e - 306_963.0).abs() < 60.0 && (n - 2_769_621.0).abs() < 60.0, "{e} {n}");
    }
}
