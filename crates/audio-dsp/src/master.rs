//! Programme master: bring a finished mix to a loudness target under a true-peak ceiling.
//!
//! The bar is measured, not assumed. A mastered programme passes when this crate's BS.1770-4 /
//! EBU R128 meter ([`crate::loudness`]) reads its integrated loudness within `tolerance_lu` of
//! the target and its maximum true peak at or under the ceiling. [`master`] returns an error
//! instead of audio when it cannot meet the bar.
//!
//! Chain, per pass (Zölzer, *DAFX* ch. 4; Giannoulis, Massberg and Reiss, JAES 2012):
//!
//! 1. Static input gain.
//! 2. Optional glue compressor (the crate's feed-forward [`Compressor`]).
//! 3. Look-ahead true-peak [`Limiter`] at an internal ceiling a little under the delivery
//!    ceiling. Its latency is removed, so output lines up with input sample for sample.
//! 4. Measurement, then a static trim to land the integrated loudness on the target.
//!
//! A static gain moves integrated loudness and true peak by the same number of dB. So when the
//! trimmed true peak would still be under the ceiling, the trim finishes the job exactly.
//! Otherwise the next pass pushes more gain into the limiter and lowers its internal ceiling by
//! any overshoot it measured. Every pass is measured again, and the result is the last
//! measurement, never an estimate.
//!
//! Sources: `docs/audio-master-sources.md`.

use crate::AudioEffect;
use crate::effects::{Compressor, Limiter};
use crate::loudness::{LoudnessMeter, LoudnessSummary};

/// Settings of the optional glue compressor before the limiter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlueSettings {
    /// Threshold relative to the loudness target (dB). −6 means "6 dB under the target".
    pub threshold_rel_db: f32,
    pub ratio: f32,
    pub knee_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
}

impl Default for GlueSettings {
    fn default() -> Self {
        GlueSettings { threshold_rel_db: 6.0, ratio: 2.0, knee_db: 6.0, attack_ms: 30.0, release_ms: 250.0 }
    }
}

/// What to master to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MasterSettings {
    /// Integrated loudness target (LUFS).
    pub target_lufs: f64,
    /// Maximum true peak (dBTP).
    pub ceiling_dbtp: f64,
    /// Allowed distance of the measured integrated loudness from the target (LU).
    pub tolerance_lu: f64,
    /// Limiter release (ms).
    pub limiter_release_ms: f32,
    /// Glue compressor before the limiter; `None` for limiter only.
    pub glue: Option<GlueSettings>,
}

impl Default for MasterSettings {
    /// EBU R 128: −23 LUFS, −1 dBTP, judged to ±0.1 LU.
    fn default() -> Self {
        MasterSettings { target_lufs: -23.0, ceiling_dbtp: -1.0, tolerance_lu: 0.1, limiter_release_ms: 60.0, glue: None }
    }
}

/// How a master was reached, with the measurements before and after.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MasterReport {
    pub settings: MasterSettings,
    pub input: LoudnessSummary,
    pub output: LoudnessSummary,
    /// Static gain in front of the limiter in the final pass (dB).
    pub input_gain_db: f64,
    /// The limiter's internal ceiling in the final pass (dBTP).
    pub limiter_ceiling_dbtp: f64,
    /// Static trim after the limiter (dB).
    pub trim_db: f64,
    /// Passes rendered (each measured).
    pub passes: u32,
}

impl MasterReport {
    /// Whether the measured output meets the bar.
    pub fn passes_bar(&self) -> bool {
        meets(&self.output, &self.settings)
    }
}

/// Why a programme was not mastered.
#[derive(Clone, Debug, PartialEq)]
pub enum MasterError {
    /// No channels or no samples.
    Empty,
    /// The channels differ in length.
    UnequalChannels,
    /// The sample rate is not a positive finite number.
    BadSampleRate,
    /// The target, ceiling or tolerance is not usable (non-finite, ceiling above 0 dBTP,
    /// tolerance not positive).
    BadSettings,
    /// The input contains NaN or infinite samples.
    NonFinite,
    /// Nothing in the programme passes the BS.1770 gates; there is no loudness to normalise.
    Silent,
    /// The bar was not met within the pass budget. The report holds the last measurement.
    NotMet(Box<MasterReport>),
}

