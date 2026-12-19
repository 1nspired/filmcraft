//! Sidechain (keyed) ducking: one signal's level lowers another's gain, e.g. dialogue lowering
//! music.
//!
//! The design follows the feed-forward compressor of Giannoulis, Massberg and Reiss (JAES 2012)
//! with the detector fed from the key instead of the programme (Reiss and McPherson, *Audio
//! Effects*, ch. 6), and a gain reduction that is limited to a maximum depth:
//!
//! 1. Key level: mean square over all key channels, smoothed with a 10 ms one-pole, in dB.
//! 2. Gain computer: the compressor's static curve (threshold, ratio, quadratic soft knee); the
//!    reduction is limited to `depth_db`.
//! 3. Smoothing in the dB domain: a branching one-pole (attack while the reduction grows,
//!    release while it shrinks) with a hold time before the release starts.
//! 4. Optional look-ahead: the programme is delayed so the gain is already falling when the key
//!    starts. [`Ducker::latency`] reports the delay; [`duck`] compensates it.
//!
//! Sources: `docs/audio-master-sources.md`.

use crate::effects::dynamics::compressor_curve;

/// Settings of the sidechain ducker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DuckSettings {
    /// Key level (dBFS, mean-square based) where ducking starts.
    pub threshold_db: f32,
    /// Ratio of the gain computer above the threshold (> 1).
    pub ratio: f32,
    /// Width of the soft knee around the threshold (dB, ≥ 0).
    pub knee_db: f32,
    /// Most the programme is lowered (dB, ≥ 0).
    pub depth_db: f32,
    /// Time constant while the reduction grows (ms).
    pub attack_ms: f32,
    /// Time the reduction is held after the key falls (ms).
    pub hold_ms: f32,
    /// Time constant while the reduction shrinks (ms).
    pub release_ms: f32,
    /// How far the programme is delayed behind the key (ms).
    pub lookahead_ms: f32,
}

impl Default for DuckSettings {
    fn default() -> Self {
        DuckSettings { threshold_db: -40.0, ratio: 4.0, knee_db: 6.0, depth_db: 12.0, attack_ms: 15.0, hold_ms: 200.0, release_ms: 400.0, lookahead_ms: 10.0 }
    }
}

impl DuckSettings {
    /// The settings with every value forced into a usable range (non-finite values fall back to
    /// the defaults).
    pub fn sanitized(self) -> Self {
        let d = DuckSettings::default();
        let pick = |v: f32, def: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { def };
        DuckSettings {
            threshold_db: pick(self.threshold_db, d.threshold_db, -120.0, 0.0),
            ratio: pick(self.ratio, d.ratio, 1.0, 100.0),
            knee_db: pick(self.knee_db, d.knee_db, 0.0, 48.0),
            depth_db: pick(self.depth_db, d.depth_db, 0.0, 96.0),
            attack_ms: pick(self.attack_ms, d.attack_ms, 0.0, 5_000.0),
            hold_ms: pick(self.hold_ms, d.hold_ms, 0.0, 10_000.0),
            release_ms: pick(self.release_ms, d.release_ms, 0.0, 30_000.0),
            lookahead_ms: pick(self.lookahead_ms, d.lookahead_ms, 0.0, 500.0),
        }
    }
}

fn one_pole(ms: f32, sr: f32) -> f32 {
    if ms <= 0.0 { 0.0 } else { (-1.0 / (ms * 0.001 * sr)).exp() }
}

/// Streaming sidechain ducker for planar f32 audio.
#[derive(Clone, Debug)]
pub struct Ducker {
    s: DuckSettings,
    det: f32,
    att: f32,
    rel: f32,
    hold: u64,
    /// Smoothed key mean square.
    ms: f32,
    /// Smoothed reduction (dB, ≥ 0).
    red: f32,
    held: u64,
    look: usize,
    delay: Vec<Vec<f32>>,
    pos: usize,
    max_red: f32,
    /// Samples processed with at least 1 dB of reduction.
    ducked: u64,
}

impl Ducker {
    /// A ducker for `channels` programme channels at `sample_rate` Hz.
    pub fn new(sample_rate: f32, channels: usize, settings: DuckSettings) -> Self {
        let s = settings.sanitized();
        let sr = if sample_rate.is_finite() && sample_rate > 0.0 { sample_rate } else { 48_000.0 };
        let look = (s.lookahead_ms * 0.001 * sr).round() as usize;
        Ducker {
            s,
            det: one_pole(10.0, sr),
            att: one_pole(s.attack_ms, sr),
            rel: one_pole(s.release_ms, sr),
            hold: (s.hold_ms * 0.001 * sr).round() as u64,
            ms: 0.0,
            red: 0.0,
            held: 0,
            look,
            delay: vec![vec![0.0; look + 1]; channels.max(1)],
            pos: 0,
            max_red: 0.0,
            ducked: 0,
        }
    }

