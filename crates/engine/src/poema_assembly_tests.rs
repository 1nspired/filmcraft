//! Original synthetic assembly transaction fixtures by @1nspired.
use crate::{Session, agent_follow};
use filmcraft_project::{ItemId, SequenceHistory};
use serde_json::{Value, json};
use std::sync::Arc;

fn fixture() -> (Session, ItemId, ItemId) {
    let mut s = Session::default();
    let (p, foreground) = crate::demo::demo_project(&s.media);
    let source = p.items.values().find(|i| i.name == "Bars and Tone").unwrap().id;
    s.project = Arc::new(p);
    s.state.active_sequence = Some(foreground);
    (s, foreground, source)
}
fn request(s: &mut Session, source: ItemId) -> (Value, ItemId) {
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    let mut request = json!({"token":read["token"],"creations":[{"name":"Synthetic song assembly","frame":{"width":320,"height":180,"rate":{"num":24,"den":1}}}],"scopes":[]});
    let (prefix, _, _) = agent_follow::stage(s, &request).unwrap();
    let added = prefix.project.items.keys().find(|id| !s.project.items.contains_key(id)).copied().unwrap();
    let q = prefix.project.sequence(added).unwrap();
    let meta = json!({"schema":1,"project_id":"p_assembly","sequence_id":"q_assembly","root":{"version":0,"author":"agent"},"fields":["version","author"],"settings":{"width":320,"height":180,"fps":24},"tracks":{},"assets":{},"links":{}});
    request["creations"][0]["metadata"] = meta.clone();
    request["creations"][0]["record"] =
        json!({"projectId":"p_assembly","sequenceId":"q_assembly","props":{"style":{"assembly":{"song_asset_id":"a_song","title":"Synthetic song"}}}});
    let mut after = meta;
    after["root"]["version"] = json!(1);
    request["scopes"] = json!([{"sequence":added.0,"operations":[{"command":"timeline.place","params":{"item":source.0,"track":q.video_tracks[0].id.0,"time":0,"sourceIn":0,"duration":q.settings.frame_rate.frame_duration().0*24,"video":true,"audio":false}},{"command":"poema.setSequenceMetadata","params":{"metadata":after}}]}]);
    request["archiveScopes"] = json!([added.0]);
    (request, added)
}
fn publish(s: &mut Session, params: Value) -> Value {
    let prepared = s.execute("agent.previewProject", params.clone()).unwrap();
    s.execute("agent.commitPreview", json!({"token":params["token"],"preview":prepared["preview"]})).unwrap()
}
#[test]
fn album_audit_preserves_retained_cut_held_pointer_and_save_history_without_a_new_schema() {
    let (mut s, _, source) = fixture();
    let (mut params, added) = request(&mut s, source);
    params["creations"][0]["record"]["props"]["style"] =
        json!({"album":{"tracks":[{"track":1,"song_asset_id":"a_song","offset":0,"duration":1,"sequence_id":"q_track"}]}});
    publish(&mut s, params);
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    let held = s.execute("agent.holdCurrent", json!({"token":read["token"],"sequence":added.0,"version":1,"standingVersion":0,"receipt":{"created":"2026-11-29T15:09:00Z","placed":1,"slots":1,"assembly":true}})).unwrap();
    let graph = s.project.clone();
    let depth = s.history.undo.len();
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    publish(&mut s, json!({"token":read["token"],"scopes":[],"assemblyAudits":[{"sequence":added.0,"version":1}]}));
    let key = SequenceHistory::key("p_assembly", "q_assembly").unwrap();
    let audit = s.sequence_history.assembly_audits[&key].clone();
    assert_eq!(audit.file, "assembly_q_assembly_v1.json");
    assert_eq!(s.project, graph);
    assert_eq!(s.history.undo.len(), depth);
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    s.execute("agent.undo", json!({"token":read["token"],"commit":held["native"]["commit"]})).unwrap();
    assert_eq!(s.sequence_history.assembly_audits[&key], audit);
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    s.execute("agent.redo", json!({"token":read["token"],"commit":held["native"]["commit"]})).unwrap();
    let bytes = filmcraft_format::try_encode_with_history(&s.project, None, Some(&s.sequence_history), false).unwrap();
    let wire: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(wire["poema_extension"]["version"], 8);
    let loaded = filmcraft_format::decode(&bytes).unwrap();
    assert_eq!(loaded.history, *s.sequence_history);
    assert_eq!(loaded.project, *s.project);
}
#[test]
fn album_audit_refuses_missing_empty_or_over_budget_catalog_before_any_prefix() {
    for tracks in [Value::Null, json!([]), json!(vec![json!({}); 9])] {
        let (mut s, _, source) = fixture();
        let (mut params, added) = request(&mut s, source);
        params["creations"][0]["record"]["props"]["style"] = json!({"album":{"tracks":tracks}});
        publish(&mut s, params);
        let graph = s.project.clone();
        let history = s.sequence_history.clone();
        let depth = s.history.undo.len();
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        assert!(
            s.execute("agent.previewProject", json!({"token":read["token"],"scopes":[],"assemblyAudits":[{"sequence":added.0,"version":1}]}))
                .unwrap_err()
                .to_string()
                .contains("bounded album")
        );
        assert_eq!(s.project, graph);
        assert_eq!(s.sequence_history, history);
        assert_eq!(s.history.undo.len(), depth);
    }
}
#[test]
fn new_assembly_is_one_edit_with_real_empty_and_populated_archives_and_unchanged_foreground() {
    let (mut s, foreground, source) = fixture();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    let (params, added) = request(&mut s, source);
    let preview = s.execute("agent.previewProject", params.clone()).unwrap();
    assert!(Arc::ptr_eq(&s.project, &before));
    assert!(s.sequence_history.is_empty());
    let committed = s.execute("agent.commitPreview", json!({"token":params["token"],"preview":preview["preview"]})).unwrap();
    assert_eq!(s.state.active_sequence, Some(foreground));
    assert_eq!(s.history.undo.len(), depth + 1);
    assert_eq!(s.project.sequence(added).unwrap().video_tracks[0].items.len(), 1);
    for (id, item) in &before.items {
        assert_eq!(s.project.items[id], *item);
    }
    let key = SequenceHistory::key("p_assembly", "q_assembly").unwrap();
    let versions = &s.sequence_history.versions[&key];
    assert!(versions[&0].snapshot.sequence(added).unwrap().video_tracks[0].items.is_empty());
    assert_eq!(versions[&1].snapshot.sequence(added), s.project.sequence(added));
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    s.execute("agent.undo", json!({"token":read["token"],"commit":committed["commit"]})).unwrap();
    assert_eq!(s.project, before);
    assert!(s.sequence_history.versions[&key].contains_key(&1));
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    s.execute("agent.redo", json!({"token":read["token"],"commit":committed["commit"]})).unwrap();
    assert_eq!(s.project.sequence(added).unwrap().video_tracks[0].items.len(), 1);
}
#[test]
fn creation_suffix_failure_and_stale_preview_never_publish_an_empty_sequence() {
    let (mut s, _, source) = fixture();
    let (params, _) = request(&mut s, source);
    let before = s.project.clone();
    let history = s.sequence_history.clone();
    let revision = s.revision;
    let mut bad = params.clone();
    bad["scopes"][0]["operations"].as_array_mut().unwrap().push(json!({"command":"poema.patchClip","params":{"clip":u64::MAX,"enabled":false}}));
    assert!(s.execute("agent.previewProject", bad).is_err());
    assert!(Arc::ptr_eq(&s.project, &before));
    assert_eq!(s.sequence_history, history);
    assert_eq!(s.revision, revision);
    let preview = s.execute("agent.previewProject", params.clone()).unwrap();
    s.bump_view();
    assert!(s.execute("agent.commitPreview", json!({"token":params["token"],"preview":preview["preview"]})).is_err());
    assert!(Arc::ptr_eq(&s.project, &before));
    assert_eq!(s.sequence_history, history);
}
#[test]
fn assembly_audit_is_essential_outside_cut_undo_and_does_not_stale_the_held_proposal() {
    let (mut s, _, source) = fixture();
    let (params, added) = request(&mut s, source);
    publish(&mut s, params);
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    let held=s.execute("agent.holdCurrent",json!({"token":read["token"],"sequence":added.0,"version":1,"standingVersion":0,"receipt":{"created":"2026-11-29T15:09:00Z","placed":1,"slots":1,"assembly":true}})).unwrap();
    let cut = s.project.clone();
    let depth = s.history.undo.len();
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    publish(&mut s, json!({"token":read["token"],"scopes":[],"assemblyAudits":[{"sequence":added.0,"version":1}]}));
    assert_eq!(s.project, cut);
    assert_eq!(s.history.undo.len(), depth);
    let key = SequenceHistory::key("p_assembly", "q_assembly").unwrap();
    let audit = s.sequence_history.assembly_audits[&key].clone();
    assert_eq!(audit.file, "assembly_q_assembly_v1.json");
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    s.execute("agent.undo", json!({"token":read["token"],"commit":held["native"]["commit"]})).unwrap();
    assert_eq!(s.sequence_history.assembly_audits[&key], audit);
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    s.execute("agent.redo", json!({"token":read["token"],"commit":held["native"]["commit"]})).unwrap();
    let bytes = filmcraft_format::try_encode_with_history(&s.project, None, Some(&s.sequence_history), false).unwrap();
    let wire: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(wire["poema_extension"]["version"], 8);
    let loaded = filmcraft_format::decode(&bytes).unwrap();
    assert_eq!(loaded.history, *s.sequence_history);
    assert_eq!(loaded.project, *s.project);
    let mut mislabeled = wire;
    mislabeled["poema_extension"]["version"] = json!(7);
    assert!(filmcraft_format::decode(&serde_json::to_vec(&mislabeled).unwrap()).unwrap_err().to_string().contains("version 8"));
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    s.execute("agent.approveHeld", json!({"token":read["token"],"sequence":added.0})).unwrap();
    assert_eq!(s.project.sequence(added).unwrap().video_tracks[0].items.len(), 1);
    assert_eq!(s.sequence_history.assembly_audits[&key], audit);
}
#[test]
fn audit_refuses_unretained_or_foreign_versions_and_redirected_creation_without_changing_state() {
    let (mut s, _, source) = fixture();
    let (mut bad, added) = request(&mut s, source);
    bad["creations"][0]["record"]["sequence"] = json!(added.0);
    let before = s.project.clone();
    assert!(s.execute("agent.previewProject", bad).is_err());
    assert!(Arc::ptr_eq(&s.project, &before));
    let (params, added) = request(&mut s, source);
    publish(&mut s, params);
    for (sequence, version) in [(added.0, 20), (u64::MAX, 1)] {
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        let cut = s.project.clone();
        let history = s.sequence_history.clone();
        assert!(
            s.execute("agent.previewProject", json!({"token":read["token"],"scopes":[],"assemblyAudits":[{"sequence":sequence,"version":version}]})).is_err()
        );
        assert!(Arc::ptr_eq(&s.project, &cut));
        assert_eq!(s.sequence_history, history);
    }
}

