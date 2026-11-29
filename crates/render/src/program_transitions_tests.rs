//! Original generated colour mattes and analytic sound by @1nspired. No files
//! from another app: fixtures are constructed here from our own numbers.
use super::support::{Rig, SR};
use crate::ItemId;
use filmcraft_media::{Generator, MediaSource, generators::GeneratorSource};
use filmcraft_project::{ClipId, ItemKind, Label, MediaClip, MediaRef, ProgramExtentPolicy, ProgramTransition, SequenceSettings, Track, TrackId, TrackKind};
use filmcraft_time::{FrameRate, TICKS_PER_SECOND, Tick, TimeRange};
use std::sync::Arc;
const RATE: FrameRate = FrameRate::FPS_24;
fn time(s: f64) -> Tick {
    Tick((s * TICKS_PER_SECOND as f64).round() as i64)
}
fn matte(r: &mut Rig, color: [f32; 4]) -> ItemId {
    let generator = GeneratorSource::new(Generator::ColorMatte { color }, 8, 8, RATE, time(10.0));
    let id = r.p.add_item(
        "Own synthetic matte",
        Label::Iris,
        ItemKind::Media(Box::new(MediaClip {
            media: MediaRef::Generator(generator.generator.clone()),
            info: generator.info().clone(),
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
    r.map.0.insert(id, Arc::new(generator));
    id
}
fn picture(r: &mut Rig, seq: ItemId, track: usize, source: ItemId, at: f64, duration: f64) -> ClipId {
    let mut c = r.p.make_track_item(source, TrackKind::Video, time(at), TimeRange::new(Tick::ZERO, time(duration)), RATE).unwrap();
    c.scale_to_frame = true;
    let id = c.id;
    r.p.sequence_mut(seq).unwrap().video_tracks[track].items.push(c);
    id
}
fn fixture() -> (Rig, Vec<ClipId>) {
    let mut r = Rig::new(&[|_, _| 0.125, |_, _| 0.25]);
    let v1 = TrackId(r.p.alloc_id());
    let v2 = TrackId(r.p.alloc_id());
    let q = r.p.sequence_mut(r.seq).unwrap();
    q.settings.width = 8;
    q.settings.height = 8;
    q.program_extent = Some(ProgramExtentPolicy::Poema);
    q.video_tracks = vec![Track::new(v1, TrackKind::Video, "Own spine".into()), Track::new(v2, TrackKind::Video, "Own overlay".into())];
    let white = matte(&mut r, [1.0, 1.0, 1.0, 1.0]);
    let blue = matte(&mut r, [0.0, 0.0, 1.0, 1.0]);
    let seq = r.seq;
    let ids = vec![picture(&mut r, seq, 0, white, 0.0, 1.0), picture(&mut r, seq, 0, white, 1.0, 1.0), picture(&mut r, seq, 0, white, 3.0, 1.0)];
    picture(&mut r, seq, 1, blue, 0.0, 4.0);
    (r, ids)
}
fn add_envelopes(r: &mut Rig, ids: &[ClipId]) {
    r.p.sequence_mut(r.seq).unwrap().program_transitions = vec![
        ProgramTransition::Dip { id: "own_dip".into(), outgoing: ids[0], incoming: ids[1], duration_ms: 500 },
        ProgramTransition::Fade { id: "own_fade".into(), clip: ids[1], duration_ms: 500 },
    ];
}
#[test]
fn the_final_picture_including_overlays_fades_on_cpu_gpu_plans_and_inside_nests() {
    let (mut r, ids) = fixture();
    add_envelopes(&mut r, &ids);
    for (at, expected) in [(0.75, 1.0), (0.875, 0.5), (1.0, 0.0), (1.125, 0.5), (1.25, 1.0), (1.75, 0.5), (2.0, 0.0), (2.5, 0.0), (3.0, 1.0)] {
        let image = crate::render_sequence(&r.p, r.seq, time(at), Default::default(), &r.map);
        assert!((image.get(4, 4)[2] - expected).abs() < 1e-5, "at {at}: {:?}", image.get(4, 4));
        assert!(image.get(4, 4)[0].abs() < 1e-5, "overlay stays blue, not a faded spine under an unmodified overlay");
        let plan = crate::plan::plan_frame(&r.p, r.seq, time(at), Default::default(), crate::plan::DeviceCaps::ALL, &r.map);
        assert_eq!(crate::plan::execute_cpu(&plan), image);
        if expected < 1.0 {
            assert!(matches!(plan, crate::plan::FramePlan::Image(_)));
        }
    }
    let parent = r.p.new_sequence("Own nest", SequenceSettings { width: 8, height: 8, ..Default::default() }, 2, 0, None);
    let red = matte(&mut r, [1.0, 0.0, 0.0, 1.0]);
    picture(&mut r, parent, 0, red, 0.0, 4.0);
    let child = r.seq;
    picture(&mut r, parent, 1, child, 0.0, 4.0);
    let plan = crate::plan::plan_frame(&r.p, parent, time(2.5), Default::default(), crate::plan::DeviceCaps::ALL, &r.map);
    let image = crate::plan::execute_cpu(&plan);
    assert!(image.get(4, 4)[..3].iter().all(|v| v.abs() < 1e-6), "the child's held programme black is opaque over the parent red");
}
#[test]
fn the_terminal_envelope_is_per_output_sample_after_the_complete_master_mix() {
    let (mut r, ids) = fixture();
    r.p.sequence_mut(r.seq).unwrap().master_volume_db = -6.0;
    let start = SR * 7 / 4;
    let count = (SR * 3 / 2) as usize;
    let plain = r.mix(start, count);
    add_envelopes(&mut r, &ids);
    let actual = r.mix_cut(start, count, &[97, 31, 509], None);
    for channel in 0..2 {
        for (i, value) in actual[channel].iter().enumerate() {
            let seconds = (start + i as i64) as f64 / SR as f64;
            let gain = if seconds < 2.0 {
                (2.0 - seconds) / 0.5
            } else if seconds < 3.0 {
                0.0
            } else {
                1.0
            };
            assert!((value - plain[channel][i] * gain as f32).abs() < 1e-6, "sample {i} at {seconds}");
        }
    }
    let during_dip = r.mix(SR, 64);
    assert!(during_dip.iter().flatten().all(|v| v.abs() > 0.1), "a picture-only dip does not duck the mix");
}
#[test]
fn preview_audio_depends_on_picture_endpoints_and_fade_removal_restores_the_hash() {
    let (mut r, ids) = fixture();
    let plain = crate::preview::audio_segments(&r.p, r.seq);
    add_envelopes(&mut r, &ids);
    let faded = crate::preview::audio_segments(&r.p, r.seq);
    assert_ne!(plain, faded);
    let q = r.p.sequence_mut(r.seq).unwrap();
    q.video_tracks[0].items[1].duration -= RATE.tick_of(3);
    let shifted = crate::preview::audio_segments(&r.p, r.seq);
    assert_ne!(faded, shifted, "audio media is unchanged but the master envelope moved");
    r.p.sequence_mut(r.seq).unwrap().program_transitions.clear();
    assert_eq!(crate::preview::audio_segments(&r.p, r.seq), plain);
}
