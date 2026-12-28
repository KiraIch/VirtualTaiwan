//! Mixer for the desktop: a few voices into the default output device.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use bevy::log::warn;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::SampleFormat;

use super::synth::{Sound, RATE, SOUNDS};
use super::{Command, Voice, CHANNELS};

type Bank = Vec<Arc<[f32]>>;

/// Most tracks that fade out at the same time.
const FADING: usize = 12;

struct Track {
    data: Arc<[f32]>,
    sound: Sound,
    pos: f64,
    /// Gains of both ears and the speed, now and as wanted.
    now: [f32; 3],
    want: [f32; 3],
}

impl Track {
    fn new(bank: &Bank, sound: Sound, v: Voice, faded_in: bool) -> Self {
        let want = levels(v);
        Self { data: bank[sound as usize].clone(), sound, pos: 0.0, now: if faded_in { want } else { [0.0, 0.0, want[2]] }, want }
    }

    /// Adds one sample; `false` once a sound without loop is over.
    fn mix(&mut self, out: &mut [f32; 2], step: f64) -> bool {
        for (n, w) in self.now.iter_mut().zip(self.want) {
            *n += (w - *n) * 0.0006;
        }
        let len = self.data.len();
        let i = self.pos as usize;
        if i >= len {
            return false;
        }
        let next = self.data[(i + 1) % len];
        let v = self.data[i] + (next - self.data[i]) * self.pos.fract() as f32;
        out[0] += v * self.now[0];
        out[1] += v * self.now[1];
        self.pos += step * f64::from(self.now[2]);
        if self.sound.is_loop() {
            self.pos %= len as f64;
        }
        true
    }

    fn is_silent(&self) -> bool {
        self.now[..2].iter().chain(&self.want[..2]).all(|g| *g < 1e-4)
    }
}