impl std::fmt::Display for MasterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MasterError::Empty => write!(f, "the programme has no audio"),
            MasterError::UnequalChannels => write!(f, "the programme's channels differ in length"),
            MasterError::BadSampleRate => write!(f, "the sample rate is not usable"),
            MasterError::BadSettings => write!(f, "the loudness target, ceiling or tolerance is not usable"),
            MasterError::NonFinite => write!(f, "the programme contains non-finite samples"),
            MasterError::Silent => write!(f, "the programme is silent below the loudness gates"),
            MasterError::NotMet(r) => write!(
                f,
                "the master did not meet the bar: {:.2} LUFS against {:.1} ±{:.2}, {:.2} dBTP against {:.1}",
                r.output.integrated_lufs, r.settings.target_lufs, r.settings.tolerance_lu, r.output.true_peak_dbtp, r.settings.ceiling_dbtp
            ),
        }
    }
}

impl std::error::Error for MasterError {}

/// Most passes rendered before giving up.
pub const MAX_PASSES: u32 = 8;
/// First internal limiter ceiling, under the delivery ceiling (dB).
const FIRST_MARGIN_DB: f64 = 0.3;
/// Below this many LU per dB of input gain, the limiter is saturated and the target unreachable.
const MIN_SLOPE: f64 = 0.02;
/// Largest change of input gain between passes (dB).
const MAX_STEP_DB: f64 = 24.0;
/// Extra step when a pass measures a true-peak overshoot (dB).
const OVERSHOOT_STEP_DB: f64 = 0.1;

fn meets(m: &LoudnessSummary, s: &MasterSettings) -> bool {
    m.integrated_lufs.is_finite() && (m.integrated_lufs - s.target_lufs).abs() <= s.tolerance_lu && m.true_peak_dbtp <= s.ceiling_dbtp
}

fn measure(ch: &[Vec<f32>], sr: f64) -> LoudnessSummary {
    let mut m = LoudnessMeter::new(sr, ch.len());
    let refs: Vec<&[f32]> = ch.iter().map(|c| c.as_slice()).collect();
    m.process(&refs);
    m.summary()
}

fn gain(db: f64) -> f32 {
    10f64.powf(db / 20.0) as f32
}

/// One pass: input gain, optional glue compressor, limiter, latency removed.
fn render(input: &[&[f32]], sr: f64, s: &MasterSettings, gain_db: f64, lim_ceiling: f64) -> Vec<Vec<f32>> {
    let nch = input.len();
    let n = input[0].len();
    let g = gain(gain_db);
    let mut glue = s.glue.map(|gs| {
        let mut c = Compressor::new(sr as f32, nch);
        // The compressor's detector reads sample peaks in dBFS; place its threshold relative to
        // where a programme at the target sits (a sine at the target peaks about 3 dB above it).
        c.set_param("threshold", (s.target_lufs as f32 + 3.0 - gs.threshold_rel_db).clamp(-60.0, 0.0));
        c.set_param("ratio", gs.ratio);
        c.set_param("knee", gs.knee_db);
        c.set_param("attack", gs.attack_ms);
        c.set_param("release", gs.release_ms);
        c.reset();
        c
    });
    let mut lim = Limiter::new(sr as f32, nch);
    lim.set_param("ceiling", lim_ceiling as f32);
    lim.set_param("release", s.limiter_release_ms);
    lim.set_param("true_peak", 1.0);
    lim.reset();
    let lat = lim.latency() + glue.as_ref().map_or(0, |c| c.latency());
    let mut out: Vec<Vec<f32>> = input.iter().map(|c| c.iter().map(|&v| v * g).chain(std::iter::repeat_n(0.0, lat)).collect()).collect();
    const BLOCK: usize = 4096;
    let total = n + lat;
    let mut pos = 0;
    while pos < total {
        let end = (pos + BLOCK).min(total);
        let mut slices: Vec<&mut [f32]> = out.iter_mut().map(|c| &mut c[pos..end]).collect();
        if let Some(c) = glue.as_mut() {
            c.process(&mut slices);
        }
        lim.process(&mut slices);
        pos = end;
    }
    for c in &mut out {
        c.drain(..lat);
    }
    out
}

