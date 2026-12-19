//! Original synthetic native component fixtures by @1nspired.
use crate::Session;
use filmcraft_project::{ClipId, ComponentLinks, ItemId, SequenceSettings, TrackKind};
use filmcraft_time::{FrameRate, TICKS_PER_SECOND, Tick};
use serde_json::{Value, json};
use std::sync::Arc;
fn fixture() -> (Session, ItemId, ItemId) {
    let mut s = Session::default();
    let (mut p, _) = crate::demo::demo_project(&s.media);
    let source = p.items.values().find(|i| i.name == "Bars and Tone").unwrap().id;
    assert_eq!(p.source_streams(source), (true, true));
    let q = p.new_sequence(
        "Synthetic component destination",
        SequenceSettings { width: 96, height: 64, frame_rate: FrameRate::FPS_24, ..Default::default() },
        1,
        2,
        None,
    );
    s.project = Arc::new(p);
    s.state.active_sequence = Some(q);
    s.state.open_sequences = vec![q];
    (s, q, source)
}
fn intent(s: &Session, item: ItemId, input: i64, output: i64, position: usize, id: &str) -> Value {
    let q = s.active_sequence().unwrap();
    json!({"item":item.0,"video":true,"audio":true,"videoTrack":q.video_tracks[0].id.0,"audioTrack":q.audio_tracks[0].id.0,"position":position,"sourceIn":(input*TICKS_PER_SECOND).to_string(),"sourceOut":(output*TICKS_PER_SECOND).to_string(),"durationFrames":(output-input)*24,"linkId":id})
}
fn clip(s: &Session, q: ItemId, id: u64) -> &filmcraft_project::TrackItem {
    s.project.sequence(q).unwrap().find_item(ClipId(id)).unwrap().1
}
#[test]
fn sync_offset_is_signed_and_absolute_and_preserves_source_relationship_undo_and_journal() {
    let (mut s, q, item) = fixture();
    let added = s.execute("poema.insertComponents", intent(&s, item, 1, 3, 0, "link_sync")).unwrap();
    let v = added["video"].as_u64().unwrap();
    let a = added["audio"].as_u64().unwrap();
    let before = s.project.clone();
    let original = clip(&s, q, a).clone();
    let depth = s.history.undo.len();
    let (_, events, _lease) = s.command_journal.subscribe().unwrap();
    for seconds in [-2, -1, 1] {
        let result = s.execute("poema.setSyncOffset", json!({"clip":a,"offset":(seconds*TICKS_PER_SECOND).to_string()})).unwrap();
        let mut expected = original.clone();
        expected.start = Tick(seconds * TICKS_PER_SECOND);
        assert_eq!(clip(&s, q, a), &expected);
        assert_eq!(clip(&s, q, v), before.sequence(q).unwrap().find_item(ClipId(v)).unwrap().1);
        assert_eq!(result["overwrites"], json!([]));
        let links = ComponentLinks::read(&s.project, q).unwrap().unwrap();
        assert_eq!(links.groups[0].sync_offsets[&a.to_string()], (seconds * TICKS_PER_SECOND).to_string());
        assert_eq!(events.try_recv().unwrap()["command"], "poema.setSyncOffset");
    }
    assert_eq!(s.history.undo.len(), depth + 3);
    let after = s.project.clone();
    for _ in 0..3 {
        s.execute("edit.undo", json!({})).unwrap();
    }
    assert_eq!(s.project, before);
    for _ in 0..3 {
        s.execute("edit.redo", json!({})).unwrap();
    }
    assert_eq!(s.project, after);
    let bytes = filmcraft_format::try_encode_with_history(&s.project, None, None, false).unwrap();
    assert_eq!(filmcraft_format::decode(&bytes).unwrap().project, *after);
}
#[test]
fn sync_offset_rejects_unlinked_picture_submicro_and_out_of_bound_without_prefix() {
    let (mut s, q, item) = fixture();
    let added = s.execute("poema.insertComponents", intent(&s, item, 1, 2, 0, "link_sync")).unwrap();
    let a = added["audio"].as_u64().unwrap();
    let v = added["video"].as_u64().unwrap();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    for params in [
        json!({"clip":v,"offset":"0"}),
        json!({"clip":a,"offset":"1"}),
        json!({"clip":a,"offset":(11*TICKS_PER_SECOND).to_string()}),
        json!({"clip":u64::MAX,"offset":"0"}),
    ] {
        assert!(s.execute("poema.setSyncOffset", params).is_err());
        assert_eq!(s.project, before);
        assert_eq!(s.history.undo.len(), depth);
    }
    s.execute("poema.unlinkComponents", json!({"clips":[a]})).unwrap();
    let unlinked = s.project.clone();
    assert!(s.execute("poema.setSyncOffset", json!({"clip":a,"offset":"0"})).is_err());
    assert_eq!(s.project, unlinked);
    assert!(s.project.sequence(q).is_some());
}
#[test]
fn sync_offset_overwrites_neighbours_natively_and_preserves_surviving_carriers() {
    for (landing, count) in [(0, 1), (1, 2), (2, 1), (3, 0)] {
        let (mut s, q, item) = fixture();
        let added = s.execute("poema.insertComponents", intent(&s, item, 0, 1, 0, "link_sync")).unwrap();
        let a = added["audio"].as_u64().unwrap();
        let track = s.project.sequence(q).unwrap().audio_tracks[0].id;
        let neighbour=s.execute("poema.insertComponents",json!({"item":item.0,"video":false,"audio":true,"audioTrack":track.0,"sourceIn":(2*TICKS_PER_SECOND).to_string(),"sourceOut":((if landing==3 {3} else {5})*TICKS_PER_SECOND).to_string(),"start":((if landing==3 {4} else {1})*TICKS_PER_SECOND).to_string()})).unwrap()["audio"].as_u64().unwrap();
        s.execute("poema.setCarrier",json!({"clip":neighbour,"identity":{"id":"b_neighbour","handoffSpans":[{"carrier":"poema:sel_neighbour poema:bite_neighbour","sourceIn":(2*TICKS_PER_SECOND).to_string(),"sourceOut":(5*TICKS_PER_SECOND).to_string()}]}})).unwrap();
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let result = s.execute("poema.setSyncOffset", json!({"clip":a,"offset":((landing+1)*TICKS_PER_SECOND).to_string()})).unwrap();
        assert_eq!(result["overwrites"][0]["original"], neighbour);
        let pieces = result["overwrites"][0]["pieces"].as_array().unwrap();
        assert_eq!(pieces.len(), if landing == 3 { 0 } else { count });
        // The independent intervals are [1,4], with one second punched out.
        let expected = match landing {
            0 => vec![(2, 4, 3, 5)],
            1 => vec![(1, 2, 2, 3), (3, 4, 4, 5)],
            2 => vec![(1, 3, 2, 4)],
            _ => vec![],
        };
        for (piece, (start, end, input, output)) in pieces.iter().zip(expected) {
            let c = clip(&s, q, piece.as_u64().unwrap());
            assert_eq!(
                (c.start, c.end(), c.source_in, c.source_out()),
                (Tick(start * TICKS_PER_SECOND), Tick(end * TICKS_PER_SECOND), Tick(input * TICKS_PER_SECOND), Tick(output * TICKS_PER_SECOND))
            );
            assert_eq!(
                c.identity.as_ref().unwrap().handoff_spans,
                before.sequence(q).unwrap().find_item(ClipId(neighbour)).unwrap().1.identity.as_ref().unwrap().handoff_spans
            );
        }
        assert_eq!(s.history.undo.len(), depth + 1);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, before);
    }
}
#[test]
fn sync_offset_settles_saved_precision_near_frames_but_retains_off_grid_sound() {
    for rate in [FrameRate::FPS_24, FrameRate::FPS_23_976, FrameRate::FPS_59_94] {
        let (mut s, q, item) = fixture();
        let added = s.execute("poema.insertComponents", intent(&s, item, 0, 1, 0, "link_sync")).unwrap();
        let a = added["audio"].as_u64().unwrap();
        Arc::make_mut(&mut s.project).sequence_mut(q).unwrap().settings.frame_rate = rate;
        for sign in [-1, 1] {
            let edge = rate.tick_of(sign);
            let requested = (edge.0 as f64 / 254016.0).round() as i64 * 254016;
            s.execute("poema.setSyncOffset", json!({"clip":a,"offset":requested.to_string()})).unwrap();
            assert_eq!(clip(&s, q, a).start, edge);
            assert_eq!(ComponentLinks::read(&s.project, q).unwrap().unwrap().groups[0].sync_offsets[&a.to_string()], requested.to_string());
        }
        let off_grid = 123456 * 254016;
        s.execute("poema.setSyncOffset", json!({"clip":a,"offset":off_grid.to_string()})).unwrap();
        assert_eq!(clip(&s, q, a).start, Tick(off_grid));
    }
}
#[test]
fn repeated_av_insert_uses_native_membership_carries_existing_sound_and_is_one_undo() {
    let (mut s, q, item) = fixture();
    let initial = s.project.clone();
    let first = s.execute("poema.insertComponents", intent(&s, item, 1, 2, 0, "link_one")).unwrap();
    let v = first["video"].as_u64().unwrap();
    let a = first["audio"].as_u64().unwrap();
    for id in [v, a] {
        let c = clip(&s, q, id);
        assert_eq!(
            (c.start, c.duration, c.source_in, c.source_out()),
            (Tick::ZERO, Tick(TICKS_PER_SECOND), Tick(TICKS_PER_SECOND), Tick(2 * TICKS_PER_SECOND))
        );
        assert!(c.identity.is_none());
    }
    s.execute("poema.setCarrier",json!({"clip":v,"identity":{"id":"c_original","handoffSpans":[{"carrier":"poema:sel_original poema:bite_original","sourceIn":TICKS_PER_SECOND.to_string(),"sourceOut":(2*TICKS_PER_SECOND).to_string()}]}})).unwrap();
    let before = s.project.clone();
    let state = serde_json::to_value(&s.state).unwrap();
    let old_v = clip(&s, q, v).clone();
    let old_a = clip(&s, q, a).clone();
    let depth = s.history.undo.len();
    let (_, events, _lease) = s.command_journal.subscribe().unwrap();
    let mut second = intent(&s, item, 3, 4, 0, "link_two");
    second["sourceOut"] = json!((7 * TICKS_PER_SECOND / 2).to_string());
    second["durationFrames"] = json!(12);
    let added = s.execute("poema.insertComponents", second).unwrap();
    let delta = Tick(TICKS_PER_SECOND / 2);
    let mut expected_v = old_v;
    expected_v.start += delta;
    let mut expected_a = old_a;
    expected_a.start += delta;
    assert_eq!(clip(&s, q, v), &expected_v);
    assert_eq!(clip(&s, q, a), &expected_a);
    for key in ["video", "audio"] {
        let c = clip(&s, q, added[key].as_u64().unwrap());
        assert_eq!((c.start, c.duration, c.source_in, c.source_out()), (Tick::ZERO, delta, Tick(3 * TICKS_PER_SECOND), Tick(7 * TICKS_PER_SECOND / 2)));
    }
    let links = ComponentLinks::read(&s.project, q).unwrap().unwrap();
    assert_eq!(links.groups.len(), 2);
    assert_eq!(links.groups[0].id, "link_one");
    assert_eq!(links.groups[1].id, "link_two");
    assert_eq!(links.groups[0].members, vec![v.to_string(), a.to_string()]);
    assert_eq!(s.history.undo.len(), depth + 1);
    assert_eq!(serde_json::to_value(&s.state).unwrap(), state);
    assert_eq!(events.try_recv().unwrap()["command"], "poema.insertComponents");
    assert!(events.try_recv().is_err());
    for (id, row) in &initial.items {
        if *id != q {
            assert_eq!(s.project.item(*id), Some(row));
        }
    }
    let after = s.project.clone();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, before);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(s.project, after);
    let bytes = filmcraft_format::try_encode_with_history(&s.project, None, None, false).unwrap();
    assert_eq!(filmcraft_format::decode(&bytes).unwrap().project, *after);
}
#[test]
fn audio_only_middle_overwrite_rewrites_only_native_geometry_and_link_intent() {
    let (mut s, q, item) = fixture();
    let first = s.execute("poema.insertComponents", intent(&s, item, 1, 3, 0, "link_original")).unwrap();
    let video = first["video"].as_u64().unwrap();
    let audio = first["audio"].as_u64().unwrap();
    s.execute("poema.setCarrier",json!({"clip":audio,"identity":{"id":"a_original","handoffSpans":[{"carrier":"poema:sel_sound","sourceIn":TICKS_PER_SECOND.to_string(),"sourceOut":(3*TICKS_PER_SECOND).to_string()}]}})).unwrap();
    let before = s.project.clone();
    let original = clip(&s, q, audio).clone();
    let track = s.project.sequence(q).unwrap().audio_tracks[0].id;
    let result=s.execute("poema.insertComponents",json!({"item":item.0,"video":false,"audio":true,"audioTrack":track.0,"sourceIn":(4*TICKS_PER_SECOND).to_string(),"sourceOut":(9*TICKS_PER_SECOND/2).to_string(),"start":(TICKS_PER_SECOND/2).to_string(),"channels":[1]})).unwrap();
    assert_eq!(result["overwrites"].as_array().unwrap().len(), 1);
    let pieces = result["overwrites"][0]["pieces"].as_array().unwrap();
    assert_eq!(pieces.len(), 2);
    assert_eq!(pieces[0], audio);
    let left = clip(&s, q, audio);
    assert_eq!(
        (left.start, left.duration, left.source_in, left.source_out()),
        (Tick::ZERO, Tick(TICKS_PER_SECOND / 2), Tick(TICKS_PER_SECOND), Tick(3 * TICKS_PER_SECOND / 2))
    );
    let right = clip(&s, q, pieces[1].as_u64().unwrap());
    assert_eq!(
        (right.start, right.duration, right.source_in, right.source_out()),
        (Tick(TICKS_PER_SECOND), Tick(TICKS_PER_SECOND), Tick(2 * TICKS_PER_SECOND), Tick(3 * TICKS_PER_SECOND))
    );
    assert_eq!(left.identity.as_ref().unwrap().handoff_spans, original.identity.as_ref().unwrap().handoff_spans);
    assert_eq!(right.identity.as_ref().unwrap().handoff_spans, original.identity.as_ref().unwrap().handoff_spans);
    assert_eq!(right.identity.as_ref().unwrap().parent.as_deref(), Some("a_original"));
    let incoming = clip(&s, q, result["audio"].as_u64().unwrap());
    assert_eq!(incoming.link, None);
    assert_eq!(incoming.source_channels, vec![1]);
    assert_eq!(
        (incoming.start, incoming.duration, incoming.source_in, incoming.source_out()),
        (Tick(TICKS_PER_SECOND / 2), Tick(TICKS_PER_SECOND / 2), Tick(4 * TICKS_PER_SECOND), Tick(9 * TICKS_PER_SECOND / 2))
    );
    assert_eq!(clip(&s, q, video), before.sequence(q).unwrap().find_item(ClipId(video)).unwrap().1);
    let link = ComponentLinks::read(&s.project, q).unwrap().unwrap().groups.remove(0);
    assert_eq!(link.members, vec![video.to_string(), audio.to_string(), right.id.0.to_string()]);
    assert_eq!(link.offsets[&right.id.0.to_string()], TICKS_PER_SECOND.to_string());
    assert!(link.sync_offsets.values().all(|v| v == "0"));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, before);
}
#[test]
fn named_clock_preserves_the_existing_gap_budget_and_linked_followers() {
    let (mut s, q, item) = fixture();
    s.execute("poema.insertComponents", intent(&s, item, 0, 1, 0, "link_one")).unwrap();
    let old = s.execute("poema.insertComponents", intent(&s, item, 1, 2, 1, "link_two")).unwrap();
    let v = old["video"].as_u64().unwrap();
    let a = old["audio"].as_u64().unwrap();
    let sequence = s.project.sequence(q).unwrap();
    let vt = sequence.video_tracks[0].id;
    let at = sequence.audio_tracks[0].id;
    s.execute(
        "timeline.move",
        json!({"moves":[{"clip":v,"track":vt.0,"time":3*TICKS_PER_SECOND},{"clip":a,"track":at.0,"time":3*TICKS_PER_SECOND}],"linked":false,"insert":false}),
    )
    .unwrap();
    let mut i = intent(&s, item, 4, 5, 1, "unused");
    i["audio"] = json!(false);
    i["clock"] = json!((5 * TICKS_PER_SECOND / 2).to_string());
    let result = s.execute("poema.insertComponents", i).unwrap();
    let added = clip(&s, q, result["video"].as_u64().unwrap());
    assert_eq!((added.start, added.duration), (Tick(5 * TICKS_PER_SECOND / 2), Tick(TICKS_PER_SECOND)));
    assert_eq!(clip(&s, q, v).start, Tick(4 * TICKS_PER_SECOND));
    assert_eq!(clip(&s, q, a).start, Tick(4 * TICKS_PER_SECOND));
}
#[test]
fn refused_component_suffixes_and_locked_destinations_leave_all_native_state_unchanged() {
    let (mut s, q, item) = fixture();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    for mutation in ["sourceOut", "speedMilli", "videoTrack", "channels"] {
        let mut i = intent(&s, item, 1, 2, 0, "link_safe");
        match mutation {
            "sourceOut" => i[mutation] = json!((1000 * TICKS_PER_SECOND).to_string()),
            "speedMilli" => i[mutation] = json!(400),
            "videoTrack" => i[mutation] = json!(u64::MAX),
            _ => i[mutation] = json!([9]),
        };
        assert!(s.execute("poema.insertComponents", i).is_err());
        assert_eq!(s.project, before);
        assert_eq!(s.history.undo.len(), depth);
    }
    Arc::make_mut(&mut s.project).sequence_mut(q).unwrap().audio_tracks[0].locked = true;
    let locked = s.project.clone();
    assert!(s.execute("poema.insertComponents", intent(&s, item, 1, 2, 0, "link_locked")).is_err());
    assert_eq!(s.project, locked);
    assert_eq!(s.project.sequence(q).unwrap().audio_tracks[0].kind, TrackKind::Audio);
}

