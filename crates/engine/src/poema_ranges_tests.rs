//! Original synthetic programme/range regression fixtures by @1nspired.
use crate::Session;
use filmcraft_project::{AudioWindow, ClipId, ComponentLinks, ProgramExtentPolicy};
use filmcraft_time::{TICKS_PER_SECOND, Tick};
use serde_json::json;
use std::sync::Arc;
fn fixture() -> (Session, u64, u64) {
    let mut s = Session::default();
    let (mut p, id) = crate::demo::demo_project(&s.media);
    let q = p.sequence_mut(id).unwrap();
    let v = q.video_tracks[0].items[0].clone();
    let a = q.audio_tracks[0].items[0].clone();
    for t in q.all_tracks_mut() {
        t.items.clear();
        t.transitions.clear();
        t.locked = false;
    }
    q.program_extent = Some(ProgramExtentPolicy::Poema);
    q.settings.frame_rate = filmcraft_time::FrameRate::FPS_24;
    q.caption_tracks.clear();
    let mut v = v;
    v.start = Tick::ZERO;
    v.duration = Tick(4 * TICKS_PER_SECOND);
    v.source_in = Tick::ZERO;
    v.source_end_offset = Tick::ZERO;
    v.link = None;
    let mut a = a;
    a.start = Tick::ZERO;
    a.duration = v.duration;
    a.source_in = Tick::ZERO;
    a.source_end_offset = Tick::ZERO;
    a.link = None;
    for c in [&mut v, &mut a] {
        c.identity = Some(Box::new(filmcraft_project::ClipIdentity {
            id: format!("own-{}", c.id.0),
            parent: None,
            protection: None,
            annotations: std::collections::BTreeMap::new(),
            handoff_spans: vec![filmcraft_project::HandoffSpan {
                carrier: "poema:sel_own poema:bite_own".into(),
                source_in: Tick::ZERO,
                source_out: Tick(4 * TICKS_PER_SECOND),
            }],
            handoff_offset: Tick::ZERO,
        }));
    }
    let ids = (v.id.0, a.id.0);
    q.video_tracks[0].items.push(v);
    q.audio_tracks[0].items.push(a);
    s.project = Arc::new(p);
    s.state.active_sequence = Some(id);
    s.execute(
        "poema.linkComponents",
        json!({"clips":[ids.0,ids.1],"id":"own-range","syncOffsets":{ids.1.to_string():"254016000"},"provenance":{"source":"own-synthetic"}}),
    )
    .unwrap();
    (s, ids.0, ids.1)
}
#[test]
fn canonical_range_cuts_native_geometry_rebuilds_both_relationships_and_undo_redo() {
    for ripple in [false, true] {
        let (mut s, v, a) = fixture();
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let seq = s.state.active_sequence.unwrap();
        let (_, events, _lease) = s.command_journal.subscribe().unwrap();
        let result =
            s.execute("poema.exciseRange", json!({"start":TICKS_PER_SECOND.to_string(),"end":(2*TICKS_PER_SECOND).to_string(),"ripple":ripple})).unwrap();
        assert_eq!(result["fragments"].as_array().unwrap().len(), 4);
        let q = s.project.sequence(seq).unwrap();
        for original in [v, a] {
            let rows = result["fragments"].as_array().unwrap().iter().filter(|r| r["original"] == original).collect::<Vec<_>>();
            assert_eq!(rows.len(), 2);
            let first = q.find_item(ClipId(rows[0]["clip"].as_u64().unwrap())).unwrap().1;
            let second = q.find_item(ClipId(rows[1]["clip"].as_u64().unwrap())).unwrap().1;
            assert_eq!((first.start, first.duration, first.source_in), (Tick::ZERO, Tick(TICKS_PER_SECOND), Tick::ZERO));
            assert_eq!(
                (second.start, second.duration, second.source_in),
                (Tick(if ripple { TICKS_PER_SECOND } else { 2 * TICKS_PER_SECOND }), Tick(2 * TICKS_PER_SECOND), Tick(2 * TICKS_PER_SECOND))
            );
        }
        let links = ComponentLinks::read(&s.project, seq).unwrap().unwrap();
        assert_eq!(links.groups.len(), 2);
        assert_eq!(links.groups[0].id, "own-range");
        assert_eq!(links.groups[1].id, "own-range_2");
        links.check(q).unwrap();
        for group in &links.groups {
            let sound = group.members.iter().find(|k| group.sync_offsets[*k] != "0").unwrap();
            assert_eq!(group.sync_offsets[sound], "254016000");
            assert_eq!(group.offsets[sound], "-254016000");
            assert_eq!(group.provenance, json!({"source":"own-synthetic"}));
        }
        assert_eq!(s.history.undo.len(), depth + 1);
        assert_eq!(events.try_recv().unwrap()["command"], "poema.exciseRange");
        assert!(events.try_recv().is_err());
        let after = s.project.clone();
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, before);
        s.execute("edit.redo", json!({})).unwrap();
        assert_eq!(s.project, after);
        let bytes = filmcraft_format::try_encode_with_history(&s.project, None, None, false).unwrap();
        assert_eq!(filmcraft_format::decode(&bytes).unwrap().project, *after);
    }
}
#[test]
fn source_anchored_range_fades_continue_phase_while_ordinary_fades_shorten() {
    let (mut s, _, a) = fixture();
    let seq = s.state.active_sequence.unwrap();
    let mut p = (*s.project).clone();
    let c = p.sequence_mut(seq).unwrap().find_item_mut(ClipId(a)).unwrap().1;
    let mut identity = c.identity.clone().unwrap();
    identity.annotations.insert("poema.editorial.v1".into(), json!({"fields":["fade_in_elapsed","fade_out_remaining"]}).to_string());
    c.identity = Some(identity);
    c.effects.push(AudioWindow { input: 3.0, output: 3.0, in_source: -0.25, out_source: 4.25, in_linear: true, out_linear: false }.effect().unwrap());
    s.project = Arc::new(p);
    s.execute("poema.exciseRange", json!({"start":TICKS_PER_SECOND.to_string(),"end":(2*TICKS_PER_SECOND).to_string(),"ripple":true})).unwrap();
    let q = s.project.sequence(seq).unwrap();
    let pieces = &q.audio_tracks[0].items;
    assert_eq!(pieces.len(), 2);
    let left = AudioWindow::from_effect(pieces[0].effect("clip_audio_window").unwrap()).unwrap();
    let right = AudioWindow::from_effect(pieces[1].effect("clip_audio_window").unwrap()).unwrap();
    assert_eq!((left.in_source, left.out_source, left.input, left.output), (-0.25, 4.25, 3.0, 3.0));
    assert_eq!((right.in_source, right.out_source, right.input, right.output), (-0.25, 6.25, 3.0, 3.0));
    let (mut s, _, a) = fixture();
    s.execute("poema.setAudioFades", json!({"clip":a,"fadeIn":3.0,"fadeOut":3.0})).unwrap();
    s.execute("poema.exciseRange", json!({"start":TICKS_PER_SECOND.to_string(),"end":(2*TICKS_PER_SECOND).to_string(),"ripple":false})).unwrap();
    let q = s.project.sequence(s.state.active_sequence.unwrap()).unwrap();
    let audio = &q.audio_tracks[0].items;
    assert_eq!(audio[0].effect("clip_audio_fades").unwrap().f64_at("out_seconds", Tick::ZERO), 0.0);
    assert_eq!(audio[1].effect("clip_audio_fades").unwrap().f64_at("in_seconds", Tick::ZERO), 1.0);
}
#[test]
fn bad_ranges_and_late_locked_tracks_leave_project_history_allocator_and_journal_untouched() {
    let (mut s, _, _) = fixture();
    let seq = s.state.active_sequence.unwrap();
    for value in [
        json!({"start":"1","end":TICKS_PER_SECOND.to_string(),"ripple":true}),
        json!({"start":"0","end":"0","ripple":false}),
        json!({"start":"0","end":(5*TICKS_PER_SECOND).to_string(),"ripple":false}),
    ] {
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let (_, events, _lease) = s.command_journal.subscribe().unwrap();
        assert!(s.execute("poema.exciseRange", value).is_err());
        assert_eq!(s.project, before);
        assert_eq!(s.history.undo.len(), depth);
        assert!(events.try_recv().is_err());
    }
    let mut p = (*s.project).clone();
    p.sequence_mut(seq).unwrap().audio_tracks[0].locked = true;
    s.project = Arc::new(p);
    let before = s.project.clone();
    let depth = s.history.undo.len();
    assert!(s.execute("poema.exciseRange", json!({"start":"0","end":TICKS_PER_SECOND.to_string(),"ripple":true})).unwrap_err().to_string().contains("locked"));
    assert_eq!(s.project, before);
    assert_eq!(s.history.undo.len(), depth);
}