// Original @1nspired fixture: a song-prep cut activates only with its contents.
#[test]
fn active_creation_publishes_with_its_cut_and_undo_restores_the_previous_foreground() {
    let (mut s, foreground, source) = fixture();
    let (mut params, added) = request(&mut s, source);
    params["creations"][0]["activate"] = json!(true);
    let before = s.project.clone();
    let state = crate::native_document::bounded_json(&(&s.state, &s.state.clipboard)).unwrap();
    let depth = s.history.undo.len();
    let preview = s.execute("agent.previewProject", params.clone()).unwrap();
    assert!(Arc::ptr_eq(&s.project, &before));
    assert_eq!(crate::native_document::bounded_json(&(&s.state, &s.state.clipboard)).unwrap(), state);
    assert!(s.sequence_history.is_empty());
    let committed = s.execute("agent.commitPreview", json!({"token":params["token"],"preview":preview["preview"]})).unwrap();
    assert_eq!(s.state.active_sequence, Some(added));
    assert_eq!(s.history.undo.len(), depth + 1);
    assert_eq!(s.project.sequence(added).unwrap().video_tracks[0].items.len(), 1);
    for (id, item) in &before.items {
        assert_eq!(s.project.items[id], *item);
    }
    let key = SequenceHistory::key("p_assembly", "q_assembly").unwrap();
    assert!(s.sequence_history.versions[&key][&0].snapshot.sequence(added).unwrap().video_tracks[0].items.is_empty());
    assert_eq!(s.sequence_history.versions[&key][&1].snapshot.sequence(added), s.project.sequence(added));
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    s.execute("agent.undo", json!({"token":read["token"],"commit":committed["commit"]})).unwrap();
    assert_eq!(s.project, before);
    assert_eq!(s.state.active_sequence, Some(foreground));
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    s.execute("agent.redo", json!({"token":read["token"],"commit":committed["commit"]})).unwrap();
    // Ordinary native Redo restores the graph, preserving the valid editor tab.
    assert_eq!(s.state.active_sequence, Some(foreground));
    assert_eq!(s.project.sequence(added).unwrap().video_tracks[0].items.len(), 1);
}
#[test]
fn active_creation_failure_and_stale_editor_leave_no_cut_or_foreground_prefix() {
    let (mut s, _, source) = fixture();
    let (mut params, _) = request(&mut s, source);
    params["creations"][0]["activate"] = json!(true);
    let before = s.project.clone();
    let state = crate::native_document::bounded_json(&(&s.state, &s.state.clipboard)).unwrap();
    let history = s.sequence_history.clone();
    let mut bad = params.clone();
    bad["scopes"][0]["operations"].as_array_mut().unwrap().push(json!({"command":"poema.patchClip","params":{"clip":u64::MAX,"enabled":false}}));
    assert!(s.execute("agent.previewProject", bad).is_err());
    assert_eq!(s.project, before);
    assert_eq!(crate::native_document::bounded_json(&(&s.state, &s.state.clipboard)).unwrap(), state);
    assert_eq!(s.sequence_history, history);
    let preview = s.execute("agent.previewProject", params.clone()).unwrap();
    s.bump_view();
    let editor = crate::native_document::bounded_json(&(&s.state, &s.state.clipboard)).unwrap();
    assert!(s.execute("agent.commitPreview", json!({"token":params["token"],"preview":preview["preview"]})).is_err());
    assert_eq!(s.project, before);
    assert_eq!(crate::native_document::bounded_json(&(&s.state, &s.state.clipboard)).unwrap(), editor);
    assert_eq!(s.sequence_history, history);
}
