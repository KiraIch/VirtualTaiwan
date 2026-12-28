//! Web Audio output. The page creates the context after the first click or key press (`window.vtAudio`).

use bevy::log::warn;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{AudioBuffer, AudioBufferSourceNode, AudioContext, AudioContextState, AudioScheduledSourceNode, GainNode, StereoPannerNode};

use super::synth::{Sound, RATE};
use super::{Command, Voice, CHANNELS};

/// Time constant of level changes.
const GLIDE_S: f64 = 0.06;

struct Track {
    sound: Sound,
    source: AudioBufferSourceNode,
    gain: GainNode,
    pan: StereoPannerNode,
}

struct Player {
    ctx: AudioContext,
    volume: GainNode,
    buffers: Vec<AudioBuffer>,
    loops: [Option<Track>; CHANNELS],
}

fn context() -> Option<AudioContext> {
    let v = js_sys::Reflect::get(&web_sys::window()?.into(), &JsValue::from_str("vtAudio")).ok()?;
    v.dyn_into().ok()
}

/// The visitor has interacted with the page.
pub fn allowed() -> bool {
    context().is_some()
}

impl Player {
    fn new(bank: Vec<Vec<f32>>) -> Result<Self, JsValue> {
        let ctx = context().ok_or("no audio context")?;
        let mut buffers = Vec::with_capacity(bank.len());
        for data in bank {
            let b = ctx.create_buffer(1, data.len() as u32, RATE as f32)?;
            b.copy_to_channel(&data, 0)?;
            buffers.push(b);
        }
        let volume = ctx.create_gain()?;
        volume.connect_with_audio_node(&ctx.destination())?;
        Ok(Self { ctx, volume, buffers, loops: std::array::from_fn(|_| None) })
    }

    fn track(&self, sound: Sound, v: Voice, gain: f32) -> Result<Track, JsValue> {
        let source = self.ctx.create_buffer_source()?;
        source.set_buffer(Some(&self.buffers[sound as usize]));
        source.set_loop(sound.is_loop());
        source.playback_rate().set_value(v.rate);
        let (volume, pan) = (self.ctx.create_gain()?, self.ctx.create_stereo_panner()?);
        volume.gain().set_value(gain);
        pan.pan().set_value(v.pan);
        source.connect_with_audio_node(&volume)?;
        volume.connect_with_audio_node(&pan)?;
        pan.connect_with_audio_node(&self.volume)?;
        source.start()?;
        Ok(Track { sound, source, gain: volume, pan })
    }

    /// Fades the track of a looping voice out and stops it.
    fn release(&mut self, i: usize, now: f64) -> Result<(), JsValue> {
        if let Some(old) = self.loops[i].take() {
            old.gain.gain().set_target_at_time(0.0, now, GLIDE_S)?;
            AudioScheduledSourceNode::stop_with_when(&old.source, now + 6.0 * GLIDE_S)?;
        }
        Ok(())
    }

    fn apply(&mut self, c: Command) -> Result<(), JsValue> {
        let now = self.ctx.current_time();
        match c {
            Command::Volume(v) => {
                self.volume.gain().set_target_at_time(v, now, GLIDE_S)?;
            }
            // Sounds started while the page is in the background would all play at once later.
            Command::Play(sound, v) => {
                if self.ctx.state() == AudioContextState::Running {
                    self.track(sound, v, v.gain)?;
                }
            }
            Command::Release(i) => self.release(i, now)?,
            Command::Loop(i, sound, v) => {
                let same = self.loops[i].as_ref().is_some_and(|t| t.sound == sound);
                if !same || v.gain <= 0.0 {
                    // Silent loops are stopped, not muted: they would still cost processor time.
                    self.release(i, now)?;
                }
                if v.gain <= 0.0 {
                    return Ok(());
                }
                if self.loops[i].is_none() {
                    self.loops[i] = Some(self.track(sound, v, 0.0)?);
                }
                if let Some(t) = &self.loops[i] {
                    t.gain.gain().set_target_at_time(v.gain, now, GLIDE_S)?;
                    t.pan.pan().set_target_at_time(v.pan, now, GLIDE_S)?;
                    t.source.playback_rate().set_target_at_time(v.rate, now, GLIDE_S)?;
                }
            }
        }
        Ok(())
    }
}

thread_local! {
    static PLAYER: std::cell::RefCell<Option<Player>> = const { std::cell::RefCell::new(None) };
}

/// Handle of the running output, which itself is bound to the page's thread.
pub struct Output(());

impl Output {
    pub fn send(&self, c: Command) {
        PLAYER.with_borrow_mut(|p| {
            if let Some(Err(e)) = p.as_mut().map(|p| p.apply(c)) {
                warn!("Sound output: {e:?}");
                *p = None;
            }
        });
    }
}

pub fn start(bank: Vec<Vec<f32>>) -> Option<Output> {
    match Player::new(bank) {
        Ok(p) => {
            PLAYER.set(Some(p));
            Some(Output(()))
        }
        Err(e) => {
            warn!("No sound: {e:?}");
            None
        }
    }
}
