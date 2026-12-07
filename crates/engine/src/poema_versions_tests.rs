use crate::{Session, poema_versions};
use serde_json::{Value, json};
use std::sync::Arc;

// Original synthetic fixtures by @1nspired. Snapshots include directory entries, bytes,
// modified times and permissions; reads do not alter the compared metadata (atime excluded).
type DiskState = std::collections::BTreeMap<std::path::PathBuf, DiskEntry>;
#[derive(Debug, PartialEq, Eq)]
struct DiskEntry {
    directory: bool,
    length: u64,
    modified: std::time::SystemTime,
    readonly: bool,
    bytes: Vec<u8>,
}
fn disk_state(root: &std::path::Path) -> DiskState {
    fn visit(root: &std::path::Path, path: &std::path::Path, out: &mut DiskState) {
        let meta = std::fs::symlink_metadata(path).unwrap();
        // Windows locks the empty ordinary autosave journal lock file against reads.
        // Exact length zero proves its empty contents; every nonempty file is read.
        let bytes = if meta.is_file() && meta.len() != 0 { std::fs::read(path).unwrap() } else { Vec::new() };
        out.insert(
            path.strip_prefix(root).unwrap().to_path_buf(),
            DiskEntry { directory: meta.is_dir(), length: meta.len(), modified: meta.modified().unwrap(), readonly: meta.permissions().readonly(), bytes },
        );
        if meta.is_dir() {
            for entry in std::fs::read_dir(path).unwrap() {
                visit(root, &entry.unwrap().path(), out);
            }
        }
    }
    let mut out = std::collections::BTreeMap::new();
    visit(root, root, &mut out);
    out
}
fn assert_platform_refusal(error: impl std::fmt::Display) {
    assert!(error.to_string().contains("managed file leases are not proved on this platform"), "{error}");
}
fn refused_save_and_open() {
    let dir = std::env::temp_dir().join(format!("fc-held-refused-save-{}", crate::agent_bridge::fresh_owner()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = session();
    hold(&mut s);
    let history = s.sequence_history.clone();
    let project = s.project.clone();
    let existing = dir.join("existing.fcproj");
    std::fs::write(&existing, filmcraft_format::try_encode_with_history(&project, None, Some(&history), true).unwrap()).unwrap();
    let before = disk_state(&dir);
    for path in [dir.join("new.fcproj"), existing.clone()] {
        for command in ["file.saveCopy", "file.saveAs"] {
            assert_platform_refusal(s.execute(command, json!({"path":path})).unwrap_err());
            assert_eq!(disk_state(&dir), before);
            assert!(Arc::ptr_eq(&s.project, &project));
            assert_eq!(s.sequence_history, history);
        }
    }
    let mut opened = Session::default();
    opened.prefs.timeline.restore_open_sequences = false;
    let empty = opened.project.clone();
    assert_platform_refusal(opened.execute("file.open", json!({"path":existing})).unwrap_err());
    assert!(Arc::ptr_eq(&opened.project, &empty));
    assert!(opened.sequence_history.is_empty());
    assert_eq!(disk_state(&dir), before);
    std::fs::remove_dir_all(dir).unwrap();
}
fn refused_autosave_and_recovery() {
    let dir = std::env::temp_dir().join(format!("fc-held-refused-recovery-{}", crate::agent_bridge::fresh_owner()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = session();
    hold(&mut s);
    let project = s.project.clone();
    let history = s.sequence_history.clone();
    let before = disk_state(&dir);
    assert_platform_refusal(s.start_autosave(crate::autosave::AutosaveConfig::new(&dir)).unwrap_err());
    assert!(s.persistence.is_none());
    assert_eq!(disk_state(&dir), before);
    assert!(Arc::ptr_eq(&s.project, &project));
    assert_eq!(s.sequence_history, history);
    let bytes = filmcraft_format::try_encode_with_history(&project, None, Some(&history), true).unwrap();
    // Build a crashed Unix session's journal independently. Both saved and unsaved
    // managed recoveries must refuse without removing the candidate or its archive.
    for (id, path) in [("saved", Some(dir.join("held.fcproj").to_string_lossy().into_owned())), ("unsaved", None)] {
        let candidate = crate::autosave::recovery_root(&dir).join(id);
        std::fs::create_dir_all(&candidate).unwrap();
        std::fs::write(candidate.join("snapshot.fcproj"), &bytes).unwrap();
        let meta = crate::autosave::JournalMeta { project_path: path, bytes: bytes.len(), ..Default::default() };
        std::fs::write(candidate.join("session.json"), serde_json::to_vec(&meta).unwrap()).unwrap();
    }
    let mut recovered = Session::default();
    recovered.start_autosave(crate::autosave::AutosaveConfig::new(&dir)).unwrap();
    recovered.persistence.as_ref().unwrap().flush().unwrap();
    let empty = recovered.project.clone();
    let candidates = recovered.recovery_candidates().to_vec();
    assert_eq!(candidates.len(), 2);
    let before = disk_state(&dir);
    for id in ["saved", "unsaved"] {
        assert_platform_refusal(recovered.execute("file.recover", json!({"id":id})).unwrap_err());
        assert!(Arc::ptr_eq(&recovered.project, &empty));
        assert!(recovered.sequence_history.is_empty());
        assert_eq!(recovered.recovery_candidates(), candidates);
        assert_eq!(disk_state(&dir), before);
        let candidate = candidates.iter().find(|c| c.id == id).unwrap();
        let intact = crate::autosave::load_candidate(candidate).unwrap();
        assert_eq!(intact.project, *project);
        assert_eq!(intact.history, *history);
    }
    // A session can become managed after ordinary autosave starts; explicit and
    // background autosave must then leave the existing recovery files untouched.
    recovered.project = project;
    recovered.sequence_history = history;
    recovered.revision += 1;
    recovered.sync_persistence();
    recovered.persistence.as_ref().unwrap().flush().unwrap();
    assert_platform_refusal(recovered.execute("file.autoSaveNow", json!({})).unwrap_err());
    assert_eq!(disk_state(&dir), before);
    recovered.persistence.take().unwrap().simulate_crash();
    std::fs::remove_dir_all(dir).unwrap();
}

// Original command-only retained-draft fixture by @1nspired.
fn retained_draft(s: &mut Session) -> (Value, Value) {
    let id = s.state.active_sequence.unwrap();
    s.execute("poema.declareVersionFloor", json!({"sequence":id.0,"floor":5})).unwrap();
    hold(s);
    decision(s, "agent.discardHeld");
    let (read, source) = imported_target(s, 3);
    let draft = s.execute("agent.previewImportedVersionDraft", json!({"token":read["token"],"sequence":id.0,"version":3,"preview":source["preview"]})).unwrap();
    (read, draft)
}
fn retained_draft_final(s: &mut Session, read: &Value, parent: &Value, delta: i64) -> Value {
    let id = s.state.active_sequence.unwrap();
    let metadata = &parent["document"]["project"]["items"][id.0.to_string()]["metadata"][crate::poema_metadata::KEY];
    let mut meta: Value = serde_json::from_str(metadata.as_str().unwrap()).unwrap();
    meta["root"] = json!({"version":7,"created":"2026-12-07T03:06:00Z","author":"agent","restored_from":3,"diff":{"author":"agent","restored_from":3,"restore_reason":"The editor requested the retained cut and a shorter ending."}});
    meta["fields"] = json!(["version", "created", "author", "restored_from", "diff"]);
    let clip = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
    s.execute(
        "agent.previewDraft",
        json!({"token":read["token"],"sequence":id.0,"basePreview":parent["preview"],"operations":[
            {"command":"timeline.trim","params":{"clip":clip,"edge":"out","deltaFrames":delta,"linked":false}},
            {"command":"poema.setSequenceMetadata","params":{"metadata":meta,"sequence":id.0}}
        ]}),
    )
    .unwrap()
}
#[test]
fn imported_private_draft_retains_only_on_final_send_and_owned_undo_keeps_both_archives() {
    let mut s = session();
    let (read, draft) = retained_draft(&mut s);
    let before = s.project.clone();
    let history = s.sequence_history.clone();
    let editor = crate::native_document::bounded_json(&s.state).unwrap();
    let depth = s.history.undo.len();
    let revision = s.revision;
    let (_, events, _lease) = s.command_journal.subscribe().unwrap();
    assert!(!history.versions["p_versions|q_original"].contains_key(&3));
    let direct = json!({"token":read["token"],"preview":draft["preview"]});
    assert!(s.execute("agent.commitPreview", direct).unwrap_err().to_string().contains("final new-version agent stamp"));
    let discarded = retained_draft_final(&mut s, &read, &draft, -1);
    s.execute("agent.discardPreview", json!({"preview":discarded["preview"]})).unwrap();
    let final_draft = retained_draft_final(&mut s, &read, &draft, -3);
    assert!(Arc::ptr_eq(&s.project, &before));
    assert_eq!(s.sequence_history, history);
    assert_eq!(s.history.undo.len(), depth);
    assert_eq!(s.revision, revision);
    assert_eq!(crate::native_document::bounded_json(&s.state).unwrap(), editor);
    assert!(events.try_recv().is_err());
    let committed = s.execute("agent.commitPreview", json!({"token":read["token"],"preview":final_draft["preview"]})).unwrap();
    let q = s.active_sequence().unwrap();
    assert_eq!(q.video_tracks[0].items[0].duration, before.sequence(q_id(&s)).unwrap().video_tracks[0].items[0].duration - q.settings.frame_rate.tick_of(5));
    assert_eq!(s.history.undo.len(), depth + 1);
    let retained = s.sequence_history.clone();
    let versions = &retained.versions["p_versions|q_original"];
    assert_eq!(versions.len(), 4);
    for version in [1, 6] {
        assert_eq!(versions[&version], history.versions["p_versions|q_original"][&version]);
    }
    assert_eq!(
        versions[&3].snapshot.sequence(versions[&3].native_sequence).unwrap().video_tracks[0].items[0].duration,
        before.sequence(q_id(&s)).unwrap().video_tracks[0].items[0].duration - q.settings.frame_rate.tick_of(2)
    );
    assert_eq!(versions[&7].snapshot.sequence(versions[&7].native_sequence).unwrap(), q);
    let bytes = filmcraft_format::try_encode_with_history(&s.project, None, Some(&retained), false).unwrap();
    let fresh = filmcraft_format::decode(&bytes).unwrap();
    assert_eq!(fresh.project, *s.project);
    assert_eq!(fresh.history, *retained);
    let undo = s.execute("agent.document", json!({})).unwrap();
    s.execute("agent.undo", json!({"token":undo["token"],"commit":committed["commit"]})).unwrap();
    assert!(Arc::ptr_eq(&s.project, &before));
    assert_eq!(s.sequence_history, retained);
    for expected in ["agent.commitPreview", "agent.undo"] {
        assert_eq!(events.try_recv().unwrap()["command"], expected);
    }
    assert!(events.try_recv().is_err());
}
fn q_id(s: &Session) -> filmcraft_project::ItemId {
    s.state.active_sequence.unwrap()
}
#[test]
fn imported_private_draft_cancel_and_history_editor_replacement_guards_preserve_the_live_graph() {
    for fault in ["cancel", "history", "editor", "replacement", "consumed"] {
        let mut s = session();
        let (read, draft) = retained_draft(&mut s);
        let mut request = json!({"token":read["token"],"sequence":q_id(&s).0,"basePreview":draft["preview"],"operations":[{"command":"timeline.trim","params":{"clip":s.active_sequence().unwrap().video_tracks[0].items[0].id.0,"edge":"out","deltaFrames":-1,"linked":false}}]});
        match fault {
            "cancel" | "consumed" => {
                s.execute("agent.discardPreview", json!({"preview":draft["preview"]})).unwrap();
            }
            "history" => s.sequence_history = Arc::new((*s.sequence_history).clone()),
            "editor" => {
                s.state.playheads.insert(q_id(&s), filmcraft_time::Tick::from_seconds_f64(1.));
            }
            "replacement" => request["project"] = json!({}),
            _ => unreachable!(),
        }
        let before = s.project.clone();
        let history = s.sequence_history.clone();
        let depth = s.history.undo.len();
        let revision = s.revision;
        assert!(s.execute("agent.previewDraft", request).is_err(), "{fault}");
        assert_eq!(s.project, before, "{fault}");
        assert_eq!(s.sequence_history, history, "{fault}");
        assert_eq!(s.history.undo.len(), depth, "{fault}");
        assert_eq!(s.revision, revision, "{fault}");
    }
}
fn imported_target(s: &mut Session, version: u64) -> (Value, Value) {
    let sequence = s.state.active_sequence.unwrap();
    let clip = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
    let mut metadata: Value = serde_json::from_str(&s.project.item(sequence).unwrap().metadata[crate::poema_metadata::KEY]).unwrap();
    metadata["root"]["version"] = json!(version);
    let read = s.execute("agent.document", json!({})).unwrap();
    let preview = s
        .execute(
            "agent.previewSequence",
            json!({"token":read["token"],"sequence":sequence.0,"operations":[
                {"command":"timeline.trim","params":{"clip":clip,"edge":"out","deltaFrames":-2,"linked":false}},
                {"command":"poema.setSequenceMetadata","params":{"metadata":metadata,"sequence":sequence.0}}
            ]}),
        )
        .unwrap();
    (read, preview)
}
#[test]
fn imported_history_checkout_and_restore_seal_native_commands_then_publish_one_owned_undo() {
    for restore in [false, true] {
        prove_imported_history_selection(restore);
    }
}
fn prove_imported_history_selection(restore: bool) {
    let mut s = session();
    let sequence = s.state.active_sequence.unwrap();
    s.execute("poema.declareVersionFloor", json!({"sequence":sequence.0,"floor":5})).unwrap();
    hold(&mut s);
    decision(&mut s, "agent.discardHeld");
    let before = s.project.clone();
    let history = s.sequence_history.clone();
    let depth = s.history.undo.len();
    let revision = s.revision;
    let original_duration = s.active_sequence().unwrap().video_tracks[0].items[0].duration;
    let delta = s.active_sequence().unwrap().settings.frame_rate.tick_of(2);
    let (_, events, _lease) = s.command_journal.subscribe().unwrap();
    let (read, source) = imported_target(&mut s, 3);
    let mut request =
        json!({"token":read["token"],"preview":source["preview"],"sequence":sequence.0,"version":3,"action":if restore{"restore"}else{"checkout"}});
    if restore {
        request["stamp"] = json!({"created":"2026-12-07T00:00:00.000Z","diff":{"author":"human","restored_from":3}});
    }
    let prepared = s.execute("agent.previewImportedVersion", request).unwrap();
    assert_eq!(s.project, before);
    assert_eq!(s.sequence_history, history);
    assert_eq!(s.history.undo.len(), depth);
    assert_eq!(s.revision, revision);
    assert!(events.try_recv().is_err());
    let selected = if restore { 7 } else { 3 };
    assert_eq!(prepared["version"], selected);
    let result = s.execute("agent.commitPreview", json!({"token":read["token"],"preview":prepared["preview"]})).unwrap();
    assert_eq!(s.active_sequence().unwrap().video_tracks[0].items[0].duration, original_duration - delta);
    assert_eq!(s.history.undo.len(), depth + 1);
    let info = s.execute("poema.versionInfo", json!({"sequence":sequence.0})).unwrap();
    assert_eq!(info["currentVersion"], selected);
    assert_eq!(info["nextVersion"], if restore { 8 } else { 7 });
    let retained = s.sequence_history.clone();
    assert_eq!(retained.floors, history.floors);
    let versions = &retained.versions["p_versions|q_original"];
    assert_eq!(versions[&1], history.versions["p_versions|q_original"][&1]);
    assert_eq!(versions[&6], history.versions["p_versions|q_original"][&6]);
    assert!(versions.contains_key(&3));
    assert_eq!(versions.len(), if restore { 4 } else { 3 });
    let published = s.project.clone();
    let undo_read = s.execute("agent.document", json!({})).unwrap();
    s.execute("agent.undo", json!({"token":undo_read["token"],"commit":result["commit"]})).unwrap();
    assert_eq!(s.project, before);
    assert_eq!(s.sequence_history, retained);
    let redo_read = s.execute("agent.document", json!({})).unwrap();
    s.execute("agent.redo", json!({"token":redo_read["token"],"commit":result["commit"]})).unwrap();
    assert_eq!(s.project, published);
    assert_eq!(s.sequence_history, retained);
    for expected in ["agent.commitPreview", "agent.undo", "agent.redo"] {
        assert_eq!(events.try_recv().unwrap()["command"], expected);
    }
    assert!(events.try_recv().is_err());
    let bytes = filmcraft_format::try_encode_with_history(&s.project, None, Some(&retained), false).unwrap();
    let decoded = filmcraft_format::decode(&bytes).unwrap();
    assert_eq!(decoded.project, *published);
    assert_eq!(decoded.history, *retained);
}
#[test]
fn imported_history_refuses_foreign_unreserved_stale_editor_and_replacement_requests_atomically() {
    for fault in ["unreserved", "existing", "foreign", "scope", "stale", "editor", "history", "replacement", "stamp", "consumed"] {
        let mut s = session();
        let sequence = s.state.active_sequence.unwrap();
        s.execute("poema.declareVersionFloor", json!({"sequence":sequence.0,"floor":5})).unwrap();
        hold(&mut s);
        decision(&mut s, "agent.discardHeld");
        let version = match fault {
            "unreserved" => 7,
            "existing" => 6,
            _ => 3,
        };
        let (read, source) = imported_target(&mut s, version);
        let mut request = json!({"token":read["token"],"preview":source["preview"],"sequence":sequence.0,"version":version,"action":"checkout"});
        match fault {
            "foreign" => request["preview"] = json!("preview-another-session"),
            "scope" => request["sequence"] = json!(sequence.0 + 100000),
            "stale" => {
                s.execute("playhead.set", json!({"frame":2})).unwrap();
                s.bump();
            }
            "editor" => s.state.selection.clear(),
            "history" => s.sequence_history = Arc::new((*s.sequence_history).clone()),
            "replacement" => request["project"] = json!({"items":{}}),
            "stamp" => request["stamp"] = json!({"created":"x","diff":{"author":"human","restored_from":version}}),
            "consumed" => {
                s.execute("agent.discardPreview", json!({"preview":source["preview"]})).unwrap();
            }
            _ => {}
        }
        // Editor state changes without a cut revision still invalidate a
        // delayed plan. Demo may start with no selection, so change the cursor.
        if fault == "editor" {
            s.state.playheads.insert(sequence, filmcraft_time::Tick::from_seconds_f64(1.0));
        }
        let project = s.project.clone();
        let history = s.sequence_history.clone();
        let depth = s.history.undo.len();
        let revision = s.revision;
        assert!(s.execute("agent.previewImportedVersion", request).is_err(), "{fault}");
        assert_eq!(s.project, project, "{fault}");
        assert_eq!(s.sequence_history, history, "{fault}");
        assert_eq!(s.history.undo.len(), depth, "{fault}");
        assert_eq!(s.revision, revision, "{fault}");
    }
}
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
    if !cfg!(unix) {
        refused_save_and_open();
        return;
    }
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
    if !cfg!(unix) {
        refused_autosave_and_recovery();
        return;
    }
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

fn select_native_version(s: &mut Session, sequence: filmcraft_project::ItemId, version: u64, restore: bool) -> Value {
    let read = s.execute("agent.document", json!({})).unwrap();
    let mut params = json!({"token":read["token"],"sequence":sequence.0,"version":version});
    if restore {
        params["stamp"] = json!({"created":"2026-11-30T16:00:00.000Z","diff":{"author":"human","restored_from":version}});
    }
    s.execute(if restore { "agent.restoreVersion" } else { "agent.checkoutVersion" }, params).unwrap()
}
#[test]
fn historical_checkout_restore_use_exact_native_graphs_and_never_reuse_a_version_after_undo() {
    let mut s = session();
    let id = s.state.active_sequence.unwrap();
    hold(&mut s);
    decision(&mut s, "agent.approveHeld");
    let current = s.project.clone();
    let history = s.sequence_history.clone();
    let depth = s.history.undo.len();
    assert_eq!(select_native_version(&mut s, id, 2, false)["changed"], false);
    assert_eq!(s.project, current);
    assert_eq!(s.history.undo.len(), depth);
    let first = history.versions["p_versions|q_original"][&1].snapshot.sequence(id).unwrap().clone();
    let second = history.versions["p_versions|q_original"][&2].snapshot.sequence(id).unwrap().clone();
    let result = select_native_version(&mut s, id, 1, false);
    assert_eq!(result["version"], 1);
    assert_eq!(*s.active_sequence().unwrap(), first);
    assert_eq!(s.history.undo.len(), depth + 1);
    assert_eq!(s.sequence_history, history);
    let checked = s.project.clone();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, current);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(s.project, checked);
    let restored = select_native_version(&mut s, id, 2, true);
    assert_eq!(restored["version"], 3);
    assert_eq!(*s.active_sequence().unwrap(), second);
    let saved = s.sequence_history.clone();
    assert_eq!(saved.versions["p_versions|q_original"].keys().copied().collect::<Vec<_>>(), vec![1, 2, 3]);
    assert_eq!(saved.versions["p_versions|q_original"][&1], history.versions["p_versions|q_original"][&1]);
    let bytes = filmcraft_format::try_encode_with_history(&s.project, None, Some(&saved), false).unwrap();
    let decoded = filmcraft_format::decode(&bytes).unwrap();
    assert_eq!(decoded.project, *s.project);
    assert_eq!(decoded.history, *saved);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, checked);
    assert_eq!(s.sequence_history, saved);
    assert_eq!(select_native_version(&mut s, id, 2, true)["version"], 4);
    assert!(s.sequence_history.versions["p_versions|q_original"].contains_key(&3));
}
#[test]
fn historical_commands_refuse_held_unknown_stale_and_replacement_or_bad_stamps_without_prefix() {
    let mut s = session();
    let id = s.state.active_sequence.unwrap();
    hold(&mut s);
    let read = s.execute("agent.document", json!({})).unwrap();
    let project = s.project.clone();
    let history = s.sequence_history.clone();
    let depth = s.history.undo.len();
    let cases = [
        ("agent.checkoutVersion", json!({"token":read["token"],"sequence":id.0,"version":2})),
        (
            "agent.restoreVersion",
            json!({"token":read["token"],"sequence":id.0,"version":2,"stamp":{"created":"now","diff":{"author":"human","restored_from":2}}}),
        ),
        ("agent.checkoutVersion", json!({"token":read["token"],"sequence":id.0,"version":999})),
        ("agent.checkoutVersion", json!({"token":"not-a-read-ticket","sequence":id.0,"version":1})),
        ("agent.checkoutVersion", json!({"token":read["token"],"sequence":id.0,"version":1,"project":{}})),
        ("agent.checkoutVersion", json!({"token":read["token"],"sequence":id.0,"version":1,"stamp":{"created":"now","diff":{}}})),
        ("agent.restoreVersion", json!({"token":read["token"],"sequence":id.0,"version":1})),
        (
            "agent.restoreVersion",
            json!({"token":read["token"],"sequence":id.0,"version":1,"stamp":{"created":"now","diff":{"author":"agent","restored_from":1}}}),
        ),
        (
            "agent.restoreVersion",
            json!({"token":read["token"],"sequence":id.0,"version":1,"stamp":{"created":"now","diff":{"author":"human","restored_from":0}}}),
        ),
        (
            "agent.restoreVersion",
            json!({"token":read["token"],"sequence":id.0,"version":1,"stamp":{"created":"now","diff":{"author":"human","restored_from":1,"large":"x".repeat(33000)}}}),
        ),
    ];
    for (command, params) in cases {
        assert!(s.execute(command, params).is_err(), "{command}");
        assert_eq!(s.project, project);
        assert_eq!(s.sequence_history, history);
        assert_eq!(s.history.undo.len(), depth);
    }
}
#[test]
fn historical_commands_refuse_unarchived_native_edits_and_divergent_media_context_without_prefix() {
    let mut s = session();
    let id = s.state.active_sequence.unwrap();
    hold(&mut s);
    decision(&mut s, "agent.approveHeld");
    let clip = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
    s.execute("timeline.trim", json!({"clip":clip,"edge":"out","deltaFrames":-1})).unwrap();
    let project = s.project.clone();
    let history = s.sequence_history.clone();
    let depth = s.history.undo.len();
    let read = s.execute("agent.document", json!({})).unwrap();
    let error = s.execute("agent.checkoutVersion", json!({"token":read["token"],"sequence":id.0,"version":1})).unwrap_err();
    assert!(error.to_string().contains("unarchived"));
    assert_eq!(s.project, project);
    assert_eq!(s.sequence_history, history);
    assert_eq!(s.history.undo.len(), depth);
    s.execute("edit.undo", json!({})).unwrap();
    let mut changed = (*s.project).clone();
    let media = changed.items.values_mut().find(|item| !matches!(item.kind, filmcraft_project::ItemKind::Sequence(_))).unwrap();
    media.name.push_str(" changed context");
    s.project = Arc::new(changed);
    let project = s.project.clone();
    let history = s.sequence_history.clone();
    let depth = s.history.undo.len();
    let read = s.execute("agent.document", json!({})).unwrap();
    let error = s.execute("agent.checkoutVersion", json!({"token":read["token"],"sequence":id.0,"version":1})).unwrap_err();
    assert!(error.to_string().contains("context changed"));
    assert_eq!(s.project, project);
    assert_eq!(s.sequence_history, history);
    assert_eq!(s.history.undo.len(), depth);
}
#[test]
fn historical_restore_preserves_live_catalog_foreground_and_pending_while_restoring_old_document_title() {
    let mut s = session();
    let id = s.state.active_sequence.unwrap();
    let old_title = s.project.item(id).unwrap().name.clone();
    let mut meta: Value = serde_json::from_str(&s.project.item(id).unwrap().metadata[crate::poema_metadata::KEY]).unwrap();
    meta["fields"].as_array_mut().unwrap().push(json!("name"));
    s.execute("poema.setSequenceMetadata", json!({"metadata":meta})).unwrap();
    hold(&mut s);
    s.execute("poema.setSequenceRecord",json!({"sequence":id.0,"projectId":"p_versions","sequenceId":"q_original","name":"Current display name","documentTitle":old_title,"props":{"bin":"own_current_bin","style":{"own":true}}})).unwrap();
    let added = s.execute("poema.createSequence", json!({"name":"Untouched foreground","frame":{"width":96,"height":64,"rate":{"num":24,"den":1}}})).unwrap();
    let other = filmcraft_project::ItemId(added["sequence"].as_u64().unwrap());
    s.execute("sequence.open", json!({"item":other.0})).unwrap();
    let foreground = s.project.item(other).unwrap().clone();
    let pending = s.project.item(id).unwrap().metadata[poema_versions::HELD].clone();
    let result = select_native_version(&mut s, id, 1, true);
    assert_eq!(result["version"], 3);
    assert_eq!(s.state.active_sequence, Some(other));
    assert_eq!(s.project.item(other).unwrap(), &foreground);
    let item = s.project.item(id).unwrap();
    assert_eq!(item.name, "Current display name");
    assert_eq!(item.metadata[poema_versions::HELD], pending);
    let record: Value = serde_json::from_str(&item.metadata[crate::poema_sequences::RECORD_KEY]).unwrap();
    assert_eq!(record["props"]["bin"], "own_current_bin");
    assert_eq!(record["props"]["style"], json!({"own":true}));
    assert_eq!(record["document_title"], old_title);
    let read = s.execute("agent.document", json!({})).unwrap();
    assert!(s.execute("agent.checkoutVersion", json!({"token":read["token"],"sequence":id.0,"version":2})).is_err());
}

#[test]
fn historical_selection_initializes_imported_catalog_inside_the_same_checked_publication() {
    let mut s = session();
    let id = s.state.active_sequence.unwrap();
    hold(&mut s);
    decision(&mut s, "agent.approveHeld");
    let old = s.project.clone();
    let depth = s.history.undo.len();
    let read = s.execute("agent.document", json!({})).unwrap();
    let result=s.execute("agent.checkoutVersion",json!({"token":read["token"],"sequence":id.0,"version":1,"catalog":{"name":"Preserved logical catalog","props":{"bin":"own_bin","created":"2026-11-30T00:00:00Z"}}})).unwrap();
    assert_eq!(result["version"], 1);
    assert_eq!(s.history.undo.len(), depth + 1);
    assert_eq!(s.project.item(id).unwrap().name, "Preserved logical catalog");
    let record: Value = serde_json::from_str(&s.project.item(id).unwrap().metadata[crate::poema_sequences::RECORD_KEY]).unwrap();
    assert_eq!(record["props"]["bin"], "own_bin");
    assert!(!s.sequence_history.versions["p_versions|q_original"][&1].snapshot.item(id).unwrap().metadata.contains_key(crate::poema_sequences::RECORD_KEY));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, old);
    let read = s.execute("agent.document", json!({})).unwrap();
    assert!(
        s.execute(
            "agent.checkoutVersion",
            json!({"token":read["token"],"sequence":id.0,"version":1,"catalog":{"name":"Bad replacement","props":{"clips":[]}}})
        )
        .is_err()
    );
    assert_eq!(s.project, old);
}

#[test]
fn reasoned_agent_history_restore_keeps_the_native_graph_and_records_append_only_reasoned_audit() {
    let mut s = session();
    let id = s.state.active_sequence.unwrap();
    hold(&mut s);
    decision(&mut s, "agent.approveHeld");
    let before = s.project.clone();
    let archive = s.sequence_history.clone();
    let target = archive.versions["p_versions|q_original"][&1].snapshot.item(id).unwrap().kind.clone();
    let depth = s.history.undo.len();
    let read = s.execute("agent.document", json!({})).unwrap();
    let result=s.execute("agent.restoreVersion",json!({"token":read["token"],"sequence":id.0,"version":1,"stamp":{"created":"2026-11-30T00:00:05Z","diff":{"author":"agent","restored_from":1,"restore_reason":"The editor requested the earlier cut."}}})).unwrap();
    assert_eq!(result["version"], 3);
    assert_eq!(s.project.item(id).unwrap().kind, target);
    assert_eq!(s.history.undo.len(), depth + 1);
    let meta: Value = serde_json::from_str(&s.project.item(id).unwrap().metadata[crate::poema_metadata::KEY]).unwrap();
    assert_eq!(meta["root"]["author"], "agent");
    assert_eq!(meta["root"]["restored_from"], 1);
    assert_eq!(meta["root"]["diff"]["restore_reason"], "The editor requested the earlier cut.");
    assert!(meta["fields"].as_array().unwrap().contains(&json!("restored_from")));
    for (version, graph) in &archive.versions["p_versions|q_original"] {
        assert_eq!(&s.sequence_history.versions["p_versions|q_original"][version], graph);
    }
    let after = s.project.clone();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, before);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(s.project, after);
    let bytes = filmcraft_format::try_encode_with_history(&s.project, None, Some(&s.sequence_history), false).unwrap();
    let reopened = filmcraft_format::decode(&bytes).unwrap();
    assert_eq!(reopened.project, *s.project);
    assert_eq!(reopened.history, *s.sequence_history);
}
#[test]
fn agent_history_missing_empty_oversized_or_foreign_author_reason_is_refused_without_prefix() {
    let mut s = session();
    let id = s.state.active_sequence.unwrap();
    hold(&mut s);
    decision(&mut s, "agent.approveHeld");
    let before = s.project.clone();
    let history = s.sequence_history.clone();
    let depth = s.history.undo.len();
    for diff in [
        json!({"author":"agent","restored_from":1}),
        json!({"author":"agent","restored_from":1,"restore_reason":"  "}),
        json!({"author":"agent","restored_from":1,"restore_reason":"x".repeat(4097)}),
        json!({"author":"unknown","restored_from":1,"restore_reason":"editor request"}),
    ] {
        let read = s.execute("agent.document", json!({})).unwrap();
        assert!(s.execute("agent.restoreVersion", json!({"token":read["token"],"sequence":id.0,"version":1,"stamp":{"created":"now","diff":diff}})).is_err());
        assert_eq!(s.project, before);
        assert_eq!(s.sequence_history, history);
        assert_eq!(s.history.undo.len(), depth);
    }
}

