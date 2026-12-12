// SPDX-License-Identifier: MIT
use std::{
    collections::VecDeque,
    f32::consts::{PI, TAU},
};

#[derive(Clone, Copy, Default)]
struct Bin {
    real: f32,
    imag: f32,
}
impl Bin {
    fn power(self) -> f32 {
        self.real * self.real + self.imag * self.imag
    }
}

struct Channel {
    prior: Vec<f32>,
    overlap: Vec<f32>,
    floor: Vec<f32>,
    gain: Vec<f32>,
}

pub struct Suppression {
    hop: usize,
    window: Vec<f32>,
    twiddles: Vec<Bin>,
    channels: Vec<Channel>,
    spectrum: Vec<Bin>,
    pending: Vec<f32>,
    ready: VecDeque<f32>,
}

impl Suppression {
    pub fn new(rate: u32, channels: u16) -> Self {
        let hop = (rate / 100) as usize;
        let size = (hop * 2).next_power_of_two();
        let bins = size / 2 + 1;
        let window = (0..hop * 2)
            .map(|index| (PI * (index as f32 + 0.5) / (2 * hop) as f32).sin())
            .collect();
        let twiddles = (0..size / 2)
            .map(|index| {
                let (imag, real) = (-TAU * index as f32 / size as f32).sin_cos();
                Bin { real, imag }
            })
            .collect();
        Self {
            hop,
            window,
            twiddles,
            channels: (0..channels)
                .map(|_| Channel {
                    prior: vec![0.0; hop],
                    overlap: vec![0.0; hop],
                    floor: vec![0.0; bins],
                    gain: vec![1.0; bins],
                })
                .collect(),
            spectrum: vec![Bin::default(); size],
            pending: Vec::with_capacity(hop * channels as usize),
            ready: VecDeque::with_capacity(hop * channels as usize),
        }
    }

    pub fn apply(&mut self, samples: &mut [f32], strength: f32) {
        let channels = self.channels.len();
        for sample in samples {
            self.pending.push(*sample);
            *sample = self.ready.pop_front().unwrap_or(0.0);
            if self.pending.len() == self.hop * channels {
                self.reduce(strength);
            }
        }
    }

    fn reduce(&mut self, strength: f32) {
        let channels = self.channels.len();
        let bins = self.spectrum.len() / 2 + 1;
        self.ready.resize(self.hop * channels, 0.0);
        for (index, channel) in self.channels.iter_mut().enumerate() {
            self.spectrum.fill(Bin::default());
            for frame in 0..self.hop {
                let sample = self.pending[frame * channels + index];
                self.spectrum[frame].real = channel.prior[frame] * self.window[frame];
                self.spectrum[frame + self.hop].real = sample * self.window[frame + self.hop];
                channel.prior[frame] = sample;
            }
            fft(&mut self.spectrum, &self.twiddles, false);
            for bin in 0..bins {
                let power = self.spectrum[bin].power();
                let estimate = &mut channel.floor[bin];
                // Follow the quiet periods quickly and let the floor rise slowly through speech.
                let coefficient = if power < *estimate { 0.27 } else { 0.018 };
                *estimate += (power - *estimate) * coefficient;
                let ratio = (*estimate / power.max(1.0e-14)).min(1.0);
                let target = (1.0 - strength * 2.0 * ratio)
                    .max((1.0 - strength * 0.9).powi(2))
                    .sqrt();
                channel.gain[bin] += (target - channel.gain[bin]) * 0.42;
            }
            let size = self.spectrum.len();
            for (bin, sample) in self.spectrum.iter_mut().enumerate() {
                let bin = bin.min(size - bin);
                let center = channel.gain[bin];
                let left = channel.gain[bin.saturating_sub(1)];
                let right = channel.gain[(bin + 1).min(bins - 1)];
                let gain = center * 0.74 + (left + right) * 0.13;
                sample.real *= gain;
                sample.imag *= gain;
            }
            fft(&mut self.spectrum, &self.twiddles, true);
            for frame in 0..self.hop {
                self.ready[frame * channels + index] =
                    channel.overlap[frame] + self.spectrum[frame].real * self.window[frame];
                channel.overlap[frame] =
                    self.spectrum[frame + self.hop].real * self.window[frame + self.hop];
            }
        }
        self.pending.clear();
    }
}

fn fft(values: &mut [Bin], roots: &[Bin], inverse: bool) {
    let size = values.len();
    let bits = size.trailing_zeros();
    for index in 0..size {
        let reverse = index.reverse_bits() >> (usize::BITS - bits);
        if index < reverse {
            values.swap(index, reverse);
        }
    }
    let mut width = 2;
    while width <= size {
        let half = width / 2;
        let stride = size / width;
        for block in values.chunks_exact_mut(width) {
            for offset in 0..half {
                let root = roots[offset * stride];
                let imaginary = if inverse { -root.imag } else { root.imag };
                let left = block[offset];
                let right = block[offset + half];
                let real = right.real * root.real - right.imag * imaginary;
                let imag = right.real * imaginary + right.imag * root.real;
                block[offset] = Bin {
                    real: left.real + real,
                    imag: left.imag + imag,
                };
                block[offset + half] = Bin {
                    real: left.real - real,
                    imag: left.imag - imag,
                };
            }
        }
        width *= 2;
    }
    if inverse {
        let rate = 1.0 / size as f32;
        for sample in values {
            sample.real *= rate;
            sample.imag *= rate;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overlap_add_is_transparent_at_zero_and_reduces_steady_noise() {
        let rate = 16000;
        let samples: Vec<f32> = (0..rate * 2)
            .map(|index| (TAU * 400.0 * index as f32 / rate as f32).sin() * 0.08)
            .collect();
        let mut zero = samples.clone();
        Suppression::new(rate, 1).apply(&mut zero, 0.0);
        let delay = (rate / 50) as usize;
        assert!(
            zero[delay..]
                .iter()
                .zip(&samples)
                .all(|(out, input)| (out - input).abs() < 0.00001)
        );
        let mut reduced = samples.clone();
        Suppression::new(rate, 1).apply(&mut reduced, 1.0);
        let power = |samples: &[f32]| samples.iter().map(|sample| sample * sample).sum::<f32>();
        assert!(power(&reduced[rate as usize..]) < power(&samples[rate as usize..]) * 0.4);
    }
}