#[test]
fn retimed_picture_has_no_sound_and_a_later_av_insert_preserves_it() {
    let (mut s, q, item) = fixture();
    let mut slow = intent(&s, item, 1, 2, 0, "unused");
    slow["audio"] = json!(false);
    slow["speedMilli"] = json!(500);
    slow["durationFrames"] = json!(48);
    let made = s.execute("poema.insertComponents", slow).unwrap();
    assert_eq!(made["audio"], Value::Null);
    let id = made["video"].as_u64().unwrap();
    let before = clip(&s, q, id).clone();
    assert_eq!(before.speed, 0.5);
    assert_eq!(before.duration, Tick(2 * TICKS_PER_SECOND));
    assert!(s.project.sequence(q).unwrap().audio_tracks.iter().all(|t| t.items.is_empty()));
    let normal = s.execute("poema.insertComponents", intent(&s, item, 3, 4, 1, "link_normal")).unwrap();
    assert_eq!(clip(&s, q, id), &before);
    for key in ["video", "audio"] {
        assert_eq!(clip(&s, q, normal[key].as_u64().unwrap()).start, Tick(2 * TICKS_PER_SECOND));
    }
}

#[test]
fn audio_take_union_replaces_parts_once_and_keeps_one_undo_journal_event() {
    let (mut s, _q, item) = fixture();
    let other = {
        let p = Arc::make_mut(&mut s.project);
        let mut copy = p.item(item).unwrap().clone();
        let id = ItemId(p.alloc_id());
        copy.id = id;
        p.items.insert(id, copy);
        id
    };
    let track = s.active_sequence().unwrap().audio_tracks[0].id;
    let place = |s: &mut Session, source: ItemId, start: i64, end: i64| {
        s.execute("poema.insertComponents", json!({"item":source.0,"video":false,"audio":true,"audioTrack":track.0,"sourceIn":"0","sourceOut":((end-start)*TICKS_PER_SECOND).to_string(),"start":(start*TICKS_PER_SECOND).to_string()})).unwrap()
    };
    let bed = place(&mut s, item, 0, 8);
    // The group consists of `other`; only its own prior placements are removed.
    let old = place(&mut s, other, 10, 11);
    let before = s.project.clone();
    let depth = s.history.undo.len();
    let (_, events, _lease) = s.command_journal.subscribe().unwrap();
    let out = s.execute("poema.insertAudioTake",json!({"track":track.0,"driftTenMillionths":0,"parts":[{"item":other.0,"sourceIn":"0","sourceOut":(2*TICKS_PER_SECOND).to_string(),"start":(2*TICKS_PER_SECOND).to_string()}]})).unwrap();
    assert_eq!(out["removed"], json!([old["audio"]]));
    assert_eq!(out["overwrites"][0]["original"], bed["audio"]);
    assert_eq!(out["overwrites"][0]["pieces"].as_array().unwrap().len(), 2);
    assert_eq!(s.history.undo.len(), depth + 1);
    assert_eq!(events.try_recv().unwrap()["command"], "poema.insertAudioTake");
    assert!(events.try_recv().is_err());
    let after = s.project.clone();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, before);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(s.project, after);
}
#[test]
fn audio_take_clock_retains_exact_source_out_and_survives_the_format() {
    let (mut s, q, item) = fixture();
    let track = s.active_sequence().unwrap().audio_tracks[0].id;
    for drift in [-10000, 1340, 10000] {
        let result=s.execute("poema.insertAudioTake",json!({"track":track.0,"driftTenMillionths":drift,"parts":[{"item":item.0,"sourceIn":"0","sourceOut":(2*TICKS_PER_SECOND).to_string(),"start":"0"}]})).unwrap();
        let c = clip(&s, q, result["created"][0]["clip"].as_u64().unwrap());
        assert_eq!(c.source_out(), Tick(2 * TICKS_PER_SECOND));
        assert_eq!(c.speed, 1.0 + f64::from(drift) / 1e7);
        assert!(((c.duration.0 as f64 / TICKS_PER_SECOND as f64) - 2.0 / c.speed).abs() <= 1e-6);
        let encoded = filmcraft_format::try_encode_with_history(&s.project, None, None, false).unwrap();
        assert_eq!(filmcraft_format::decode(&encoded).unwrap().project, *s.project);
    }
}
#[test]
fn audio_take_bad_inputs_and_a_late_locked_source_leave_no_prefix() {
    let (mut s, _, item) = fixture();
    let track = s.active_sequence().unwrap().audio_tracks[0].id;
    let part = json!({"item":item.0,"sourceIn":"0","sourceOut":TICKS_PER_SECOND.to_string(),"start":"0"});
    for bad in [
        json!({"track":track.0,"parts":[],"driftTenMillionths":0}),
        json!({"track":track.0,"parts":[part.clone(),part.clone()],"driftTenMillionths":0}),
        json!({"track":track.0,"parts":[part.clone()],"driftTenMillionths":i32::MIN}),
        json!({"track":u64::MAX,"parts":[part.clone()],"driftTenMillionths":0}),
    ] {
        let before = s.project.clone();
        let depth = s.history.undo.len();
        assert!(s.execute("poema.insertAudioTake", bad).is_err());
        assert_eq!(s.project, before);
        assert_eq!(s.history.undo.len(), depth);
    }
    s.execute("poema.insertAudioTake", json!({"track":track.0,"parts":[part.clone()],"driftTenMillionths":0})).unwrap();
    s.execute("timeline.setTrack", json!({"track":track.0,"locked":true})).unwrap();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    assert!(s.execute("poema.insertAudioTake", json!({"track":track.0,"parts":[part],"driftTenMillionths":0})).is_err());
    assert_eq!(s.project, before);
    assert_eq!(s.history.undo.len(), depth);
}
#[test]
fn audio_take_separated_parts_carve_one_neighbour_into_three_pieces() {
    let (mut s, q, item) = fixture();
    let mut parts = vec![];
    for start in [1, 4] {
        let p = Arc::make_mut(&mut s.project);
        let mut copy = p.item(item).unwrap().clone();
        let id = ItemId(p.alloc_id());
        copy.id = id;
        p.items.insert(id, copy);
        parts.push(json!({"item":id.0,"sourceIn":"0","sourceOut":TICKS_PER_SECOND.to_string(),"start":(start*TICKS_PER_SECOND).to_string()}));
    }
    let track = s.active_sequence().unwrap().audio_tracks[0].id;
    let bed = s
        .execute(
            "poema.insertComponents",
            json!({"item":item.0,"video":false,"audio":true,"audioTrack":track.0,"sourceIn":"0","sourceOut":(6*TICKS_PER_SECOND).to_string(),"start":"0"}),
        )
        .unwrap();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    let out = s.execute("poema.insertAudioTake", json!({"track":track.0,"parts":parts,"driftTenMillionths":0})).unwrap();
    assert_eq!(out["overwrites"].as_array().unwrap().len(), 1);
    assert_eq!(out["overwrites"][0]["original"], bed["audio"]);
    assert_eq!(out["overwrites"][0]["pieces"].as_array().unwrap().len(), 3);
    let spans =
        s.project.sequence(q).unwrap().audio_tracks[0].items.iter().map(|c| (c.start.0 / TICKS_PER_SECOND, c.end().0 / TICKS_PER_SECOND)).collect::<Vec<_>>();
    assert_eq!(spans, vec![(0, 1), (1, 2), (2, 4), (4, 5), (5, 6)]);
    assert_eq!(s.history.undo.len(), depth + 1);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, before);
}

