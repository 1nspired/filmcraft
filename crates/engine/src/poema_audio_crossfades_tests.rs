//! Original generated clean-join/handle/history fixtures by @1nspired.
use crate::Session;
use filmcraft_project::{ClipId, ClipIdentity, ItemId, SequenceSettings, TrackKind};
use filmcraft_time::{FrameRate, Tick, TimeRange};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
fn fixture() -> (Session, ItemId, Vec<ClipId>) {
    let mut s = Session::default();
    let (mut p, _) = crate::demo::demo_project(&s.media);
    let source = p.items.values().find(|i| i.name == "Ambient_Score.wav").unwrap().id;
    let q = p.new_sequence("Own audio joins", SequenceSettings::default(), 0, 1, None);
    let mut ids = vec![];
    for n in 0..3 {
        let mut c = p
            .make_track_item(
                source,
                TrackKind::Audio,
                Tick::from_units(n * 2, 1),
                TimeRange::new(Tick::from_units(1 + n * 2, 1), Tick::from_units(2, 1)),
                FrameRate::FPS_24,
            )
            .unwrap();
        c.identity = Some(Box::new(ClipIdentity {
            id: format!("own-crossfade-{n}"),
            parent: None,
            protection: None,
            annotations: BTreeMap::from([(
                "poema.editorial.v1".into(),
                r#"{"schema":1,"fields":["id","source_in","source_out","timeline_start","timeline_end","duration","fade_in","fade_out"],"props":{"why":"own fixture","original_author":"own"}}"#.to_string(),
            )]),
            handoff_spans: vec![],
            handoff_offset: Tick::ZERO,
        }));
        ids.push(c.id);
        p.sequence_mut(q).unwrap().audio_tracks[0].items.push(c);
    }
    s.project = Arc::new(p);
    s.state.active_sequence = Some(q);
    s.state.open_sequences = vec![q];
    (s, q, ids)
}
#[test]
fn audio_crossfades_keep_clean_geometry_and_replace_only_the_owned_side() {
    let (mut s, q, ids) = fixture();
    s.execute("poema.setAudioFades", json!({"clip":ids[0].0,"fadeIn":0.2,"fadeOut":0.3,"fadeOutCurve":"linear"})).unwrap();
    s.execute("poema.setAudioFades", json!({"clip":ids[1].0,"fadeIn":0.4,"fadeOut":0.25})).unwrap();
    let before = s.project.clone();
    s.execute("poema.audioCrossfade", json!({"outgoing":ids[0].0,"incoming":ids[1].0,"durationMs":500})).unwrap();
    let sequence = s.project.sequence(q).unwrap();
    assert_eq!(sequence.audio_crossfades.len(), 1);
    assert_eq!(sequence.audio_tracks[0].transitions.len(), 1);
    for id in &ids {
        let a = before.sequence(q).unwrap().find_item(*id).unwrap().1;
        let b = sequence.find_item(*id).unwrap().1;
        assert_eq!((a.start, a.duration, a.source_in), (b.start, b.duration, b.source_in));
    }
    assert_eq!(sequence.find_item(ids[0]).unwrap().1.effect("clip_audio_fades").unwrap().f64_at("out_seconds", Tick::ZERO), 0.0);
    assert_eq!(sequence.find_item(ids[0]).unwrap().1.effect("clip_audio_fades").unwrap().f64_at("in_seconds", Tick::ZERO), 0.2);
    s.execute("poema.audioCrossfade", json!({"outgoing":ids[0].0,"incoming":ids[1].0,"durationMs":750,"curve":"linear"})).unwrap();
    s.execute("poema.audioCrossfade", json!({"outgoing":ids[0].0,"incoming":ids[1].0,"remove":true})).unwrap();
    let mut actual = (*s.project).clone();
    actual.next_id = before.next_id;
    assert_eq!(actual, *before);
}
#[test]
fn chained_audio_join_removal_preserves_the_other_native_transition() {
    let (mut s, q, ids) = fixture();
    for pair in ids.windows(2) {
        s.execute("poema.audioCrossfade", json!({"outgoing":pair[0].0,"incoming":pair[1].0,"durationMs":500})).unwrap();
    }
    let second = s.project.sequence(q).unwrap().audio_tracks[0].transitions[1].clone();
    s.execute("poema.audioCrossfade", json!({"outgoing":ids[0].0,"incoming":ids[1].0,"remove":true})).unwrap();
    assert_eq!(s.project.sequence(q).unwrap().audio_tracks[0].transitions, [second]);
    s.project.sequence(q).unwrap().check().unwrap();
}
#[test]
fn invalid_audio_join_or_raw_edge_change_leaves_project_history_and_journal_untouched() {
    let (mut s, _, ids) = fixture();
    s.execute("poema.audioCrossfade", json!({"outgoing":ids[0].0,"incoming":ids[1].0,"durationMs":500})).unwrap();
    for params in [
        json!({"outgoing":ids[0].0,"incoming":ids[2].0,"durationMs":500}),
        json!({"outgoing":ids[0].0,"incoming":ids[1].0,"durationMs":49}),
        json!({"outgoing":ids[0].0,"incoming":ids[1].0,"durationMs":500,"curve":"wrong"}),
        json!({"outgoing":ids[0].0,"incoming":ids[1].0,"durationMs":500,"extra":true}),
    ] {
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let revision = s.revision;
        assert!(s.execute("poema.audioCrossfade", params).is_err());
        assert_eq!(s.project, before);
        assert_eq!(s.history.undo.len(), depth);
        assert_eq!(s.revision, revision);
    }
    let before = s.project.clone();
    let depth = s.history.undo.len();
    assert!(s.execute("timeline.trim", json!({"clip":ids[0].0,"edge":"out","mode":"regular","deltaFrames":-3})).is_err());
    assert_eq!(s.project, before);
    assert_eq!(s.history.undo.len(), depth);
}
#[test]
fn owned_audio_join_batches_are_single_undo_and_pushed_command() {
    let (mut s, _, ids) = fixture();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    let (_, events, _lease) = s.command_journal.subscribe().unwrap();
    let basis = s.execute("agent.snapshot", json!({})).unwrap();
    let applied=s.execute("agent.apply",json!({"token":basis["token"],"operations":[{"command":"poema.audioCrossfade","params":{"outgoing":ids[0].0,"incoming":ids[1].0,"durationMs":500}}]})).unwrap();
    assert_eq!(s.history.undo.len(), depth + 1);
    assert_eq!(events.try_iter().count(), 1);
    let basis = s.execute("agent.snapshot", json!({})).unwrap();
    s.execute("agent.undo", json!({"token":basis["token"],"commit":applied["commit"]})).unwrap();
    assert_eq!(s.project, before);
    assert_eq!(events.try_iter().count(), 1);
}
#[test]
fn native_audio_transition_and_original_fades_survive_files_and_require_extension_v7() {
    let (mut s, _, ids) = fixture();
    s.execute("poema.audioCrossfade", json!({"outgoing":ids[0].0,"incoming":ids[1].0,"durationMs":500})).unwrap();
    let bytes = filmcraft_format::try_encode_with_history(&s.project, None, None, false).unwrap();
    assert_eq!(filmcraft_format::decode(&bytes).unwrap().project, *s.project);
    let mut wire: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(wire["schema_version"], 19);
    assert_eq!(wire["poema_extension"]["version"], 7);
    wire["poema_extension"]["version"] = json!(6);
    assert!(filmcraft_format::decode(&serde_json::to_vec(&wire).unwrap()).unwrap_err().to_string().contains("version 7"));
}