// Original higher-id fixture: change an existing native instance through the
// checked editor layer and archive it, then undo that edit while retaining history.
fn future_identity_fixture(s: &mut Session, id: filmcraft_project::ItemId) -> Arc<filmcraft_project::Project> {
    let mut future = (*s.project).clone();
    let allocated = filmcraft_project::ClipId(future.alloc_id());
    if let filmcraft_project::ItemKind::Sequence(q) = &mut future.item_mut(id).unwrap().kind {
        let q = Arc::make_mut(q);
        let old = q.video_tracks[0].items[0].id;
        q.video_tracks[0].items[0].id = allocated;
        for transition in &mut q.video_tracks[0].transitions {
            if transition.from == Some(old) {
                transition.from = Some(allocated);
            }
            if transition.to == Some(old) {
                transition.to = Some(allocated);
            }
        }
    }
    let item = future.item_mut(id).unwrap();
    let mut meta: Value = serde_json::from_str(&item.metadata[crate::poema_metadata::KEY]).unwrap();
    meta["root"]["version"] = json!(3);
    item.metadata.insert(crate::poema_metadata::KEY.into(), serde_json::to_string(&meta).unwrap());
    let future = Arc::new(future);
    let history = poema_versions::captured_follows(s, &future, &[id]).unwrap();
    let copy = future.clone();
    s.edit("Original new-instance identity fixture", move |p, _| {
        *p = (*copy).clone();
        Ok(())
    })
    .unwrap();
    s.sequence_history = history;
    s.execute("edit.undo", json!({})).unwrap();
    future
}
#[test]
fn historical_checkout_and_restore_preserve_future_identity_allocator_after_editor_undo() {
    for restore in [false, true] {
        let mut s = session();
        let id = s.state.active_sequence.unwrap();
        hold(&mut s);
        decision(&mut s, "agent.approveHeld");
        let before = s.project.clone();
        let future = future_identity_fixture(&mut s, id);
        assert_eq!(s.project, before);
        assert!(future.next_id > before.next_id);
        let project = s.project.clone();
        let history = s.sequence_history.clone();
        let depth = s.history.undo.len();
        let revision = s.revision;
        let status = s.execute("poema.checkVersionIdentity", json!({"sequence":id.0,"version":3})).unwrap();
        assert_eq!(status["supported"], true);
        assert_eq!(s.project, project);
        assert_eq!(s.sequence_history, history);
        assert_eq!(s.history.undo.len(), depth);
        assert_eq!(s.revision, revision);
        select_native_version(&mut s, id, 3, restore);
        assert_eq!(s.project.item(id).unwrap().kind, future.item(id).unwrap().kind);
        assert!(s.project.next_id >= future.next_id);
        assert!(s.project.next_id > s.project.max_id());
        let after = s.project.clone();
        let bytes = filmcraft_format::try_encode_with_history(&s.project, None, Some(&s.sequence_history), false).unwrap();
        assert_eq!(filmcraft_format::decode(&bytes).unwrap().project, *s.project);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, before);
        s.execute("edit.redo", json!({})).unwrap();
        assert_eq!(s.project, after);
    }
}
#[test]
fn historical_introduced_identity_collision_is_inspected_and_refused_before_any_prefix() {
    for restore in [false, true] {
        let mut s = session();
        let id = s.state.active_sequence.unwrap();
        let settings = s.active_sequence().unwrap().settings.clone();
        let mut other = None;
        s.edit("Original sibling fixture", |p, _| {
            other = Some(p.new_sequence("Original sibling", settings, 1, 1, None));
            Ok(())
        })
        .unwrap();
        let other = other.unwrap();
        hold(&mut s);
        decision(&mut s, "agent.approveHeld");
        let future = future_identity_fixture(&mut s, id);
        let collider = s.project.next_id;
        assert!(future.next_id > collider);
        let source = s.active_sequence().unwrap().video_tracks[0].items[0].clone();
        s.edit("Original unrelated native allocation", move |p, _| {
            let mut clip = source;
            clip.id = filmcraft_project::ClipId(p.alloc_id());
            if let filmcraft_project::ItemKind::Sequence(q) = &mut p.item_mut(other).unwrap().kind {
                Arc::make_mut(q).video_tracks[0].items.push(clip);
            }
            Ok(())
        })
        .unwrap();
        let before = s.project.clone();
        let history = s.sequence_history.clone();
        let depth = s.history.undo.len();
        let revision = s.revision;
        let status = s.execute("poema.checkVersionIdentity", json!({"sequence":id.0,"version":3})).unwrap();
        assert_eq!(status["supported"], false);
        assert!(status["reason"].as_str().unwrap().contains("collide"));
        assert_eq!(s.project, before);
        assert_eq!(s.sequence_history, history);
        assert_eq!(s.history.undo.len(), depth);
        assert_eq!(s.revision, revision);
        let read = s.execute("agent.document", json!({})).unwrap();
        let mut params = json!({"token":read["token"],"sequence":id.0,"version":3});
        if restore {
            params["stamp"] = json!({"created":"now","diff":{"author":"human","restored_from":3}});
        }
        let error = s.execute(if restore { "agent.restoreVersion" } else { "agent.checkoutVersion" }, params).unwrap_err();
        assert!(error.to_string().contains("collide"));
        assert_eq!(s.project, before);
        assert_eq!(s.sequence_history, history);
        assert_eq!(s.history.undo.len(), depth);
        assert_eq!(s.revision, revision);
    }
}