fn scratch_fixture() -> (Session, ItemId, u64, u64) {
    let (mut s, q, item) = fixture();
    let out = s.execute("poema.insertComponents", intent(&s, item, 0, 4, 0, "scratch_pair")).unwrap();
    let audio = out["audio"].as_u64().unwrap();
    let video = out["video"].as_u64().unwrap();
    for (clip, id) in [(audio, "scratch_audio"), (video, "scratch_picture")] {
        s.execute("poema.setCarrier", json!({"clip":clip,"identity":{"id":id,"handoffSpans":[]}})).unwrap();
    }
    (s, q, audio, video)
}
fn scratch_intent(audio: u64, fade: f64) -> Value {
    json!({"clips":[audio],"keep":[{"start":TICKS_PER_SECOND.to_string(),"end":(3*TICKS_PER_SECOND).to_string()}],"fade":fade,"event":"applause"})
}
#[test]
fn scratch_mask_splits_only_sound_and_keeps_links_carriers_one_undo_and_journal() {
    let (mut s, q, audio, video) = scratch_fixture();
    let before = s.project.clone();
    let picture = clip(&s, q, video).clone();
    let depth = s.history.undo.len();
    let (_, events, _lease) = s.command_journal.subscribe().unwrap();
    let result = s.execute("poema.isolateScratch", scratch_intent(audio, 1.0)).unwrap();
    assert_eq!(result["pieces"], 3);
    assert_eq!(result["kept"], 1);
    assert_eq!(result["muted"], 2);
    assert_eq!(clip(&s, q, video), &picture);
    let sequence = s.project.sequence(q).unwrap();
    let sound = &sequence.audio_tracks[0].items;
    assert_eq!(sound.iter().map(|c| c.enabled).collect::<Vec<_>>(), vec![false, true, false]);
    assert_eq!(sound[0].id.0, audio);
    let window = filmcraft_project::AudioWindow::from_effect(sound[1].effect("clip_audio_window").unwrap()).unwrap();
    assert_eq!((window.in_source, window.out_source), (1.0, 3.0));
    let links = ComponentLinks::read(&s.project, q).unwrap().unwrap();
    assert_eq!(links.groups[0].members.len(), 4);
    for c in sound {
        assert_eq!(links.groups[0].offsets[&c.id.0.to_string()], c.start.0.to_string());
        assert!(c.identity.as_ref().unwrap().annotations.contains_key("poema.scratchIsolation.v1"));
    }
    assert_eq!(s.history.undo.len(), depth + 1);
    assert_eq!(events.try_recv().unwrap()["command"], "poema.isolateScratch");
    assert!(events.try_recv().is_err());
    let after = s.project.clone();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, before);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(s.project, after);
}
#[test]
fn scratch_windows_survive_the_ordinary_human_razor_and_native_file() {
    let (mut s, q, audio, _) = scratch_fixture();
    s.execute("poema.isolateScratch", scratch_intent(audio, 1.0)).unwrap();
    let middle = s.project.sequence(q).unwrap().audio_tracks[0].items[1].id;
    s.execute("poema.unlinkComponents", json!({"clips":[middle.0]})).unwrap();
    let before = clip(&s, q, middle.0).effect("clip_audio_window").unwrap().clone();
    s.execute("timeline.razor", json!({"clip":middle.0,"time":2*TICKS_PER_SECOND})).unwrap();
    let halves = s.project.sequence(q).unwrap().audio_tracks[0].items.iter().filter(|c| c.enabled).collect::<Vec<_>>();
    assert_eq!(halves.len(), 2);
    for c in halves {
        assert_eq!(c.effect("clip_audio_window"), Some(&before));
    }
    let bytes = filmcraft_format::try_encode_with_history(&s.project, None, None, false).unwrap();
    let wire: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(wire["poema_extension"]["version"], 9);
    assert_eq!(filmcraft_format::decode(&bytes).unwrap().project, *s.project);
    let mut downgraded = wire;
    downgraded["poema_extension"]["version"] = json!(8);
    assert!(filmcraft_format::decode(&serde_json::to_vec(&downgraded).unwrap()).unwrap_err().to_string().contains("version 9"));
}
#[test]
fn scratch_mask_manual_mute_and_late_refusal_preserve_the_original() {
    let (mut s, q, audio, _) = scratch_fixture();
    s.execute("poema.patchClip", json!({"clip":audio,"enabled":false})).unwrap();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    let mut late = scratch_intent(audio, 1.0);
    late["clips"] = json!([audio, u64::MAX]);
    assert!(s.execute("poema.isolateScratch", late).is_err());
    assert_eq!(s.project, before);
    assert_eq!(s.history.undo.len(), depth);
    let result = s.execute("poema.isolateScratch", scratch_intent(audio, 1.0)).unwrap();
    assert_eq!(result["kept"], 0);
    assert!(s.project.sequence(q).unwrap().audio_tracks[0].items.iter().all(|c| !c.enabled));
}
#[test]
fn scratch_mask_empty_overlap_and_locked_requests_leave_no_prefix() {
    let (mut s, _, audio, _) = scratch_fixture();
    let mut empty = scratch_intent(audio, 0.0);
    empty["keep"] = json!([]);
    let mut excessive = scratch_intent(audio, 0.0);
    excessive["fade"] = json!(6);
    for invalid in [empty, excessive] {
        let before = s.project.clone();
        assert!(s.execute("poema.isolateScratch", invalid).is_err());
        assert_eq!(s.project, before);
    }
    let mut overlap = scratch_intent(audio, 1.0);
    overlap["keep"] =
        json!([{"start":"0","end":(2*TICKS_PER_SECOND).to_string()},{"start":TICKS_PER_SECOND.to_string(),"end":(3*TICKS_PER_SECOND).to_string()}]);
    let before = s.project.clone();
    assert!(s.execute("poema.isolateScratch", overlap).is_err());
    assert_eq!(s.project, before);
    let track = s.active_sequence().unwrap().audio_tracks[0].id;
    s.execute("timeline.setTrack", json!({"track":track.0,"locked":true})).unwrap();
    let before = s.project.clone();
    assert!(s.execute("poema.isolateScratch", scratch_intent(audio, 1.0)).is_err());
    assert_eq!(s.project, before);
}

