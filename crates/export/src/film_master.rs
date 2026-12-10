//! The film master on the export's mix bus.
//!
//! A film's master ([`FilmMaster`]: a loudness target, a true-peak ceiling and optional
//! dynamics) is a property of the film. The film stores it (format/project, a later change);
//! this module is the export side of that field. [`export_film`] takes the settings as an
//! argument and applies them in-process. The mix of the export range is mastered with
//! [`filmcraft_audio_dsp::master`] before anything is encoded, so the picture and every other
//! export setting are unchanged. Export ▸ Effects ▸ Loudness Normalization, when also on, runs
//! after the master as a delivery level of its own.
//!
//! The range is whatever the export delivers: the whole sequence, In/Out, or `settings.range`
//! for a range or chapter delivery. Each delivered file is mastered as its own programme and
//! meets the bar on its own.
//!
//! The bar is measured on the delivered file. A lossy encode moves loudness (AAC at 256 kb/s
//! moved a mastered programme by about −0.15 LU), so after writing, [`export_film`] decodes the
//! file with FilmCraft's own readers and measures it. A file that misses is mastered and
//! written once more: the measured miss comes off the target, and any true-peak overshoot plus
//! 0.1 dB comes off the ceiling. If it still misses, the file is removed and the export is
//! refused. A file the readers cannot open (an in-memory sink, a caller-held handle, a format
//! with no reader) is not re-measured, and the report and `Report::warnings` both say so.
//!
//! Memory: the master holds the whole range in memory, two copies while it runs (an hour of
//! 48 kHz stereo is about 1.4 GB each).

use std::sync::Arc;

use filmcraft_audio_dsp::loudness::{LoudnessMeter, measure};
use filmcraft_audio_dsp::master::{FILM_TOLERANCE_LU, master};
pub use filmcraft_audio_dsp::master::{FilmDynamics, FilmMaster};
use filmcraft_project::{ItemId, Project};
use filmcraft_render::SourceProvider;

use crate::{ExportError, ExportSettings, Progress, Report, Result};

/// The film's master and the corrections a delivered file asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MasterPlan {
    pub film: FilmMaster,
    /// Added to the target the master aims at (LU). Zero on the first attempt.
    pub target_shift_lu: f64,
    /// Added to the ceiling the master holds (dB, never positive).
    pub ceiling_shift_db: f64,
}

impl MasterPlan {
    pub fn new(film: FilmMaster) -> Self {
        MasterPlan { film, target_shift_lu: 0.0, ceiling_shift_db: 0.0 }
    }

    /// Master `mix` (planar, `sr` Hz). Refuses when the settings are out of range, the mix is
    /// silent below the gates, or the master cannot meet the bar on the mix itself.
    pub(crate) fn master(&self, mix: &[Vec<f32>], sr: u32) -> Result<(Vec<Vec<f32>>, MasteredMix)> {
        let refused = |why: String| ExportError::Unsupported(format!("film master: {why}; nothing was exported"));
        if !self.film.is_valid() {
            return Err(refused("the settings are outside their ranges".into()));
        }
        let refs: Vec<&[f32]> = mix.iter().map(Vec::as_slice).collect();
        let before = measure(&refs, f64::from(sr));
        let target = self.film.target_lufs.unwrap_or((before.integrated_lufs * 10.0).round() / 10.0);
        if !target.is_finite() {
            return Err(refused("the mix is silent below the loudness gates".into()));
        }
        let mut s = self.film.master_settings(target);
        s.target_lufs += self.target_shift_lu;
        s.ceiling_dbtp += self.ceiling_shift_db.min(0.0);
        let (out, r) = master(&refs, f64::from(sr), &s).map_err(|e| refused(e.to_string()))?;
        Ok((
            out,
            MasteredMix {
                target_lufs: target,
                ceiling_dbtp: self.film.ceiling_dbtp,
                aimed_lufs: s.target_lufs,
                held_ceiling_dbtp: s.ceiling_dbtp,
                mix_lufs: before.integrated_lufs,
                mix_true_peak_dbtp: before.true_peak_dbtp,
                mastered_lufs: r.output.integrated_lufs,
                mastered_true_peak_dbtp: r.output.true_peak_dbtp,
                mastered_lra: r.output.loudness_range_lu,
                passes: r.passes,
            },
        ))
    }
}