// Original @1nspired private-history draft fixtures: only the engine reads the
// immutable archive. Independent expectations use the original saved graph.
#[test]
fn private_historical_draft_has_no_live_prefix_and_one_final_stamped_undo() {
    let mut s = session();
    let id = s.state.active_sequence.unwrap();
    // Own plain fixture: a picture-only gesture has no implicit linked trim or
    // transition cleanup. Those existing edit laws are not this restore oracle.
    s.state.linked_selection = false;
    let q = match &mut Arc::make_mut(&mut s.project).item_mut(id).unwrap().kind {
        filmcraft_project::ItemKind::Sequence(q) => Arc::make_mut(q),
        _ => panic!("own fixture sequence"),
    };
    for track in q.video_tracks.iter_mut().chain(&mut q.audio_tracks) {
        track.transitions.clear();
        for clip in &mut track.items {
            clip.link = None;
        }
    }

    let original = s.project.clone();
    hold(&mut s);
    decision(&mut s, "agent.approveHeld");
    let before = s.project.clone();
    let history = s.sequence_history.clone();
    let editor = crate::native_document::bounded_json(&s.state).unwrap();
    let depth = s.history.undo.len();
    let rev = s.revision;
    let (_, events, _lease) = s.command_journal.subscribe().unwrap();
    let read = s.execute("agent.document", json!({})).unwrap();
    let request = json!({"token":read["token"],"sequence":id.0,"version":1});
    let draft = s.execute("agent.previewVersionDraft", request).unwrap();
    let mut expected = (*before).clone();
    let saved = original.item(id).unwrap();
    let target = expected.item_mut(id).unwrap();
    target.kind = saved.kind.clone();
    target.metadata.insert(crate::poema_metadata::KEY.into(), saved.metadata[crate::poema_metadata::KEY].clone());
    let mut independent = Session { project: Arc::new(expected), ..Default::default() };
    let document = crate::native_document::read(&mut independent, &Value::Null).unwrap();
    assert_eq!(draft["document"]["project"], document["project"]);
    assert!(Arc::ptr_eq(&s.project, &before));
    assert_eq!(s.sequence_history, history);
    assert_eq!(s.revision, rev);
    assert_eq!(s.history.undo.len(), depth);
    assert_eq!(crate::native_document::bounded_json(&s.state).unwrap(), editor);
    assert!(events.try_recv().is_err());
    let direct = json!({"token":read["token"],"preview":draft["preview"]});
    assert!(s.execute("agent.commitPreview", direct).unwrap_err().to_string().contains("final new-version agent stamp"));
    let mut meta: Value = serde_json::from_str(&saved.metadata[crate::poema_metadata::KEY]).unwrap();
    meta["root"] = json!({"version":3,"created":"2026-12-02T00:00:00Z","author":"agent","restored_from":1,"diff":{"author":"agent","restored_from":1,"restore_reason":"The editor requested the first cut, then one frame shorter."}});
    meta["fields"] = json!(["version", "created", "author", "restored_from", "diff"]);
    let clip = original.sequence(id).unwrap().video_tracks[0].items[0].id;
    let staged = s.execute("agent.previewDraft", json!({"token":read["token"],"sequence":id.0,"basePreview":draft["preview"],"operations":[{"command":"timeline.trim","params":{"clip":clip.0,"edge":"out","deltaFrames":-1}},{"command":"poema.setSequenceMetadata","params":{"metadata":meta}}]})).unwrap();
    assert!(Arc::ptr_eq(&s.project, &before));
    assert!(events.try_recv().is_err());
    let committed = s.execute("agent.commitPreview", json!({"token":read["token"],"preview":staged["preview"]})).unwrap();
    assert_eq!(s.history.undo.len(), depth + 1);
    assert_eq!(events.try_recv().unwrap()["command"], "agent.commitPreview");
    assert!(events.try_recv().is_err());
    assert_eq!(s.execute("poema.versionInfo", json!({"sequence":id.0})).unwrap()["currentVersion"], 3);
    let mut intended = original.sequence(id).unwrap().clone();
    intended.video_tracks[0].items[0].duration -= intended.settings.frame_rate.frame_duration();
    assert_eq!(*s.project.sequence(id).unwrap(), intended);
    assert_eq!(s.sequence_history.versions["p_versions|q_original"][&1], history.versions["p_versions|q_original"][&1]);
    let bytes = filmcraft_format::try_encode_with_history(&s.project, None, Some(&s.sequence_history), false).unwrap();
    let reopened = filmcraft_format::decode(&bytes).unwrap();
    assert_eq!(reopened.project, *s.project);
    assert_eq!(reopened.history, *s.sequence_history);
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    s.execute("agent.undo", json!({"token":read["token"],"commit":committed["commit"]})).unwrap();
    assert!(Arc::ptr_eq(&s.project, &before));
    assert_eq!(crate::native_document::bounded_json(&s.state).unwrap(), editor);
    assert_eq!(events.try_recv().unwrap()["command"], "agent.undo");
    assert!(events.try_recv().is_err());
    assert!(s.sequence_history.versions["p_versions|q_original"].contains_key(&3));
}
#[test]
fn private_history_draft_refuses_held_unknown_replacement_and_stale_without_changes() {
    let mut s = session();
    let id = s.state.active_sequence.unwrap();
    hold(&mut s);
    let read = s.execute("agent.document", json!({})).unwrap();
    let before = s.project.clone();
    let history = s.sequence_history.clone();
    let depth = s.history.undo.len();
    let revision = s.revision;
    for request in [
        json!({"token":read["token"],"sequence":id.0,"version":2}),
        json!({"token":read["token"],"sequence":id.0,"version":999}),
        json!({"token":read["token"],"sequence":id.0,"version":1,"project":{}}),
        json!({"token":read["token"],"sequence":id.0,"version":1,"basePreview":"foreign"}),
        json!({"token":"foreign","sequence":id.0,"version":1}),
    ] {
        assert!(s.execute("agent.previewVersionDraft", request).is_err());
        assert!(Arc::ptr_eq(&s.project, &before));
        assert_eq!(s.sequence_history, history);
        assert_eq!(s.history.undo.len(), depth);
        assert_eq!(s.revision, revision);
    }
    let preview = s.execute("agent.previewVersionDraft", json!({"token":read["token"],"sequence":id.0,"version":1})).unwrap();
    s.state.selection.clear();
    assert!(s.execute("agent.commitPreview", json!({"token":read["token"],"preview":preview["preview"]})).is_err());
    s.execute("agent.discardPreview", json!({"preview":preview["preview"]})).unwrap();
    assert!(
        s.execute("agent.previewDraft", json!({"token":read["token"],"sequence":id.0,"basePreview":preview["preview"],"operations":[{"command":"edit.undo"}]}))
            .is_err()
    );
    assert!(Arc::ptr_eq(&s.project, &before));
    assert_eq!(s.sequence_history, history);
    assert_eq!(s.history.undo.len(), depth);
}
#[test]
fn private_history_refuses_differing_sequence_annotations_instead_of_silent_state_loss() {
    let mut s = session();
    let id = s.state.active_sequence.unwrap();
    hold(&mut s);
    decision(&mut s, "agent.approveHeld");
    Arc::make_mut(&mut s.project).item_mut(id).unwrap().metadata.insert("own_unproved_history_fixture".into(), "audible-state".into());
    let read = s.execute("agent.document", json!({})).unwrap();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    assert!(
        s.execute("agent.previewVersionDraft", json!({"token":read["token"],"sequence":id.0,"version":1}))
            .unwrap_err()
            .to_string()
            .contains("historical sequence annotations differ")
    );
    assert!(Arc::ptr_eq(&s.project, &before));
    assert_eq!(s.history.undo.len(), depth);
}

