use super::Levels;
use realfft::{RealFftPlanner, RealToComplex, num_complex::Complex32};
use serde::Serialize;
use std::sync::{Arc, Mutex};

const SIZE: usize = 2048;
const BINS: usize = 128;

#[derive(Serialize, Default)]
pub struct Reading {
    input: f32,
    output: f32,
    levels: Levels,
    spectrum: Vec<f32>,
}

#[derive(Default)]
struct Capture {
    reading: Reading,
    ring: Vec<f32>,
    cursor: usize,
    remaining: usize,
    rate: f32,
}

#[derive(Default)]
pub struct Meter {
    capture: Mutex<Capture>,
    analyzer: Mutex<Option<Analyzer>>,
}

impl Meter {
    pub fn reset(&self) {
        *self.capture.lock().unwrap() = Capture::default();
    }

    pub fn push(
        &self,
        input: f32,
        output: f32,
        levels: Levels,
        samples: &[f32],
        channels: usize,
        rate: u32,
    ) {
        // Never make the audio task wait on a visual update.
        let Ok(mut capture) = self.capture.try_lock() else {
            return;
        };
        let c = &mut *capture;
        c.reading.input = c.reading.input.max(input);
        c.reading.output = c.reading.output.max(output);
        c.reading.levels = levels;
        if c.remaining == 0 {
            return;
        }
        // Analyze only while visible. Average adjacent frames at high rates
        // so that the bass resolution stays similar across capture formats.
        let stride = (rate as usize / 44100).max(1);
        c.rate = rate as f32 / stride as f32;
        let width = channels * stride;
        for group in samples.chunks_exact(width) {
            c.ring[c.cursor] = group.iter().sum::<f32>() / width as f32;
            c.cursor = (c.cursor + 1) % SIZE;
        }
        c.remaining = c.remaining.saturating_sub(1);
    }

    pub fn read(&self, spectrum: bool) -> Reading {
        let mut capture = self.capture.lock().unwrap();
        let c = &mut *capture;
        let mut reading = std::mem::take(&mut c.reading);
        if !spectrum {
            c.remaining = 0;
            return reading;
        }
        if c.remaining == 0 {
            c.ring.resize(SIZE, 0.);
            c.ring.fill(0.);
        }
        c.remaining = 20;
        let mut window = [0.; SIZE];
        let (past, recent) = c.ring.split_at(c.cursor);
        window[..recent.len()].copy_from_slice(recent);
        window[recent.len()..].copy_from_slice(past);
        let rate = c.rate;
        drop(capture);
        if rate > 0. {
            let mut analyzer = self.analyzer.lock().unwrap();
            reading.spectrum = analyzer
                .get_or_insert_with(Analyzer::new)
                .spectrum(&mut window, rate);
        }
        reading
    }
}

struct Analyzer {
    fft: Arc<dyn RealToComplex<f32>>,
    scratch: Vec<Complex32>,
    bins: Vec<Complex32>,
    window: Vec<f32>,
}

impl Analyzer {
    fn new() -> Self {
        let fft = RealFftPlanner::new().plan_fft_forward(SIZE);
        let window = (0..SIZE)
            .map(|i| {
                (std::f32::consts::PI * i as f32 / SIZE as f32)
                    .sin()
                    .powi(2)
            })
            .collect();
        Self {
            scratch: fft.make_scratch_vec(),
            bins: fft.make_output_vec(),
            window,
            fft,
        }
    }

    fn spectrum(&mut self, input: &mut [f32], rate: f32) -> Vec<f32> {
        for (x, w) in input.iter_mut().zip(&self.window) {
            *x *= *w;
        }
        self.fft
            .process_with_scratch(input, &mut self.bins, &mut self.scratch)
            .unwrap();
        // Logarithmic bins from 20 Hz to 20 kHz. Calibrate the Hann window so
        // a bin-centred full-scale sine reads 0 dBFS.
        let scale = (4. / SIZE as f32).powi(2);
        let mut start = 1;
        (0..BINS)
            .map(|i| {
                let hz = 20. * 1000f32.powf((i + 1) as f32 / BINS as f32);
                let end = ((hz * SIZE as f32 / rate).round() as usize).clamp(1, self.bins.len());
                let power = self.bins[start..end.max(start + 1).min(self.bins.len())]
                    .iter()
                    .map(|x| x.norm_sqr())
                    .fold(0., f32::max);
                start = end;
                10. * (power * scale).max(1e-9).log10()
            })
            .collect()
    }
}
