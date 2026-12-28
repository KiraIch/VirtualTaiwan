//! Every sound of the game, computed when it starts: no audio files.

use std::f32::consts::TAU;

/// Samples per second. Nothing here needs treble beyond 11 kHz.
pub const RATE: u32 = 22_050;
const DT: f32 = 1.0 / RATE as f32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sound {
    /// Idling engines; played faster they rev up.
    Scooter,
    Car,
    Rain,
    /// Rain as heard from inside.
    RainIndoors,
    Waves,
    /// Rolling train.
    Train,
    /// Summer cicada / night cricket buzz in parks and forests.
    Cicada,
    Thunder,
    /// Calls of the acoustic pedestrian signal along the north-south and the east-west axis.
    Cuckoo,
    Chirp,
    /// Hiss and beeps of a bus door.
    BusDoor,
    /// Train entering a station.
    Arrival,
    /// Collision thud and crunch.
    Crash,
    /// Short dual-tone Taiwanese car horn.
    Horn,
    /// Metallic railway level-crossing bell.
    CrossingBell,
    /// Soft walking heel-tap footstep.
    Footstep,
    /// Five-note Taiwan garbage truck chime motif.
    GarbageChime,
    /// Taiwanese emergency ambulance/police hi-lo siren wail.
    Siren,
    /// Double-bump bridge expansion joint "ka-thunk".
    JointThunk,
    /// Mechanical turn-signal relay click.
    Blinker,
    /// Short dry-road tire skid screech.
    Screech,
    /// Deep vehicle explosion boom with blast crackle.
    Explosion,
}

pub const SOUNDS: [Sound; 22] = [
    Sound::Scooter,
    Sound::Car,
    Sound::Rain,
    Sound::RainIndoors,
    Sound::Waves,
    Sound::Train,
    Sound::Cicada,
    Sound::Thunder,
    Sound::Cuckoo,
    Sound::Chirp,
    Sound::BusDoor,
    Sound::Arrival,
    Sound::Crash,
    Sound::Horn,
    Sound::CrossingBell,
    Sound::Footstep,
    Sound::GarbageChime,
    Sound::Siren,
    Sound::JointThunk,
    Sound::Blinker,
    Sound::Screech,
    Sound::Explosion,
];

impl Sound {
    pub fn is_loop(self) -> bool {
        (self as usize) <= Self::Cicada as usize
    }
}

struct Noise(u32);

impl Noise {
    /// White noise, -1..=1.
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
}

/// One-pole low-pass filter.
#[derive(Default)]
struct Low(f32);

impl Low {
    fn run(&mut self, x: f32, hz: f32) -> f32 {
        self.0 += (x - self.0) * (1.0 - (-TAU * hz * DT).exp());
        self.0
    }
}

fn count(seconds: f32) -> usize {
    (seconds * RATE as f32) as usize
}

/// `f` gets the time and must not depend on when a loop starts; the end fades into what precedes the beginning.
fn seamless(seconds: f32, mut f: impl FnMut(f32) -> f32) -> Vec<f32> {
    let (n, fade) = (count(seconds), count(0.25));
    let raw: Vec<f32> = (0..n + fade).map(|i| f(i as f32 * DT)).collect();
    let mut out = raw[fade..].to_vec();
    for (i, v) in out[n - fade..].iter_mut().enumerate() {
        let k = i as f32 / fade as f32;
        // Constant power, because both ends are unrelated noise.
        *v = *v * (1.0 - k).sqrt() + raw[i] * k.sqrt();
    }
    out
}

/// Firing strokes of an engine: `per_s` thumps of `hz` with some noise in each.
fn engine(per_s: usize, hz: f32, bite: f32, mut noise: Noise) -> Vec<f32> {
    let n = RATE as usize;
    let mut out = vec![0.0; n];
    let mut dull = Low::default();
    for k in 0..per_s {
        let start = k * n / per_s;
        let strength = 0.85 + 0.15 * noise.next();
        for i in 0..n {
            let t = i as f32 * DT;
            let fade = (-t * 34.0).exp();
            if fade < 1e-3 {
                break;
            }
            let hiss = dull.run(noise.next(), 1_800.0) * bite;
            // Wrapping around keeps the loop exact.
            out[(start + i) % n] += strength * fade * (1.0 - (-t * 900.0).exp()) * ((TAU * hz * t).sin() + 0.45 * (TAU * hz * 2.03 * t).sin() + hiss);
        }
    }
    out
}

fn beep(out: &mut [f32], from: f32, len: f32, hz: f32, end_hz: f32, gain: f32) {
    let mut phase = 0.0;
    for i in 0..count(len) {
        let t = i as f32 * DT;
        let k = t / len;
        phase += TAU * (hz + (end_hz - hz) * k) * DT;
        let shape = (t * 160.0).min(1.0) * ((len - t) * 60.0).clamp(0.0, 1.0);
        if let Some(v) = out.get_mut(count(from) + i) {
            *v += gain * shape * (phase.sin() + 0.18 * (2.0 * phase).sin());
        }
    }
}