#[test]
fn private_history_draft_rejects_incomplete_or_foreign_final_stamps_without_publication() {
    let mut s = session();
    let id = s.state.active_sequence.unwrap();
    hold(&mut s);
    decision(&mut s, "agent.approveHeld");
    let before = s.project.clone();
    let history = s.sequence_history.clone();
    let depth = s.history.undo.len();
    let revision = s.revision;
    let basis = s.execute("agent.document", json!({})).unwrap();
    let restore = s.execute("agent.previewVersionDraft", json!({"token":basis["token"],"sequence":id.0,"version":1})).unwrap();
    for (key, value) in [("created", json!("")), ("reason", json!("")), ("restored_from", json!(2)), ("version", json!(2)), ("project_id", json!("p_foreign"))]
    {
        let mut meta: Value = serde_json::from_str(&before.item(id).unwrap().metadata[crate::poema_metadata::KEY]).unwrap();
        meta["root"] = json!({"version":3,"created":"2026-12-02T00:00:00Z","author":"agent","restored_from":1,"diff":{"author":"agent","restored_from":1,"restore_reason":"The editor requested the original cut."}});
        meta["fields"] = json!(["version", "created", "author", "restored_from", "diff"]);
        if key == "project_id" {
            meta[key] = value;
        } else if key == "reason" {
            meta["root"]["diff"]["restore_reason"] = value;
        } else {
            meta["root"][key] = value;
        }
        let staged=s.execute("agent.previewDraft",json!({"token":basis["token"],"sequence":id.0,"basePreview":restore["preview"],"operations":[{"command":"poema.setSequenceMetadata","params":{"metadata":meta}}]})).unwrap();
        assert!(
            s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":staged["preview"]}))
                .unwrap_err()
                .to_string()
                .contains("final new-version agent stamp")
        );
        s.execute("agent.discardPreview", json!({"preview":staged["preview"]})).unwrap();
        assert!(Arc::ptr_eq(&s.project, &before));
        assert_eq!(s.sequence_history, history);
        assert_eq!(s.history.undo.len(), depth);
        assert_eq!(s.revision, revision);
    }
}

