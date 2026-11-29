use super::*;
use filmcraft_project::{SequenceHistory, SequenceVersion};
use std::sync::Arc;
fn fixture() -> (Project, SequenceHistory) {
    let mut project = Project::new("essential history");
    let q = project.new_sequence("q", Default::default(), 1, 1, None);
    let mut history = SequenceHistory::default();
    history.declare_floor(SequenceHistory::key("p_test", "q_test").unwrap(), 19).unwrap();
    history
        .insert(SequenceVersion {
            project_id: "p_test".into(),
            sequence_id: "q_test".into(),
            native_sequence: q,
            version: 20,
            snapshot: Arc::new(project.clone()),
            signature: "a".repeat(64),
        })
        .unwrap();
    (project, history)
}
#[test]
fn essential_history_roundtrips_even_when_view_is_unreadable() {
    let (project, history) = fixture();
    let bytes = encode_with_history(&project, None, Some(&history), false);
    let mut doc: Value = serde_json::from_slice(&bytes).unwrap();
    doc["view"] = serde_json::json!({"open_sequences":"broken"});
    let loaded = decode(&serde_json::to_vec(&doc).unwrap()).unwrap();
    assert_eq!(loaded.project, project);
    assert_eq!(loaded.history, history);
    assert!(loaded.view.is_none());
    assert_eq!(loaded.schema_version, 19);
}
#[test]
fn corrupt_history_refuses_the_whole_file_instead_of_dropping_it() {
    let (project, history) = fixture();
    let doc: Value = serde_json::from_slice(&encode_with_history(&project, None, Some(&history), false)).unwrap();
    for bad in
        [serde_json::json!(null), serde_json::json!({"versions":"bad"}), serde_json::json!({"unexpected":true}), serde_json::json!({"floors":{"invalid":1}})]
    {
        let mut altered = doc.clone();
        altered["poema_extension"]["history"] = bad;
        assert!(matches!(decode(&serde_json::to_vec(&altered).unwrap()), Err(FormatError::Corrupt(_))));
    }
    let mut altered = doc;
    altered["poema_extension"]["history"]["versions"]["p_test|q_test"]["20"]["signature"] = serde_json::json!("bad");
    assert!(decode(&serde_json::to_vec(&altered).unwrap()).is_err());
}
#[test]
fn schema21_migrates_to_empty_essential_history_without_changing_project() {
    let (project, _) = fixture();
    let mut doc: Value = serde_json::from_slice(&encode(&project, false)).unwrap();
    doc["schema_version"] = serde_json::json!(21);
    let loaded = decode_legacy_poema(&serde_json::to_vec(&doc).unwrap()).unwrap();
    assert!(loaded.history.is_empty());
    assert_eq!(loaded.project, project);
    assert!(loaded.migrated());
}
#[test]
fn history_files_refuse_oversize_and_dangling_pending_pointers() {
    let (mut project, history) = fixture();
    let q = project.sequences().next().unwrap().id;
    project.item_mut(q).unwrap().metadata.insert("poema.held.v1".into(), "{\"version\":99,\"base\":\"bad\",\"props\":{}}".into());
    assert!(decode(&encode_with_history(&project, None, Some(&history), false)).is_err());
    let (mut project, history) = fixture();
    project.notes = "x".repeat(4 * 1024 * 1024);
    assert!(decode(&encode_with_history(&project, None, Some(&history), false)).is_err());
}
#[test]
fn native_history_ids_are_monotonic_and_versions_cannot_be_overwritten() {
    let (_, mut history) = fixture();
    let key = SequenceHistory::key("p_test", "q_test").unwrap();
    let version = (*history.versions[&key][&20]).clone();
    assert_eq!(history.next_version(&key, 1).unwrap(), 21);
    assert!(history.insert(version).is_err());
    history.declare_floor(key.clone(), 1).unwrap();
    assert_eq!(history.next_version(&key, 1).unwrap(), 21);
    assert!(SequenceHistory::key("p|foreign", "q").is_err());
    assert!(history.declare_floor("invalid".into(), 1).is_err());
    history.declare_floor(key.clone(), filmcraft_project::MAX_EDITORIAL_VERSION).unwrap();
    assert!(history.next_version(&key, 1).is_err());
}
