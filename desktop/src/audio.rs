use crate::{
    protocol::Format,
    voice::{Denoiser, Engine},
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

#[cfg_attr(target_os = "windows", path = "audio_windows.rs")]
#[cfg_attr(target_os = "linux", path = "audio_linux.rs")]
#[cfg_attr(target_os = "macos", path = "audio_mac.rs")]
mod platform;

use platform::Output;
#[cfg(target_os = "windows")]
pub use platform::capture_rms;
pub use platform::{default_capture_name, endpoints, setup};

#[derive(Clone, Serialize, Deserialize)]
pub struct Endpoint {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Live,
    Toggle,
    PushToTalk,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub gain_db: f32,
    pub mode: Mode,
    pub gate: bool,
    pub threshold_db: f32,
    pub attack_ms: f32,
    pub hold_ms: f32,
    pub release_ms: f32,
    pub suppression: bool,
    pub engine: Engine,
    pub strength: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            gain_db: 0.0,
            mode: Mode::Live,
            gate: false,
            threshold_db: -45.0,
            attack_ms: 5.0,
            hold_ms: 80.0,
            release_ms: 120.0,
            suppression: false,
            engine: Engine::DeepFilter,
            strength: 0.6,
        }
    }
}

impl Settings {
    pub fn clamp(&mut self) {
        self.gain_db = self.gain_db.clamp(-24.0, 24.0);
        self.threshold_db = self.threshold_db.clamp(-90.0, 0.0);
        self.attack_ms = self.attack_ms.clamp(1.0, 1000.0);
        self.hold_ms = self.hold_ms.clamp(0.0, 2000.0);
        self.release_ms = self.release_ms.clamp(1.0, 3000.0);
        self.strength = self.strength.clamp(0.0, 1.0);
    }
}

pub fn peak(samples: &[f32]) -> f32 {
    samples
        .iter()
        .fold(0.0f32, |peak, &sample| peak.max(sample.abs()))
}

#[derive(Default)]
pub struct Processor {
    envelope: f32,
    hold: usize,
    initialized: bool,
    suppressor: Option<Denoiser>,
}

impl Processor {
    pub fn process(
        &mut self,
        samples: &mut [f32],
        format: &Format,
        settings: &Settings,
        muted: bool,
    ) {
        let channels = format.channels as usize;
        let rate = format.rate as f32;
        let gain = 10.0f32.powf(settings.gain_db / 20.0);
        let threshold = 10.0f32.powf(settings.threshold_db / 20.0);
        if !self.initialized {
            self.envelope = if settings.gate { 0.0 } else { 1.0 };
            self.initialized = true;
        }
        if settings.suppression && settings.strength > 0.0 {
            if self
                .suppressor
                .as_ref()
                .is_none_or(|d| d.engine != settings.engine)
            {
                self.suppressor =
                    Some(Denoiser::new(settings.engine, format.rate, format.channels));
            }
            if let Some(denoiser) = &mut self.suppressor {
                denoiser.apply(samples, format.channels, settings.strength);
            }
        } else {
            self.suppressor = None;
        }
        let attack = 1.0 - (-1000.0 / (rate * settings.attack_ms)).exp();
        let release = 1.0 - (-1000.0 / (rate * settings.release_ms)).exp();
        for frame in samples.chunks_exact_mut(channels) {
            if settings.gate {
                if peak(frame) >= threshold {
                    self.hold = (rate * settings.hold_ms / 1000.0) as usize;
                }
                if peak(frame) >= threshold || self.hold > 0 {
                    self.hold = self.hold.saturating_sub(1);
                    self.envelope += (1.0 - self.envelope) * attack;
                } else {
                    self.envelope *= 1.0 - release;
                }
            } else {
                self.envelope = 1.0;
                self.hold = 0;
            }
            for sample in frame {
                let amplified = *sample * gain * self.envelope;
                *sample = if muted {
                    0.0
                } else if gain > 1.0 && amplified.abs() > 0.95 {
                    amplified.signum()
                        * (0.95 + 0.05 * (1.0 - (-20.0 * (amplified.abs() - 0.95)).exp()))
                } else {
                    amplified
                };
            }
        }
    }

    pub fn added_ms(&self) -> u32 {
        self.suppressor.as_ref().map_or(0, Denoiser::delay_ms)
    }

    pub fn denoiser(&self) -> &'static str {
        self.suppressor.as_ref().map_or("", |d| d.description)
    }
}

#[derive(Default, Clone, Serialize)]
pub struct OutputStatus {
    pub format: String,
    pub buffer_ms: f32,
    pub underruns: u64,
    pub problem: String,
}

pub struct Playout {
    pub send: mpsc::SyncSender<Vec<f32>>,
}