/// Master a planar programme. Returns the mastered audio and its measured report, or why the
/// bar could not be met.
pub fn master(input: &[&[f32]], sample_rate: f64, settings: &MasterSettings) -> Result<(Vec<Vec<f32>>, MasterReport), MasterError> {
    let s = *settings;
    if !(sample_rate.is_finite() && sample_rate > 0.0) {
        return Err(MasterError::BadSampleRate);
    }
    if !(s.target_lufs.is_finite() && s.ceiling_dbtp.is_finite() && s.ceiling_dbtp <= 0.0 && s.tolerance_lu.is_finite() && s.tolerance_lu > 0.0) {
        return Err(MasterError::BadSettings);
    }
    let Some(first) = input.first() else { return Err(MasterError::Empty) };
    if first.is_empty() {
        return Err(MasterError::Empty);
    }
    if input.iter().any(|c| c.len() != first.len()) {
        return Err(MasterError::UnequalChannels);
    }
    if input.iter().any(|c| c.iter().any(|v| !v.is_finite())) {
        return Err(MasterError::NonFinite);
    }
    let mut m = LoudnessMeter::new(sample_rate, input.len());
    m.process(input);
    let inp = m.summary();
    if !inp.integrated_lufs.is_finite() {
        return Err(MasterError::Silent);
    }

    let mut gain_db = s.target_lufs - inp.integrated_lufs;
    let mut lim_ceiling = s.ceiling_dbtp - FIRST_MARGIN_DB;
    let mut last: Option<(Vec<Vec<f32>>, MasterReport)> = None;
    // (input gain, limited loudness) of the previous pass, for the secant slope: under heavy
    // limiting the loudness rises much less than 1 dB per dB of input gain.
    let mut prev: Option<(f64, f64)> = None;
    for pass in 1..=MAX_PASSES {
        let mut out = render(input, sample_rate, &s, gain_db, lim_ceiling);
        let lim_out = measure(&out, sample_rate);
        if !lim_out.integrated_lufs.is_finite() {
            return Err(MasterError::Silent);
        }
        let trim = s.target_lufs - lim_out.integrated_lufs;
        let mut report =
            MasterReport { settings: s, input: inp, output: lim_out, input_gain_db: gain_db, limiter_ceiling_dbtp: lim_ceiling, trim_db: 0.0, passes: pass };
        if lim_out.true_peak_dbtp + trim <= s.ceiling_dbtp {
            let t = gain(trim);
            out.iter_mut().for_each(|c| c.iter_mut().for_each(|v| *v *= t));
            report.trim_db = trim;
            report.output = measure(&out, sample_rate);
            if report.passes_bar() {
                return Ok((out, report));
            }
            // Gating moved by the trim: aim the limiter input at the remaining error.
            gain_db += s.target_lufs - report.output.integrated_lufs;
        } else {
            // The trim would lift the peaks over the ceiling. If the limiter itself overshot the
            // delivery ceiling, lower its ceiling by the overshoot; either way, push more gain
            // into it, by the secant slope of loudness against gain.
            let overshoot = lim_out.true_peak_dbtp - s.ceiling_dbtp;
            if overshoot > 0.0 {
                lim_ceiling -= overshoot + OVERSHOOT_STEP_DB;
            }
            let raw_slope = match prev {
                Some((g0, i0)) if (gain_db - g0).abs() > 1e-6 => (lim_out.integrated_lufs - i0) / (gain_db - g0),
                _ => 1.0,
            };
            prev = Some((gain_db, lim_out.integrated_lufs));
            if raw_slope < MIN_SLOPE {
                // More gain no longer makes it louder: the target is out of reach under this
                // ceiling.
                last = Some((out, report));
                break;
            }
            let slope = raw_slope.min(1.0);
            gain_db += (trim / slope).min(MAX_STEP_DB);
        }
        last = Some((out, report));
    }
    match last {
        Some((_, report)) => Err(MasterError::NotMet(Box::new(report))),
        None => Err(MasterError::Empty),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    /// Speech-like programme: noise bursts with a syllable envelope, quiet gaps, and sparse
    /// sharp transients (claps), louder in the second half. Deterministic.
    fn programme(sr: f64, secs: f64, seed: u64) -> Vec<Vec<f32>> {
        let n = (sr * secs) as usize;
        let mut rng = Rng::new(seed);
        let mut l = Vec::with_capacity(n);
        let mut r = Vec::with_capacity(n);
        let (mut lp_l, mut lp_r) = (0.0f32, 0.0f32);
        for i in 0..n {
            let t = i as f64 / sr;
            let syll = (0.5 + 0.5 * (2.0 * std::f64::consts::PI * 4.0 * t).sin()).powi(2) as f32;
            let phrase = if (t % 3.0) < 2.2 { 1.0 } else { 0.03 };
            let level = if t < secs / 2.0 { 0.08 } else { 0.2 };
            lp_l = 0.7 * lp_l + 0.3 * rng.uniform();
            lp_r = 0.7 * lp_r + 0.3 * rng.uniform();
            let mut a = level * syll * phrase;
            // A clap every 1.7 s: a 3 ms burst near full scale.
            if (t % 1.7) < 0.003 {
                a = 0.9;
            }
            l.push(a * lp_l * 3.0);
            r.push(a * lp_r * 3.0);
        }
        vec![l, r]
    }

    fn refs(x: &[Vec<f32>]) -> Vec<&[f32]> {
        x.iter().map(|c| c.as_slice()).collect()
    }

    #[test]
    fn meets_the_bar_across_rates_and_targets() {
        for sr in [44_100.0, 48_000.0, 96_000.0] {
            let x = programme(sr, 20.0, 7);
            for (target, ceiling) in [(-23.0, -1.0), (-16.0, -1.0), (-14.0, -2.0)] {
                for glue in [None, Some(GlueSettings::default())] {
                    let s = MasterSettings { target_lufs: target, ceiling_dbtp: ceiling, glue, ..MasterSettings::default() };
                    let (out, rep) = master(&refs(&x), sr, &s).unwrap_or_else(|e| panic!("{sr} Hz {target}/{ceiling}: {e}"));
                    // Measured independently of the report.
                    let m = measure(&out, sr);
                    assert!((m.integrated_lufs - target).abs() <= 0.1, "{sr} Hz: I {} vs {target}", m.integrated_lufs);
                    assert!(m.true_peak_dbtp <= ceiling, "{sr} Hz: TP {} over {ceiling}", m.true_peak_dbtp);
                    assert_eq!(m, rep.output);
                    assert_eq!(out[0].len(), x[0].len());
                }
            }
        }
    }

    #[test]
    fn a_programme_already_inside_the_bar_is_only_trimmed() {
        let sr = 48_000.0;
        let x = vec![sine(997.0, 0.1, sr, 480_000, 0.0)];
        let inp = measure(&x, sr);
        let s = MasterSettings { target_lufs: inp.integrated_lufs + 2.0, ..MasterSettings::default() };
        let (out, rep) = master(&refs(&x), sr, &s).unwrap();
        assert_eq!(rep.passes, 1);
        // The limiter never engaged: the output is the input scaled by one gain.
        let ratio = out[0][100_000] as f64 / x[0][100_000] as f64;
        assert!((db(ratio) - 2.0).abs() < 0.05, "gain {}", db(ratio));
    }

    #[test]
    fn heavy_limiting_still_meets_the_bar() {
        // Peaky input pushed ~15 dB into a −1 dBTP ceiling, to −10.5 LUFS.
        let sr = 48_000.0;
        let x = programme(sr, 15.0, 3);
        let s = MasterSettings { target_lufs: -10.5, ceiling_dbtp: -1.0, ..MasterSettings::default() };
        let (out, rep) = master(&refs(&x), sr, &s).unwrap_or_else(|e| panic!("{e}"));
        assert!(rep.passes_bar());
        assert!(rep.passes >= 1);
        let m = measure(&out, sr);
        assert!(m.true_peak_dbtp <= -1.0 && (m.integrated_lufs + 10.5).abs() <= 0.1);
    }

    #[test]
    fn refuses_what_it_cannot_master() {
        let sr = 48_000.0;
        let z = vec![0.0f32; 48_000];
        assert_eq!(master(&[&z, &z], sr, &MasterSettings::default()).unwrap_err(), MasterError::Silent);
        assert_eq!(master(&[], sr, &MasterSettings::default()).unwrap_err(), MasterError::Empty);
        let a = vec![0.1f32; 10];
        let b = vec![0.1f32; 11];
        assert_eq!(master(&[&a, &b], sr, &MasterSettings::default()).unwrap_err(), MasterError::UnequalChannels);
        let mut nan = sine(997.0, 0.1, sr, 48_000, 0.0);
        nan[5] = f32::NAN;
        assert_eq!(master(&[&nan], sr, &MasterSettings::default()).unwrap_err(), MasterError::NonFinite);
        let ok = sine(997.0, 0.1, sr, 48_000, 0.0);
        assert_eq!(master(&[&ok], f64::NAN, &MasterSettings::default()).unwrap_err(), MasterError::BadSampleRate);
        let bad = MasterSettings { ceiling_dbtp: 1.0, ..MasterSettings::default() };
        assert_eq!(master(&[&ok], sr, &bad).unwrap_err(), MasterError::BadSettings);
        // A target no limiter can reach under the ceiling is reported, not faked.
        let impossible = MasterSettings { target_lufs: 0.0, ceiling_dbtp: -6.0, ..MasterSettings::default() };
        match master(&[&ok], sr, &impossible) {
            Err(MasterError::NotMet(r)) => assert!(!r.passes_bar()),
            other => panic!("expected NotMet, got {:?}", other.map(|(_, r)| r)),
        }
    }
}
