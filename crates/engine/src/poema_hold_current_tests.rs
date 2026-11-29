//! Original generated held-current lifecycle fixtures by @1nspired.
use crate::Session;
use filmcraft_project::{ClipId, ItemId, Project};
use serde_json::{Value, json};
use std::sync::Arc;
fn fixture() -> (Session, ItemId, ClipId, Arc<Project>) {
    fixture_with_foreground(false)
}
fn fixture_with_foreground(inactive: bool) -> (Session, ItemId, ClipId, Arc<Project>) {
    let mut s = Session::default();
    let (mut p, q) = crate::demo::demo_project(&s.media);
    let source = p.items.values().find(|i| i.name == "Bars and Tone").unwrap().id;
    let seq = p.sequence_mut(q).unwrap();
    for t in seq.all_tracks_mut() {
        t.items.clear();
        t.transitions.clear();
    }
    let settings = seq.settings.clone();
    let meta = json!({"schema":1,"project_id":"p_current","sequence_id":"q_current","root":{"version":0,"author":"agent"},"fields":["version","author"],"settings":{"width":settings.width,"height":settings.height,"fps":settings.frame_rate.as_f64()},"tracks":{},"assets":{},"links":{}});
    p.items.get_mut(&q).unwrap().metadata.insert(crate::poema_metadata::KEY.into(), meta.to_string());
    let foreground = if inactive { p.new_sequence("Unrelated foreground", settings.clone(), 1, 1, None) } else { q };
    s.project = Arc::new(p);
    s.state.active_sequence = Some(foreground);
    let standing = s.project.clone();
    let mut next = meta;
    next["root"]["version"] = json!(1);
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    let preview=s.execute("agent.previewProject",json!({"token":read["token"],"scopes":[{"sequence":q.0,"operations":[{"command":"timeline.place","params":{"item":source.0,"track":"V1","time":0,"sourceIn":0,"duration":settings.frame_rate.frame_duration().0*24,"video":true,"audio":false}},{"command":"poema.setSequenceMetadata","params":{"metadata":next}}]}],"archiveScopes":[q.0]})).unwrap();
    s.execute("agent.commitPreview", json!({"token":read["token"],"preview":preview["preview"]})).unwrap();
    let clip = s.project.sequence(q).unwrap().video_tracks[0].items[0].id;
    (s, q, clip, standing)
}
fn request(s: &mut Session, q: ItemId) -> Value {
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    json!({"token":read["token"],"sequence":q.0,"version":1,"standingVersion":0,"receipt":{"created":"2026-11-29T14:04:00Z","placed":1,"slots":1,"assembly":true}})
}
#[test]
fn published_finish_holds_over_empty_zero_and_keeps_both_graphs_through_owned_undo_and_file_roundtrip() {
    let (mut s, q, clip, standing) = fixture();
    let candidate = s.project.clone();
    let archive = s.sequence_history.clone();
    let depth = s.history.undo.len();
    let next_id = s.project.next_id;
    s.state.selection = vec![clip];
    let (_, events, _lease) = s.command_journal.subscribe().unwrap();
    let params = request(&mut s, q);
    let held = s.execute("agent.holdCurrent", params).unwrap();
    assert_eq!(held["version"], 1);
    assert_eq!(held["standingVersion"], 0);
    assert_eq!(s.project.sequence(q), standing.sequence(q));
    assert_eq!(s.project.next_id, next_id);
    assert!(s.state.selection.is_empty());
    assert_eq!(s.state.active_sequence, Some(q));
    assert_eq!(s.history.undo.len(), depth + 1);
    assert_eq!(events.try_iter().count(), 1);
    assert_eq!(s.sequence_history, archive);
    let restored = s.project.clone();
    let bytes = filmcraft_format::try_encode_with_history(&s.project, None, Some(&s.sequence_history), false).unwrap();
    let loaded = filmcraft_format::decode(&bytes).unwrap();
    assert_eq!(loaded.project, *restored);
    assert_eq!(loaded.history, *archive);
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    s.execute("agent.undo", json!({"token":read["token"],"commit":held["native"]["commit"]})).unwrap();
    assert_eq!(s.project, candidate);
    assert_eq!(s.sequence_history, archive);
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    s.execute("agent.redo", json!({"token":read["token"],"commit":held["native"]["commit"]})).unwrap();
    assert_eq!(s.project, restored);
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    s.execute("agent.approveHeld", json!({"token":read["token"],"sequence":q.0})).unwrap();
    assert_eq!(s.project.sequence(q), candidate.sequence(q));
    assert_eq!(s.project.next_id, next_id);
    let info = s.execute("poema.versionInfo", json!({"sequence":q.0})).unwrap();
    assert_eq!(info["currentVersion"], 1);
    assert_eq!(info["nextVersion"], 2);
}
#[test]
fn declining_published_finish_preserves_standing_zero_and_can_undo_the_decision() {
    let (mut s, q, _, standing) = fixture();
    let p = request(&mut s, q);
    s.execute("agent.holdCurrent", p).unwrap();
    let held = s.project.clone();
    let archive = s.sequence_history.clone();
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    let done = s.execute("agent.discardHeld", json!({"token":read["token"],"sequence":q.0})).unwrap();
    assert_eq!(done["approved"], false);
    assert_eq!(s.project.sequence(q), standing.sequence(q));
    assert_eq!(s.sequence_history, archive);
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    s.execute("agent.undo", json!({"token":read["token"],"commit":done["native"]["commit"]})).unwrap();
    assert_eq!(s.project, held);
    let info = s.execute("poema.versionInfo", json!({"sequence":q.0})).unwrap();
    assert_eq!(info["nextVersion"], 2);
}
#[test]
fn current_hold_refuses_wrong_versions_foreign_addresses_extra_graphs_and_missing_history_without_a_prefix() {
    for case in ["wrong-current", "not-older", "missing-address", "replacement", "missing-history"] {
        let (mut s, q, _, _) = fixture();
        let mut p = request(&mut s, q);
        match case {
            "wrong-current" => p["version"] = json!(9),
            "not-older" => p["standingVersion"] = json!(1),
            "missing-address" => p["sequence"] = json!(u64::MAX),
            "replacement" => p["project"] = json!({}),
            _ => {
                Arc::make_mut(&mut s.sequence_history).versions.get_mut("p_current|q_current").unwrap().remove(&0);
            }
        }
        let before = s.project.clone();
        let history = s.sequence_history.clone();
        let depth = s.history.undo.len();
        let rev = s.revision;
        assert!(s.execute("agent.holdCurrent", p).is_err(), "{case}");
        assert_eq!(s.project, before);
        assert_eq!(s.sequence_history, history);
        assert_eq!(s.history.undo.len(), depth);
        assert_eq!(s.revision, rev);
    }
}
#[test]
fn a_changed_current_cut_or_later_editor_change_never_gets_silently_replaced() {
    let (mut s, q, clip, _) = fixture();
    s.execute("timeline.trim", json!({"clip":clip.0,"edge":"out","deltaFrames":-1})).unwrap();
    let before = s.project.clone();
    let p = request(&mut s, q);
    let depth = s.history.undo.len();
    assert!(s.execute("agent.holdCurrent", p).unwrap_err().to_string().contains("diverged"));
    assert_eq!(s.project, before);
    assert_eq!(s.history.undo.len(), depth);
    let (mut s, q, _, _) = fixture();
    let p = request(&mut s, q);
    s.execute("agent.holdCurrent", p).unwrap();
    s.execute("file.newSequence", json!({"name":"Unrelated editor allocation"})).unwrap();
    let before = s.project.clone();
    let history = s.sequence_history.clone();
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    assert!(s.execute("agent.approveHeld", json!({"token":read["token"],"sequence":q.0})).unwrap_err().to_string().contains("changed since proposal"));
    assert_eq!(s.project, before);
    assert_eq!(s.sequence_history, history);
}
#[test]
fn holding_an_inactive_current_version_preserves_the_foreground_and_unrelated_sequence() {
    let (mut s, q, _, _) = fixture_with_foreground(true);
    let other = s.state.active_sequence.unwrap();
    let before = s.project.sequence(other).unwrap().clone();
    let state = crate::native_document::bounded_json(&s.state).unwrap();
    let p = request(&mut s, q);
    s.execute("agent.holdCurrent", p).unwrap();
    assert_eq!(s.state.active_sequence, Some(other));
    assert_eq!(s.project.sequence(other), Some(&before));
    assert_eq!(crate::native_document::bounded_json(&s.state).unwrap(), state);
}