#[test]
fn saved_audio_record_edges_keeps_source_edges_and_native_undo_instead_of_rounding_a_source_span() {
    let (mut s, q, item) = fixture();
    Arc::make_mut(&mut s.project).sequence_mut(q).unwrap().settings.frame_rate = FrameRate::FPS_23_976;
    let rate = s.project.sequence(q).unwrap().settings.frame_rate;
    let input = Tick(125125 * 254016);
    let output = Tick(4087417 * 254016);
    let duration = rate.tick_of(95);
    let params = json!({"item":item.0,"video":false,"audio":true,"audioTrack":s.project.sequence(q).unwrap().audio_tracks[0].id.0,"start":rate.tick_of(3).0.to_string(),"sourceIn":input.0.to_string(),"sourceOut":output.0.to_string()});
    let before = s.project.clone();
    let ordinary = s.execute("poema.insertComponents", params.clone()).unwrap();
    assert_eq!(clip(&s, q, ordinary["audio"].as_u64().unwrap()).duration, output - input);
    s.undo().unwrap();
    assert_eq!(s.project, before);
    let depth = s.history.undo.len();
    let (_, events, _lease) = s.command_journal.subscribe().unwrap();
    let mut precise = params;
    precise["recordEnd"] = json!((rate.tick_of(3) + duration).0.to_string());
    let made = s.execute("poema.insertComponents", precise).unwrap();
    let id = made["audio"].as_u64().unwrap();
    let audio = clip(&s, q, id);
    assert_eq!(audio.duration, duration);
    assert_eq!(audio.start, rate.tick_of(3));
    assert_eq!(audio.source_in, input);
    assert_eq!(audio.source_out(), output);
    assert_ne!(audio.duration, output - input);
    assert_eq!(s.history.undo.len(), depth + 1);
    assert_eq!(events.try_recv().unwrap()["command"], "poema.insertComponents");
    assert!(events.try_recv().is_err());
    let after = s.project.clone();
    s.undo().unwrap();
    assert_eq!(s.project, before);
    s.redo().unwrap();
    assert_eq!(s.project, after);
    s.execute("poema.setAudioFades", json!({"clip":id,"fadeIn":0,"fadeOut":0})).unwrap();
    assert_eq!(clip(&s, q, id).duration, duration);
    assert_eq!(clip(&s, q, id).source_out(), output);
}
#[test]
fn saved_audio_record_edges_refuses_foreign_modes_bad_clocks_and_large_residuals_without_prefix() {
    let (mut s, q, item) = fixture();
    let frame = s.project.sequence(q).unwrap().settings.frame_rate.tick_of(24);
    let base = json!({"item":item.0,"video":false,"audio":true,"audioTrack":s.project.sequence(q).unwrap().audio_tracks[0].id.0,"start":"0","sourceIn":"0","sourceOut":frame.0.to_string(),"recordEnd":frame.0.to_string()});
    let before = s.project.clone();
    let state = crate::native_document::bounded_json(&(&s.state, &s.state.clipboard)).unwrap();
    let depth = s.history.undo.len();
    let revision = s.revision;
    for (key, value) in [
        ("recordEnd", json!("0")),
        ("recordEnd", json!("01")),
        ("recordEnd", json!((frame.0 + 508033).to_string())),
        ("recordEnd", json!((frame.0 - 508033).to_string())),
        ("start", json!("1")),
        ("sourceIn", json!("1")),
        ("video", json!(true)),
        ("durationFrames", json!(24)),
        ("clock", json!("0")),
    ] {
        let mut p = base.clone();
        p[key] = value;
        assert!(s.execute("poema.insertComponents", p).is_err(), "{key}");
        assert!(Arc::ptr_eq(&s.project, &before));
        assert_eq!(s.history.undo.len(), depth);
        assert_eq!(s.revision, revision);
        assert_eq!(crate::native_document::bounded_json(&(&s.state, &s.state.clipboard)).unwrap(), state);
    }
}

