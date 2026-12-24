use super::{settings::Shape, *};
use crate::{audio::Mode, protocol::Sample};
use std::{f32::consts::TAU, time::Instant};

fn format(rate: u32, channels: u16) -> Format {
    Format {
        rate,
        channels,
        sample: Sample::F32,
        source: String::new(),
        raw: true,
        route: String::new(),
        profile: String::new(),
        mono_playout: false,
        device_rate: None,
        device_channels: None,
        device_encoding: None,
        effects: String::new(),
    }
}

fn sine(rate: u32, hz: f32, count: usize) -> Vec<f32> {
    (0..count)
        .map(|i| (TAU * hz * i as f32 / rate as f32).sin() * 0.1)
        .collect()
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
}

#[test]
fn preferences_upgrade_and_round_trip() {
    let mut s: Settings = serde_json::from_str(
        r#"{"mode":"push_to_talk","compression":true,"gain_db":-5,"gate":true}"#,
    )
    .unwrap();
    let defaults = Settings::default();
    assert_eq!(s.mode, Mode::PushToTalk);
    assert!(s.compression && s.gate && !s.equalizer && !s.reverb);
    assert_eq!(s.gain_db, -5.);
    assert_eq!(s.comp_threshold_db, -18.);
    s.order.reverse();
    s.equalizer = true;
    s.bands[1].db = 4.2;
    assert_eq!(
        serde_json::from_str::<Settings>(&serde_json::to_string(&s).unwrap()).unwrap(),
        s
    );
    s.order[0] = s.order[1];
    s.feedback = 2.;
    s.bands[1].q = 0.;
    s.clamp();
    assert_eq!(s.order, defaults.order);
    assert_eq!(s.feedback, 0.85);
    assert_eq!(s.bands[1].q, 0.2);
    if let Some(dir) = std::env::var_os("VOXTETHER_FIXTURES") {
        std::fs::write(
            std::path::PathBuf::from(dir).join("audio-defaults.json"),
            serde_json::to_vec(&defaults).unwrap(),
        )
        .unwrap();
    }
}

#[test]
fn equalizer_matches_center_gain_shelves_cuts_and_notch() {
    let fmt = format(48000, 1);
    for (shape, hz, gain, expected) in [
        (Shape::Bell, 1000., 6., 6.),
        (Shape::Bell, 1000., -12., -12.),
        (Shape::LowShelf, 50., 6., 6.),
        (Shape::HighShelf, 12000., -6., -6.),
        (Shape::HighPass, 1000., 0., -3.01),
        (Shape::LowPass, 1000., 0., -3.01),
        (Shape::HighPass, 250., 0., -24.14),
        (Shape::LowPass, 4000., 0., -24.50),
        (Shape::Notch, 1000., 0., -80.),
    ] {
        let mut s = Settings {
            auto_gain: false,
            equalizer: true,
            ..Settings::default()
        };
        let b = &mut s.bands[2];
        b.shape = shape;
        b.hz = 1000.;
        b.db = gain;
        b.q = std::f32::consts::FRAC_1_SQRT_2;
        let mut x = sine(fmt.rate, hz, 9600);
        let reference = rms(&x[4800..]);
        Processor::default().process(&mut x, &fmt, &s, false);
        let measured = 20. * (rms(&x[4800..]) / reference).log10();
        if shape == Shape::Notch {
            assert!(measured < -75., "{measured}");
        } else {
            assert!(
                (measured - expected).abs() < 0.12,
                "{shape:?} {hz}: {measured}"
            );
        }
    }
}

#[test]
fn audible_order_changes_and_dry_bypass() {
    let fmt = format(48000, 2);
    let mut s = Settings {
        auto_gain: false,
        gain_db: 12.,
        drive: true,
        drive_mix: 1.,
        drive_db: 18.,
        ..Settings::default()
    };
    let mut a = [0.04; 960];
    let mut b = a;
    Processor::default().process(&mut a, &fmt, &s, false);
    s.order.swap(2, 6);
    Processor::default().process(&mut b, &fmt, &s, false);
    assert!((a[0] - b[0]).abs() > 0.05);
    s.bypass = true;
    s.output_db = -18.;
    let original = sine(48000, 330., 960);
    let mut dry = original.clone();
    let mut p = Processor::default();
    p.process(&mut dry, &fmt, &s, false);
    assert_eq!(dry, original);
    assert_eq!(p.process(&mut dry, &fmt, &s, true), 0.);
    assert_eq!(dry, vec![0.; 960]);
}

