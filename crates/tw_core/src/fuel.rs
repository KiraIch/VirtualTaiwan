//! Fuel use of the vehicles the player drives. The tank gauge, the range shown in the HUD and the burn per frame all
//! come from the same numbers.

use crate::traffic_ai::VehicleKind;

/// How much faster than in reality tanks run dry. The map has real distances, so at 1.0 a car would cross the island
/// twice without a stop; higher values make filling stations matter. This is the only knob.
pub const FUEL_USE_SCALE: f32 = 3.0;
/// Below this share of the tank the warning lamp lights up.
pub const LOW_FUEL: f32 = 0.2;
/// Slower than this the engine idles.
const IDLE_MPS: f32 = 0.5;

/// Tank and consumption of one kind of vehicle, as in reality.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FuelSpec {
    pub tank_l: f32,
    pub km_per_l: f32,
    pub idle_l_per_h: f32,
}

impl FuelSpec {
    /// `None` for vehicles without an engine.
    pub const fn of(kind: VehicleKind) -> Option<Self> {
        let (tank_l, km_per_l, idle_l_per_h) = match kind {
            VehicleKind::Scooter125cc => (6.0, 38.0, 0.25),
            VehicleKind::SedanTaxi => (45.0, 14.5, 0.8),
            VehicleKind::PrivateCar => (50.0, 14.5, 0.9),
            VehicleKind::Truck => (70.0, 8.0, 1.2),
            VehicleKind::CityBus => (200.0, 2.8, 2.5),
            VehicleKind::YouBike => return None,
        };
        Some(Self { tank_l, km_per_l, idle_l_per_h })
    }

    /// Tank level (`0.0..=1.0`) after `dt` seconds at `speed_mps`.
    pub fn burn(&self, level: f32, speed_mps: f32, dt: f32) -> f32 {
        let v = speed_mps.abs();
        let liters = if v < IDLE_MPS { self.idle_l_per_h * dt / 3600.0 } else { v * dt / 1000.0 / self.km_per_l };
        (level - liters * FUEL_USE_SCALE / self.tank_l).max(0.0)
    }

    /// Kilometers left at a tank level, at the rate of [`burn`](Self::burn).
    pub fn range_km(&self, level: f32) -> f32 {
        level.max(0.0) * self.tank_l * self.km_per_l / FUEL_USE_SCALE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KINDS: [VehicleKind; 5] = [VehicleKind::Scooter125cc, VehicleKind::SedanTaxi, VehicleKind::PrivateCar, VehicleKind::Truck, VehicleKind::CityBus];

    #[test]
    fn the_range_shown_is_the_distance_driven() {
        for kind in KINDS {
            let spec = FuelSpec::of(kind).unwrap();
            for speed in [8.0f32, -5.0, 20.0] {
                let (mut level, mut km) = (0.5f32, 0.0f64);
                let promised = spec.range_km(level);
                // Frames of 1/60 s, a minute at a time.
                while level > 0.0 {
                    for _ in 0..3600 {
                        if level > 0.0 {
                            level = spec.burn(level, speed, 1.0 / 60.0);
                            km += f64::from(speed.abs()) / 60_000.0;
                        }
                    }
                }
                assert!((km as f32 / promised - 1.0).abs() < 0.03, "{kind:?} at {speed} m/s: {km} km of {promised} km");
            }
        }
    }

    #[test]
    fn a_tank_lasts_for_a_long_drive_and_hours_of_idling() {
        for kind in KINDS {
            let spec = FuelSpec::of(kind).unwrap();
            assert!((60.0..400.0).contains(&spec.range_km(1.0)), "{kind:?}: {} km", spec.range_km(1.0));
            let mut hours = 0;
            let mut level = 1.0;
            while level > 0.0 {
                level = spec.burn(level, 0.0, 3600.0);
                hours += 1;
            }
            assert!((5..48).contains(&hours), "{kind:?}: {hours} h");
        }
        assert_eq!(FuelSpec::of(VehicleKind::YouBike), None);
    }

    #[test]
    fn an_empty_tank_stays_empty() {
        let spec = FuelSpec::of(VehicleKind::Scooter125cc).unwrap();
        assert_eq!(spec.burn(0.0, 20.0, 1.0), 0.0);
        assert_eq!(spec.range_km(0.0), 0.0);
    }
}
