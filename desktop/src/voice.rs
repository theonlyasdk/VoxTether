//! Local speech denoisers. One input block is 10 ms at 48 kHz.
//! Keep model construction and its first inference off the stream task.
use crate::noise::Suppression;
use anyhow::{Result, ensure};
use deep_filter_rt::tract::{DfParams, DfTract, RuntimeParams};
use ndarray::Array2;
use nnnoiseless::DenoiseState;
use serde::{Deserialize, Serialize};
use std::{
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Instant,
};

const HOP: usize = 480;

#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Engine {
    #[default]
    DeepFilter,
    Rnnoise,
    Spectral,
}

enum Network {
    Deep(Box<DfTract>),
    Light(Vec<Box<DenoiseState<'static>>>),
}

struct Voice {
    network: Network,
    input: Array2<f32>,
    output: Array2<f32>,
    dry: Vec<f32>,
    cursor: usize,
    elapsed: usize,
    residual_floor: f32,
    mix: f32,
}

impl Voice {
    fn new(engine: Engine, channels: usize) -> Result<Self> {
        let (network, delay) = match engine {
            Engine::DeepFilter => {
                let params = RuntimeParams::default_with_ch(channels);
                let df = DfTract::new(DfParams::default(), &params)?;
                ensure!(df.hop_size == HOP);
                let delay = df.delay();
                (Network::Deep(Box::new(df)), delay)
            }
            Engine::Rnnoise => (
                Network::Light((0..channels).map(|_| DenoiseState::new()).collect()),
                HOP,
            ),
            Engine::Spectral => unreachable!(),
        };
        let mut voice = Self {
            network,
            input: Array2::zeros((channels, HOP)),
            output: Array2::zeros((channels, HOP)),
            dry: vec![0.; delay * channels],
            cursor: 0,
            elapsed: 0,
            residual_floor: 0.,
            mix: 0.,
        };
        voice.infer()?;
        Ok(voice)
    }

    fn infer(&mut self) -> Result<()> {
        match &mut self.network {
            Network::Deep(df) => {
                df.process(self.input.view(), self.output.view_mut())?;
            }
            Network::Light(states) => {
                for (ch, state) in states.iter_mut().enumerate() {
                    let mut row = self.input.row_mut(ch);
                    let input = row.as_slice_mut().unwrap();
                    for sample in input.iter_mut() {
                        *sample *= 32768.;
                    }
                    let mut result = self.output.row_mut(ch);
                    let output = result.as_slice_mut().unwrap();
                    state.process_frame(output, input);
                    for sample in output {
                        *sample /= 32768.;
                    }
                }
            }
        }
        ensure!(
            self.output.iter().all(|x| x.is_finite()),
            "Non-finite denoiser output"
        );
        Ok(())
    }