/// What the master measured and did to the mix of one export (before encoding).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct MasteredMix {
    /// The film's target (LUFS): its stored one, or the mix's own loudness to 0.1 LU.
    pub target_lufs: f64,
    /// The film's ceiling (dBTP).
    pub ceiling_dbtp: f64,
    /// The target the master aimed at, with any encode correction (LUFS).
    pub aimed_lufs: f64,
    /// The ceiling the master held, with any encode correction (dBTP).
    pub held_ceiling_dbtp: f64,
    pub mix_lufs: f64,
    pub mix_true_peak_dbtp: f64,
    pub mastered_lufs: f64,
    pub mastered_true_peak_dbtp: f64,
    pub mastered_lra: f64,
    /// Passes the master rendered and measured.
    pub passes: u32,
}

/// The delivered file, measured after encoding.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct Delivered {
    pub integrated_lufs: f64,
    pub true_peak_dbtp: f64,
    pub loudness_range_lu: f64,
}

/// What [`export_film`] did, and what the delivered file measured.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct FilmMasterReport {
    pub target_lufs: f64,
    pub ceiling_dbtp: f64,
    pub tolerance_lu: f64,
    /// The final attempt's master.
    pub mastered: MasteredMix,
    /// The delivered file's measurement; `None` when it could not be read back (see `note`).
    pub delivered: Option<Delivered>,
    /// Exports written (1, or 2 when the first file missed the bar).
    pub attempts: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl FilmMasterReport {
    /// Whether the delivered file was measured and meets the bar.
    pub fn passes_bar(&self) -> bool {
        self.delivered.is_some_and(|d| meets(&d, self.target_lufs, self.ceiling_dbtp))
    }
}

fn meets(d: &Delivered, target: f64, ceiling: f64) -> bool {
    d.integrated_lufs.is_finite() && (d.integrated_lufs - target).abs() <= FILM_TOLERANCE_LU && d.true_peak_dbtp <= ceiling
}

/// Most exports written for one delivery: the first, and one corrected for the encode.
const MAX_ATTEMPTS: u32 = 2;
/// Margin under the ceiling taken when a delivered file overshot it (dB).
const OVERSHOOT_MARGIN_DB: f64 = 0.1;

/// Export with the film's master on the mix, then measure the delivered file against the bar.
/// Exports with no audio run as [`crate::export`] (the report is `None`). On a refusal no output
/// is left at `settings.path`.
pub fn export_film(
    project: &Arc<Project>,
    seq: ItemId,
    settings: &ExportSettings,
    film: &FilmMaster,
    sources: &dyn SourceProvider,
    progress: &Progress,
) -> Result<(Report, Option<FilmMasterReport>)> {
    if !settings.has_audio() {
        return crate::run::export_planned(project, seq, settings, None, sources, progress).map(|r| (r, None));
    }
    if !film.is_valid() {
        return Err(ExportError::Unsupported("film master: the settings are outside their ranges; nothing was exported".into()));
    }
    let mut plan = MasterPlan::new(*film);
    let mut attempts = 0;
    let before = written_at(settings);
    loop {
        attempts += 1;
        let mut report = match crate::run::export_planned(project, seq, settings, Some(plan), sources, progress) {
            Ok(r) => r,
            Err(e) => {
                remove_output(settings, before);
                return Err(e);
            }
        };
        let mastered = progress
            .film_master
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .ok_or_else(|| ExportError::Encode("internal: the film master did not run".into()))?;
        let (target, ceiling) = (mastered.target_lufs, mastered.ceiling_dbtp);
        let delivered = match readable_path(settings) {
            Some(path) => match measure_delivered(path, settings, project, seq) {
                Ok(d) => Ok(d),
                Err(why) => Err(format!("the delivered file was not re-measured ({why}); the bar was measured on the mastered mix before encoding")),
            },
            None => {
                Err("the export went to a sink or a caller-held file, so it was not re-measured; the bar was measured on the mastered mix before encoding"
                    .into())
            }
        };
        let d = match delivered {
            Ok(d) => d,
            Err(note) => {
                report.warnings.push(format!("Film master: {note}."));
                let r = FilmMasterReport {
                    target_lufs: target,
                    ceiling_dbtp: ceiling,
                    tolerance_lu: FILM_TOLERANCE_LU,
                    mastered,
                    delivered: None,
                    attempts,
                    note: Some(note),
                };
                return Ok((report, Some(r)));
            }
        };
        let r = FilmMasterReport {
            target_lufs: target,
            ceiling_dbtp: ceiling,
            tolerance_lu: FILM_TOLERANCE_LU,
            mastered,
            delivered: Some(d),
            attempts,
            note: None,
        };
        if r.passes_bar() {
            return Ok((report, Some(r)));
        }
        if attempts >= MAX_ATTEMPTS || !d.integrated_lufs.is_finite() {
            remove_output(settings, before);
            return Err(ExportError::Encode(format!(
                "film master: the delivered file measured {:.2} LUFS and {:.2} dBTP against {:.1} LUFS ±{:.1} and {:.1} dBTP after {attempts} attempts; it was removed",
                d.integrated_lufs, d.true_peak_dbtp, target, FILM_TOLERANCE_LU, ceiling
            )));
        }
        plan.target_shift_lu += target - d.integrated_lufs;
        if d.true_peak_dbtp > ceiling {
            plan.ceiling_shift_db -= d.true_peak_dbtp - ceiling + OVERSHOOT_MARGIN_DB;
        }
    }
}

