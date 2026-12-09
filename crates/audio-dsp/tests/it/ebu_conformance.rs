//! EBU Tech 3341 v4.0 (Table 1) and EBU Tech 3342 v4 (Table 1) minimum-requirement signals,
//! synthesised here from the tables' formulas (provenance: `docs/audio-master-sources.md`).
//!
//! Covered: Tech 3341 cases 1–6 and 9–23, Tech 3342 cases 1–4. Not covered: Tech 3341 cases 7–8
//! and Tech 3342 cases 5–6, which are authentic programme recordings published only as EBU
//! files, not formulas.
//!
//! Tolerances are the documents' own: ±0.1 LU for momentary, short-term and integrated loudness,
//! +0.2/−0.4 dB for true peak, ±1 LU for loudness range. Loudness cases run at 44.1, 48 and
//! 96 kHz; the documents' files are 48 kHz.

use filmcraft_audio_dsp::loudness::LoudnessMeter;
use std::f64::consts::PI;

const TOL: f64 = 0.1;
const RATES: [f64; 3] = [44_100.0, 48_000.0, 96_000.0];

fn amp(dbfs: f64) -> f64 {
    10f64.powf(dbfs / 20.0)
}

/// A 1 kHz tone made of `(seconds, dBFS)` segments, continuous in phase; `None` is silence.
fn tones(sr: f64, segs: &[(f64, Option<f64>)]) -> Vec<f32> {
    let mut out = Vec::new();
    let mut t_samples = 0.0f64;
    for &(secs, level) in segs {
        let start = t_samples.round() as usize;
        t_samples += secs * sr;
        let end = t_samples.round() as usize;
        for n in start..end {
            let v = match level {
                Some(db) => amp(db) * (2.0 * PI * 1000.0 * n as f64 / sr).sin(),
                None => 0.0,
            };
            out.push(v as f32);
        }
    }
    out
}

fn on(secs: f64, db: f64) -> (f64, Option<f64>) {
    (secs, Some(db))
}
fn off(secs: f64) -> (f64, Option<f64>) {
    (secs, None)
}

/// Readings taken after every `hop` seconds of input: (time s, momentary, short-term).
struct Run {
    meter: LoudnessMeter,
    readings: Vec<(f64, f64, f64)>,
}

fn run(chans: &[&[f32]], sr: f64, hop: f64) -> Run {
    let mut meter = LoudnessMeter::new(sr, chans.len());
    let n = chans[0].len();
    let step = ((hop * sr).round() as usize).max(1);
    let mut readings = Vec::new();
    let mut pos = 0;
    while pos < n {
        let end = (pos + step).min(n);
        let s: Vec<&[f32]> = chans.iter().map(|c| &c[pos..end]).collect();
        meter.process(&s);
        readings.push((end as f64 / sr, meter.momentary(), meter.short_term()));
        pos = end;
    }
    Run { meter, readings }
}

fn stereo(x: &[f32], sr: f64) -> Run {
    run(&[x, x], sr, 0.1)
}

fn near(got: f64, want: f64, what: &str) {
    assert!((got - want).abs() <= TOL, "{what}: {got:.3} LUFS, expected {want:.1} ±{TOL}");
}

#[test]
fn tech3341_cases_1_2_steady_tone() {
    for sr in RATES {
        for level in [-23.0, -33.0] {
            let r = stereo(&tones(sr, &[on(20.0, level)]), sr);
            let m = &r.meter;
            let what = format!("case {} at {sr} Hz", if level == -23.0 { 1 } else { 2 });
            near(m.momentary(), level, &format!("{what} M"));
            near(m.short_term(), level, &format!("{what} S"));
            near(m.integrated(), level, &format!("{what} I"));
        }
    }
}

#[test]
fn tech3341_cases_3_4_5_gating() {
    for sr in RATES {
        let cases: [(u8, Vec<(f64, Option<f64>)>); 3] = [
            (3, vec![on(10.0, -36.0), on(60.0, -23.0), on(10.0, -36.0)]),
            (4, vec![on(10.0, -72.0), on(10.0, -36.0), on(60.0, -23.0), on(10.0, -36.0), on(10.0, -72.0)]),
            (5, vec![on(20.0, -26.0), on(20.1, -20.0), on(20.0, -26.0)]),
        ];
        for (case, segs) in cases {
            let r = stereo(&tones(sr, &segs), sr);
            near(r.meter.integrated(), -23.0, &format!("case {case} at {sr} Hz I"));
        }
    }
}

#[test]
fn tech3341_case_6_five_channel() {
    for sr in RATES {
        // L R C Ls Rs (the meter's 5-channel order).
        let ch: Vec<Vec<f32>> = [-28.0, -28.0, -24.0, -30.0, -30.0].iter().map(|&db| tones(sr, &[on(20.0, db)])).collect();
        let refs: Vec<&[f32]> = ch.iter().map(|c| c.as_slice()).collect();
        let r = run(&refs, sr, 0.1);
        near(r.meter.integrated(), -23.0, &format!("case 6 at {sr} Hz I"));
    }
}

