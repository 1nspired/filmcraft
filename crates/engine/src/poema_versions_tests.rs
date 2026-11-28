use crate::{Session, poema_versions};
use serde_json::{Value, json};
use std::sync::Arc;

fn session() -> Session {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    let q = s.active_sequence().unwrap();
    let meta = json!({"schema":1,"project_id":"p_versions","sequence_id":"q_original","root":{"version":1},"settings":{"width":q.settings.width,"height":q.settings.height,"fps":q.settings.frame_rate.as_f64()},"fields":["version"],"tracks":{},"assets":{},"links":{}});
    s.execute("poema.setSequenceMetadata", json!({"metadata":meta})).unwrap();
    s
}
fn prepare(s: &mut Session) -> (Value, Value) {
    let sequence = s.state.active_sequence.unwrap();
    let info = s.execute("poema.versionInfo", json!({"sequence":sequence.0})).unwrap();
    let mut meta: Value = serde_json::from_str(&s.project.item(sequence).unwrap().metadata[crate::poema_metadata::KEY]).unwrap();
    meta["root"]["version"] = info["nextVersion"].clone();
    let clip = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
    let read = s.execute("agent.document", json!({})).unwrap();
    let preview=s.execute("agent.previewSequence",json!({"token":read["token"],"sequence":sequence.0,"operations":[{"command":"timeline.trim","params":{"clip":clip,"edge":"out","deltaFrames":-1}},{"command":"poema.setSequenceMetadata","params":{"metadata":meta,"sequence":sequence.0}}]})).unwrap();
    (read, preview)
}
fn hold(s: &mut Session) -> Value {
    let (read, preview) = prepare(s);
    s.execute(
        "agent.holdPreview",
        json!({"token":read["token"],"preview":preview["preview"],"receipt":{"created":"2026-11-28T12:00:00.000Z","placed":1,"slots":1,"assembly":true}}),
    )
    .unwrap()
}
fn decision(s: &mut Session, command: &str) -> Value {
    let read = s.execute("agent.document", json!({})).unwrap();
    let id = s.state.active_sequence.unwrap().0;
    s.execute(command, json!({"token":read["token"],"sequence":id})).unwrap()
}
#[test]
fn native_held_proposal_does_not_change_cut_and_decline_retains_version_across_undo() {
    let mut s = session();
    let sequence = s.state.active_sequence.unwrap();
    let before = s.active_sequence().unwrap().clone();
    let depth = s.history.undo.len();
    let (_, events, _lease) = s.command_journal.subscribe().unwrap();
    let held = hold(&mut s);
    assert_eq!(held["version"], 2);
    assert_eq!(*s.active_sequence().unwrap(), before);
    assert_eq!(s.history.undo.len(), depth + 1);
    assert_eq!(events.try_recv().unwrap()["command"], "agent.holdPreview");
    assert!(events.try_recv().is_err());
    let archive = s.sequence_history.clone();
    decision(&mut s, "agent.discardHeld");
    assert_eq!(*s.active_sequence().unwrap(), before);
    s.execute("edit.undo", json!({})).unwrap();
    assert!(s.project.item(sequence).unwrap().metadata[poema_versions::HELD].contains("\"version\":2"));
    assert_eq!(s.sequence_history, archive);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(s.project.item(sequence).unwrap().metadata[poema_versions::HELD], "null");
    assert_eq!(hold(&mut s)["version"], 3);
    assert_eq!(s.execute("poema.versionInfo", json!({"sequence":sequence.0})).unwrap()["versions"].as_array().unwrap().len(), 3);
}
#[test]
fn native_approval_is_one_guarded_undo_and_uses_archived_graph() {
    let mut s = session();
    let sequence = s.state.active_sequence.unwrap();
    let before = s.active_sequence().unwrap().clone();
    hold(&mut s);
    let archived = s.sequence_history.versions["p_versions|q_original"][&2].snapshot.sequence(sequence).unwrap().clone();
    let archive = s.sequence_history.clone();
    let depth = s.history.undo.len();
    let approved = decision(&mut s, "agent.approveHeld");
    assert_eq!(approved["version"], 2);
    assert_eq!(*s.active_sequence().unwrap(), archived);
    assert_eq!(s.history.undo.len(), depth + 1);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(*s.active_sequence().unwrap(), before);
    assert!(s.project.item(sequence).unwrap().metadata[poema_versions::HELD].contains("\"version\":2"));
    assert_eq!(s.sequence_history, archive);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(*s.active_sequence().unwrap(), archived);
}
#[test]
fn native_pending_stale_approval_and_foreign_version_reads_never_write_live_project() {
    let mut s = session();
    let sequence = s.state.active_sequence.unwrap();
    hold(&mut s);
    let foreign = s.execute("agent.versionDocument", json!({"sequence":sequence.0,"version":2})).unwrap();
    let before = s.project.clone();
    let revision = s.revision;
    assert!(s.execute("agent.apply", json!({"token":foreign["token"],"operations":[{"command":"sequence.addEdit","params":{}}]})).is_err());
    assert!(Arc::ptr_eq(&before, &s.project));
    assert_eq!(s.revision, revision);
    let clip = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
    s.execute("timeline.trim", json!({"clip":clip,"edge":"out","deltaFrames":-1})).unwrap();
    let read = s.execute("agent.document", json!({})).unwrap();
    let before = s.project.clone();
    let archive = s.sequence_history.clone();
    assert!(s.execute("agent.approveHeld", json!({"token":read["token"],"sequence":sequence.0})).is_err());
    assert!(Arc::ptr_eq(&before, &s.project));
    assert_eq!(s.sequence_history, archive);
    decision(&mut s, "agent.discardHeld");
}
#[test]
fn native_import_floor_never_reuses_declined_or_undone_ids() {
    let mut s = session();
    let sequence = s.state.active_sequence.unwrap();
    s.execute("poema.declareVersionFloor", json!({"sequence":sequence.0,"floor":19})).unwrap();
    assert_eq!(hold(&mut s)["version"], 20);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(hold(&mut s)["version"], 21);
    let before = s.sequence_history.clone();
    for params in [
        json!({"sequence":sequence.0,"floor":-1}),
        json!({"sequence":sequence.0,"floor":9007199254740992u64}),
        json!({"sequence":sequence.0,"floor":0,"project":{}}),
    ] {
        assert!(s.execute("poema.declareVersionFloor", params).is_err());
        assert_eq!(s.sequence_history, before);
    }
}
#[test]
fn native_save_copy_and_open_keep_essential_history_when_view_restore_is_disabled() {
    let mut s = session();
    hold(&mut s);
    let history = s.sequence_history.clone();
    let path = std::env::temp_dir().join(format!("fc-held-save-{}.fcproj", crate::agent_bridge::fresh_owner()));
    s.execute("file.saveCopy", json!({"path":path})).unwrap();
    let loaded = filmcraft_format::decode(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(loaded.history, *history);
    let mut b = Session::default();
    b.prefs.timeline.restore_open_sequences = false;
    b.execute("file.open", json!({"path":path})).unwrap();
    assert_eq!(b.sequence_history, history);
    assert_eq!(b.history.undo.len(), 0);
    assert_eq!(decision(&mut b, "agent.approveHeld")["version"], 2);
    b.execute("file.newProject", json!({})).unwrap();
    assert!(b.sequence_history.is_empty());
    std::fs::remove_file(path).unwrap();
}
#[test]
fn native_hostile_hold_payload_and_missing_archive_refuse_atomically() {
    let mut s = session();
    let (read, preview) = prepare(&mut s);
    let before = s.project.clone();
    let history = s.sequence_history.clone();
    for receipt in [json!({"tracks":[]}), json!({"created":"x".repeat(20000)})] {
        assert!(s.execute("agent.holdPreview", json!({"token":read["token"],"preview":preview["preview"],"receipt":receipt})).is_err());
        assert!(Arc::ptr_eq(&before, &s.project));
        assert_eq!(s.sequence_history, history);
    }
    assert!(s.execute("agent.holdPreview", json!({"token":read["token"],"preview":preview["preview"],"receipt":{},"project":{}})).is_err());
    assert!(s.execute("agent.versionDocument", json!({"sequence":s.state.active_sequence.unwrap().0,"version":99})).is_err());
}
#[test]
fn native_history_capacity_refuses_before_publishing_a_hold() {
    let mut s = session();
    Arc::make_mut(&mut s.project).notes = "x".repeat(1_500_000);
    let (read, preview) = prepare(&mut s);
    let before = s.project.clone();
    let history = s.sequence_history.clone();
    let depth = s.history.undo.len();
    assert!(
        s.execute(
            "agent.holdPreview",
            json!({"token":read["token"],"preview":preview["preview"],"receipt":{"created":"fixture","placed":1,"slots":1,"assembly":true}})
        )
        .is_err()
    );
    assert!(Arc::ptr_eq(&before, &s.project));
    assert_eq!(s.sequence_history, history);
    assert_eq!(s.history.undo.len(), depth);
}
#[test]
fn native_autosave_and_crash_recovery_preserve_the_archive_and_pending_pointer() {
    let dir = std::env::temp_dir().join(format!("fc-held-recovery-{}", crate::agent_bridge::fresh_owner()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = session();
    let mut cfg = crate::autosave::AutosaveConfig::new(&dir);
    cfg.journal_debounce = std::time::Duration::from_millis(1);
    s.start_autosave(cfg).unwrap();
    s.execute("file.saveAs", json!({"path":dir.join("held.fcproj")})).unwrap();
    hold(&mut s);
    s.sync_persistence();
    s.persistence.as_ref().unwrap().flush().unwrap();
    let project = s.project.clone();
    let history = s.sequence_history.clone();
    let autosave = s.execute("file.autoSaveNow", json!({})).unwrap();
    let saved = filmcraft_format::decode(&std::fs::read(autosave["path"].as_str().unwrap()).unwrap()).unwrap();
    assert_eq!(saved.project, *project);
    assert_eq!(saved.history, *history);
    s.persistence.take().unwrap().simulate_crash();
    drop(s); // A crashed process releases its native project/file lease too.
    let mut recovered = Session::default();
    recovered.start_autosave(crate::autosave::AutosaveConfig::new(&dir)).unwrap();
    assert_eq!(recovered.recovery_candidates().len(), 1);
    recovered.execute("file.recover", json!({})).unwrap();
    assert_eq!(recovered.project, project);
    assert_eq!(recovered.sequence_history, history);
    assert_eq!(decision(&mut recovered, "agent.approveHeld")["version"], 2);
    recovered.shutdown();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn native_pending_approval_refuses_intervening_native_id_allocation() {
    let mut s = session();
    hold(&mut s);
    let sequence = s.state.active_sequence.unwrap();
    s.execute(
        "poema.createSequence",
        json!({"name":"Unrelated native allocation","frame":{"width":96,"height":64,"rate":{"num":24,"den":1}},"activate":false}),
    )
    .unwrap();
    let read = s.execute("agent.document", json!({})).unwrap();
    let before = s.project.clone();
    let archive = s.sequence_history.clone();
    assert!(s.execute("agent.approveHeld", json!({"token":read["token"],"sequence":sequence.0})).is_err());
    assert!(Arc::ptr_eq(&before, &s.project));
    assert_eq!(s.sequence_history, archive);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(decision(&mut s, "agent.approveHeld")["version"], 2);
}

#[test]
fn native_current_copy_never_inherits_its_sources_held_pointer() {
    let mut s = session();
    hold(&mut s);
    let source = s.state.active_sequence.unwrap();
    let before = s.project.item(source).unwrap().clone();
    let result = s.execute("poema.createSequence", json!({"name":"Current copy","from":source.0,"activate":false})).unwrap();
    let copy = s.project.item(filmcraft_project::ItemId(result["sequence"].as_u64().unwrap())).unwrap();
    assert_eq!(copy.kind, before.kind);
    assert!(!copy.metadata.contains_key(poema_versions::HELD));
    assert_eq!(s.project.item(source).unwrap().metadata, before.metadata);
    assert_eq!(s.state.active_sequence, Some(source));
}

#[test]
fn ordinary_native_labels_keep_their_existing_undo_behavior_before_proposal_use() {
    let mut s = session();
    let sequence = s.state.active_sequence.unwrap();
    for _ in 0..2 {
        let (read, preview) = prepare(&mut s);
        let applied = s.execute("agent.commitPreview", json!({"token":read["token"],"preview":preview["preview"]})).unwrap();
        assert!(s.sequence_history.versions.is_empty());
        assert_eq!(s.execute("poema.versionInfo", json!({"sequence":sequence.0})).unwrap()["currentVersion"], 2);
        let read = s.execute("agent.document", json!({})).unwrap();
        s.execute("agent.undo", json!({"token":read["token"],"commit":applied["commit"]})).unwrap();
        assert_eq!(s.execute("poema.versionInfo", json!({"sequence":sequence.0})).unwrap()["nextVersion"], 2);
    }
    assert_eq!(hold(&mut s)["version"], 2);
    decision(&mut s, "agent.discardHeld");
    assert_eq!(hold(&mut s)["version"], 3);
}