// A speech cut can retain sub-microsecond source precision independently of
// its frame-based record duration. The default range contract stays strict.
#[test]
fn saved_source_precision_is_opt_in_bounded_native_and_undoable() {
    for residual in [-508032, -1, 1, 508032, 508033] {
        let (mut s, v, a) = fixture();
        let seq = s.state.active_sequence.unwrap();
        let mut p = (*s.project).clone();
        for id in [v, a] {
            p.sequence_mut(seq).unwrap().find_item_mut(ClipId(id)).unwrap().1.source_end_offset = Tick(residual);
        }
        s.project = Arc::new(p);
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let params = json!({"start":TICKS_PER_SECOND.to_string(),"end":(2*TICKS_PER_SECOND).to_string(),"ripple":true});
        assert!(s.execute("poema.exciseRange", params.clone()).is_err());
        assert_eq!(s.project, before);
        assert_eq!(s.history.undo.len(), depth);
        let mut opted = params;
        opted["sourcePrecision"] = json!(true);
        if residual == 508033 {
            assert!(s.execute("poema.exciseRange", opted).is_err());
            assert_eq!(s.project, before);
            assert_eq!(s.history.undo.len(), depth);
        } else {
            let receipt = s.execute("poema.exciseRange", opted).unwrap();
            assert_eq!(receipt["fragments"].as_array().unwrap().len(), 4);
            let q = s.project.sequence(seq).unwrap();
            for original in [v, a] {
                let rows = receipt["fragments"].as_array().unwrap().iter().filter(|r| r["original"] == original).collect::<Vec<_>>();
                let first = q.find_item(ClipId(rows[0]["clip"].as_u64().unwrap())).unwrap().1;
                let second = q.find_item(ClipId(rows[1]["clip"].as_u64().unwrap())).unwrap().1;
                assert_eq!(first.start, Tick::ZERO);
                assert_eq!(first.duration, Tick(TICKS_PER_SECOND));
                assert_eq!(second.start, Tick(TICKS_PER_SECOND));
                assert_eq!(second.source_in, Tick(2 * TICKS_PER_SECOND));
                assert_eq!(second.source_out(), Tick(4 * TICKS_PER_SECOND + residual));
            }
            s.execute("edit.undo", json!({})).unwrap();
            assert_eq!(s.project, before);
        }
    }
}

