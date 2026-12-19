//! Original generated preview-size fixtures by @1nspired.
//! A whole multicam session is staged as one prepared publication: a request at
//! the bound, in one scope, stages and commits as one Undo that restores the
//! project exactly, and one operation past the bound refuses with nothing changed.
use crate::Session;
use crate::agent_follow::MAX_PREVIEW_OPERATIONS;
use filmcraft_project::ItemId;
use serde_json::{Value, json};
use std::sync::Arc;

fn fixture() -> (Session, ItemId, ItemId, i64) {
    let mut s = Session::default();
    let (mut p, q) = crate::demo::demo_project(&s.media);
    let source = p.items.values().find(|i| i.name == "Bars and Tone").unwrap().id;
    let seq = p.sequence_mut(q).unwrap();
    for t in seq.all_tracks_mut() {
        t.items.clear();
        t.transitions.clear();
    }
    let frame = seq.settings.frame_rate.frame_duration().0;
    s.project = Arc::new(p);
    s.state.active_sequence = Some(q);
    (s, q, source, frame)
}

// A session lays several operations per clip, so each one-frame shot is placed
// over itself this many times: the cut has n / PER_SHOT shots, end to end.
const PER_SHOT: usize = 16;
fn placements(source: ItemId, frame: i64, n: usize) -> Vec<Value> {
    (0..n)
        .map(|i| json!({"command":"timeline.place","params":{"item":source.0,"track":"V1","time":frame * (i / PER_SHOT) as i64,"sourceIn":0,"duration":frame,"video":true,"audio":false}}))
        .collect()
}

#[test]
fn a_preview_at_the_bound_in_one_scope_publishes_as_one_undo_that_restores_the_project() {
    let (mut s, q, source, frame) = fixture();
    let n = MAX_PREVIEW_OPERATIONS;
    assert!(n > 256, "past a single agent.apply batch");
    let standing = s.project.clone();
    let depth = s.history.undo.len();
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    let preview =
        s.execute("agent.previewProject", json!({"token":read["token"],"scopes":[{"sequence":q.0,"operations":placements(source, frame, n)}]})).unwrap();
    let done = s.execute("agent.commitPreview", json!({"token":read["token"],"preview":preview["preview"]})).unwrap();
    assert_eq!(s.project.sequence(q).unwrap().video_tracks[0].items.len(), n.div_ceil(PER_SHOT), "every shot is in the published cut, once");
    assert_eq!(s.history.undo.len(), depth + 1, "the whole publication is one Undo");
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    s.execute("agent.undo", json!({"token":read["token"],"commit":done["commit"]})).unwrap();
    assert_eq!(*s.project, *standing, "one Undo restores the project exactly");
}

#[test]
fn a_preview_one_past_the_bound_refuses_and_changes_nothing() {
    let (mut s, q, source, frame) = fixture();
    let standing = s.project.clone();
    let depth = s.history.undo.len();
    let read = s.execute("agent.snapshot", json!({})).unwrap();
    let refused = s
        .execute(
            "agent.previewProject",
            json!({"token":read["token"],"scopes":[{"sequence":q.0,"operations":placements(source, frame, MAX_PREVIEW_OPERATIONS + 1)}]}),
        )
        .unwrap_err();
    assert!(refused.to_string().contains("need bounded scopes"), "refused by the operation bound: {refused}");
    assert_eq!(*s.project, *standing);
    assert_eq!(s.history.undo.len(), depth);
}