    /// Delay of the programme output, in samples.
    pub fn latency(&self) -> usize {
        self.look
    }

    /// Largest reduction applied so far (dB, ≥ 0).
    pub fn max_reduction_db(&self) -> f32 {
        self.max_red
    }

    /// Current reduction (dB, ≥ 0).
    pub fn reduction_db(&self) -> f32 {
        self.red
    }

    /// Duck `main` in place by the level of `key`. Processes the common length of all slices;
    /// key channels beyond the first may be absent (a missing key is silence).
    pub fn process(&mut self, main: &mut [&mut [f32]], key: &[&[f32]]) {
        let n = main.iter().map(|c| c.len()).chain(key.iter().map(|c| c.len())).min().unwrap_or(0);
        let nk = key.len().max(1) as f32;
        let nch = main.len().min(self.delay.len());
        let dlen = self.look + 1;
        for i in 0..n {
            let mut sq = 0.0f32;
            for k in key {
                let v = k[i];
                if v.is_finite() {
                    sq += v * v;
                }
            }
            self.ms = self.det * self.ms + (1.0 - self.det) * (sq / nk);
            if !(1e-30..=f32::MAX).contains(&self.ms) {
                self.ms = 0.0;
            }
            let level = 10.0 * self.ms.max(1e-20).log10();
            let s = &self.s;
            let target = (level - compressor_curve(level, s.threshold_db, s.ratio, s.knee_db)).clamp(0.0, s.depth_db);
            if target >= self.red {
                self.red = self.att * self.red + (1.0 - self.att) * target;
                self.held = 0;
            } else if self.held < self.hold {
                self.held += 1;
            } else {
                self.red = self.rel * self.red + (1.0 - self.rel) * target;
            }
            if !self.red.is_finite() || self.red < 1e-7 {
                self.red = 0.0;
            }
            self.max_red = self.max_red.max(self.red);
            if self.red >= 1.0 {
                self.ducked += 1;
            }
            let g = 10f32.powf(-self.red / 20.0);
            let out = (self.pos + 1) % dlen;
            for ch in 0..nch {
                self.delay[ch][self.pos] = main[ch][i];
                main[ch][i] = self.delay[ch][out] * g;
            }
            self.pos = out;
        }
    }
}

/// What an offline [`duck`] did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DuckReport {
    /// Largest reduction (dB, ≥ 0).
    pub max_reduction_db: f32,
    /// Seconds during which the programme was lowered by at least 1 dB.
    pub ducked_seconds: f64,
}

