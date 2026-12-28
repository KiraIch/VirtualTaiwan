//! Slow weather: how streets get wet and dry again, and when mist lies in the valleys.

use crate::contracts::WeatherState;
use crate::crowd::on_curve;

/// Water on the streets, both 0..=1.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Wetness {
    /// Damp surface: darker and shinier than the dry road.
    pub film: f32,
    /// Fill level of the hollows, which outlast the film.
    pub puddles: f32,
}

/// Seconds until a dry street is soaked, and until a soaked one is dry again: film and puddles.
const SOAK_S: [f32; 2] = [8.0, 25.0];
const DRY_S: [f32; 2] = [240.0, 600.0];

impl Wetness {
    /// State after a long time of the same weather.
    pub fn settled(weather: WeatherState) -> Self {
        let v = match weather {
            WeatherState::Sunny => 0.0,
            WeatherState::PlumRain => 0.8,
            WeatherState::AfternoonThunderstorm | WeatherState::Typhoon => 1.0,
        };
        Self { film: v, puddles: v }
    }

    pub fn step(&mut self, dt_s: f32, weather: WeatherState) {
        let want = Self::settled(weather);
        let go = |now: f32, want: f32, k: usize| {
            if want > now {
                (now + dt_s / SOAK_S[k]).min(want)
            } else {
                (now - dt_s / DRY_S[k]).max(want)
            }
        };
        *self = Self { film: go(self.film, want.film, 0), puddles: go(self.puddles, want.puddles, 1) };
    }
}

/// Density of the mist on low ground, 0..=1: thickest around sunrise, more of it after rain.
pub fn valley_mist_at(world_time_s: f64, weather: WeatherState, wet: Wetness) -> f32 {
    const CLEAR: [(f32, f32); 9] = [(0.0, 0.25), (3.0, 0.5), (5.0, 0.9), (6.3, 0.9), (8.5, 0.12), (11.0, 0.0), (17.0, 0.0), (20.0, 0.08), (24.0, 0.25)];
    let calm = on_curve(&CLEAR, world_time_s);
    match weather {
        WeatherState::Sunny => (calm * (1.0 + 0.4 * wet.puddles) + 0.12 * wet.film).min(1.0),
        WeatherState::PlumRain => 0.45 + 0.4 * calm,
        WeatherState::AfternoonThunderstorm => 0.3,
        // The storm blows it away.
        WeatherState::Typhoon => 0.1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streets_dry_slowly_and_puddles_last_longest() {
        let mut w = Wetness::default();
        for _ in 0..30 {
            w.step(1.0, WeatherState::AfternoonThunderstorm);
        }
        assert_eq!(w, Wetness::settled(WeatherState::AfternoonThunderstorm));
        for _ in 0..120 {
            w.step(1.0, WeatherState::Sunny);
        }
        assert!((0.4..0.6).contains(&w.film) && w.puddles > 0.75, "{w:?}");
        for _ in 0..180 {
            w.step(1.0, WeatherState::Sunny);
        }
        assert!(w.film == 0.0 && w.puddles > 0.4, "{w:?}");
        // One big step (time skipped) ends in the same state as many small ones.
        w.step(7_200.0, WeatherState::Sunny);
        assert_eq!(w, Wetness::default());
    }

    #[test]
    fn mist_belongs_to_the_early_morning() {
        let dry = Wetness::default();
        let at = |h: f64| valley_mist_at(h * 3600.0, WeatherState::Sunny, dry);
        assert!(at(5.5) > 0.8 && at(13.0) == 0.0 && at(9.0) < 0.15);
        let damp = Wetness { film: 0.5, puddles: 1.0 };
        assert!(valley_mist_at(13.0 * 3600.0, WeatherState::Sunny, damp) > 0.0);
        for h in 0..24 {
            for w in [WeatherState::Sunny, WeatherState::PlumRain, WeatherState::Typhoon] {
                assert!((0.0..=1.0).contains(&valley_mist_at(f64::from(h) * 3600.0, w, damp)));
            }
        }
    }
}