#[test]
fn a_bounds_safe_older_archive_with_unowned_overlap_is_not_restored_as_a_new_edit() {
    let (mut s, q, _, _) = fixture();
    let (old, old_q) = crate::demo::demo_project(&s.media);
    let ids: Vec<_> = old.sequence(old_q).unwrap().video_tracks.iter().flat_map(|t| t.items.iter().map(|c| c.id)).take(2).collect();
    assert_eq!(ids.len(), 2);
    let mut damaged = (*s.sequence_history.versions["p_current|q_current"][&0].snapshot).clone();
    let mut a = s.project.sequence(q).unwrap().video_tracks[0].items[0].clone();
    a.id = ids[0];
    let mut b = a.clone();
    b.id = ids[1];
    damaged.sequence_mut(q).unwrap().video_tracks[0].items = vec![a, b];
    assert!(damaged.sequence(q).unwrap().check_bounds().is_ok());
    assert!(damaged.sequence(q).unwrap().check().is_err());
    // This explicitly represents a file from an older build: the compatibility
    // reader accepts bounded structural mistakes, but a new edit must check them.
    let row = Arc::make_mut(Arc::make_mut(&mut s.sequence_history).versions.get_mut("p_current|q_current").unwrap().get_mut(&0).unwrap());
    row.signature = crate::poema_versions::signature(&damaged, q).unwrap();
    row.snapshot = Arc::new(damaged);
    let bytes = filmcraft_format::try_encode_with_history(&s.project, None, Some(&s.sequence_history), false).unwrap();
    let loaded = filmcraft_format::decode(&bytes).unwrap();
    s.project = Arc::new(loaded.project);
    s.sequence_history = Arc::new(loaded.history);
    let p = request(&mut s, q);
    let before = s.project.clone();
    let history = s.sequence_history.clone();
    let depth = s.history.undo.len();
    let revision = s.revision;
    assert!(s.execute("agent.holdCurrent", p).is_err());
    assert_eq!(s.project, before);
    assert_eq!(s.sequence_history, history);
    assert_eq!(s.history.undo.len(), depth);
    assert_eq!(s.revision, revision);
}