#[test]
fn saved_audio_record_precision_stays_independent_of_camera_frames() {
    for rate in [filmcraft_time::FrameRate::FPS_24, filmcraft_time::FrameRate::FPS_23_976, filmcraft_time::FrameRate::FPS_59_94] {
        let (mut s, _, audio) = fixture();
        let seq = s.state.active_sequence.unwrap();
        let mut p = (*s.project).clone();
        let q = p.sequence_mut(seq).unwrap();
        q.settings.frame_rate = rate;
        // Records of the camera stay on this sequence's grid; this synthetic
        // independent recording keeps its constructor's saved milliseconds.
        q.video_tracks[0].items[0].duration = rate.tick_of(96);
        let a = q.find_item_mut(ClipId(audio)).unwrap().1;
        a.duration = Tick(4379 * TICKS_PER_SECOND / 1000);
        s.project = Arc::new(p);
        let before = s.project.clone();
        let (start, end) = (rate.tick_of(31), rate.tick_of(34));
        let raw = 4379.0 / 1000.0 - end.seconds();
        let edge = rate.snap_nearest(Tick((raw * TICKS_PER_SECOND as f64).round() as i64));
        let expected = if (raw - edge.seconds()).abs() < 1e-6 {
            edge
        } else {
            Tick((format!("{raw:.6}").parse::<f64>().unwrap() * TICKS_PER_SECOND as f64).round() as i64)
        };
        let receipt =
            s.execute("poema.exciseRange", json!({"start":start.0.to_string(),"end":end.0.to_string(),"ripple":true,"sourcePrecision":true})).unwrap();
        let rows = receipt["fragments"].as_array().unwrap().iter().filter(|r| r["original"] == audio).collect::<Vec<_>>();
        let q = s.project.sequence(seq).unwrap();
        let second = q.find_item(ClipId(rows[1]["clip"].as_u64().unwrap())).unwrap().1;
        assert_eq!(second.start, start);
        assert_eq!(second.duration, expected);
        assert_eq!(second.source_out(), Tick(4379 * TICKS_PER_SECOND / 1000));
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, before);
    }
}

#[test]
fn speech_precision_uses_native_source_fades_without_inventing_editorial_continuations() {
    let (mut s, _, audio) = fixture();
    s.execute("poema.setAudioFades", json!({"clip":audio,"fadeIn":0.15,"fadeOut":0.25})).unwrap();
    let before = s.project.clone();
    let seq = s.state.active_sequence.unwrap();
    let rate = s.active_sequence().unwrap().settings.frame_rate;
    let receipt = s
        .execute("poema.exciseRange", json!({"start":rate.tick_of(31).0.to_string(),"end":rate.tick_of(34).0.to_string(),"ripple":true,"sourcePrecision":true}))
        .unwrap();
    let rows = receipt["fragments"].as_array().unwrap().iter().filter(|r| r["original"] == audio).collect::<Vec<_>>();
    for (i, row) in rows.iter().enumerate() {
        let c = s.project.sequence(seq).unwrap().find_item(ClipId(row["clip"].as_u64().unwrap())).unwrap().1;
        assert!(c.effect("clip_audio_fades").is_none());
        let w = AudioWindow::from_effect(c.effect("clip_audio_window").unwrap()).unwrap();
        assert_eq!(w.input, if i == 0 { 0.15 } else { 0.0 });
        assert_eq!(w.output, if i == 0 { 0.0 } else { 0.25 });
        assert_eq!(w.in_source, c.source_in.seconds());
        assert_eq!(w.out_source, c.source_out().seconds());
        assert!(c.identity.as_ref().unwrap().annotations.is_empty());
    }
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, before);
}
