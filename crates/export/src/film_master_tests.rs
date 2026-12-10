//! The film master on the export: the bar in the delivered file at 44.1, 48 and 96 kHz, range
//! delivery, the picture and timing unchanged, and refusals that leave no output.

use std::path::PathBuf;
use std::sync::Arc;

use filmcraft_media::generators::GeneratorSource;
use filmcraft_media::{FrameRequest, Generator, MediaSource};
use filmcraft_project::{ItemKind, Label, MediaClip, MediaRef, SequenceSettings, TrackKind};
use filmcraft_render::SourceMap;
use filmcraft_time::TICKS_PER_SECOND;

use super::film_master::{FilmDynamics, FilmMaster, measure_delivered};
use super::*;

/// A scratch directory under the workspace `target/`, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let d = filmcraft_testkit::fixtures::workspace_root().join("target").join("export-tests").join(format!("master-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Scratch(d)
    }
    fn path(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().to_string()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const SECONDS: i64 = 6;

/// A 6 s film at `sr`: a grey matte over tones that change level (quiet, loud, middling, and
/// silence for the first half second), so the master has dynamics to work on. `levels` empty
/// = no audio items.
fn film(sr: u32, levels: &[f32]) -> (Arc<Project>, ItemId, SourceMap) {
    film_at(sr, FrameRate::FPS_24, levels)
}

fn film_at(sr: u32, r: FrameRate, levels: &[f32]) -> (Arc<Project>, ItemId, SourceMap) {
    let mut p = Project::new("f");
    let dur = Tick(SECONDS * TICKS_PER_SECOND);
    let mut m = SourceMap::default();
    let mut add = |p: &mut Project, g: GeneratorSource| {
        let info = g.info().clone();
        let id = p.add_item(
            &info.name.clone(),
            Label::Iris,
            ItemKind::Media(Box::new(MediaClip {
                media: MediaRef::Generator(g.generator.clone()),
                info,
                interpret: Default::default(),
                mark_in: None,
                mark_out: None,
                markers: vec![],
                offline: false,
                proxy: None,
                identity: None,
            })),
            None,
        );
        m.0.insert(id, Arc::new(g) as Arc<dyn MediaSource>);
        id
    };
    let v = add(&mut p, GeneratorSource::new(Generator::ColorMatte { color: [0.3, 0.5, 0.7, 1.0] }, 64, 36, r, dur));
    let seq = p.new_sequence("s", SequenceSettings { width: 64, height: 36, frame_rate: r, sample_rate: sr, ..Default::default() }, 1, 1, None);
    let vi = p.make_track_item(v, TrackKind::Video, Tick::ZERO, TimeRange::new(Tick::ZERO, Tick(SECONDS * TICKS_PER_SECOND)), r).unwrap();
    p.sequence_mut(seq).unwrap().video_tracks[0].items.push(vi);
    // levels share the 5.5 s after the half second of silence
    let span = 11 * TICKS_PER_SECOND / 2 / levels.len().max(1) as i64;
    for (i, &db) in levels.iter().enumerate() {
        let a = add(&mut p, GeneratorSource::new(Generator::Tone { hz: 440.0 + 110.0 * i as f32, db }, 64, 36, r, dur));
        let at = Tick(TICKS_PER_SECOND / 2 + span * i as i64);
        let ai = p.make_track_item(a, TrackKind::Audio, at, TimeRange::new(Tick::ZERO, Tick(span)), r).unwrap();
        p.sequence_mut(seq).unwrap().audio_tracks[0].items.push(ai);
    }
    (Arc::new(p), seq, m)
}

const LEVELS: [f32; 3] = [-30.0, -8.0, -20.0];

fn wedding_master() -> FilmMaster {
    FilmMaster { target_lufs: Some(-16.0), ceiling_dbtp: -1.0, dynamics: Some(FilmDynamics::default()) }
}

/// Integrated loudness and true peak of a delivered file, read by the crate's decoders.
fn delivered(path: &str, s: &ExportSettings, p: &Project, seq: ItemId) -> (f64, f64) {
    let d = measure_delivered(path, s, p, seq).unwrap();
    (d.integrated_lufs, d.true_peak_dbtp)
}

#[test]
fn delivered_files_meet_the_bar_at_each_rate() {
    let dir = Scratch::new("rates");
    let master = wedding_master();
    for sr in [44_100, 48_000, 96_000] {
        let (p, seq, m) = film(sr, &LEVELS);
        let path = dir.path(&format!("m{sr}.aiff"));
        let s = ExportSettings { format: Format::Aiff, path: path.clone(), ..Default::default() };
        let (_, rep) = export_film(&p, seq, &s, &master, &m, &Progress::default()).unwrap();
        let rep = rep.unwrap();
        assert!(rep.passes_bar(), "{sr} Hz: {rep:?}");
        let (i, tp) = delivered(&path, &s, &p, seq);
        assert!((i + 16.0).abs() <= 0.1, "{sr} Hz: {i:.3} LUFS");
        assert!(tp <= -1.0, "{sr} Hz: {tp:.3} dBTP");
        assert!((rep.mastered.mix_lufs + 16.0).abs() > 1.0, "{sr} Hz: the mix started away from the target");
    }
}

#[test]
fn lossy_deliveries_are_measured_after_encoding() {
    let dir = Scratch::new("lossy");
    let (p, seq, m) = film(48_000, &LEVELS);
    let master = wedding_master();
    for (format, name) in [(Format::H264, "film.mp4"), (Format::Aac, "film.m4a")] {
        let path = dir.path(name);
        let s = ExportSettings { format, path: path.clone(), ..Default::default() };
        let (report, rep) = export_film(&p, seq, &s, &master, &m, &Progress::default()).unwrap();
        let rep = rep.unwrap();
        assert!(rep.passes_bar(), "{name}: {rep:?}");
        assert!(report.warnings.iter().all(|w| !w.contains("Film master")), "{name}: {:?}", report.warnings);
        let (i, tp) = delivered(&path, &s, &p, seq);
        assert!((i + 16.0).abs() <= 0.1 && tp <= -1.0, "{name}: {i:.3} LUFS {tp:.3} dBTP");
    }
}

#[test]
fn a_range_delivery_is_mastered_as_its_own_programme() {
    let dir = Scratch::new("range");
    let (p, seq, m) = film(48_000, &LEVELS);
    let master = wedding_master();
    // the quiet first level and the start of the loud one: louder or quieter than the whole film
    let range = TimeRange::new(Tick(TICKS_PER_SECOND), Tick(2 * TICKS_PER_SECOND));
    let path = dir.path("chapter.m4a");
    let s = ExportSettings { format: Format::Aac, path: path.clone(), range: Some(range), ..Default::default() };
    let (_, rep) = export_film(&p, seq, &s, &master, &m, &Progress::default()).unwrap();
    let rep = rep.unwrap();
    assert!(rep.passes_bar(), "{rep:?}");
    let (i, tp) = delivered(&path, &s, &p, seq);
    assert!((i + 16.0).abs() <= 0.1 && tp <= -1.0, "range: {i:.3} LUFS {tp:.3} dBTP");
}

#[test]
fn the_master_leaves_picture_and_timing_alone() {
    let dir = Scratch::new("picture");
    let (p, seq, m) = film(48_000, &LEVELS);
    let plain = dir.path("plain.mp4");
    let mastered = dir.path("mastered.mp4");
    let s = |path: &str| ExportSettings { format: Format::H264, path: path.to_string(), ..Default::default() };
    export(&p, seq, &s(&plain), &m, &Progress::default()).unwrap();
    export_film(&p, seq, &s(&mastered), &wedding_master(), &m, &Progress::default()).unwrap();
    let open = |path: &str| filmcraft_codecs::open_bytes(path, std::fs::read(path).unwrap().into()).unwrap();
    let (a, b) = (open(&plain), open(&mastered));
    assert_eq!(a.info().duration, b.info().duration, "same length");
    for t in [0, TICKS_PER_SECOND, 5 * TICKS_PER_SECOND] {
        let fa = a.video_frame(FrameRequest::full(Tick(t))).unwrap().to_rgba8();
        let fb = b.video_frame(FrameRequest::full(Tick(t))).unwrap().to_rgba8();
        let worst = fa.iter().zip(fb.iter()).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0);
        assert!(fa.len() == fb.len() && worst <= 2, "frame at {t} ticks differs by {worst}");
    }
    // the half second of silence ends at the same sample: the master adds no delay
    let onset = |src: &filmcraft_media::SharedSource| {
        let buf = src.audio(0, 48_000, 48_000).unwrap();
        buf.channels[0].iter().position(|s| s.abs() > 1e-3).unwrap() as i64
    };
    assert!((onset(&a) - onset(&b)).abs() <= 64, "onset {} against {}", onset(&a), onset(&b));
}