#[test]
fn a_new_finish_clears_its_pending_predecessor_in_the_same_preview_commit_and_undo() {
    let mut s = session();
    let sequence = s.state.active_sequence.unwrap();
    let held = hold(&mut s);
    let before = s.project.clone();
    let archive = s.sequence_history.clone();
    let candidate = archive.versions["p_versions|q_original"][&held["version"].as_u64().unwrap()].clone();
    let depth = s.history.undo.len();
    let (_, events, _lease) = s.command_journal.subscribe().unwrap();
    let info = s.execute("poema.versionInfo", json!({"sequence":sequence.0})).unwrap();
    let mut meta: Value = serde_json::from_str(&before.item(sequence).unwrap().metadata[crate::poema_metadata::KEY]).unwrap();
    meta["root"]["version"] = info["nextVersion"].clone();
    let clip = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
    let read = s.execute("agent.document", json!({})).unwrap();
    let preview = s
        .execute(
            "agent.previewProject",
            json!({
                "token":read["token"], "archiveScopes":[sequence.0],
                "scopes":[{"sequence":sequence.0,"operations":[
                    {"command":"poema.clearHeld","params":{"sequence":sequence.0}},
                    {"command":"timeline.trim","params":{"clip":clip,"edge":"out","deltaFrames":-1}},
                    {"command":"poema.setSequenceMetadata","params":{"metadata":meta}}
                ]}]
            }),
        )
        .unwrap();
    assert!(Arc::ptr_eq(&s.project, &before));
    assert_eq!(s.sequence_history, archive);
    assert_eq!(s.history.undo.len(), depth);
    assert!(events.try_recv().is_err());
    let committed = s.execute("agent.commitPreview", json!({"token":read["token"],"preview":preview["preview"]})).unwrap();
    let after = s.project.clone();
    assert_eq!(after.item(sequence).unwrap().metadata[poema_versions::HELD], "null");
    assert_ne!(after.sequence(sequence), before.sequence(sequence));
    assert_eq!(s.sequence_history.versions["p_versions|q_original"][&held["version"].as_u64().unwrap()], candidate);
    assert_eq!(s.history.undo.len(), depth + 1);
    let basis = s.execute("agent.document", json!({})).unwrap();
    s.execute("agent.undo", json!({"token":basis["token"],"commit":committed["commit"]})).unwrap();
    assert_eq!(crate::native_document::bounded_json(&s.project).unwrap(), crate::native_document::bounded_json(&before).unwrap());
    assert_eq!(s.sequence_history.versions["p_versions|q_original"][&held["version"].as_u64().unwrap()], candidate);
    let basis = s.execute("agent.document", json!({})).unwrap();
    s.execute("agent.redo", json!({"token":basis["token"],"commit":committed["commit"]})).unwrap();
    assert_eq!(crate::native_document::bounded_json(&s.project).unwrap(), crate::native_document::bounded_json(&after).unwrap());
    for command in ["agent.commitPreview", "agent.undo", "agent.redo"] {
        assert_eq!(events.try_recv().unwrap()["command"], command);
    }
    assert!(events.try_recv().is_err());
}

