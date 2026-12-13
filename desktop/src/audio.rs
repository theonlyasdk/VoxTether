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
    pub auto_gain: bool,
    pub compression: bool,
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
            auto_gain: true,
            compression: false,
            mode: Mode::Live,
            gate: false,
            threshold_db: -35.0,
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
    agc_gain: f32,
    comp_env: f32,
    comp_gain: f32,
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
        const AGC_TARGET: f32 = 0.78;
        const AGC_CEILING: f32 = 0.98;
        const AGC_FLOOR: f32 = 0.004;
        const COMP_CEILING: f32 = 0.95;

        let channels = format.channels as usize;
        let rate = format.rate as f32;
        let manual_gain = 10.0f32.powf(settings.gain_db / 20.0);
        let threshold = 10.0f32.powf(settings.threshold_db / 20.0);
        if !self.initialized {
            self.envelope = if settings.gate { 0.0 } else { 1.0 };
            self.agc_gain = 1.0;
            self.comp_env = 0.0;
            self.comp_gain = 1.0;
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
        let agc_attack = 1.0 - (-1000.0 / (rate * 2.0)).exp();
        let agc_release = 1.0 - (-1000.0 / (rate * 450.0)).exp();
        let comp_attack = 1.0 - (-1000.0 / (rate * 10.0)).exp();
        let comp_release = 1.0 - (-1000.0 / (rate * 120.0)).exp();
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
            let gain = if settings.auto_gain {
                let gated_peak = peak(frame) * self.envelope;
                if !muted && gated_peak > AGC_FLOOR {
                    let desired = (AGC_TARGET / gated_peak).clamp(0.1, 32.0);
                    let coeff = if desired < self.agc_gain {
                        agc_attack
                    } else {
                        agc_release
                    };
                    self.agc_gain += (desired - self.agc_gain) * coeff;
                }
                if !muted && gated_peak * self.agc_gain > AGC_CEILING {
                    self.agc_gain = (AGC_CEILING / gated_peak).min(self.agc_gain);
                }
                self.agc_gain
            } else {
                self.agc_gain = 1.0;
                manual_gain
            };
            let comp_gain = if settings.compression && !muted {
                let pre_comp_peak = peak(frame) * gain * self.envelope;
                let env_coeff = if pre_comp_peak > self.comp_env {
                    comp_attack
                } else {
                    comp_release
                };
                self.comp_env += (pre_comp_peak - self.comp_env) * env_coeff;
                let env_db = 20.0 * self.comp_env.max(1e-6).log10();
                let thresh_db = -18.0f32;
                let ratio = 3.0f32;
                let knee_db = 6.0f32;
                let over = env_db - thresh_db;
                let gr_db = if over <= -knee_db * 0.5 {
                    0.0
                } else if over < knee_db * 0.5 {
                    let x = over + knee_db * 0.5;
                    ((1.0 / ratio) - 1.0) * (x * x) / (2.0 * knee_db)
                } else {
                    ((1.0 / ratio) - 1.0) * over
                };
                let desired_comp = 10.0f32.powf((gr_db + 2.0) / 20.0);
                let gain_coeff = if desired_comp < self.comp_gain {
                    comp_attack
                } else {
                    comp_release
                };
                self.comp_gain += (desired_comp - self.comp_gain) * gain_coeff;
                if pre_comp_peak * self.comp_gain > COMP_CEILING {
                    self.comp_gain = (COMP_CEILING / pre_comp_peak).min(self.comp_gain);
                }
                self.comp_gain
            } else {
                self.comp_env = 0.0;
                self.comp_gain = 1.0;
                1.0
            };
            for sample in frame {
                let amplified = *sample * gain * self.envelope * comp_gain;
                *sample = if muted {
                    0.0
                } else if settings.compression {
                    amplified
                } else if settings.auto_gain {
                    amplified.clamp(-AGC_CEILING, AGC_CEILING)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::Sample;

    fn test_format() -> Format {
        Format {
            rate: 48000,
            channels: 1,
            sample: Sample::S16,
            source: String::new(),
            raw: false,
            route: String::new(),
            profile: String::new(),
            mono_playout: false,
            device_rate: None,
            device_channels: None,
            device_encoding: None,
            effects: String::new(),
        }
    }

    #[test]
    fn auto_gain_boosts_quiet_speech_and_never_clips_on_transients() {
        let format = test_format();
        let settings = Settings {
            auto_gain: true,
            ..Settings::default()
        };
        let mut processor = Processor::default();

        // Feed 1 second of quiet speech-level signal (0.05 amplitude).
        let mut quiet = vec![0.05f32; 48000];
        processor.process(&mut quiet, &format, &settings, false);
        let settled_peak = quiet[47000..].iter().fold(0.0f32, |m, &s| m.max(s.abs()));
        assert!(
            settled_peak > 0.65 && settled_peak <= 0.98,
            "expected auto-gain to boost quiet signal near target without clipping, got {settled_peak}"
        );

        // Sudden loud transient right after high gain: must never exceed 0.98.
        let mut transient = vec![0.9f32; 480];
        processor.process(&mut transient, &format, &settings, false);
        let max_sample = transient.iter().fold(0.0f32, |m, &s| m.max(s.abs()));
        assert!(
            max_sample <= 0.98,
            "auto-gain must never clip on sudden transients, got {max_sample}"
        );
    }

    #[test]
    fn auto_gain_does_not_boost_silence() {
        let format = test_format();
        let settings = Settings {
            auto_gain: true,
            ..Settings::default()
        };
        let mut processor = Processor::default();

        let mut noise_floor = vec![0.0005f32; 48000];
        processor.process(&mut noise_floor, &format, &settings, false);
        let max_sample = noise_floor.iter().fold(0.0f32, |m, &s| m.max(s.abs()));
        assert!(
            max_sample < 0.001,
            "auto-gain should not boost background silence, got {max_sample}"
        );
    }
}
