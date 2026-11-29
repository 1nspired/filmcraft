//! Original synthetic overlay/atomicity fixtures by @1nspired.
use crate::Session;
use filmcraft_project::{ClipId, ClipIdentity, SequenceSettings, TrackKind};
use filmcraft_time::{FrameRate, Tick, TimeRange};
use serde_json::json;
use std::{collections::BTreeMap, sync::Arc};
fn fixture() -> (Session, Vec<ClipId>) {
    let mut s = Session::default();
    let (mut p, _) = crate::demo::demo_project(&s.media);
    let source = p.items.values().find(|i| i.name == "Bars and Tone").unwrap().id;
    let settings = SequenceSettings { frame_rate: FrameRate::FPS_24, ..SequenceSettings::default() };
    let q = p.new_sequence("Own beat overlays", settings, 2, 1, None);
    let mut ids = vec![];
    for n in 0..2 {
        let mut c = p
            .make_track_item(source, TrackKind::Video, Tick::from_units(n * 2, 1), TimeRange::new(Tick::ZERO, Tick::from_units(2, 1)), FrameRate::FPS_24)
            .unwrap();
        for e in &mut c.effects {
            filmcraft_project::resolve_auto_points(e, (1920, 1080), (1920, 1080));
        }
        c.identity = Some(Box::new(ClipIdentity {
            id: format!("own-overlay-{n}"),
            parent: None,
            protection: None,
            annotations: BTreeMap::new(),
            handoff_spans: vec![],
            handoff_offset: Tick::ZERO,
        }));
        ids.push(c.id);
        p.sequence_mut(q).unwrap().video_tracks[1].items.push(c);
    }
    s.project = Arc::new(p);
    s.state.active_sequence = Some(q);
    (s, ids)
}
#[test]
fn overlay_goals_publish_the_checked_final_track_without_an_intermediate_overlap() {
    let (mut s, ids) = fixture();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    let (_, events, _lease) = s.command_journal.subscribe().unwrap();
    s.execute("poema.beatOverlays",json!({"goals":[{"clip":ids[0].0,"start":Tick::from_units(1,1).0.to_string(),"sourceOut":Tick::from_units(2,1).0.to_string()},{"clip":ids[1].0,"start":Tick::from_units(3,1).0.to_string(),"sourceOut":Tick::from_units(2,1).0.to_string()}]})).unwrap();
    assert_eq!(s.history.undo.len(), depth + 1);
    assert_eq!(events.try_iter().count(), 1);
    let q = s.active_sequence().unwrap();
    q.check().unwrap();
    for (id, start) in ids.iter().zip([1, 3]) {
        let c = q.find_item(*id).unwrap().1;
        assert_eq!(c.start, Tick::from_units(start, 1));
        let old = before.sequence(s.state.active_sequence.unwrap()).unwrap().find_item(*id).unwrap().1;
        assert_eq!(c.identity, old.identity);
        assert_eq!(c.item, old.item);
        assert_eq!(c.source_in, old.source_in);
    }
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, before);
}
#[test]
fn a_bad_goal_never_publishes_a_valid_prefix_or_changes_undo() {
    let (mut s, ids) = fixture();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    let revision = s.revision;
    for goals in [
        json!([{"clip":ids[0].0,"start":"0","sourceOut":Tick::from_units(1,1).0.to_string()},{"clip":ids[1].0,"start":"1","sourceOut":Tick::from_units(2,1).0.to_string()}]),
        json!([{"clip":ids[0].0,"start":"0","sourceOut":"0"}]),
        json!([{"clip":ids[0].0,"start":"0","sourceOut":Tick::from_units(3,1).0.to_string()}]),
        json!([{"clip":ids[0].0,"start":"0","sourceOut":Tick::from_units(2,1).0.to_string()},{"clip":ids[0].0,"start":"0","sourceOut":Tick::from_units(2,1).0.to_string()}]),
    ] {
        assert!(s.execute("poema.beatOverlays", json!({"goals":goals})).is_err());
        assert_eq!(s.project, before);
        assert_eq!(s.history.undo.len(), depth);
        assert_eq!(s.revision, revision);
    }
}
#[test]
fn locked_or_protected_overlay_goals_refuse_and_quiet_goals_are_native_noops() {
    let (mut s, ids) = fixture();
    let request = json!({"goals":[{"clip":ids[0].0,"start":"0","sourceOut":Tick::from_units(2,1).0.to_string()}]});
    let revision = s.revision;
    assert_eq!(s.execute("poema.beatOverlays", request.clone()).unwrap()["changed"], false);
    assert_eq!(s.revision, revision);
    let q = s.state.active_sequence.unwrap();
    Arc::make_mut(&mut s.project).sequence_mut(q).unwrap().video_tracks[1].locked = true;
    let before = s.project.clone();
    assert!(s.execute("poema.beatOverlays", request.clone()).is_err());
    assert_eq!(s.project, before);
    let track = &mut Arc::make_mut(&mut s.project).sequence_mut(q).unwrap().video_tracks[1];
    track.locked = false;
    track.items[0].identity.as_mut().unwrap().protection = Some("human".into());
    let before = s.project.clone();
    assert!(s.execute("poema.beatOverlays", request).is_err());
    assert_eq!(s.project, before);
}
#[test]
fn guarded_agent_overlay_batches_keep_their_owned_undo() {
    let (mut s, ids) = fixture();
    let before = s.project.clone();
    let basis = s.execute("agent.snapshot", json!({})).unwrap();
    let applied=s.execute("agent.apply",json!({"token":basis["token"],"operations":[{"command":"poema.beatOverlays","params":{"goals":[{"clip":ids[0].0,"start":"0","sourceOut":Tick::from_units(1,1).0.to_string()}]}}]})).unwrap();
    let basis = s.execute("agent.snapshot", json!({})).unwrap();
    s.execute("agent.undo", json!({"token":basis["token"],"commit":applied["commit"]})).unwrap();
    assert_eq!(s.project, before);
}

#[test]
fn hostile_tick_goals_refuse_without_unwinding_or_changing_the_project() {
    let (mut s, ids) = fixture();
    let sequence = s.state.active_sequence.unwrap();
    Arc::make_mut(&mut s.project).sequence_mut(sequence).unwrap().video_tracks[1].items[0].source_in = Tick::from_units(1, 1);
    let before = s.project.clone();
    let depth = s.history.undo.len();
    let revision = s.revision;
    for (start, out) in [
        ("0".to_string(), i64::MIN.to_string()),
        (i64::MAX.to_string(), Tick::from_units(3, 1).0.to_string()),
        ("00".to_string(), Tick::from_units(3, 1).0.to_string()),
        ("-1".to_string(), Tick::from_units(3, 1).0.to_string()),
    ] {
        assert!(s.execute("poema.beatOverlays", json!({"goals":[{"clip":ids[0].0,"start":start,"sourceOut":out}]})).is_err());
        assert_eq!(s.project, before);
        assert_eq!(s.history.undo.len(), depth);
        assert_eq!(s.revision, revision);
    }
}