/// Duck a whole programme by a whole key, offline, with the look-ahead delay removed so the
/// output lines up with the input sample for sample. `main` and `key` should share a rate and
/// length; the key is treated as silent past its end.
pub fn duck(main: &[&[f32]], key: &[&[f32]], sample_rate: f32, settings: DuckSettings) -> (Vec<Vec<f32>>, DuckReport) {
    let n = main.iter().map(|c| c.len()).min().unwrap_or(0);
    let mut d = Ducker::new(sample_rate, main.len(), settings);
    let look = d.latency();
    let mut out: Vec<Vec<f32>> = main.iter().map(|c| c[..n].iter().copied().chain(std::iter::repeat_n(0.0, look)).collect()).collect();
    // The key is advanced by the look-ahead relative to the delayed programme: feed it unshifted
    // and drop the first `look` output samples.
    let keys: Vec<Vec<f32>> = key.iter().map(|c| (0..n + look).map(|i| c.get(i).copied().unwrap_or(0.0)).collect()).collect();
    // Output samples before `look` belong to the padding in front of the programme: process
    // them first so they are not counted.
    let mut pos = 0;
    let mut counted_from = 0u64;
    for end in [look, n + look] {
        let mut slices: Vec<&mut [f32]> = out.iter_mut().map(|c| &mut c[pos..end]).collect();
        let ks: Vec<&[f32]> = keys.iter().map(|k| &k[pos..end]).collect();
        d.process(&mut slices, &ks);
        if end == look {
            counted_from = d.ducked;
        }
        pos = end;
    }
    let ducked = d.ducked - counted_from;
    for c in &mut out {
        c.drain(..look);
    }
    let report = DuckReport { max_reduction_db: d.max_reduction_db(), ducked_seconds: ducked as f64 / sample_rate.max(1.0) as f64 };
    (out, report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    const SR: f32 = 48_000.0;

    fn music(n: usize) -> Vec<f32> {
        sine(220.0, 0.25, SR as f64, n, 0.0)
    }

    /// Key: silence, then a −20 dBFS tone from `on` to `off` seconds, then silence.
    fn key(n: usize, on: f64, off: f64) -> Vec<f32> {
        let t = sine(1000.0, 0.1, SR as f64, n, 0.0);
        (0..n).map(|i| if (i as f64 / SR as f64) >= on && (i as f64 / SR as f64) < off { t[i] } else { 0.0 }).collect()
    }

    fn level_db(x: &[f32], from: f64, to: f64) -> f64 {
        db(rms(&x[(from * SR as f64) as usize..(to * SR as f64) as usize]))
    }

    #[test]
    fn lowers_the_programme_only_while_the_key_is_active() {
        let n = (6.0 * SR) as usize;
        let m = music(n);
        let k = key(n, 2.0, 4.0);
        let s = DuckSettings { depth_db: 12.0, threshold_db: -40.0, ratio: 20.0, ..DuckSettings::default() };
        let (out, rep) = duck(&[&m], &[&k], SR, s);
        let before = level_db(&out[0], 0.5, 1.5);
        let during = level_db(&out[0], 2.5, 3.5);
        let after = level_db(&out[0], 5.2, 5.9);
        let dry = level_db(&m, 0.5, 1.5);
        assert!((before - dry).abs() < 0.05, "untouched before the key: {before} vs {dry}");
        assert!(during < dry - 10.0 && during >= dry - 12.05, "ducked by about the depth: {}", dry - during);
        assert!(after > dry - 0.5, "recovered after hold and release: {}", dry - after);
        assert!(rep.max_reduction_db <= 12.0 + 1e-3 && rep.max_reduction_db > 11.0);
        // Key 2 s, plus 0.2 s hold, plus the release from 12 dB to 1 dB (400 ms · ln 12 ≈ 1 s).
        assert!(rep.ducked_seconds > 2.0 && rep.ducked_seconds < 3.5, "{}", rep.ducked_seconds);
    }

    #[test]
    fn look_ahead_starts_the_duck_before_the_key() {
        let n = (3.0 * SR) as usize;
        let m = music(n);
        let k = key(n, 1.0, 2.5);
        let s = DuckSettings { lookahead_ms: 50.0, attack_ms: 5.0, ratio: 20.0, ..DuckSettings::default() };
        let (with, _) = duck(&[&m], &[&k], SR, s);
        let (without, _) = duck(&[&m], &[&k], SR, DuckSettings { lookahead_ms: 0.0, ..s });
        // In the 40 ms before the key, only the look-ahead version is already lower.
        let a = level_db(&with[0], 0.96, 1.0);
        let b = level_db(&without[0], 0.96, 1.0);
        assert!(a < b - 1.0, "look-ahead {a} vs none {b}");
    }

    #[test]
    fn quiet_key_below_threshold_leaves_the_programme_alone() {
        let n = (2.0 * SR) as usize;
        let m = music(n);
        let k: Vec<f32> = sine(1000.0, 0.001, SR as f64, n, 0.0); // −60 dBFS
        let (out, rep) = duck(&[&m, &m], &[&k], SR, DuckSettings { knee_db: 0.0, ..DuckSettings::default() });
        assert_eq!(rep.max_reduction_db, 0.0);
        assert!(out[1].iter().zip(&m).all(|(a, b)| a == b));
    }

    #[test]
    fn block_size_does_not_change_the_result() {
        let n = (2.0 * SR) as usize;
        let m = music(n);
        let k = key(n, 0.5, 1.2);
        let s = DuckSettings::default();
        let mut a = m.clone();
        let mut d = Ducker::new(SR, 1, s);
        d.process(&mut [&mut a], &[&k]);
        let mut b = m.clone();
        let mut d2 = Ducker::new(SR, 1, s);
        for (mc, kc) in b.chunks_mut(333).zip(k.chunks(333)) {
            d2.process(&mut [mc], &[kc]);
        }
        assert_eq!(a, b);
    }

    #[test]
    fn hostile_settings_and_input_stay_finite() {
        let s = DuckSettings {
            threshold_db: f32::NAN,
            ratio: 0.0,
            knee_db: -5.0,
            depth_db: f32::INFINITY,
            attack_ms: -1.0,
            hold_ms: f32::NAN,
            release_ms: 1e30,
            lookahead_ms: 1e9,
        };
        let n = 4800;
        let m = music(n);
        let mut k = key(n, 0.0, 0.1);
        k[10] = f32::NAN;
        k[11] = f32::INFINITY;
        let (out, _) = duck(&[&m], &[&k], SR, s);
        assert_eq!(out[0].len(), n);
        assert!(out[0].iter().all(|v| v.is_finite()));
    }
}
