//! Original synthetic command/persistence fixtures by @1nspired.
use crate::Session;
use filmcraft_project::{COMPONENT_LINKS_KEY, ClipId, ComponentLinks};
use filmcraft_time::Tick;
use serde_json::{Value, json};
use std::sync::Arc;
fn fixture() -> (Session, u64, u64, u64) {
    let mut s = Session::default();
    let (mut p, q) = crate::demo::demo_project(&s.media);
    let new = p.alloc_id();
    let seq = p.sequence_mut(q).unwrap();
    for t in seq.all_tracks_mut() {
        for c in &mut t.items {
            c.link = None;
        }
    }
    let v = seq.video_tracks[0].items[0].id.0;
    let a = seq.audio_tracks[0].items[0].id.0;
    let mut other = seq.audio_tracks[0].items[0].clone();
    other.id = ClipId(new);
    other.start = seq.audio_tracks[0].items.iter().map(|c| c.end()).max().unwrap() + seq.settings.frame_rate.frame_duration();
    seq.audio_tracks[0].items.push(other);
    s.project = Arc::new(p);
    s.state.active_sequence = Some(q);
    (s, v, a, new)
}
fn intent(v: u64, a: u64, b: u64) -> Value {
    json!({"clips":[b,v,a,b],"id":"link_synthetic","syncOffsets":{a.to_string():"254016000",b.to_string():"-508032000"},"provenance":{"source":"human","rationale":"synthetic named sound"}})
}
#[test]
fn component_links_keep_request_order_exact_offsets_geometry_carriers_and_one_undo() {
    let (mut s, v, a, b) = fixture();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    let (_, events, _lease) = s.command_journal.subscribe().unwrap();
    s.execute("poema.linkComponents", intent(v, a, b)).unwrap();
    let q = s.state.active_sequence.unwrap();
    let state = ComponentLinks::read(&s.project, q).unwrap().unwrap();
    let group = &state.groups[0];
    assert_eq!(group.members, vec![b.to_string(), v.to_string(), a.to_string()]);
    assert_eq!(group.sync_offsets[&a.to_string()], "254016000");
    assert_eq!(group.sync_offsets[&b.to_string()], "-508032000");
    for t in before.sequence(q).unwrap().all_tracks() {
        for c in &t.items {
            let now = s.project.sequence(q).unwrap().find_item(c.id).unwrap().1;
            let mut expected = c.clone();
            if [v, a, b].contains(&c.id.0) {
                expected.link = Some(group.native.parse().unwrap());
            }
            assert_eq!(now, &expected);
        }
    }
    assert_eq!(s.history.undo.len(), depth + 1);
    assert_eq!(events.try_recv().unwrap()["command"], "poema.linkComponents");
    assert!(events.try_recv().is_err());
    let after = s.project.clone();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, before);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(s.project, after);
    let bytes = filmcraft_format::try_encode_with_history(&s.project, None, None, false).unwrap();
    let loaded = filmcraft_format::decode(&bytes).unwrap();
    assert_eq!(loaded.project, *after);
    let wire: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(wire["poema_extension"]["version"], 7);
    for version in [1, 2, 3] {
        let mut bad = wire.clone();
        bad["poema_extension"]["version"] = json!(version);
        assert!(filmcraft_format::decode(&serde_json::to_vec(&bad).unwrap()).unwrap_err().to_string().contains("version 4"));
    }
}
#[test]
fn component_unlink_is_sequential_dissolves_lonely_partner_and_undo_restores_intent() {
    let (mut s, v, a, b) = fixture();
    s.execute("poema.linkComponents", intent(v, a, b)).unwrap();
    let before = s.project.clone();
    let result = s.execute("poema.unlinkComponents", json!({"clips":[b,a,v,b]})).unwrap();
    assert_eq!(result["changed"], json!([b, a]));
    let q = s.state.active_sequence.unwrap();
    assert!(ComponentLinks::read(&s.project, q).unwrap().unwrap().groups.is_empty());
    for id in [v, a, b] {
        assert_eq!(s.project.sequence(q).unwrap().find_item(ClipId(id)).unwrap().1.link, None);
    }
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, before);
    let snapshot = s.project.clone();
    let depth = s.history.undo.len();
    assert_eq!(s.execute("poema.unlinkComponents", json!({"clips":[u64::MAX]})).unwrap()["changed"], json!([]));
    assert_eq!(s.project, snapshot);
    assert_eq!(s.history.undo.len(), depth);
}
#[test]
fn unproved_native_membership_changes_refuse_without_prefix_writes_or_history_loss() {
    let (mut s, v, a, b) = fixture();
    s.execute("poema.linkComponents", intent(v, a, b)).unwrap();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    let refusal = s.execute("clip.link", json!({"clips":[a]})).unwrap_err().to_string();
    assert!(refusal.contains("canonical link"), "{refusal}");
    assert_eq!(s.project, before);
    assert_eq!(s.history.undo.len(), depth);
    let q = s.state.active_sequence.unwrap();
    let error = s
        .edit("unproved split", |p, _| {
            let seq = p.sequence_mut(q).unwrap();
            let mut c = seq.find_item(ClipId(v)).unwrap().1.clone();
            c.id = ClipId(u64::MAX - 1);
            c.start += Tick(1);
            seq.video_tracks[0].items.push(c);
            Ok(())
        })
        .unwrap_err();
    assert!(error.to_string().contains("preservation proof"));
    assert_eq!(s.project, before);
    assert_eq!(s.history.undo.len(), depth);
    let mut corrupt = (*before).clone();
    corrupt.item_mut(q).unwrap().metadata.insert(COMPONENT_LINKS_KEY.into(), "{bad".into());
    assert!(filmcraft_format::try_encode_with_history(&corrupt, None, None, false).is_err());
    let mut wire: Value = serde_json::from_slice(&filmcraft_format::try_encode_with_history(&before, None, None, false).unwrap()).unwrap();
    for entry in wire["poema_extension"]["state"].as_array_mut().unwrap() {
        if entry["path"].as_array().unwrap().iter().any(|v| v == COMPONENT_LINKS_KEY) {
            entry["value"] = json!("{bad");
        }
    }
    assert!(filmcraft_format::decode(&serde_json::to_vec(&wire).unwrap()).is_err());
}
#[test]
fn invalid_component_suffix_and_locked_requested_member_leave_the_project_unchanged() {
    let (mut s, v, a, b) = fixture();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    let mut bad = intent(v, a, b);
    bad["clips"] = json!([v, a, u64::MAX]);
    assert!(s.execute("poema.linkComponents", bad).is_err());
    assert_eq!(s.project, before);
    assert_eq!(s.history.undo.len(), depth);
    let q = s.state.active_sequence.unwrap();
    Arc::make_mut(&mut s.project).sequence_mut(q).unwrap().audio_tracks[0].locked = true;
    let locked = s.project.clone();
    assert!(s.execute("poema.linkComponents", intent(v, a, b)).is_err());
    assert_eq!(s.project, locked);
}