#[test]
fn saved_audio_mixed_record_edges_derive_duration_without_rounding_it_or_overlapping_the_next_bed() {
    let (mut s, q, item) = fixture();
    Arc::make_mut(&mut s.project).sequence_mut(q).unwrap().settings.frame_rate = FrameRate::FPS_59_94;
    let rate = s.project.sequence(q).unwrap().settings.frame_rate;
    let start = Tick(7909900 * 254016);
    let end = rate.tick_of(713);
    let source_out = Tick(3985317 * 254016);
    let params = json!({"item":item.0,"video":false,"audio":true,"audioTrack":s.project.sequence(q).unwrap().audio_tracks[0].id.0,"start":start.0.to_string(),"sourceIn":"0","sourceOut":source_out.0.to_string(),"recordEnd":end.0.to_string()});
    let before = s.project.clone();
    let depth = s.history.undo.len();
    let made = s.execute("poema.insertComponents", params).unwrap();
    let id = made["audio"].as_u64().unwrap();
    let c = clip(&s, q, id);
    assert_eq!(c.start, start);
    assert_eq!(c.end(), end);
    assert_eq!(c.duration, end - start);
    assert_eq!(c.source_out(), source_out);
    assert_ne!(c.duration.0 % 254016, 0);
    assert_ne!(c.duration.0 % rate.frame_duration().0, 0);
    s.execute("poema.setAudioFades", json!({"clip":id,"fadeIn":0,"fadeOut":0})).unwrap();
    assert_eq!(clip(&s, q, id).end(), end);
    assert_eq!(clip(&s, q, id).source_out(), source_out);
    let second=s.execute("poema.insertComponents",json!({"item":item.0,"video":false,"audio":true,"audioTrack":s.project.sequence(q).unwrap().audio_tracks[0].id.0,"start":end.0.to_string(),"sourceIn":"0","sourceOut":rate.tick_of(240).0.to_string(),"recordEnd":(end+rate.tick_of(240)).0.to_string()})).unwrap();
    assert_eq!(clip(&s, q, second["audio"].as_u64().unwrap()).start, clip(&s, q, id).end());
    s.active_sequence().unwrap().check().unwrap();
    while s.history.undo.len() > depth {
        s.undo().unwrap();
    }
    assert_eq!(s.project, before);
}