#[test]
fn superseding_refuses_invalid_or_missing_history_and_a_rejected_batch_keeps_the_pending_pointer() {
    let mut s = session();
    let sequence = s.state.active_sequence.unwrap();
    hold(&mut s);
    let before = s.project.clone();
    let archive = s.sequence_history.clone();
    let depth = s.history.undo.len();
    let revision = s.revision;
    for request in [json!({}), json!({"sequence":-1}), json!({"sequence":u64::MAX}), json!({"sequence":sequence.0,"project":{}})] {
        assert!(s.execute("poema.clearHeld", request).is_err());
        assert!(Arc::ptr_eq(&s.project, &before));
        assert_eq!(s.sequence_history, archive);
        assert_eq!(s.history.undo.len(), depth);
        assert_eq!(s.revision, revision);
    }
    let basis = s.execute("agent.document", json!({})).unwrap();
    assert!(
        s.execute(
            "agent.previewProject",
            json!({"token":basis["token"],"scopes":[{"sequence":sequence.0,"operations":[
                {"command":"poema.clearHeld","params":{"sequence":sequence.0}},
                {"command":"timeline.trim","params":{"clip":u64::MAX,"edge":"out","deltaFrames":-1}}
            ]}]})
        )
        .is_err()
    );
    assert!(Arc::ptr_eq(&s.project, &before));
    assert_eq!(s.sequence_history, archive);
    assert_eq!(s.history.undo.len(), depth);
    assert_eq!(s.revision, revision);
    Arc::make_mut(&mut s.sequence_history).versions.get_mut("p_versions|q_original").unwrap().remove(&2);
    let missing_archive = s.sequence_history.clone();
    assert!(s.execute("poema.clearHeld", json!({"sequence":sequence.0})).unwrap_err().to_string().contains("held native graph is missing"));
    assert!(Arc::ptr_eq(&s.project, &before));
    assert_eq!(s.sequence_history, missing_archive);
    assert_eq!(s.history.undo.len(), depth);
    assert_eq!(s.revision, revision);

    let mut ordinary = Session::default();
    ordinary.execute("file.openDemoProject", json!({})).unwrap();
    let before = ordinary.project.clone();
    let depth = ordinary.history.undo.len();
    let sequence = ordinary.state.active_sequence.unwrap();
    assert!(ordinary.execute("poema.clearHeld", json!({"sequence":sequence.0})).is_err());
    assert!(Arc::ptr_eq(&ordinary.project, &before));
    assert_eq!(ordinary.history.undo.len(), depth);
    assert!(ordinary.sequence_history.is_empty());
}

