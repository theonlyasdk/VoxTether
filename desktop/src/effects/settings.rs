use crate::{audio::Mode, voice::Engine};
use serde::{Deserialize, Serialize};

// Fixed slots guarantee bounded state and one instance of each expensive processor.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Suppression,
    Gate,
    Level,
    Equalizer,
    DeEsser,
    Compression,
    Drive,
    Delay,
    Reverb,
}

const ORDER: [Effect; 9] = [
    Effect::Suppression,
    Effect::Gate,
    Effect::Level,
    Effect::Equalizer,
    Effect::DeEsser,
    Effect::Compression,
    Effect::Drive,
    Effect::Delay,
    Effect::Reverb,
];

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    HighPass,
    LowShelf,
    Bell,
    HighShelf,
    LowPass,
    Notch,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Band {
    pub enabled: bool,
    pub shape: Shape,
    pub hz: f32,
    pub db: f32,
    pub q: f32,
}

impl Band {
    fn new(shape: Shape, hz: f32, q: f32) -> Self {
        Self {
            enabled: true,
            shape,
            hz,
            db: 0.,
            q,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub mode: Mode,
    pub bypass: bool,
    pub order: [Effect; 9],
    pub level: bool,
    pub gain_db: f32,
    pub auto_gain: bool,
    pub gate: bool,
    pub threshold_db: f32,
    pub attack_ms: f32,
    pub hold_ms: f32,
    pub release_ms: f32,
    pub suppression: bool,
    pub engine: Engine,
    pub strength: f32,
    pub equalizer: bool,
    pub bands: [Band; 6],
    pub de_esser: bool,
    pub ess_hz: f32,
    pub ess_threshold_db: f32,
    pub ess_range_db: f32,
    pub compression: bool,
    pub comp_threshold_db: f32,
    pub ratio: f32,
    pub knee_db: f32,
    pub comp_attack_ms: f32,
    pub comp_release_ms: f32,
    pub makeup_db: f32,
    pub drive: bool,
    pub drive_db: f32,
    pub drive_mix: f32,
    pub delay: bool,
    pub delay_ms: f32,
    pub feedback: f32,
    pub delay_mix: f32,
    pub reverb: bool,
    pub decay_s: f32,
    pub damping: f32,
    pub reverb_mix: f32,
    pub output_db: f32,
}

impl Default for Settings {
    fn default() -> Self {
        use Shape::*;
        Self {
            mode: Mode::Live,
            bypass: false,
            order: ORDER,
            level: true,
            gain_db: 0.,
            auto_gain: true,
            gate: false,
            threshold_db: -35.,
            attack_ms: 5.,
            hold_ms: 80.,
            release_ms: 120.,
            suppression: false,
            engine: Engine::DeepFilter,
            strength: 0.6,
            equalizer: false,
            bands: [
                Band::new(LowShelf, 65., 0.71),
                Band::new(Bell, 180., 1.),
                Band::new(Bell, 500., 1.),
                Band::new(Bell, 1500., 1.),
                Band::new(Bell, 4000., 1.),
                Band::new(HighShelf, 10500., 0.71),
            ],
            de_esser: false,
            ess_hz: 6500.,
            ess_threshold_db: -28.,
            ess_range_db: 6.,
            compression: false,
            comp_threshold_db: -18.,
            ratio: 3.,
            knee_db: 6.,
            comp_attack_ms: 10.,
            comp_release_ms: 120.,
            makeup_db: 2.,
            drive: false,
            drive_db: 6.,
            drive_mix: 0.35,
            delay: false,
            delay_ms: 160.,
            feedback: 0.25,
            delay_mix: 0.15,
            reverb: false,
            decay_s: 1.2,
            damping: 0.45,
            reverb_mix: 0.14,
            output_db: 0.,
        }
    }
}

impl Settings {
    pub fn clamp(&mut self) {
        if !ORDER.iter().all(|effect| self.order.contains(effect)) {
            self.order = ORDER;
        }
        self.gain_db = self.gain_db.clamp(-24., 24.);
        self.threshold_db = self.threshold_db.clamp(-90., 0.);
        self.attack_ms = self.attack_ms.clamp(1., 1000.);
        self.hold_ms = self.hold_ms.clamp(0., 2000.);
        self.release_ms = self.release_ms.clamp(1., 3000.);
        self.strength = self.strength.clamp(0., 1.);
        for band in &mut self.bands {
            band.hz = band.hz.clamp(20., 20000.);
            band.db = band.db.clamp(-15., 15.);
            band.q = band.q.clamp(0.2, 12.);
        }
        self.ess_hz = self.ess_hz.clamp(2000., 12000.);
        self.ess_threshold_db = self.ess_threshold_db.clamp(-60., 0.);
        self.ess_range_db = self.ess_range_db.clamp(0., 18.);
        self.comp_threshold_db = self.comp_threshold_db.clamp(-60., 0.);
        self.ratio = self.ratio.clamp(1., 20.);
        self.knee_db = self.knee_db.clamp(0., 24.);
        self.comp_attack_ms = self.comp_attack_ms.clamp(0.1, 100.);
        self.comp_release_ms = self.comp_release_ms.clamp(5., 2000.);
        self.makeup_db = self.makeup_db.clamp(-12., 18.);
        self.drive_db = self.drive_db.clamp(0., 24.);
        self.drive_mix = self.drive_mix.clamp(0., 1.);
        self.delay_ms = self.delay_ms.clamp(10., 750.);
        self.feedback = self.feedback.clamp(0., 0.85);
        self.delay_mix = self.delay_mix.clamp(0., 1.);
        self.decay_s = self.decay_s.clamp(0.2, 5.);
        self.damping = self.damping.clamp(0., 0.95);
        self.reverb_mix = self.reverb_mix.clamp(0., 1.);
        self.output_db = self.output_db.clamp(-24., 12.);
    }
}