#[test]
fn cancelled_audio_handle_preview_keeps_the_whole_project_undo_and_journal() {
    let (mut s, _, ids) = fixture();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    let (_, events, _lease) = s.command_journal.subscribe().unwrap();
    let basis = s.execute("agent.snapshot", json!({})).unwrap();
    let preview = s
        .execute(
            "agent.preview",
            json!({"token":basis["token"],"operations":[
                {"command":"poema.audioCrossfade","params":{"outgoing":ids[0].0,"incoming":ids[1].0,"durationMs":500}},
                {"command":"poema.audioCrossfade","params":{"outgoing":ids[0].0,"incoming":ids[1].0,"remove":true}}
            ]}),
        )
        .unwrap();
    assert_eq!(preview["changed"], false);
    s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":preview["preview"]})).unwrap();
    assert_eq!(s.project, before);
    assert_eq!(s.history.undo.len(), depth);
    assert_eq!(events.try_iter().count(), 0);
}
#[test]
fn archived_audio_join_provenance_is_required_even_with_a_clean_live_cut() {
    let (mut s, q, ids) = fixture();
    let clean = s.project.clone();
    s.execute("poema.audioCrossfade", json!({"outgoing":ids[0].0,"incoming":ids[1].0,"durationMs":500})).unwrap();
    let mut history = filmcraft_project::SequenceHistory::default();
    history
        .insert(filmcraft_project::SequenceVersion {
            project_id: "p_fixture".into(),
            sequence_id: "q_fixture".into(),
            native_sequence: q,
            version: 1,
            snapshot: s.project.clone(),
            signature: "a".repeat(64),
        })
        .unwrap();
    let bytes = filmcraft_format::try_encode_with_history(&clean, None, Some(&history), false).unwrap();
    let loaded = filmcraft_format::decode(&bytes).unwrap();
    assert_eq!(loaded.project, *clean);
    assert_eq!(loaded.history, history);
    let mut wire: Value = serde_json::from_slice(&bytes).unwrap();
    wire["poema_extension"]["version"] = json!(6);
    assert!(filmcraft_format::decode(&serde_json::to_vec(&wire).unwrap()).unwrap_err().to_string().contains("version 7"));
    let bytes = filmcraft_format::try_encode_with_history(&clean, None, None, false).unwrap();
    let mut old: Value = serde_json::from_slice(&bytes).unwrap();
    old["poema_extension"]["version"] = json!(6);
    assert_eq!(filmcraft_format::decode(&serde_json::to_vec(&old).unwrap()).unwrap().project, *clean);
}