impl Playout {
    pub fn begin(
        endpoint: Endpoint,
        format: Format,
        wired: bool,
        status: Arc<Mutex<OutputStatus>>,
    ) -> Self {
        let (send, receive) = mpsc::sync_channel::<Vec<f32>>(24);
        thread::spawn(move || {
            let result = render(endpoint, format, wired, &status, receive);
            if let Err(error) = result {
                status.lock().unwrap().problem = format!("{error:#}");
            }
        });
        Self { send }
    }
}

fn render(
    endpoint: Endpoint,
    format: Format,
    wired: bool,
    info: &Mutex<OutputStatus>,
    receive: mpsc::Receiver<Vec<f32>>,
) -> Result<()> {
    let mut output = Output::open(&endpoint, &format)?;
    let (out_rate, out_channels, description) = output.format();
    let output_channels = out_channels as usize;
    let input_channels = format.channels as usize;
    let mut audio = VecDeque::new();
    let mut available = Vec::new();
    let mut position = 0.0f64;
    let mut filled = false;
    let mut underruns = 0;
    let target = format.rate as usize * if wired { 28 } else { 75 } / 1000;
    let mut status_tick = 0u32;
    let mut ratio_adjustment = 0.0f64;
    let sinc_ratio = (out_rate as f64 / format.rate as f64).min(1.0);
    let kernels = sinc_table(sinc_ratio.min(0.999) * 0.95);
    {
        let mut status = info.lock().unwrap();
        status.format = description;
        status.problem.clear();
    }
    loop {
        loop {
            match receive.try_recv() {
                Ok(samples) => audio.extend(samples),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
            }
        }
        let frames = audio.len() / input_channels;
        if frames > target * 4 {
            audio.drain(..(frames - target) * input_channels);
            position = 0.0;
            filled = false;
        }
        let wanted = output.available()?.min(out_rate as usize / 50);
        if wanted == 0 {
            thread::sleep(Duration::from_millis(2));
            continue;
        }
        if !filled && frames >= target {
            filled = true;
        }
        let measured = (frames as f64 - target as f64) / format.rate as f64;
        ratio_adjustment = (ratio_adjustment * 0.985
            + (measured * 0.12).clamp(-0.003, 0.003) * 0.015)
            .clamp(-0.003, 0.003);
        let advance = (format.rate as f64 / out_rate as f64) * (1.0 + ratio_adjustment);
        available.clear();
        for _ in 0..wanted {
            let index = position.floor() as usize;
            if !filled || index + 12 >= audio.len() / input_channels {
                if filled {
                    underruns += 1;
                }
                filled = false;
                available.extend(std::iter::repeat_n(0.0, output_channels));
                continue;
            }
            let fraction = position.fract();
            let weights = &kernels[(fraction * 128.0) as usize];
            let sample_at = |channel: usize| {
                if input_channels == 1 && channel >= 2 {
                    return 0.0;
                }
                if input_channels > 1 && channel >= input_channels {
                    return 0.0;
                }
                let channel = channel.min(input_channels - 1);
                if out_rate == format.rate && fraction == 0.0 {
                    return audio[index * input_channels + channel];
                }
                weights
                    .iter()
                    .enumerate()
                    .map(|(tap, weight)| {
                        let frame = (index as isize + tap as isize - 11).max(0) as usize;
                        audio[frame * input_channels + channel] * weight
                    })
                    .sum::<f32>()
            };
            for channel in 0..output_channels {
                if output_channels == 1 && input_channels > 1 {
                    available.push((sample_at(0) + sample_at(1)) * 0.5);
                } else {
                    available.push(sample_at(channel));
                }
            }
            position += advance;
        }
        let remove = (position.floor() as usize).saturating_sub(12);
        if remove > 0 {
            audio.drain(..remove * input_channels);
            position -= remove as f64;
        }
        output.write(&available)?;
        status_tick += 1;
        if status_tick % 12 == 0 {
            let mut status = info.lock().unwrap();
            status.buffer_ms = (audio.len() / input_channels) as f32 * 1000.0 / format.rate as f32;
            status.underruns = underruns;
        }
        thread::sleep(Duration::from_millis(2));
    }
}

fn sinc_table(cutoff: f64) -> Vec<[f32; 24]> {
    (0..128)
        .map(|phase| {
            let fraction = phase as f64 / 128.0;
            let mut weights = [0.0; 24];
            for (tap, weight) in weights.iter_mut().enumerate() {
                let x = tap as f64 - 11.0 - fraction;
                let angle = std::f64::consts::PI * x;
                let window = 0.5 + 0.5 * (angle / 12.0).cos();
                let sinc = if x == 0.0 {
                    cutoff
                } else {
                    (angle * cutoff).sin() / angle
                };
                *weight = (sinc * window) as f32;
            }
            let sum: f32 = weights.iter().sum();
            for weight in &mut weights {
                *weight /= sum;
            }
            weights
        })
        .collect()
}
