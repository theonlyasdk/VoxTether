use crate::protocol::Format;
pub use crate::effects::{Processor, Settings};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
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
    PushToMute,
}

pub fn peak(samples: &[f32]) -> f32 {
    samples
        .iter()
        .fold(0.0f32, |peak, &sample| peak.max(sample.abs()))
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
    let mut audio: Vec<f32> = Vec::new();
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
            let direct = out_rate == format.rate && fraction == 0.0;
            let sample_at = |channel: usize| {
                if direct {
                    return audio[index * input_channels + channel];
                }
                resample_channel(&audio, input_channels, index, channel, weights)
            };
            mix_frame(&mut available, input_channels, output_channels, sample_at);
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

fn mix_frame(
    output: &mut Vec<f32>,
    inputs: usize,
    outputs: usize,
    mut sample_at: impl FnMut(usize) -> f32,
) {
    if inputs == 1 && outputs >= 2 {
        let mono = sample_at(0);
        output.push(mono);
        output.push(mono);
        output.extend(std::iter::repeat_n(0.0, outputs - 2));
    } else if outputs == 1 && inputs > 1 {
        output.push((sample_at(0) + sample_at(1)) * 0.5);
    } else {
        for channel in 0..outputs {
            output.push(if channel < inputs {
                sample_at(channel)
            } else {
                0.0
            });
        }
    }
}

#[inline]
fn resample_channel(
    audio: &[f32],
    inputs: usize,
    index: usize,
    channel: usize,
    weights: &[f32; 24],
) -> f32 {
    let mut sum = 0.0f32;
    if index >= 11 {
        let start = (index - 11) * inputs + channel;
        for (tap, &weight) in weights.iter().enumerate() {
            sum += audio[start + tap * inputs] * weight;
        }
    } else {
        for (tap, &weight) in weights.iter().enumerate() {
            let frame = (index as isize + tap as isize - 11).max(0) as usize;
            sum += audio[frame * inputs + channel] * weight;
        }
    }
    sum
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

    #[test]
    fn mixing_resamples_mono_once_and_pads_unused_channels() {
        let mut output = Vec::new();
        let mut calls = 0;
        mix_frame(&mut output, 1, 2, |channel| {
            assert_eq!(channel, 0);
            calls += 1;
            0.75
        });
        assert_eq!(calls, 1);
        mix_frame(&mut output, 1, 4, |_| -0.5);
        mix_frame(&mut output, 2, 1, |i| [0.25, 0.75][i]);
        mix_frame(&mut output, 2, 3, |i| [0.1, 0.2][i]);
        assert_eq!(
            output,
            [0.75, 0.75, -0.5, -0.5, 0.0, 0.0, 0.5, 0.1, 0.2, 0.0]
        );
    }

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
