//! Original synthetic programme/Undo/cache fixtures by @1nspired.
use crate::Session;
use filmcraft_project::{ClipId, ClipIdentity, ItemId, ProgramExtentPolicy, ProgramTransition, SequenceSettings, TrackKind};
use filmcraft_time::{FrameRate, TICKS_PER_SECOND, Tick, TimeRange};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
fn fixture() -> (Session, ItemId, Vec<ClipId>) {
    let mut s = Session::default();
    let (mut p, _) = crate::demo::demo_project(&s.media);
    let source = p.items.values().find(|i| i.name == "Bars and Tone").unwrap().id;
    let q = p.new_sequence("Own programme transition", SequenceSettings::default(), 1, 1, None);
    let mut ids = vec![];
    for (n, start) in [0, 1, 3].into_iter().enumerate() {
        let mut c = p
            .make_track_item(source, TrackKind::Video, Tick(start * TICKS_PER_SECOND), TimeRange::new(Tick::ZERO, Tick(TICKS_PER_SECOND)), FrameRate::FPS_24)
            .unwrap();
        for e in &mut c.effects {
            filmcraft_project::resolve_auto_points(e, (1920, 1080), (1920, 1080));
        }
        c.identity = Some(Box::new(ClipIdentity {
            id: format!("own-programme-{n}"),
            parent: None,
            protection: None,
            annotations: BTreeMap::new(),
            handoff_spans: vec![],
            handoff_offset: Tick::ZERO,
        }));
        ids.push(c.id);
        p.sequence_mut(q).unwrap().video_tracks[0].items.push(c);
    }
    let audio = p.make_track_item(source, TrackKind::Audio, Tick::ZERO, TimeRange::new(Tick::ZERO, Tick(4 * TICKS_PER_SECOND)), FrameRate::FPS_24).unwrap();
    p.sequence_mut(q).unwrap().audio_tracks[0].items.push(audio);
    p.sequence_mut(q).unwrap().program_extent = Some(ProgramExtentPolicy::Poema);
    s.project = Arc::new(p);
    s.state.active_sequence = Some(q);
    s.state.open_sequences = vec![q];
    (s, q, ids)
}
#[test]
fn replacing_and_removing_a_native_dip_preserves_geometry_and_undo_ownership() {
    let (mut s, q, ids) = fixture();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    let (_, events, _lease) = s.command_journal.subscribe().unwrap();
    let first = s.execute("poema.programDip", json!({"outgoing":ids[0].0,"incoming":ids[1].0,"durationMs":500})).unwrap();
    let after = s.project.clone();
    let mut expected = before.sequence(q).unwrap().clone();
    expected.program_transitions = after.sequence(q).unwrap().program_transitions.clone();
    assert_eq!(after.sequence(q).unwrap(), &expected);
    assert_eq!(s.history.undo.len(), depth + 1);
    let second = s.execute("poema.programDip", json!({"outgoing":ids[0].0,"incoming":ids[1].0,"durationMs":1000})).unwrap();
    assert_ne!(first["transitionId"], second["transitionId"]);
    assert_eq!(s.project.sequence(q).unwrap().program_transitions.len(), 1);
    let updated = s.project.clone();
    s.execute("poema.programDip", json!({"outgoing":ids[0].0,"incoming":ids[1].0,"remove":true})).unwrap();
    assert!(s.project.sequence(q).unwrap().program_transitions.is_empty());
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, updated);
    s.execute("edit.redo", json!({})).unwrap();
    for command in ["poema.programDip", "poema.programDip", "poema.programDip", "edit.undo", "edit.redo"] {
        assert_eq!(events.try_recv().unwrap()["command"], command);
    }
    assert!(events.try_recv().is_err());
}
#[test]
fn a_terminal_envelope_tracks_native_edges_and_invalid_deletion_rolls_back() {
    let (mut s, q, ids) = fixture();
    s.execute("poema.programFade", json!({"clip":ids[1].0,"durationMs":500})).unwrap();
    let before = s.project.clone();
    let visual = filmcraft_render::preview::video_segments(&s.project, q);
    let audio = filmcraft_render::preview::audio_segments(&s.project, q);
    s.execute("timeline.trim", json!({"clip":ids[1].0,"edge":"out","mode":"regular","deltaFrames":-3})).unwrap();
    let current = s.project.sequence(q).unwrap();
    let f = &current.program_transitions[0];
    assert_eq!(f.window(current).unwrap().1, current.video_tracks[0].items[1].end());
    assert_eq!(ProgramTransition::picture_gain(current, Tick(2 * TICKS_PER_SECOND)), 0.0);
    assert_eq!(ProgramTransition::audio_gain(current, Tick(2 * TICKS_PER_SECOND)), 0.0);
    assert_eq!(ProgramTransition::audio_gain(current, Tick(3 * TICKS_PER_SECOND)), 1.0);
    assert_ne!(filmcraft_render::preview::video_segments(&s.project, q), visual);
    assert_ne!(filmcraft_render::preview::audio_segments(&s.project, q), audio);
    let trimmed = s.project.clone();
    s.execute("timeline.select", json!({"clips":[ids[1].0]})).unwrap();
    assert!(s.execute("edit.clear", json!({})).is_err());
    assert_eq!(s.project, trimmed);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, before);
    assert_eq!(filmcraft_render::preview::video_segments(&s.project, q), visual);
    assert_eq!(filmcraft_render::preview::audio_segments(&s.project, q), audio);
}
#[test]
fn invalid_programme_requests_never_allocate_history_or_replace_a_valid_envelope() {
    let (mut s, q, ids) = fixture();
    s.execute("poema.programFade", json!({"clip":ids[1].0,"durationMs":500})).unwrap();
    for (cmd, request) in [
        ("poema.programDip", json!({"outgoing":ids[0].0,"incoming":ids[2].0,"durationMs":500})),
        ("poema.programFade", json!({"clip":ids[0].0,"durationMs":500})),
        ("poema.programFade", json!({"clip":ids[1].0,"durationMs":10001})),
        ("poema.programDip", json!({"outgoing":ids[0].0,"incoming":ids[1].0,"durationMs":3000})),
        ("poema.programFade", json!({"clip":ids[1].0,"durationMs":500,"extra":true})),
    ] {
        let before = s.project.clone();
        let depth = s.history.undo.len();
        assert!(s.execute(cmd, request).is_err());
        assert_eq!(s.project, before);
        assert_eq!(s.history.undo.len(), depth);
    }
    let mut p = (*s.project).clone();
    p.sequence_mut(q).unwrap().video_tracks[0].locked = true;
    s.project = Arc::new(p);
    let before = s.project.clone();
    assert!(s.execute("poema.programFade", json!({"clip":ids[1].0,"remove":true})).is_err());
    assert_eq!(s.project, before);
}
#[test]
fn programme_envelopes_survive_native_files_and_cannot_be_mislabeled_as_v5() {
    let (mut s, _, ids) = fixture();
    s.execute("poema.programDip", json!({"outgoing":ids[0].0,"incoming":ids[1].0,"durationMs":500})).unwrap();
    s.execute("poema.programFade", json!({"clip":ids[1].0,"durationMs":500})).unwrap();
    let bytes = filmcraft_format::try_encode_with_history(&s.project, None, None, false).unwrap();
    assert_eq!(filmcraft_format::decode(&bytes).unwrap().project, *s.project);
    let mut wire: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(wire["schema_version"], 19);
    assert_eq!(wire["poema_extension"]["version"], 7);
    wire["poema_extension"]["version"] = json!(5);
    assert!(filmcraft_format::decode(&serde_json::to_vec(&wire).unwrap()).unwrap_err().to_string().contains("version 6"));
}

#[test]
fn a_cancelled_programme_preview_does_not_publish_allocator_noise_or_undo() {
    let (mut s, _, ids) = fixture();
    let before = s.project.clone();
    let revision = s.revision;
    let depth = s.history.undo.len();
    let (_, events, _lease) = s.command_journal.subscribe().unwrap();
    let basis = s.execute("agent.snapshot", json!({})).unwrap();
    let preview = s
        .execute(
            "agent.preview",
            json!({"token":basis["token"],"operations":[
                {"command":"poema.programDip","params":{"outgoing":ids[0].0,"incoming":ids[1].0,"durationMs":500}},
                {"command":"poema.programDip","params":{"outgoing":ids[0].0,"incoming":ids[1].0,"remove":true}}
            ]}),
        )
        .unwrap();
    assert_eq!(preview["changed"], false);
    let result = s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":preview["preview"]})).unwrap();
    assert_eq!(result["changed"], false);
    assert_eq!(s.project, before);
    assert_eq!(s.revision, revision);
    assert_eq!(s.history.undo.len(), depth);
    assert!(events.try_recv().is_err());
}
