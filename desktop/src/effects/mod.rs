//! In-place desktop processing. The receiver constructs one processor per
//! negotiated stream format. Raw PCM remains separate from the entire rack.
mod dynamics;
mod eq;
pub mod meter;
mod settings;
mod space;

use crate::{audio::peak, protocol::Format, voice::Denoiser};
use serde::Serialize;
use settings::Effect;
pub use settings::Settings;

fn amplitude(db: f32) -> f32 {
    10f32.powf(db * 0.05)
}

#[derive(Clone, Copy, Serialize)]
pub struct Levels {
    pub gate: f32,
    pub gain: f32,
    pub compressor: f32,
    pub de_esser: f32,
    pub limiter: f32,
}

impl Default for Levels {
    fn default() -> Self {
        Self {
            gate: 1.,
            gain: 1.,
            compressor: 1.,
            de_esser: 1.,
            limiter: 1.,
        }
    }
}

#[derive(Default)]
pub struct Processor {
    suppressor: Option<Denoiser>,
    gate: Option<dynamics::Gate>,
    level: Option<dynamics::Level>,
    eq: Option<eq::Equalizer>,
    de_esser: Option<dynamics::DeEsser>,
    compressor: Option<dynamics::Compressor>,
    echo: space::Echo,
    room: space::Room,
    echo_active: bool,
    room_active: bool,
    trim: Option<f32>,
    pub levels: Levels,
}

impl Processor {
    /// Returns the peak of the exact signal sent to playout and processed takes.
    pub fn process(
        &mut self,
        samples: &mut [f32],
        format: &Format,
        s: &Settings,
        muted: bool,
    ) -> f32 {
        let channels = format.channels as usize;
        let rate = format.rate;
        let active = !s.bypass && !muted;
        let denoise = !s.bypass && s.suppression && s.strength > 0.;
        if !denoise {
            self.suppressor = None;
        }
        if !active || !s.gate {
            self.gate = None;
            self.levels.gate = 1.;
        }
        if !active || !s.level {
            self.level = None;
            self.levels.gain = 1.;
        }
        if !active || !s.equalizer {
            self.eq = None;
        }
        if !active || !s.de_esser {
            self.de_esser = None;
            self.levels.de_esser = 1.;
        }
        if !active || !s.compression {
            self.compressor = None;
            self.levels.compressor = 1.;
        }
        if self.echo_active && (!active || !s.delay) {
            self.echo.clear();
        }
        if self.room_active && (!active || !s.reverb) {
            self.room.clear();
        }
        self.echo_active = active && s.delay;
        self.room_active = active && s.reverb;
        if !active {
            self.trim = None;
            self.levels.limiter = 1.;
            if muted {
                // Never feed private audio into a filter with memory. Keep the
                // speech model warm for push-to-talk without leaking its tail.
                samples.fill(0.);
                if let Some(denoiser) = &mut self.suppressor {
                    denoiser.apply(samples, format.channels, s.strength);
                    samples.fill(0.);
                }
                return 0.;
            }
            return peak(samples);
        }

        for effect in s.order {
            match effect {
                Effect::Suppression if denoise => {
                    if self
                        .suppressor
                        .as_ref()
                        .is_none_or(|d| d.engine != s.engine)
                    {
                        self.suppressor = Some(Denoiser::new(s.engine, rate, format.channels));
                    }
                    if let Some(denoiser) = &mut self.suppressor {
                        denoiser.apply(samples, format.channels, s.strength);
                    }
                }
                Effect::Gate if s.gate => {
                    self.levels.gate = self
                        .gate
                        .get_or_insert_default()
                        .process(samples, channels, rate, s);
                }
                Effect::Level if s.level => {
                    self.levels.gain = self
                        .level
                        .get_or_insert_default()
                        .process(samples, channels, rate, s);
                }
                Effect::Equalizer if s.equalizer => {
                    self.eq
                        .get_or_insert_default()
                        .process(samples, channels, rate, &s.bands);
                }
                Effect::DeEsser if s.de_esser => {
                    self.levels.de_esser = self
                        .de_esser
                        .get_or_insert_default()
                        .process(samples, channels, rate, s);
                }
                Effect::Compression if s.compression => {
                    self.levels.compressor = self
                        .compressor
                        .get_or_insert_default()
                        .process(samples, channels, rate, s);
                }
                Effect::Drive if s.drive => dynamics::saturate(samples, s),
                Effect::Delay if s.delay => self.echo.process(samples, channels, rate, s),
                Effect::Reverb if s.reverb => self.room.process(samples, channels, rate, s),
                _ => {}
            }
        }
        dynamics::ramp(samples, channels, &mut self.trim, amplitude(s.output_db));
        let output = peak(samples);
        if output <= 1. && self.levels.limiter == 1. {
            return output;
        }
        dynamics::limit(samples, channels, rate, &mut self.levels.limiter);
        peak(samples)
    }

    pub fn added_ms(&self) -> u32 {
        self.suppressor.as_ref().map_or(0, Denoiser::delay_ms)
    }

    pub fn denoiser(&self) -> &'static str {
        self.suppressor.as_ref().map_or("", |d| d.description)
    }
}

#[cfg(test)]
mod tests;