    fn apply(&mut self, samples: &mut [f32], strength: f32) -> Result<()> {
        let channels = self.input.nrows();
        ensure!(samples.len() == channels * HOP);
        for (i, frame) in samples.chunks_exact(channels).enumerate() {
            for (ch, &sample) in frame.iter().enumerate() {
                self.input[(ch, i)] = sample;
            }
        }
        self.infer()?;
        // Blend only time-aligned samples. Mixing the live input with the delayed
        // estimate directly would create audible comb filtering on speech.
        let delay = self.dry.len() / channels;
        // A large correction during a loud syllable may remove part of the voice.
        // Track the typical RMS correction, then ease off for those transients.
        // Use the same mix for both channels to avoid shifting the stereo image.
        let end = self.cursor + samples.len();
        let dry = &mut self.dry[self.cursor..end];
        let mut signal = 0.;
        let mut residual = 0.;
        for (i, frame) in dry.chunks_exact(channels).enumerate() {
            for (ch, x) in frame.iter().enumerate() {
                signal += x * x;
                residual += (x - self.output[(ch, i)]).powi(2);
            }
        }
        let rms = (signal / samples.len() as f32).sqrt();
        let correction = (residual / samples.len() as f32).sqrt();
        if self.elapsed == delay {
            self.residual_floor = correction;
        }
        let speed = if correction > self.residual_floor {
            0.015
        } else {
            0.18
        };
        self.residual_floor += (correction - self.residual_floor) * speed;
        let floor = self.residual_floor.max(1e-5);
        let target = if rms > 2. * floor {
            strength * (1.3 * floor / correction.max(1e-6)).min(1.)
        } else {
            strength
        };
        let step = (target - self.mix) * if target < self.mix { 0.95 } else { 0.12 } / HOP as f32;
        for (i, frame) in samples.chunks_exact_mut(channels).enumerate() {
            self.mix += step;
            let fade = (self.elapsed.saturating_sub(delay) as f32 / (HOP * 2) as f32).min(1.);
            for (ch, sample) in frame.iter_mut().enumerate() {
                let original = std::mem::replace(&mut dry[i * channels + ch], *sample);
                let enhanced = original + (self.output[(ch, i)] - original) * self.mix;
                *sample += (enhanced - *sample) * fade;
            }
            self.elapsed = self.elapsed.saturating_add(1);
        }
        self.cursor = end % self.dry.len();
        Ok(())
    }
}

enum State {
    Loading(Receiver<Result<Voice>>),
    Ready(Voice),
    Classic(Suppression),
}

pub struct Denoiser {
    pub engine: Engine,
    state: State,
    pub description: &'static str,
    slow: u8,
}

impl Denoiser {
    pub fn new(engine: Engine, rate: u32, channels: u16) -> Self {
        let (state, description) = if engine == Engine::Spectral {
            (State::Classic(Suppression::new(rate, channels)), "Spectral")
        } else if rate != 48000 || channels > 2 {
            (
                State::Classic(Suppression::new(rate, channels)),
                "Spectral fallback · AI needs 48 kHz mono or stereo",
            )
        } else {
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(Voice::new(engine, channels as usize));
            });
            (State::Loading(rx), "Preparing AI · unfiltered")
        };
        Self {
            engine,
            state,
            description,
            slow: 0,
        }
    }

    pub fn delay_ms(&self) -> u32 {
        match &self.state {
            State::Ready(voice) => (voice.dry.len() / voice.input.nrows() / 48) as u32,
            State::Loading(_) => 0,
            State::Classic(_) => 20,
        }
    }

    fn fallback(&mut self, channels: u16, reason: &'static str) {
        self.state = State::Classic(Suppression::new(48000, channels));
        self.description = reason;
    }

    pub fn apply(&mut self, samples: &mut [f32], channels: u16, strength: f32) {
        if let State::Loading(rx) = &self.state {
            match rx.try_recv() {
                Ok(Ok(voice)) => {
                    self.state = State::Ready(voice);
                    self.description = match self.engine {
                        Engine::DeepFilter => "DeepFilterNet3",
                        _ => "RNNoise",
                    };
                }
                Err(TryRecvError::Empty) => return,
                _ => self.fallback(channels, "AI unavailable · using spectral"),
            }
        }
        match &mut self.state {
            State::Classic(classic) => classic.apply(samples, strength),
            State::Loading(_) => (),
            State::Ready(voice) => {
                let start = Instant::now();
                if voice.apply(samples, strength).is_err() {
                    self.fallback(channels, "AI frame error · using spectral");
                    return;
                }
                // Ignore isolated scheduling spikes. Never build a backlog of AI work.
                if start.elapsed().as_micros() > 9000 {
                    self.slow += 1;
                } else {
                    self.slow = self.slow.saturating_sub(1);
                }
                if self.slow >= 5 {
                    self.fallback(channels, "CPU overloaded · using spectral");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_engines_handle_stereo_and_reduce_noise() -> Result<()> {
        for engine in [Engine::DeepFilter, Engine::Rnnoise] {
            let mut voice = Voice::new(engine, 2)?;
            let mut seed = 72u32;
            let mut input_power = 0f64;
            let mut output_power = 0f64;
            let mut times = Vec::new();
            for block in 0..150 {
                let mut audio = [0.; HOP * 2];
                for sample in &mut audio {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    *sample = (seed as i32 as f32) * 1e-11;
                    if block >= 50 {
                        input_power += (*sample as f64).powi(2);
                    }
                }
                let start = Instant::now();
                voice.apply(&mut audio, 0.75)?;
                if block >= 50 {
                    times.push(start.elapsed().as_micros());
                    for sample in audio {
                        output_power += (sample as f64).powi(2);
                    }
                }
            }
            times.sort();
            eprintln!(
                "{engine:?} stereo, 75% strength, median {} us, p95 {} us, noise change {:.2} dB",
                times[50],
                times[94],
                10.0 * (output_power / input_power).log10()
            );
            assert!(output_power < input_power * 0.6);
        }
        Ok(())
    }

    #[test]
    fn original_mix_tracks_each_engines_delay() -> Result<()> {
        for (engine, hops) in [(Engine::DeepFilter, 3), (Engine::Rnnoise, 1)] {
            let mut voice = Voice::new(engine, 1)?;
            for index in 0..12 {
                let mut block = [index as f32 / 16.; HOP];
                voice.apply(&mut block, 0.)?;
                if index >= hops + 2 {
                    assert_eq!(block, [(index - hops) as f32 / 16.; HOP]);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn unsupported_streams_keep_their_format() {
        let mut d = Denoiser::new(Engine::DeepFilter, 44100, 2);
        let mut audio = [0.1; 882];
        d.apply(&mut audio, 2, 0.6);
        assert!(d.description.contains("fallback"));
        assert_eq!(d.delay_ms(), 20);
    }

    // Optional local diagnostic. Input and outputs are mono 48 kHz little-endian f32.
    #[test]
    #[ignore = "requires local speech fixtures"]
    fn voice_fixture() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var("VOICE_FIXTURE")?);
        for name in ["clean", "noisy"] {
            let bytes = std::fs::read(root.join(format!("{name}.f32")))?;
            for engine in [Engine::DeepFilter, Engine::Rnnoise] {
                let mut voice = Voice::new(engine, 1)?;
                let mut samples: Vec<_> = bytes
                    .chunks_exact(4)
                    .map(|v| f32::from_le_bytes(v.try_into().unwrap()))
                    .collect();
                let mut times = Vec::new();
                for block in samples.chunks_exact_mut(HOP) {
                    let start = Instant::now();
                    voice.apply(block, 0.75)?;
                    times.push(start.elapsed().as_micros());
                }
                times.sort();
                eprintln!(
                    "{name} {engine:?}: p50 {} us, p95 {} us",
                    times[times.len() / 2],
                    times[times.len() * 95 / 100]
                );
                let output: Vec<u8> = samples.into_iter().flat_map(f32::to_le_bytes).collect();
                std::fs::write(root.join(format!("{name}-{engine:?}.f32")), output)?;
            }
        }
        Ok(())
    }
}
