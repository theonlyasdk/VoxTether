use super::settings::{Band, Shape};
use std::f64::consts::TAU;

// Normalized digital biquads. Double precision matters for low cuts at high
// capture rates. Keeping coefficients and state in f64 also avoids f32 denormals.
#[derive(Clone, Copy)]
struct Coefficients {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

impl Coefficients {
    fn new(band: Band, rate: u32) -> Option<Self> {
        use Shape::*;
        if !band.enabled || (band.db == 0. && matches!(band.shape, Bell | LowShelf | HighShelf)) {
            return None;
        }
        let w = TAU * (band.hz as f64 / rate as f64).min(0.475);
        let (sin, c) = w.sin_cos();
        let alpha = sin / (2. * band.q as f64);
        let a = 10f64.powf(band.db as f64 / 40.);
        let (b0, b1, b2, a0, a1, a2) = match band.shape {
            Bell => (
                1. + alpha * a,
                -2. * c,
                1. - alpha * a,
                1. + alpha / a,
                -2. * c,
                1. - alpha / a,
            ),
            Notch => (1., -2. * c, 1., 1. + alpha, -2. * c, 1. - alpha),
            HighPass | LowPass => {
                let sign = if band.shape == HighPass { -1. } else { 1. };
                let b = (1. - sign * c) * 0.5;
                (b, sign * 2. * b, b, 1. + alpha, -2. * c, 1. - alpha)
            }
            LowShelf | HighShelf => {
                let sign = if band.shape == LowShelf { 1. } else { -1. };
                let p = a + 1.;
                let m = (a - 1.) * sign;
                let d = 2. * a.sqrt() * alpha;
                (
                    a * (p - m * c + d),
                    2. * a * (m - p * c),
                    a * (p - m * c - d),
                    p + m * c + d,
                    -2. * (m + p * c),
                    p + m * c - d,
                )
            }
        };
        Some(Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        })
    }
}

#[derive(Default, Clone, Copy)]
struct Filter {
    coeff: Option<Coefficients>,
    state: [[f64; 2]; 8],
}

impl Filter {
    #[inline]
    fn tick(&mut self, channel: usize, input: f32) -> f32 {
        let Some(c) = self.coeff else { return input };
        let s = &mut self.state[channel];
        let x = input as f64;
        let y = c.b0 * x + s[0];
        s[0] = c.b1 * x - c.a1 * y + s[1];
        s[1] = c.b2 * x - c.a2 * y;
        y as f32
    }

    fn flush_silence(&mut self) {
        for state in &mut self.state {
            if state[0].abs() + state[1].abs() < 1e-25 {
                *state = [0.; 2];
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Equalizer {
    settings: Option<[Band; 6]>,
    filters: [Filter; 6],
    previous: [Filter; 6],
    remaining: [usize; 6],
}

impl Equalizer {
    pub fn process(&mut self, samples: &mut [f32], channels: usize, rate: u32, bands: &[Band; 6]) {
        // Crossfade individual edits, including shape changes and bypass.
        // Interpolating a high-Q biquad's poles directly can create large spikes.
        let fade = (rate / 250) as usize;
        for (i, band) in bands.iter().enumerate() {
            if self.settings.is_none_or(|old| old[i] != *band) {
                self.previous[i] = self.filters[i];
                self.filters[i] = Filter {
                    coeff: Coefficients::new(*band, rate),
                    ..Filter::default()
                };
                self.remaining[i] = if self.settings.is_some() { fade } else { 0 };
            }
        }
        let Self {
            filters,
            previous,
            remaining,
            ..
        } = self;
        // One pass over the samples keeps the audio buffer in cache for all bands.
        for frame in samples.chunks_exact_mut(channels) {
            for (i, filter) in filters.iter_mut().enumerate() {
                if remaining[i] != 0 {
                    let mix = 1. - remaining[i] as f32 / fade as f32;
                    let old_filter = &mut previous[i];
                    for (ch, sample) in frame.iter_mut().enumerate() {
                        let old = old_filter.tick(ch, *sample);
                        *sample = old + mix * (filter.tick(ch, *sample) - old);
                    }
                    remaining[i] -= 1;
                } else if filter.coeff.is_some() {
                    for (ch, sample) in frame.iter_mut().enumerate() {
                        *sample = filter.tick(ch, *sample);
                    }
                }
            }
        }
        for filter in filters.iter_mut() {
            if filter.coeff.is_some() {
                filter.flush_silence();
            }
        }
        self.settings = Some(*bands);
    }
}
