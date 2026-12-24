use super::{Settings, amplitude};
use crate::audio::peak;

fn step(rate: u32, ms: f32) -> f32 {
    -(-1000. / (rate as f32 * ms)).exp_m1()
}

#[derive(Default)]
pub(super) struct Gate {
    envelope: f32,
    hold: usize,
}

impl Gate {
    pub fn process(
        &mut self,
        samples: &mut [f32],
        channels: usize,
        rate: u32,
        s: &Settings,
    ) -> f32 {
        let threshold = amplitude(s.threshold_db);
        let attack = step(rate, s.attack_ms);
        let release = step(rate, s.release_ms);
        let hold = (rate as f32 * s.hold_ms / 1000.) as usize;
        for frame in samples.chunks_exact_mut(channels) {
            let open = peak(frame) >= threshold;
            if open {
                self.hold = hold;
            }
            if open || self.hold > 0 {
                self.hold = self.hold.saturating_sub(1);
                self.envelope += (1. - self.envelope) * attack;
            } else {
                self.envelope *= 1. - release;
                if self.envelope < 1e-12 {
                    self.envelope = 0.;
                }
            }
            for sample in frame {
                *sample *= self.envelope;
            }
        }
        self.envelope
    }
}

#[derive(Default)]
pub(super) struct Level {
    gain: Option<f32>,
}

impl Level {
    pub fn process(
        &mut self,
        samples: &mut [f32],
        channels: usize,
        rate: u32,
        s: &Settings,
    ) -> f32 {
        if !s.auto_gain {
            return ramp(samples, channels, &mut self.gain, amplitude(s.gain_db));
        }
        let attack = step(rate, 2.);
        let release = step(rate, 450.);
        let gain = self.gain.get_or_insert(1.);
        for frame in samples.chunks_exact_mut(channels) {
            let input = peak(frame);
            if input > 0.004 {
                let desired = (0.78 / input).clamp(0.1, 32.);
                let coeff = if desired < *gain { attack } else { release };
                *gain += (desired - *gain) * coeff;
                if input * *gain > 0.98 {
                    *gain = 0.98 / input;
                }
            }
            for x in frame {
                *x = (*x * *gain).clamp(-0.98, 0.98);
            }
        }
        *gain
    }
}

pub(super) fn ramp(
    samples: &mut [f32],
    channels: usize,
    prev: &mut Option<f32>,
    target: f32,
) -> f32 {
    let start = prev.replace(target).unwrap_or(target);
    if start == target {
        if target != 1. {
            for x in samples {
                *x *= target;
            }
        }
    } else {
        let step = (target - start) / (samples.len() / channels) as f32;
        for (i, frame) in samples.chunks_exact_mut(channels).enumerate() {
            let gain = start + step * (i + 1) as f32;
            for x in frame {
                *x *= gain;
            }
        }
    }
    target
}

pub(super) struct Compressor {
    env: f32,
    gain: f32,
}

impl Default for Compressor {
    fn default() -> Self {
        Self { env: 0., gain: 1. }
    }
}

impl Compressor {
    pub fn process(
        &mut self,
        samples: &mut [f32],
        channels: usize,
        rate: u32,
        s: &Settings,
    ) -> f32 {
        let attack = step(rate, s.comp_attack_ms);
        let release = step(rate, s.comp_release_ms);
        let half = 0.5 * s.knee_db;
        let lo = amplitude(s.comp_threshold_db - half);
        let hi = amplitude(s.comp_threshold_db + half);
        let threshold = amplitude(s.comp_threshold_db);
        let makeup = amplitude(s.makeup_db);
        let slope = s.ratio.recip() - 1.;
        for frame in samples.chunks_exact_mut(channels) {
            let input = peak(frame);
            self.env += (input - self.env) * if input > self.env { attack } else { release };
            let reduction = if self.env <= lo {
                1.
            } else if self.env >= hi {
                (self.env / threshold).powf(slope)
            } else {
                let x = 20. * self.env.log10() - s.comp_threshold_db + half;
                amplitude(slope * x * x / (2. * s.knee_db))
            };
            let desired = makeup * reduction;
            self.gain += (desired - self.gain) * if desired < self.gain { attack } else { release };
            if input * self.gain > 0.95 {
                self.gain = 0.95 / input;
            }
            for x in frame {
                *x *= self.gain;
            }
        }
        if self.env < 1e-12 {
            self.env = 0.;
        }
        (self.gain / makeup).min(1.)
    }
}

#[derive(Default)]
pub(super) struct DeEsser {
    state: [[f32; 2]; 8],
    attenuation: f32,
}

impl DeEsser {
    pub fn process(
        &mut self,
        samples: &mut [f32],
        channels: usize,
        rate: u32,
        s: &Settings,
    ) -> f32 {
        // A unity-peak state-variable bandpass isolates sibilance. Subtract only
        // the hot part of this band, with a single detector across all channels.
        let g = (std::f32::consts::PI * (s.ess_hz / rate as f32).min(0.475)).tan();
        let a = 1. / (1. + g * (g + 1.));
        let threshold = amplitude(s.ess_threshold_db);
        let limit = 1. - amplitude(-s.ess_range_db);
        let attack = step(rate, 0.4);
        let release = step(rate, 55.);
        let mut band = [0.; 8];
        for frame in samples.chunks_exact_mut(channels) {
            let mut level = 0f32;
            for (ch, x) in frame.iter().enumerate() {
                let [bp, lp] = &mut self.state[ch];
                let v = a * (*bp + g * (*x - *lp));
                *bp = 2. * v - *bp;
                *lp += 2. * g * v;
                band[ch] = v;
                level = level.max(v.abs());
            }
            let target = if level > threshold {
                (1. - threshold / level).min(limit)
            } else {
                0.
            };
            self.attenuation += (target - self.attenuation)
                * if target > self.attenuation {
                    attack
                } else {
                    release
                };
            for (ch, x) in frame.iter_mut().enumerate() {
                *x -= self.attenuation * band[ch];
            }
        }
        for state in &mut self.state[..channels] {
            if state[0].abs() + state[1].abs() < 1e-18 {
                *state = [0.; 2];
            }
        }
        if self.attenuation < 1e-12 {
            self.attenuation = 0.;
        }
        1. - self.attenuation
    }
}

pub(super) fn saturate(samples: &mut [f32], s: &Settings) {
    let gain = amplitude(s.drive_db);
    for x in samples {
        let hot = (*x * gain).clamp(-3., 3.);
        let square = hot * hot;
        let soft = hot * (27. + square) / (27. + 9. * square);
        *x += s.drive_mix * (soft - *x);
    }
}

// A linked sample-peak ceiling needs no lookahead. Never change the stereo
// balance by clipping individual channels after a boost or a time effect.
pub(super) fn limit(samples: &mut [f32], channels: usize, rate: u32, gain: &mut f32) {
    let release = step(rate, 60.);
    for frame in samples.chunks_exact_mut(channels) {
        let p = peak(frame);
        if p * *gain > 1. {
            *gain = p.recip();
        } else if *gain < 1. {
            *gain += (1. - *gain) * release;
            if *gain > 0.9999 {
                *gain = 1.;
            }
        }
        for x in frame {
            *x = (*x * *gain).clamp(-1., 1.);
        }
    }
}