fn levels(v: Voice) -> [f32; 3] {
    let angle = (v.pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
    [v.gain * angle.cos(), v.gain * angle.sin(), v.rate]
}

struct Mixer {
    bank: Bank,
    loops: [Option<Track>; CHANNELS],
    /// Former looping tracks on their way to silence.
    fading: Vec<Track>,
    shots: Vec<Track>,
    volume: f32,
    /// Input samples per output frame.
    step: f64,
}

impl Mixer {
    fn new(bank: Bank, rate: u32) -> Self {
        Self { bank, loops: std::array::from_fn(|_| None), fading: Vec::with_capacity(FADING), shots: Vec::with_capacity(16), volume: 1.0, step: f64::from(RATE) / f64::from(rate) }
    }

    fn apply(&mut self, c: Command) {
        match c {
            Command::Volume(v) => self.volume = v,
            Command::Play(sound, v) if self.shots.len() < 12 => self.shots.push(Track::new(&self.bank, sound, v, true)),
            Command::Play(..) => {}
            Command::Loop(i, sound, v) => {
                if self.loops[i].as_ref().is_some_and(|t| t.sound != sound) {
                    self.release(i);
                }
                match &mut self.loops[i] {
                    Some(t) => t.want = levels(v),
                    slot => *slot = Some(Track::new(&self.bank, sound, v, false)),
                }
            }
            Command::Release(i) => self.release(i),
        }
    }

    fn release(&mut self, channel: usize) {
        if let Some(mut t) = self.loops[channel].take() {
            (t.want[0], t.want[1]) = (0.0, 0.0);
            if self.fading.len() < FADING {
                self.fading.push(t);
            }
        }
    }

    fn fill(&mut self, out: &mut [f32], channels: usize) {
        for frame in out.chunks_mut(channels) {
            let mut v = [0.0; 2];
            for t in self.loops.iter_mut().flatten().filter(|t| !t.is_silent()) {
                t.mix(&mut v, self.step);
            }
            let step = self.step;
            self.fading.retain_mut(|t| !t.is_silent() && t.mix(&mut v, step));
            self.shots.retain_mut(|t| t.mix(&mut v, step));
            // Soft limit instead of clipping.
            let v = v.map(|x| (x * self.volume).tanh());
            for (c, s) in frame.iter_mut().enumerate() {
                *s = match (channels, c) {
                    (1, _) => (v[0] + v[1]) * 0.5,
                    (_, 0 | 1) => v[c],
                    _ => 0.0,
                };
            }
        }
    }
}

/// Handle of the running output.
pub struct Output(Mutex<Sender<Command>>);

impl Output {
    pub fn send(&self, c: Command) {
        if let Ok(tx) = self.0.lock() {
            // The other end is gone if no device could be opened: the game stays silent.
            let _ = tx.send(c);
        }
    }
}

/// There is always a chance to play on the desktop.
pub fn allowed() -> bool {
    true
}

pub fn start(bank: Vec<Vec<f32>>) -> Option<Output> {
    debug_assert_eq!(bank.len(), SOUNDS.len());
    let bank: Bank = bank.into_iter().map(Arc::from).collect();
    let (tx, rx) = channel();
    // Streams cannot leave their thread, so one keeps it.
    let spawned = std::thread::Builder::new().name("sound".into()).spawn(move || match open(bank, rx) {
        Ok(stream) => loop {
            std::thread::park();
            // Keeps the stream alive.
            let _ = &stream;
        },
        Err(e) => warn!("No sound: {e}"),
    });
    spawned.ok()?;
    Some(Output(Mutex::new(tx)))
}

fn open(bank: Bank, rx: Receiver<Command>) -> Result<cpal::Stream, String> {
    let device = cpal::default_host().default_output_device().ok_or("no output device")?;
    let format = device.default_output_config().map_err(|e| e.to_string())?;
    if format.sample_format() != SampleFormat::F32 {
        return Err(format!("unsupported sample format {}", format.sample_format()));
    }
    let config = format.config();
    let channels = usize::from(config.channels.max(1));
    let mut mixer = Mixer::new(bank, config.sample_rate);
    let fill = move |out: &mut [f32], _: &cpal::OutputCallbackInfo| {
        while let Ok(c) = rx.try_recv() {
            mixer.apply(c);
        }
        mixer.fill(out, channels);
    };
    let stream = device.build_output_stream(&config, fill, |e| warn!("Sound output: {e}"), None).map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voices_pan_loop_and_end() {
        let bank: Bank = SOUNDS.iter().map(|_| Arc::from(vec![0.5f32; 2_205])).collect();
        let mut m = Mixer::new(bank, 44_100);
        m.apply(Command::Play(Sound::Chirp, Voice { gain: 1.0, pan: 1.0, rate: 1.0 }));
        let mut out = vec![0.0; 2 * 44_100];
        m.fill(&mut out, 2);
        assert!(out[1] > 0.4 && out[0].abs() < 1e-3);
        // A tenth of a second at half the rate of the device.
        assert!(out[2 * 4_300 + 1] > 0.4 && out[2 * 4_500 + 1] == 0.0 && m.shots.is_empty());

        m.apply(Command::Loop(0, Sound::Rain, Voice { gain: 1.0, pan: 0.0, rate: 1.0 }));
        m.fill(&mut out, 2);
        assert!(out[0].abs() < 0.01, "fades in");
        assert!(out[2 * 44_099] > 0.3 && out[2 * 44_099] == out[2 * 44_099 + 1]);
        m.apply(Command::Volume(0.0));
        m.fill(&mut out, 2);
        assert!(out.iter().all(|v| *v == 0.0));

        // A released track fades out while its successor fades in.
        m.apply(Command::Volume(1.0));
        m.apply(Command::Release(0));
        m.apply(Command::Loop(0, Sound::Rain, Voice { gain: 1.0, pan: 1.0, rate: 1.0 }));
        m.fill(&mut out, 2);
        assert!(out[0] > 0.3 && out[1] > 0.3 && out[1] < 0.5, "no jump");
        assert!(out[2 * 44_099].abs() < 1e-3 && out[2 * 44_099 + 1] > 0.4 && m.fading.is_empty());
    }
}