/// Bell-like tone that rings out.
fn bell(out: &mut [f32], from: f32, hz: f32, gain: f32) {
    let start = count(from).min(out.len());
    for (i, v) in out[start..].iter_mut().enumerate() {
        let t = i as f32 * DT;
        *v += gain * (t * 300.0).min(1.0) * ((-t * 3.2).exp() * (TAU * hz * t).sin() + 0.3 * (-t * 6.0).exp() * (TAU * hz * 2.76 * t).sin());
    }
}

pub fn render(sound: Sound) -> Vec<f32> {
    let mut n = Noise(0x9E37_79B9 ^ (sound as u32 + 1).wrapping_mul(0x85EB_CA6B));
    let (mut a, mut b) = (Low::default(), Low::default());
    let mut out = match sound {
        // Idle of a single cylinder at 1700 rpm, and of four cylinders at 800 rpm.
        Sound::Scooter => engine(14, 96.0, 1.1, n),
        Sound::Car => engine(27, 62.0, 0.35, n),
        Sound::Rain => {
            let mut drop = (0.0f32, 0.0f32);
            seamless(3.0, |t| {
                let w = n.next();
                let hiss = w - a.run(w, 900.0);
                if n.next() > 0.9975 {
                    drop = (0.5 + 0.5 * n.next().abs(), 1_400.0 + 1_600.0 * n.next().abs());
                }
                drop.0 *= 0.985;
                b.run(hiss, 6_500.0) * 0.5 + drop.0 * (TAU * drop.1 * t).sin() * 0.35
            })
        }
        Sound::RainIndoors => seamless(3.0, |_| {
            let w = n.next();
            b.run(a.run(w, 420.0), 700.0) * 2.0
        }),
        Sound::Waves => {
            const PERIOD: f32 = 7.0;
            seamless(2.0 * PERIOD, |t| {
                let w = n.next();
                let k = (t / PERIOD).fract();
                // Slow swell, quick break, long retreat over the pebbles.
                let swell = if k < 0.38 { (k / 0.38).powi(3) } else { (-(k - 0.38) * 4.2).exp() };
                a.run(w, 260.0) * (0.5 + 1.6 * swell) + (b.run(w, 3_200.0) - a.0) * 0.55 * swell
            })
        }
        Sound::Train => seamless(2.0, |t| {
            let joint = |at: f32| (-((t - at).rem_euclid(1.0)) * 42.0).exp();
            let w = n.next();
            a.run(w, 170.0) * 2.4 + b.run(w, 900.0) * 0.7 * (joint(0.05) + 0.7 * joint(0.21))
        }),
        Sound::Cicada => seamless(3.2, |t| {
            // Soft wind rustling through park/forest leaves (band-limited noise, zero shrill sine tones).
            let w = n.next();
            let rustle = b.run(w, 1_350.0) - a.run(w, 340.0);
            let swell = 0.55 + 0.45 * (TAU * t / 3.2).sin();
            let flutter = 0.75 + 0.25 * (TAU * t * 3.0 / 3.2).cos();
            rustle * swell * flutter * 0.85
        }),
        Sound::Thunder => {
            let mut roll = Low::default();
            (0..count(6.0))
                .map(|i| {
                    let t = i as f32 * DT;
                    let w = n.next();
                    let crack = b.run(w, 2_400.0) * (-t * 7.0).exp() * 0.8;
                    // Echoes come and go while the rumble dies away.
                    let wander = (0.55 + 9.0 * roll.run(n.next(), 1.6)).clamp(0.15, 1.4);
                    (a.run(w, 85.0) * 5.0 * wander * (-t * 0.62).exp() * (t * 9.0).min(1.0) + crack) * ((6.0 - t) * 2.0).min(1.0)
                })
                .collect()
        }
        Sound::Cuckoo => {
            let mut v = vec![0.0; count(0.5)];
            beep(&mut v, 0.0, 0.14, 1_180.0, 1_160.0, 0.8);
            beep(&mut v, 0.2, 0.2, 940.0, 925.0, 0.8);
            v
        }
        Sound::Chirp => {
            let mut v = vec![0.0; count(0.3)];
            beep(&mut v, 0.0, 0.09, 2_000.0, 2_900.0, 0.8);
            beep(&mut v, 0.12, 0.09, 2_000.0, 2_900.0, 0.8);
            v
        }
        Sound::BusDoor => {
            let mut v: Vec<f32> = (0..count(1.5))
                .map(|i| {
                    let t = i as f32 * DT;
                    let w = n.next();
                    let puff = (t * 40.0).min(1.0) * (-t * 4.5).exp();
                    let thud = if t > 0.95 { (-(t - 0.95) * 30.0).exp() * (TAU * 74.0 * t).sin() } else { 0.0 };
                    (w - a.run(w, 1_500.0)) * 0.55 * puff + thud * 0.8
                })
                .collect();
            for k in 0..3 {
                beep(&mut v, 0.1 + k as f32 * 0.24, 0.12, 1_560.0, 1_560.0, 0.22);
            }
            v
        }
        Sound::Arrival => {
            let mut v: Vec<f32> = (0..count(4.5))
                .map(|i| {
                    let t = i as f32 * DT;
                    let w = n.next();
                    let near = (t / 1.6).min(1.0) * ((4.5 - t) / 2.2).clamp(0.0, 1.0);
                    let brakes = (TAU * (1_900.0 - 90.0 * t) * t).sin() * ((t - 1.8) * 1.4).clamp(0.0, 1.0) * ((4.2 - t) * 1.6).clamp(0.0, 1.0);
                    (a.run(w, 240.0) * 2.2 + (w - b.run(w, 1_200.0)) * 0.10) * near + brakes * 0.05
                })
                .collect();
            for (at, hz) in [(0.0, 784.0), (0.28, 659.3), (0.56, 987.8)] {
                bell(&mut v, at, hz, 0.4);
            }
            v
        }
        Sound::Crash => {
            let len = 0.38;
            let total = count(len);
            let mut phase = 0.0f32;
            (0..total)
                .map(|i| {
                    let t = i as f32 * DT;
                    let w = n.next();
                    let hz = 70.0 - 35.0 * (t / len).min(1.0);
                    phase += TAU * hz * DT;
                    let thump = phase.sin() * (-t * 14.0).exp() * 0.9;
                    let crunch = (b.run(w, 1_900.0) - a.run(w, 260.0)) * (-t * 11.0).exp() * 0.75;
                    let env = (t * 260.0).min(1.0) * ((len - t) / 0.025).clamp(0.0, 1.0);
                    (thump + crunch) * env
                })
                .collect()
        }
        Sound::Horn => {
            let len = 0.34;
            let total = count(len);
            (0..total)
                .map(|i| {
                    let t = i as f32 * DT;
                    let env = (t / 0.02).min(1.0) * ((len - t) / 0.025).clamp(0.0, 1.0);
                    let f1 = (TAU * 415.0 * t).sin() + 0.22 * (TAU * 830.0 * t).sin();
                    let f2 = (TAU * 520.0 * t).sin() + 0.18 * (TAU * 1_040.0 * t).sin();
                    (f1 + f2) * 0.42 * env
                })
                .collect()
        }
        Sound::CrossingBell => {
            let len = 0.42;
            let mut v = vec![0.0; count(len)];
            bell(&mut v, 0.0, 1_240.0, 0.5);
            bell(&mut v, 0.0, 1_860.0, 0.32);
            bell(&mut v, 0.20, 1_240.0, 0.46);
            bell(&mut v, 0.20, 1_860.0, 0.28);
            for (i, s) in v.iter_mut().enumerate() {
                let t = i as f32 * DT;
                *s *= ((len - t) / 0.04).clamp(0.0, 1.0);
            }
            v
        }
        Sound::Footstep => {
            let len = 0.12;
            let total = count(len);
            (0..total)
                .map(|i| {
                    let t = i as f32 * DT;
                    let env = (t * 280.0).min(1.0) * (-t * 42.0).exp() * ((len - t) / 0.015).clamp(0.0, 1.0);
                    let tap = a.run(n.next(), 320.0) * 1.4;
                    let thud = (TAU * 95.0 * t).sin() * 0.6;
                    (tap + thud) * env
                })
                .collect()
        }
        Sound::GarbageChime => {
            // Gentle music-box 〈給愛麗絲〉 (Für Elise) opening phrase.
            let len = 2.4;
            let mut v = vec![0.0; count(len)];
            let notes = [
                (0.00, 659.3), // E5
                (0.22, 622.3), // D#5
                (0.44, 659.3), // E5
                (0.66, 622.3), // D#5
                (0.88, 659.3), // E5
                (1.10, 493.9), // B4
                (1.32, 587.3), // D5
                (1.54, 523.3), // C5
                (1.76, 440.0), // A4
            ];
            for (at, hz) in notes {
                bell(&mut v, at, hz, 0.36);
            }
            for (i, s) in v.iter_mut().enumerate() {
                let t = i as f32 * DT;
                *s *= ((len - t) / 0.14).clamp(0.0, 1.0);
            }
            v
        }
        Sound::Siren => {
            let len = 1.25;
            let total = count(len);
            let mut phase = 0.0f32;
            (0..total)
                .map(|i| {
                    let t = i as f32 * DT;
                    let hz = if t < 0.62 { 670.0 + 230.0 * (t / 0.62) } else { 900.0 - 230.0 * ((t - 0.62) / 0.63).min(1.0) };
                    phase += TAU * hz * DT;
                    let env = (t / 0.04).min(1.0) * ((len - t) / 0.06).clamp(0.0, 1.0);
                    (phase.sin() + 0.22 * (phase * 2.0).sin()) * 0.52 * env
                })
                .collect()
        }
        Sound::JointThunk => {
            let len = 0.20;
            let total = count(len);
            (0..total)
                .map(|i| {
                    let t = i as f32 * DT;
                    let w = n.next();
                    let mut bump = |at: f32, g: f32| {
                        let d = t - at;
                        if d < 0.0 {
                            0.0
                        } else {
                            g * (-d * 65.0).exp() * ((TAU * 86.0 * d).sin() * 0.8 + a.run(w, 420.0) * 0.55)
                        }
                    };
                    (bump(0.0, 1.0) + bump(0.085, 0.72)) * ((len - t) / 0.02).clamp(0.0, 1.0)
                })
                .collect()
        }
        Sound::Blinker => {
            let len = 0.045;
            let total = count(len);
            (0..total)
                .map(|i| {
                    let t = i as f32 * DT;
                    let w = n.next();
                    let snap = (-t * 280.0).exp() * ((TAU * 1_900.0 * t).sin() * 0.7 + (w - a.run(w, 1_100.0)) * 0.65);
                    let body = (-t * 110.0).exp() * (TAU * 240.0 * t).sin() * 0.45;
                    (snap + body) * ((len - t) / 0.008).clamp(0.0, 1.0)
                })
                .collect()
        }
        Sound::Screech => {
            let len = 0.42;
            let total = count(len);
            let mut phase = 0.0f32;
            (0..total)
                .map(|i| {
                    let t = i as f32 * DT;
                    let w = n.next();
                    let hz = 1_180.0 + 190.0 * (TAU * 7.5 * t).sin() - 160.0 * (t / len);
                    phase += TAU * hz * DT;
                    let squeal = phase.sin() * 0.5 + (phase * 1.49).sin() * 0.25;
                    let grit = (b.run(w, 2_800.0) - a.run(w, 950.0)) * 0.45;
                    let env = (t / 0.03).min(1.0) * ((len - t) / 0.06).clamp(0.0, 1.0);
                    (squeal + grit) * env
                })
                .collect()
        }
        Sound::Explosion => {
            let len = 1.35;
            let total = count(len);
            let mut phase = 0.0f32;
            (0..total)
                .map(|i| {
                    let t = i as f32 * DT;
                    let w = n.next();
                    let hz = 68.0 * (-t * 2.2).exp() + 26.0;
                    phase += TAU * hz * DT;
                    let boom = phase.sin() * (-t * 3.1).exp() * 1.1;
                    let rumble = a.run(w, 160.0) * 2.6 * (-t * 2.4).exp();
                    let crack = (b.run(w, 2_200.0) - a.0) * (-t * 8.5).exp() * 0.9;
                    let env = (t * 450.0).min(1.0) * ((len - t) / 0.14).clamp(0.0, 1.0);
                    (boom + rumble + crack) * env
                })
                .collect()
        }
    };
    let peak = out.iter().fold(1e-6f32, |m, v| m.max(v.abs()));
    out.iter_mut().for_each(|v| *v *= 0.9 / peak);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loudness(v: &[f32]) -> f32 {
        (v.iter().map(|x| x * x).sum::<f32>() / v.len() as f32).sqrt()
    }

    #[test]
    fn sounds_are_audible_bounded_and_small() {
        let mut samples = 0;
        for s in SOUNDS {
            let v = render(s);
            assert!(v.iter().all(|x| x.is_finite() && x.abs() <= 0.901), "{s:?}");
            assert!(loudness(&v) > 0.02, "{s:?} is silent: {}", loudness(&v));
            assert!((v.iter().sum::<f32>() / v.len() as f32).abs() < 0.05, "{s:?} has an offset");
            samples += v.len();
        }
        assert!(samples * 4 < 4 << 20);
    }

    #[test]
    fn loops_do_not_click_at_the_seam() {
        for s in SOUNDS.into_iter().filter(|s| s.is_loop()) {
            let v = render(s);
            let largest = v.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
            assert!((v[0] - v[v.len() - 1]).abs() <= largest * 1.05, "{s:?}");
        }
    }

    #[test]
    fn one_shots_end_in_silence() {
        for s in SOUNDS.into_iter().filter(|s| !s.is_loop()) {
            let v = render(s);
            assert!(v[v.len() - 40..].iter().all(|x| x.abs() < 0.06), "{s:?}");
        }
    }
}