// B5 linked trims: original @1nspired generated bars/tone fixture. Expected
// intervals below are independently derived from the requested source window.
fn linked_trim_fixture() -> (Session, ItemId, u64, u64, u64, u64) {
    linked_trim_fixture_on_separate_lanes(true)
}
fn linked_trim_fixture_on_separate_lanes(separate: bool) -> (Session, ItemId, u64, u64, u64, u64) {
    let (mut s, q, item) = fixture();
    s.execute("poema.setExtentPolicy", json!({"policy":"poema"})).unwrap();
    let first = s.execute("poema.insertComponents", intent(&s, item, 1, 3, 0, "trim_first")).unwrap();
    let mut next_intent = intent(&s, item, 4, 6, 1, "trim_next");
    if separate {
        next_intent["audioTrack"] = json!(s.project.sequence(q).unwrap().audio_tracks[1].id.0);
    }
    let next = s.execute("poema.insertComponents", next_intent).unwrap();
    let v = first["video"].as_u64().unwrap();
    let a = first["audio"].as_u64().unwrap();
    s.execute("poema.setCarrier",json!({"clip":v,"identity":{"id":"v_trim","handoffSpans":[{"carrier":"poema:sel_trim poema:bite_trim","sourceIn":TICKS_PER_SECOND.to_string(),"sourceOut":(3*TICKS_PER_SECOND).to_string()}]}})).unwrap();
    (s, q, v, a, next["video"].as_u64().unwrap(), next["audio"].as_u64().unwrap())
}
#[test]
fn linked_trim_crops_sound_and_carries_following_hosts_in_one_complete_undo() {
    let (mut s, q, v, a, nv, na) = linked_trim_fixture();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    let (_, events, _lease) = s.command_journal.subscribe().unwrap();
    let result = s
        .execute("poema.trimComponents", json!({"clip":v,"sourceIn":(TICKS_PER_SECOND*3/2).to_string(),"sourceOut":(TICKS_PER_SECOND*5/2).to_string()}))
        .unwrap();
    let mut expected = (*before).clone();
    let seq = expected.sequence_mut(q).unwrap();
    for id in [v, a] {
        let c = seq.find_item_mut(ClipId(id)).unwrap().1;
        c.source_in = Tick(TICKS_PER_SECOND * 3 / 2);
        c.duration = Tick(TICKS_PER_SECOND);
    }
    seq.find_item_mut(ClipId(v)).unwrap().1.identity.as_mut().unwrap().protection = Some("human".into());
    for id in [nv, na] {
        seq.find_item_mut(ClipId(id)).unwrap().1.start = Tick(TICKS_PER_SECOND);
    }
    assert_eq!(*s.project, expected);
    assert_eq!(s.history.undo.len(), depth + 1);
    assert_eq!(result["removed"], json!([]));
    assert_eq!(events.try_recv().unwrap()["command"], "poema.trimComponents");
    let after = s.project.clone();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, before);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(s.project, after);
}
#[test]
fn link_off_head_trim_parks_sound_and_records_sync_without_changing_its_source() {
    let (mut s, q, v, a, nv, na) = linked_trim_fixture();
    let before = s.project.clone();
    s.execute(
        "poema.trimComponents",
        json!({"clip":v,"sourceIn":(TICKS_PER_SECOND*3/2).to_string(),"sourceOut":(3*TICKS_PER_SECOND).to_string(),"unlinked":true}),
    )
    .unwrap();
    assert_eq!(clip(&s, q, a), before.sequence(q).unwrap().find_item(ClipId(a)).unwrap().1);
    assert_eq!(clip(&s, q, v).duration, Tick(TICKS_PER_SECOND * 3 / 2));
    for id in [nv, na] {
        assert_eq!(clip(&s, q, id).start, Tick(TICKS_PER_SECOND * 3 / 2));
    }
    let links = ComponentLinks::read(&s.project, q).unwrap().unwrap();
    let group = links.groups.iter().find(|g| g.members.contains(&a.to_string())).unwrap();
    assert_eq!(group.offsets[&a.to_string()], (TICKS_PER_SECOND / 2).to_string());
    assert_eq!(group.sync_offsets[&a.to_string()], (-TICKS_PER_SECOND / 2).to_string());
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, before);
}
#[test]
fn malformed_linked_trims_leave_project_history_and_journal_untouched() {
    let (mut s, _q, v, _a, _nv, _na) = linked_trim_fixture();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    let (_, events, _lease) = s.command_journal.subscribe().unwrap();
    for params in [
        json!({}),
        json!({"clip":u64::MAX,"sourceIn":"0","sourceOut":"1"}),
        json!({"clip":v,"sourceIn":"01","sourceOut":"2"}),
        json!({"clip":v,"sourceIn":"-1","sourceOut":"2"}),
        json!({"clip":v,"sourceIn":"2","sourceOut":"1"}),
        json!({"clip":v,"sourceIn":"0","sourceOut":i64::MAX.to_string()}),
        json!({"clip":v,"sourceIn":"0","sourceOut":"1","replacement":{}}),
    ] {
        assert!(s.execute("poema.trimComponents", params).is_err());
        assert_eq!(s.project, before);
        assert_eq!(s.history.undo.len(), depth);
        assert!(events.try_recv().is_err());
    }
}