// Original trip fixtures by @1nspired; no files or client media.
fn trip_state() -> Value {
    json!({"stops":[{"status":"pending","label":"Own section"}],"cursor":0,"done":false,"flagged":0,"tally":{"uses":{},"names":{},"spans":[],"story_tod":null}})
}
#[test]
fn trip_bookkeeping_is_undoable_without_rewriting_immutable_cut_versions() {
    let mut s = session();
    let id = s.state.active_sequence.unwrap();
    hold(&mut s);
    decision(&mut s, "agent.discardHeld");
    let archive = s.sequence_history.clone();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    let request = json!({"sequence":id.0,"projectId":"p_versions","sequenceId":"q_original","walk":trip_state()});
    let basis = s.execute("agent.document", json!({})).unwrap();
    let preview = s
        .execute(
            "agent.previewProject",
            json!({"token":basis["token"],"scopes":[{"sequence":id.0,"operations":[{"command":"poema.setWalkState","params":request}]}]}),
        )
        .unwrap();
    assert!(Arc::ptr_eq(&s.project, &before));
    assert_eq!(s.history.undo.len(), depth);
    let commit = s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":preview["preview"]})).unwrap();
    assert_eq!(s.sequence_history, archive);
    assert_eq!(s.project.sequence(id), before.sequence(id));
    assert_eq!(poema_versions::signature(&s.project, id).unwrap(), poema_versions::signature(&before, id).unwrap());
    let with_trip = s.project.clone();
    let info = s.execute("poema.versionInfo", json!({"sequence":id.0})).unwrap();
    let mut meta: Value = serde_json::from_str(&s.project.item(id).unwrap().metadata[crate::poema_metadata::KEY]).unwrap();
    meta["root"]["version"] = info["nextVersion"].clone();
    let clip = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
    let basis = s.execute("agent.document", json!({})).unwrap();
    let next=s.execute("agent.previewProject",json!({"token":basis["token"],"archiveScopes":[id.0],"scopes":[{"sequence":id.0,"operations":[{"command":"timeline.trim","params":{"clip":clip,"edge":"out","deltaFrames":-1}},{"command":"poema.setSequenceMetadata","params":{"metadata":meta}}]}]})).unwrap();
    s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":next["preview"]})).unwrap();
    for (version, old) in &archive.versions["p_versions|q_original"] {
        assert_eq!(&s.sequence_history.versions["p_versions|q_original"][version], old);
    }
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, with_trip);
    let basis = s.execute("agent.document", json!({})).unwrap();
    assert!(s.execute("agent.undo", json!({"token":basis["token"],"commit":commit["commit"]})).unwrap_err().to_string().contains("another owner's history"));
    assert_eq!(s.project, with_trip);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, before);
}
#[test]
fn trip_rejects_foreign_ordinary_and_bad_suffix_without_a_bookkeeping_prefix() {
    let mut s = session();
    let id = s.state.active_sequence.unwrap();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    let revision = s.revision;
    for params in [
        json!({}),
        json!({"sequence":id.0,"projectId":"p_foreign","sequenceId":"q_original","walk":trip_state()}),
        json!({"sequence":id.0,"projectId":"p_versions","sequenceId":"q_original","walk":{"stops":[],"cursor":0}}),
    ] {
        assert!(s.execute("poema.setWalkState", params).is_err());
        assert!(Arc::ptr_eq(&s.project, &before));
        assert_eq!(s.history.undo.len(), depth);
        assert_eq!(s.revision, revision);
    }
    let basis = s.execute("agent.document", json!({})).unwrap();
    assert!(s.execute("agent.previewProject",json!({"token":basis["token"],"scopes":[{"sequence":id.0,"operations":[{"command":"poema.setWalkState","params":{"sequence":id.0,"projectId":"p_versions","sequenceId":"q_original","walk":trip_state()}},{"command":"timeline.trim","params":{"clip":u64::MAX,"edge":"out","deltaFrames":-1}}]}]})).is_err());
    assert!(Arc::ptr_eq(&s.project, &before));
    assert_eq!(s.history.undo.len(), depth);
    assert_eq!(s.revision, revision);
    let mut ordinary = Session::default();
    ordinary.execute("file.openDemoProject", json!({})).unwrap();
    let id = ordinary.state.active_sequence.unwrap();
    let before = ordinary.project.clone();
    assert!(ordinary.execute("poema.setWalkState", json!({"sequence":id.0,"projectId":"p_versions","sequenceId":"q_original","walk":trip_state()})).is_err());
    assert!(Arc::ptr_eq(&ordinary.project, &before));
}

#[test]
fn trip_state_cannot_advance_behind_a_pending_finish_that_would_restore_its_older_trip() {
    let mut s = session();
    hold(&mut s);
    let id = s.state.active_sequence.unwrap();
    let before = s.project.clone();
    let history = s.sequence_history.clone();
    let depth = s.history.undo.len();
    assert!(
        s.execute("poema.setWalkState", json!({"sequence":id.0,"projectId":"p_versions","sequenceId":"q_original","walk":trip_state()}))
            .unwrap_err()
            .to_string()
            .contains("pending finish")
    );
    assert!(Arc::ptr_eq(&s.project, &before));
    assert_eq!(s.sequence_history, history);
    assert_eq!(s.history.undo.len(), depth);
}