/// Poema's delivery: H.264 with the exact presentation clock on a Poema-managed sequence. The
/// master meets the bar in the delivered file and leaves the audio track's samples, priming and
/// edit exactly as the unmastered delivery writes them.
#[test]
fn poema_exact_delivery_is_mastered_with_its_presentation_unchanged() {
    let dir = Scratch::new("poema");
    for rate in [FrameRate::FPS_24, FrameRate::FPS_23_976, FrameRate::FPS_59_94] {
        let (mut p, seq, m) = film_at(48_000, rate, &LEVELS);
        Arc::make_mut(&mut p).item_mut(seq).unwrap().metadata.insert("poema.editorial.v1".into(), "{}".into());
        let s = |name: &str| ExportSettings {
            format: Format::H264,
            poema_exact_presentation: true,
            path: dir.path(&format!("{}-{name}.mp4", rate.num)),
            ..Default::default()
        };
        let (plain, mastered) = (s("plain"), s("mastered"));
        export(&p, seq, &plain, &m, &Progress::default()).unwrap();
        let (_, rep) = export_film(&p, seq, &mastered, &wedding_master(), &m, &Progress::default()).unwrap();
        assert!(rep.unwrap().passes_bar(), "{}", rate.num);
        let (i, tp) = delivered(&mastered.path, &mastered, &p, seq);
        assert!((i + 16.0).abs() <= 0.1 && tp <= -1.0, "{}: {i:.3} LUFS {tp:.3} dBTP", rate.num);
        let audio = |path: &str| {
            let file = filmcraft_isobmff::open(std::fs::read(path).unwrap()).unwrap();
            let t = &file.tracks[file.track_of_kind(filmcraft_isobmff::TrackKind::Audio).unwrap()];
            (t.samples.iter().map(|s| u64::from(s.duration)).collect::<Vec<_>>(), t.edits[0].media_time, t.edits[0].segment_duration, file.timescale)
        };
        assert_eq!(audio(&plain.path), audio(&mastered.path), "{}: the audio presentation is unchanged", rate.num);
    }
}