#[test]
fn archived_only_component_links_are_essential_and_validate_before_read_or_write() {
    let (mut s, v, a, b) = fixture();
    let original = s.project.clone();
    s.execute("poema.linkComponents", intent(v, a, b)).unwrap();
    let linked = s.project.clone();
    let q = s.state.active_sequence.unwrap();
    let key = filmcraft_project::SequenceHistory::key("p_fixture", "q_fixture").unwrap();
    let version = filmcraft_project::SequenceVersion {
        project_id: "p_fixture".into(),
        sequence_id: "q_fixture".into(),
        native_sequence: q,
        version: 1,
        snapshot: linked.clone(),
        signature: "f".repeat(64),
    };
    let history = filmcraft_project::SequenceHistory {
        floors: std::collections::BTreeMap::from([(key.clone(), 1)]),
        versions: std::collections::BTreeMap::from([(key, std::collections::BTreeMap::from([(1, Arc::new(version))]))]),
        follow_records: Default::default(),
        assembly_audits: Default::default(),
        fit_pick_records: Default::default(),
    };
    let bytes = filmcraft_format::try_encode_with_history(&original, None, Some(&history), false).unwrap();
    let loaded = filmcraft_format::decode(&bytes).unwrap();
    assert_eq!(loaded.project, *original);
    assert_eq!(loaded.history, history);
    let mut old: Value = serde_json::from_slice(&bytes).unwrap();
    old["poema_extension"]["version"] = json!(3);
    assert!(filmcraft_format::decode(&serde_json::to_vec(&old).unwrap()).unwrap_err().to_string().contains("version 4"));
    let mut corrupt = history.clone();
    let version = corrupt.versions.values_mut().next().unwrap().values_mut().next().unwrap();
    Arc::make_mut(&mut Arc::make_mut(version).snapshot).item_mut(q).unwrap().metadata.insert(COMPONENT_LINKS_KEY.into(), "{bad".into());
    assert!(filmcraft_format::try_encode_with_history(&original, None, Some(&corrupt), false).is_err());
    let mut bad: Value = serde_json::from_slice(&bytes).unwrap();
    bad["poema_extension"]["history"]["versions"]["p_fixture|q_fixture"]["1"]["snapshot"]["items"][q.0.to_string()]["metadata"][COMPONENT_LINKS_KEY] =
        json!("{bad");
    assert!(filmcraft_format::decode(&serde_json::to_vec(&bad).unwrap()).is_err());
}