/// The written file's path, when the export wrote one by path.
fn readable_path(settings: &ExportSettings) -> Option<&str> {
    (settings.sink.is_none() && settings.output_file.is_none() && !settings.path.is_empty()).then_some(settings.path.as_str())
}

/// When the file at the export's path was last written (`None`: no file).
fn written_at(settings: &ExportSettings) -> Option<std::time::SystemTime> {
    readable_path(settings).and_then(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
}

/// Remove what a refused export wrote by path. A file the export did not write (unchanged
/// since `before`), a caller-held file and a sink are left alone.
fn remove_output(settings: &ExportSettings, before: Option<std::time::SystemTime>) {
    if let Some(path) = readable_path(settings)
        && let Some(now) = written_at(settings)
        && before != Some(now)
    {
        let _ = std::fs::remove_file(path);
    }
}

/// Decode the delivered file with FilmCraft's own readers and measure the export range's audio.
pub fn measure_delivered(path: &str, settings: &ExportSettings, project: &Project, seq: ItemId) -> std::result::Result<Delivered, String> {
    let q = project.sequence(seq).ok_or("no such sequence")?;
    let r = settings.resolve(q.settings.width, q.settings.height, q.settings.frame_rate, q.settings.sample_rate);
    let range = crate::export_range(project, seq, settings).map_err(|e| e.to_string())?;
    let sr = r.sample_rate;
    let frames = range.end().to_units_floor(i64::from(sr)) - range.start.to_units_floor(i64::from(sr));
    let src = open_delivered(path)?;
    let mut meter: Option<LoudnessMeter> = None;
    let mut pos = 0i64;
    while pos < frames {
        let n = (frames - pos).min(i64::from(sr)) as usize;
        let buf = src.audio(pos, n, sr).map_err(|e| e.to_string())?;
        if buf.channels.first().is_none_or(Vec::is_empty) {
            break;
        }
        let m = meter.get_or_insert_with(|| LoudnessMeter::new(f64::from(sr), buf.channels.len()));
        let refs: Vec<&[f32]> = buf.channels.iter().map(Vec::as_slice).collect();
        m.process(&refs);
        pos += n as i64;
    }
    let s = meter.ok_or("the file has no audio")?.summary();
    Ok(Delivered { integrated_lufs: s.integrated_lufs, true_peak_dbtp: s.true_peak_dbtp, loudness_range_lu: s.loudness_range_lu })
}

#[cfg(any(unix, windows))]
fn open_delivered(path: &str) -> std::result::Result<filmcraft_media::SharedSource, String> {
    let reader = filmcraft_media::reader::FileReader::open(std::path::Path::new(path)).map_err(|e| e.to_string())?;
    filmcraft_media::reader::open_reader(path, Arc::new(reader), &filmcraft_codecs::reader_openers(), &filmcraft_codecs::openers()).map_err(|e| e.to_string())
}

#[cfg(not(any(unix, windows)))]
fn open_delivered(_path: &str) -> std::result::Result<filmcraft_media::SharedSource, String> {
    Err("files cannot be read back on this platform".into())
}