#[test]
fn refusals_leave_no_output() {
    let dir = Scratch::new("refuse");
    // a film with no sound to measure keeps no target: the master refuses
    let (p, seq, m) = film(48_000, &[]);
    let keep_loudness = FilmMaster { target_lufs: None, ceiling_dbtp: -1.0, dynamics: Some(FilmDynamics::default()) };
    let path = dir.path("silent.mp4");
    let s = ExportSettings { format: Format::H264, path: path.clone(), ..Default::default() };
    let e = export_film(&p, seq, &s, &keep_loudness, &m, &Progress::default()).unwrap_err();
    assert!(e.to_string().contains("silent"), "{e}");
    assert!(!std::path::Path::new(&path).exists(), "a refused export leaves no file");
    // settings outside their ranges are refused before anything is written
    let (p, seq, m) = film(48_000, &LEVELS);
    let bad = FilmMaster { target_lufs: Some(-3.0), ..wedding_master() };
    let path = dir.path("bad.m4a");
    let s = ExportSettings { format: Format::Aac, path: path.clone(), ..Default::default() };
    assert!(export_film(&p, seq, &s, &bad, &m, &Progress::default()).is_err());
    assert!(!std::path::Path::new(&path).exists());
    // a target the ceiling cannot reach: the master cannot meet the bar, nothing is delivered
    let hot = FilmMaster { target_lufs: Some(-6.0), ceiling_dbtp: -6.0, dynamics: None };
    let path = dir.path("hot.aiff");
    let s = ExportSettings { format: Format::Aiff, path: path.clone(), ..Default::default() };
    let e = export_film(&p, seq, &s, &hot, &m, &Progress::default()).unwrap_err();
    assert!(e.to_string().contains("film master"), "{e}");
    assert!(!std::path::Path::new(&path).exists());
}