#[test]
fn tech3341_case_9_short_term_constant_after_3s() {
    for sr in RATES {
        let segs: Vec<_> = (0..5).flat_map(|_| [on(1.34, -20.0), on(1.66, -30.0)]).collect();
        let x = tones(sr, &segs);
        let r = run(&[&x, &x], sr, 0.01);
        let late: Vec<_> = r.readings.iter().filter(|(t, _, _)| *t >= 3.0 - 1e-9).collect();
        assert!(!late.is_empty());
        for (t, _, s) in late {
            near(*s, -23.0, &format!("case 9 at {sr} Hz, S at {t:.2} s"));
        }
    }
}

#[test]
fn tech3341_case_12_momentary_constant_after_1s() {
    for sr in RATES {
        let segs: Vec<_> = (0..25).flat_map(|_| [on(0.18, -20.0), on(0.22, -30.0)]).collect();
        let x = tones(sr, &segs);
        let r = run(&[&x, &x], sr, 0.01);
        let late: Vec<_> = r.readings.iter().filter(|(t, _, _)| *t >= 1.0 - 1e-9).collect();
        assert!(!late.is_empty());
        for (t, m, _) in late {
            near(*m, -23.0, &format!("case 12 at {sr} Hz, M at {t:.2} s"));
        }
    }
}

#[test]
fn tech3341_cases_10_13_max_of_offset_bursts() {
    for sr in RATES {
        for i in 1..=20 {
            let i = i as f64;
            // Case 10: i·0.15 s silence, 3 s at −23 dBFS, 1 s silence; max S = −23.
            let x = tones(sr, &[off(i * 0.15), on(3.0, -23.0), off(1.0)]);
            near(stereo(&x, sr).meter.max_short_term(), -23.0, &format!("case 10 i={i} at {sr} Hz max S"));
            // Case 13: i·20 ms silence, 400 ms at −23 dBFS, 1 s silence; max M = −23.
            let x = tones(sr, &[off(i * 0.02), on(0.4, -23.0), off(1.0)]);
            near(stereo(&x, sr).meter.max_momentary(), -23.0, &format!("case 13 i={i} at {sr} Hz max M"));
        }
    }
}

/// Cases 11 and 14: one programme of 20 segments; a live meter's maximum over each segment.
fn successive_maxima(sr: f64, unit: f64, tone: f64, short_term: bool) -> Vec<f64> {
    let span = 2.0 * tone;
    let segs: Vec<_> = (1..=20).flat_map(|i| [off(i as f64 * unit), on(tone, -38.0 + i as f64), off(tone - i as f64 * unit)]).filter(|s| s.0 > 0.0).collect();
    let x = tones(sr, &segs);
    let r = run(&[&x, &x], sr, 0.005);
    (1..=20)
        .map(|i| {
            let (a, b) = ((i - 1) as f64 * span, i as f64 * span);
            r.readings
                .iter()
                .filter(|(t, _, _)| *t > a + 1e-9 && *t <= b + 1e-9)
                .map(|&(_, m, s)| if short_term { s } else { m })
                .fold(f64::NEG_INFINITY, f64::max)
        })
        .collect()
}

#[test]
fn tech3341_cases_11_14_successive_maxima() {
    for sr in RATES {
        for (k, v) in successive_maxima(sr, 0.15, 3.0, true).iter().enumerate() {
            near(*v, -37.0 + k as f64, &format!("case 11 segment {} at {sr} Hz max S", k + 1));
        }
        for (k, v) in successive_maxima(sr, 0.02, 0.4, false).iter().enumerate() {
            near(*v, -37.0 + k as f64, &format!("case 14 segment {} at {sr} Hz max M", k + 1));
        }
    }
}

/// Stereo sine at `fs / div` with peak `a` and starting phase `deg`, 10 ms fade in and out.
fn tp_sine(sr: f64, div: f64, a: f64, deg: f64) -> Vec<f32> {
    let n = sr as usize;
    let fade = (0.01 * sr) as usize;
    (0..n)
        .map(|k| {
            let g = (k.min(n - 1 - k) as f64 / fade as f64).min(1.0);
            (g * a * (2.0 * PI * k as f64 / div + deg.to_radians()).sin()) as f32
        })
        .collect()
}

fn assert_tp(x: &[f32], sr: f64, want: f64, what: &str) {
    let mut m = LoudnessMeter::new(sr, 2);
    m.process(&[x, x]);
    let tp = m.true_peak_dbtp();
    assert!(tp <= want + 0.2 && tp >= want - 0.4, "{what}: {tp:.3} dBTP, expected {want:.1} +0.2/−0.4");
}