#[test]
fn delay_is_sample_accurate_and_tails_never_survive_mute_or_bypass() {
    let fmt = format(48000, 2);
    let mut s = Settings {
        level: false,
        delay: true,
        delay_ms: 25.,
        feedback: 0.5,
        delay_mix: 0.5,
        ..Settings::default()
    };
    let mut x = vec![0.; 3 * 960];
    x[0] = 0.8;
    let mut p = Processor::default();
    for frame in x.chunks_exact_mut(960) {
        p.process(frame, &fmt, &s, false);
    }
    assert_eq!(x[0], 0.4);
    assert_eq!(x[2400], 0.4);
    assert_eq!(x.iter().filter(|v| **v != 0.).count(), 2);
    s.reverb = true;
    for bypass in [false, true] {
        p.process(&mut [0.2; 960], &fmt, &s, false);
        s.bypass = bypass;
        let mut private = [0.5; 960];
        p.process(&mut private, &fmt, &s, !bypass);
        if !bypass {
            assert_eq!(private, [0.; 960]);
        }
        s.bypass = false;
        for _ in 0..12 {
            let mut silence = [0.; 960];
            p.process(&mut silence, &fmt, &s, false);
            assert_eq!(silence, [0.; 960]);
        }
    }
}

#[test]
fn de_esser_targets_sibilance_and_linked_compressor_respects_ratio() {
    let fmt = format(48000, 1);
    let mut s = Settings {
        level: false,
        de_esser: true,
        ess_threshold_db: -45.,
        ess_range_db: 12.,
        ..Settings::default()
    };
    let mut low = sine(48000, 200., 4800);
    let mut high = sine(48000, s.ess_hz, 4800);
    Processor::default().process(&mut low, &fmt, &s, false);
    Processor::default().process(&mut high, &fmt, &s, false);
    assert!(rms(&low[2400..]) > 0.069);
    assert!(rms(&high[2400..]) < 0.03);
    s.de_esser = false;
    s.compression = true;
    s.ratio = 4.;
    s.knee_db = 0.;
    s.makeup_db = 0.;
    s.comp_threshold_db = -24.;
    let mut x = [amplitude(-8.), amplitude(-8.) * 0.5].repeat(48000);
    Processor::default().process(&mut x, &format(48000, 2), &s, false);
    assert!((x[95998] - amplitude(-20.)).abs() < 0.001);
    assert_eq!(x[95998] * 0.5, x[95999]);
}

fn full_rack() -> Settings {
    let mut s = Settings {
        gate: true,
        equalizer: true,
        de_esser: true,
        compression: true,
        drive: true,
        delay: true,
        reverb: true,
        ..Settings::default()
    };
    for (b, db) in s.bands.iter_mut().zip([2., -1., 3., -2., 1., 2.]) {
        b.db = db;
    }
    s
}

#[test]
fn rack_stays_finite_at_extreme_formats_and_during_edits() {
    for (rate, channels) in [(8000, 1), (44100, 2), (96000, 4), (384000, 8)] {
        let mut p = Processor::default();
        let mut s = full_rack();
        s.output_db = 12.;
        s.feedback = 0.85;
        let fmt = format(rate, channels);
        let mut x = vec![0.; (rate / 100) as usize * channels as usize];
        for i in 0..16 {
            for (n, b) in s.bands.iter_mut().enumerate() {
                b.q = if i % 2 == 0 { 12. } else { 0.2 };
                b.hz = if (n + i) % 2 == 0 { 20. } else { 20000. };
                b.db = 15.;
            }
            x.fill(0.);
            x[0] = 0.85;
            p.process(&mut x, &fmt, &s, false);
            assert!(x.iter().all(|v| v.is_finite() && v.abs() <= 1.));
            for frame in x.chunks_exact(channels as usize) {
                assert!(frame[1..].iter().all(|v| *v == 0.), "channel bleed");
            }
        }
    }
}

#[test]
fn benchmark_rack() {
    let fmt = format(48000, 2);
    let source = sine(48000, 470., 960);
    for (name, s) in [
        ("Default", Settings::default()),
        (
            "Six bands",
            Settings {
                equalizer: true,
                bands: full_rack().bands,
                ..Settings::default()
            },
        ),
        ("All except denoiser", full_rack()),
    ] {
        let mut p = Processor::default();
        let mut samples = source.clone();
        let mut times = Vec::with_capacity(500);
        for i in 0..550 {
            samples.copy_from_slice(&source);
            let start = Instant::now();
            let peak = p.process(std::hint::black_box(&mut samples), &fmt, &s, false);
            let elapsed = start.elapsed().as_nanos();
            assert!(peak > 0. && peak <= 1.);
            if i >= 50 {
                times.push(elapsed);
            }
        }
        times.sort_unstable();
        eprintln!(
            "{name}, 48 kHz stereo, 10 ms block: p50 {:.2} us, p95 {:.2} us",
            times[250] as f64 / 1000.,
            times[475] as f64 / 1000.
        );
    }
}