#[test]
fn link_off_ripple_cannot_slide_following_sound_over_parked_sound() {
    let (mut s, _q, v, _a, _nv, _na) = linked_trim_fixture_on_separate_lanes(false);
    let before = s.project.clone();
    let depth = s.history.undo.len();
    let revision = s.revision;
    let (_, events, _lease) = s.command_journal.subscribe().unwrap();
    let error = s
        .execute(
            "poema.trimComponents",
            json!({"clip":v,"sourceIn":(TICKS_PER_SECOND*3/2).to_string(),"sourceOut":(3*TICKS_PER_SECOND).to_string(),"unlinked":true}),
        )
        .unwrap_err();
    assert!(error.to_string().contains("overlap"), "{error}");
    assert_eq!(s.project, before);
    assert_eq!(s.history.undo.len(), depth);
    assert_eq!(s.revision, revision);
    assert!(events.try_recv().is_err());
}

#[test]
fn linked_trim_roll_parks_sound_at_the_beginning_of_the_whole_gesture() {
    let (mut s, q, v, _a, nv, na) = linked_trim_fixture();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    let basis = s.execute("agent.snapshot", json!({})).unwrap();
    let (_, events, _lease) = s.command_journal.subscribe().unwrap();
    s.execute("agent.apply",json!({"token":basis["token"],"operations":[
        {"command":"poema.trimComponents","params":{"clip":v,"sourceIn":(TICKS_PER_SECOND*3/2).to_string(),"sourceOut":(3*TICKS_PER_SECOND).to_string()}},
        {"command":"poema.trimComponents","params":{"clip":nv,"sourceIn":(TICKS_PER_SECOND*9/2).to_string(),"sourceOut":(6*TICKS_PER_SECOND).to_string(),"unlinked":true}}
    ]})).unwrap();
    assert_eq!(clip(&s, q, nv).start, Tick(TICKS_PER_SECOND * 3 / 2));
    assert_eq!(clip(&s, q, na), before.sequence(q).unwrap().find_item(ClipId(na)).unwrap().1);
    let links = ComponentLinks::read(&s.project, q).unwrap().unwrap();
    let group = links.groups.iter().find(|g| g.members.contains(&na.to_string())).unwrap();
    assert_eq!(group.offsets[&na.to_string()], TICKS_PER_SECOND.to_string());
    assert_eq!(group.sync_offsets[&na.to_string()], (-TICKS_PER_SECOND / 2).to_string());
    assert_eq!(s.history.undo.len(), depth + 1);
    assert_eq!(events.try_recv().unwrap()["command"], "agent.apply");
    assert!(events.try_recv().is_err());
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, before);
}