#[test]
fn tech3341_cases_15_19_true_peak_sines() {
    for sr in [44_100.0, 48_000.0] {
        let cases = [(15, 4.0, 0.5, 0.0, -6.0), (16, 4.0, 0.5, 45.0, -6.0), (17, 6.0, 0.5, 60.0, -6.0), (18, 8.0, 0.5, 67.5, -6.0), (19, 4.0, 1.41, 45.0, 3.0)];
        for (case, div, a, deg, want) in cases {
            assert_tp(&tp_sine(sr, div, a, deg), sr, want, &format!("case {case} at {sr} Hz"));
        }
    }
}

/// Kaiser-windowed sinc low-pass (cut-off `fc` as a fraction of the sample rate), unity DC gain.
fn lowpass(taps: usize, fc: f64, beta: f64) -> Vec<f64> {
    let i0 = |x: f64| {
        let (mut s, mut t, q) = (1.0, 1.0, x * x / 4.0);
        for k in 1..60 {
            t *= q / (k * k) as f64;
            s += t;
        }
        s
    };
    let c = (taps - 1) as f64 / 2.0;
    let h: Vec<f64> = (0..taps)
        .map(|n| {
            let t = n as f64 - c;
            let sinc = if t == 0.0 { 2.0 * fc } else { (2.0 * PI * fc * t).sin() / (PI * t) };
            let r = t / c;
            sinc * i0(beta * (1.0 - r * r).max(0.0).sqrt()) / i0(beta)
        })
        .collect();
    let sum: f64 = h.iter().sum();
    h.into_iter().map(|v| v / sum).collect()
}

/// Cases 20–23: an fs/6 sine (0.5) with one phase-continuous period of an fs/4 sine (1.0),
/// built at 4·fs, low-passed and decimated with `offset` samples at the 4·fs rate.
fn tp_burst(sr: f64, offset: usize) -> Vec<f32> {
    let hi_len = 4 * sr as usize;
    let (p6, p4) = (24usize, 16usize); // periods at 4·fs
    let insert_at = (hi_len / 2) / p6 * p6; // a rising zero crossing of the fs/6 tone
    let mut hi = Vec::with_capacity(hi_len + p4);
    let mut k6 = 0usize;
    let mut n = 0usize;
    while hi.len() < hi_len + p4 {
        if n == insert_at {
            for j in 0..p4 {
                hi.push((2.0 * PI * j as f64 / p4 as f64).sin());
            }
        }
        hi.push(0.5 * (2.0 * PI * k6 as f64 / p6 as f64).sin());
        k6 += 1;
        n += 1;
    }
    let fade = (0.01 * 4.0 * sr) as usize;
    let len = hi.len();
    for (k, v) in hi.iter_mut().enumerate() {
        *v *= (k.min(len - 1 - k) as f64 / fade as f64).min(1.0);
    }
    let h = lowpass(1023, 0.5 / 4.0 * 0.95, 10.0);
    let half = h.len() / 2;
    (0..)
        .map(|k| offset + 4 * k)
        .take_while(|&i| i < len)
        .map(|i| {
            let mut acc = 0.0;
            for (j, &c) in h.iter().enumerate() {
                if let Some(&v) = (i + j).checked_sub(half).and_then(|p| hi.get(p)) {
                    acc += c * v;
                }
            }
            acc as f32
        })
        .collect()
}

#[test]
fn tech3341_cases_20_23_true_peak_burst() {
    for sr in [44_100.0, 48_000.0] {
        for offset in 0..4 {
            assert_tp(&tp_burst(sr, offset), sr, 0.0, &format!("case {} at {sr} Hz", 20 + offset));
        }
    }
}

#[test]
fn tech3342_cases_1_4_loudness_range() {
    let cases: [(u8, &[f64], f64); 4] =
        [(1, &[-20.0, -30.0], 10.0), (2, &[-20.0, -15.0], 5.0), (3, &[-40.0, -20.0], 20.0), (4, &[-50.0, -35.0, -20.0, -35.0, -50.0], 15.0)];
    for sr in RATES {
        for (case, levels, want) in cases {
            let once: Vec<_> = levels.iter().map(|&db| on(20.0, db)).collect();
            // "The expected response is unchanged if the test signal is repeated."
            for reps in [1, 2] {
                let segs: Vec<_> = (0..reps).flat_map(|_| once.iter().copied()).collect();
                let lra = stereo(&tones(sr, &segs), sr).meter.loudness_range();
                assert!((lra - want).abs() <= 1.0, "Tech 3342 case {case} ×{reps} at {sr} Hz: LRA {lra:.2}, expected {want} ±1");
            }
        }
    }
}