// Original synthetic sequence-filing cases by @1nspired. They use the engine's
// own guarded commands, essential archive and Undo, with no media or OS timers.
fn filing_session() -> Session {
    let mut s = session();
    let id = s.state.active_sequence.unwrap();
    s.execute("poema.setSequenceRecord", json!({"sequence":id.0,"projectId":"p_versions","sequenceId":"q_original","props":{"bin":"b_reels","superseded":true,"style":{"own":true},"created":"synthetic"}})).unwrap();
    s
}
fn file(s: &mut Session, bin: &str) -> Value {
    let id = s.state.active_sequence.unwrap();
    s.execute("poema.fileSequence", json!({"sequence":id.0,"projectId":"p_versions","sequenceId":"q_original","toBin":bin})).unwrap()
}
fn record_of(s: &Session) -> Value {
    serde_json::from_str(&s.project.item(s.state.active_sequence.unwrap()).unwrap().metadata[crate::poema_sequences::RECORD_KEY]).unwrap()
}
#[test]
fn filing_keeps_immutable_archive_hashes_and_still_allows_the_next_checked_cut() {
    let mut s = filing_session();
    hold(&mut s);
    decision(&mut s, "agent.discardHeld");
    let id = s.state.active_sequence.unwrap();
    let before = s.project.clone();
    let archive = s.sequence_history.clone();
    let depth = s.history.undo.len();
    assert_eq!(file(&mut s, "b_mom_ceremony")["changed"], true);
    assert_eq!(s.project.sequence(id), before.sequence(id));
    assert_eq!(record_of(&s)["props"], json!({"bin":"b_mom_ceremony","style":{"own":true},"created":"synthetic"}));
    assert_eq!(s.sequence_history, archive);
    assert_eq!(s.history.undo.len(), depth + 1);
    let quiet = s.project.clone();
    let revision = s.revision;
    assert_eq!(file(&mut s, "b_mom_ceremony")["changed"], false);
    assert!(Arc::ptr_eq(&s.project, &quiet));
    assert_eq!(s.revision, revision);
    let (_, preview) = prepare(&mut s);
    s.execute("agent.discardPreview", json!({"preview":preview["preview"]})).unwrap();
    // The archived publication gate is stricter than an ordinary preview.
    let mut meta: Value = serde_json::from_str(&s.project.item(id).unwrap().metadata[crate::poema_metadata::KEY]).unwrap();
    meta["root"]["version"] = json!(3);
    let clip = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
    let basis = s.execute("agent.document", json!({})).unwrap();
    let preview=s.execute("agent.previewProject",json!({"token":basis["token"],"archiveScopes":[id.0],"scopes":[{"sequence":id.0,"operations":[{"command":"timeline.trim","params":{"clip":clip,"edge":"out","deltaFrames":-1}},{"command":"poema.setSequenceMetadata","params":{"metadata":meta}}]}]})).unwrap();
    s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":preview["preview"]})).unwrap();
    for (version, old) in &archive.versions["p_versions|q_original"] {
        assert_eq!(&s.sequence_history.versions["p_versions|q_original"][version], old);
    }
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, quiet);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, before);
}
#[test]
fn filing_a_held_cut_keeps_its_receipt_and_cut_while_approval_keeps_current_filing() {
    for approve in [false, true] {
        let mut s = filing_session();
        let original = s.active_sequence().unwrap().clone();
        hold(&mut s);
        let id = s.state.active_sequence.unwrap();
        let before = s.project.clone();
        let archive = s.sequence_history.clone();
        let old_pending: Value = serde_json::from_str(&s.project.item(id).unwrap().metadata[poema_versions::HELD]).unwrap();
        file(&mut s, "b_mom_ceremony");
        let filed = s.project.clone();
        let pending: Value = serde_json::from_str(&s.project.item(id).unwrap().metadata[poema_versions::HELD]).unwrap();
        assert_ne!(pending["base"], old_pending["base"]);
        assert_eq!(pending["base"], poema_versions::signature(&s.project, id).unwrap());
        assert_eq!(pending["version"], old_pending["version"]);
        assert_eq!(pending["props"], old_pending["props"]);
        assert_eq!(s.active_sequence().unwrap(), &original);
        assert_eq!(s.sequence_history, archive);
        let bytes = filmcraft_format::try_encode_with_history(&s.project, None, Some(&s.sequence_history), false).unwrap();
        let reopened = filmcraft_format::decode(&bytes).unwrap();
        assert_eq!(reopened.project, *s.project);
        assert_eq!(reopened.history, *s.sequence_history);
        let expected = if approve { archive.versions["p_versions|q_original"][&2].snapshot.sequence(id).unwrap().clone() } else { original.clone() };
        decision(&mut s, if approve { "agent.approveHeld" } else { "agent.discardHeld" });
        assert_eq!(s.active_sequence().unwrap(), &expected);
        assert_eq!(record_of(&s)["props"], json!({"bin":"b_mom_ceremony","style":{"own":true},"created":"synthetic"}));
        assert_eq!(s.sequence_history, archive);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, filed);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, before);
    }
}
#[test]
fn filing_refuses_stale_held_cut_and_hostile_requests_without_changing_project_or_history() {
    let mut s = filing_session();
    hold(&mut s);
    let id = s.state.active_sequence.unwrap();
    let clip = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
    s.execute("timeline.trim", json!({"clip":clip,"edge":"out","deltaFrames":-1})).unwrap();
    let before = s.project.clone();
    let archive = s.sequence_history.clone();
    let revision = s.revision;
    let depth = s.history.undo.len();
    for params in [
        json!({}),
        json!({"sequence":id.0,"projectId":"p_foreign","sequenceId":"q_original","toBin":"b_reels"}),
        json!({"sequence":id.0,"projectId":"p_versions","sequenceId":"q_original","toBin":"../outside"}),
        json!({"sequence":id.0,"projectId":"p_versions","sequenceId":"q_original","toBin":"b_socials"}),
        json!({"sequence":id.0,"projectId":"p_versions","sequenceId":"q_original","toBin":"b_socials","props":{}}),
    ] {
        assert!(s.execute("poema.fileSequence", params).is_err());
        assert!(Arc::ptr_eq(&s.project, &before));
        assert_eq!(s.sequence_history, archive);
        assert_eq!(s.revision, revision);
        assert_eq!(s.history.undo.len(), depth);
    }
    let mut ordinary = Session::default();
    ordinary.execute("file.openDemoProject", json!({})).unwrap();
    let id = ordinary.state.active_sequence.unwrap();
    let before = ordinary.project.clone();
    assert!(ordinary.execute("poema.fileSequence", json!({"sequence":id.0,"projectId":"p_versions","sequenceId":"q_original","toBin":"b_socials"})).is_err());
    assert!(Arc::ptr_eq(&ordinary.project, &before));
}

#[test]
fn filing_with_an_invalid_batch_suffix_keeps_the_complete_prior_catalog_and_pending_pointer() {
    let mut s = filing_session();
    hold(&mut s);
    let id = s.state.active_sequence.unwrap();
    let before = s.project.clone();
    let archive = s.sequence_history.clone();
    let depth = s.history.undo.len();
    let read = s.execute("agent.document", json!({})).unwrap();
    assert!(s.execute("agent.preview",json!({"token":read["token"],"operations":[{"command":"poema.fileSequence","params":{"sequence":id.0,"projectId":"p_versions","sequenceId":"q_original","toBin":"b_socials"}},{"command":"timeline.trim","params":{"clip":u64::MAX,"edge":"out","deltaFrames":-1}}]})).is_err());
    assert!(Arc::ptr_eq(&s.project, &before));
    assert_eq!(s.sequence_history, archive);
    assert_eq!(s.history.undo.len(), depth);
}

#[test]
fn filing_exception_never_accepts_unarchived_sound_style_or_allocator_changes() {
    for change in ["cut", "style", "allocator"] {
        let mut s = filing_session();
        hold(&mut s);
        decision(&mut s, "agent.discardHeld");
        let id = s.state.active_sequence.unwrap();
        file(&mut s, "b_socials");
        let mut changed = (*s.project).clone();
        match change {
            "cut" => changed.sequence_mut(id).unwrap().audio_tracks[0].volume_db += 0.125,
            "style" => {
                let item = changed.item_mut(id).unwrap();
                let mut record: Value = serde_json::from_str(&item.metadata[crate::poema_sequences::RECORD_KEY]).unwrap();
                record["props"]["style"]["other"] = json!(true);
                item.metadata.insert(crate::poema_sequences::RECORD_KEY.into(), serde_json::to_string(&record).unwrap());
            }
            _ => changed.next_id += 1,
        }
        s.project = Arc::new(changed);
        let before = s.project.clone();
        let mut next = (*s.project).clone();
        let item = next.item_mut(id).unwrap();
        let mut meta: Value = serde_json::from_str(&item.metadata[crate::poema_metadata::KEY]).unwrap();
        meta["root"]["version"] = json!(3);
        item.metadata.insert(crate::poema_metadata::KEY.into(), serde_json::to_string(&meta).unwrap());
        assert!(poema_versions::captured_project(&s, &s.project, &Arc::new(next), &[id]).is_err(), "{change}");
        assert!(Arc::ptr_eq(&s.project, &before));
    }
}

#[test]
fn holding_a_newly_published_cut_keeps_current_filing_over_the_old_standing_catalog() {
    let mut s = filing_session();
    hold(&mut s);
    decision(&mut s, "agent.discardHeld");
    let id = s.state.active_sequence.unwrap();
    file(&mut s, "b_socials");
    let filed = s.project.clone();
    let mut meta: Value = serde_json::from_str(&s.project.item(id).unwrap().metadata[crate::poema_metadata::KEY]).unwrap();
    meta["root"]["version"] = json!(3);
    let clip = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
    let basis = s.execute("agent.document", json!({})).unwrap();
    let next=s.execute("agent.previewProject",json!({"token":basis["token"],"archiveScopes":[id.0],"scopes":[{"sequence":id.0,"operations":[{"command":"timeline.trim","params":{"clip":clip,"edge":"out","deltaFrames":-1}},{"command":"poema.setSequenceMetadata","params":{"metadata":meta}}]}]})).unwrap();
    s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":next["preview"]})).unwrap();
    let published = s.project.clone();
    let history = s.sequence_history.clone();
    let basis = s.execute("agent.document", json!({})).unwrap();
    s.execute("agent.holdCurrent",json!({"token":basis["token"],"sequence":id.0,"version":3,"standingVersion":1,"receipt":{"created":"2026-12-06T00:00:00Z","placed":1,"slots":1,"assembly":false}})).unwrap();
    assert_eq!(s.project.sequence(id), filed.sequence(id));
    assert_eq!(record_of(&s)["props"]["bin"], "b_socials");
    assert_eq!(s.sequence_history, history);
    decision(&mut s, "agent.approveHeld");
    assert_eq!(s.project.sequence(id), published.sequence(id));
    assert_eq!(record_of(&s)["props"]["bin"], "b_socials");
    assert_eq!(s.sequence_history, history);
}
