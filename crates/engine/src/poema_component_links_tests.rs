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

fn delete_fixture(rate: filmcraft_time::FrameRate, nominal: i64) -> (Session, filmcraft_project::ItemId, Vec<ClipId>, Vec<ClipId>) {
    use filmcraft_project::{ClipIdentity, ProgramExtentPolicy, SequenceSettings, TrackKind};
    use filmcraft_time::TimeRange;
    let mut s = Session::default();
    s.prefs.media_analysis.auto_transcribe = false;
    let (mut p, _) = crate::demo::demo_project(&s.media);
    let source = p.items.values().find(|i| i.name == "Bars and Tone").unwrap().id;
    let seq = p.new_sequence("Synthetic linked deletes", SequenceSettings { frame_rate: rate, ..Default::default() }, 1, 2, None);
    p.sequence_mut(seq).unwrap().program_extent = Some(ProgramExtentPolicy::Poema);
    let mut video = Vec::new();
    let mut audio = Vec::new();
    for i in 0..5 {
        for kind in [TrackKind::Video, TrackKind::Audio] {
            let mut c = p.make_track_item(source, kind, rate.tick_of(i * 2 * nominal), TimeRange::new(Tick::ZERO, rate.tick_of(2 * nominal)), rate).unwrap();
            // Pure geometry fixture: omit unresolved automatic motion NaNs.
            c.effects.clear();
            c.identity = Some(Box::new(ClipIdentity {
                id: format!("delete_{}", c.id.0),
                parent: None,
                protection: None,
                annotations: Default::default(),
                handoff_offset: Tick::ZERO,
                handoff_spans: Vec::new(),
            }));
            let q = p.sequence_mut(seq).unwrap();
            if kind == TrackKind::Video {
                video.push(c.id);
                q.video_tracks[0].items.push(c);
            } else {
                audio.push(c.id);
                q.audio_tracks[0].items.push(c);
            }
        }
    }
    let bed = p.make_track_item(source, TrackKind::Audio, Tick::ZERO, TimeRange::new(Tick::ZERO, rate.tick_of(10 * nominal)), rate).unwrap();
    let q = p.sequence_mut(seq).unwrap();
    q.audio_tracks[1].items.push(bed);
    q.audio_tracks[1].sync_lock = false;
    s.project = Arc::new(p);
    s.state.active_sequence = Some(seq);
    s.state.linked_selection = true;
    for (v, a) in video.iter().zip(&audio) {
        s.execute(
            "poema.linkComponents",
            json!({"clips":[v.0,a.0],"id":format!("link_{}",v.0),"syncOffsets":{a.0.to_string():"0"},"provenance":{"fixture":"linked deletes"}}),
        )
        .unwrap();
    }
    (s, seq, video, audio)
}

#[test]
fn ordinary_linked_deletes_preserve_canonical_intent_geometry_history_and_one_undo() {
    use filmcraft_time::FrameRate;
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::new(60000, 1001), 60)] {
        for family in ["remove", "ripple_delete", "lift"] {
            let (mut s, seq, video, audio) = delete_fixture(rate, nominal);
            let index = if family == "lift" { 2 } else { 1 };
            let before = s.project.clone();
            let links = ComponentLinks::read(&before, seq).unwrap().unwrap();
            let depth = s.history.undo.len();
            let (_, events, _lease) = s.command_journal.subscribe().unwrap();
            let (command, params) = match family {
                "remove" => ("timeline.delete", json!({"clips":[video[index].0,audio[index].0],"ripple":true})),
                "ripple_delete" => ("edit.rippleDelete", json!({"clip":video[index].0})),
                _ => ("edit.clear", json!({"clip":video[index].0})),
            };
            s.execute(command, params).unwrap();
            let after = s.project.clone();
            let q = after.sequence(seq).unwrap();
            let mut expected = before.sequence(seq).unwrap().clone();
            for track in [&mut expected.video_tracks[0], &mut expected.audio_tracks[0]] {
                track.items.remove(index);
                if family != "lift" {
                    for c in &mut track.items[index..] {
                        c.start -= rate.tick_of(2 * nominal);
                    }
                }
            }
            assert_eq!(q, &expected, "{family} geometry, carriers and untouched followers at {rate:?}");
            let mut expected_links = links.clone();
            expected_links.groups.remove(index);
            assert_eq!(ComponentLinks::read(&after, seq).unwrap().unwrap(), expected_links);
            assert_eq!(s.history.undo.len(), depth + 1);
            assert_eq!(events.try_recv().unwrap()["command"], command);
            assert!(events.try_recv().is_err());
            let encoded = filmcraft_format::try_encode_with_history(&after, None, None, false).unwrap();
            assert_eq!(filmcraft_format::decode(&encoded).unwrap().project, *after);
            s.execute("edit.undo", json!({})).unwrap();
            assert_eq!(s.project, before);
            s.execute("edit.redo", json!({})).unwrap();
            assert_eq!(s.project, after);
        }
    }
}

#[test]
fn guarded_agent_clear_uses_the_same_canonical_deletion_and_undo_boundary() {
    use filmcraft_time::FrameRate;
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::new(60000, 1001), 60)] {
        let (mut s, seq, video, _) = delete_fixture(rate, nominal);
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        let preview = s.execute("agent.preview", json!({"token":basis["token"],"operations":[{"command":"edit.clear","params":{"clip":video[2].0}}]})).unwrap();
        assert_eq!(s.project, before);
        assert_eq!(s.history.undo.len(), depth);
        s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":preview["preview"]})).unwrap();
        assert_eq!(s.history.undo.len(), depth + 1);
        let state = ComponentLinks::read(&s.project, seq).unwrap().unwrap();
        assert_eq!(state.groups.len(), 4);
        assert!(s.project.sequence(seq).unwrap().find_item(video[2]).is_none());
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, before);
    }
}

#[test]
fn exact_partial_clears_keep_valid_groups_and_dissolve_pictureless_or_lonely_sound() {
    // Alt selection is exact: it need not delete a person's other linked takes.
    for remove in ["extra_audio", "picture", "last_audio"] {
        let (mut s, v, a, b) = fixture();
        s.execute("poema.linkComponents", intent(v, a, b)).unwrap();
        s.state.linked_selection = false;
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let seq = s.state.active_sequence.unwrap();
        let targets = match remove {
            "extra_audio" => vec![b],
            "picture" => vec![v],
            _ => vec![a, b],
        };
        s.execute("edit.clear", json!({"clips":targets})).unwrap();
        let state = ComponentLinks::read(&s.project, seq).unwrap().unwrap();
        if remove == "extra_audio" {
            let mut expected = ComponentLinks::read(&before, seq).unwrap().unwrap();
            let group = &mut expected.groups[0];
            group.members.retain(|m| m != &b.to_string());
            group.offsets.remove(&b.to_string());
            group.sync_offsets.remove(&b.to_string());
            assert_eq!(state, expected);
        } else {
            assert!(state.groups.is_empty());
            for id in [v, a, b].into_iter().filter(|id| !targets.contains(id)) {
                let mut expected = before.sequence(seq).unwrap().find_item(ClipId(id)).unwrap().1.clone();
                expected.link = None;
                assert_eq!(s.project.sequence(seq).unwrap().find_item(ClipId(id)).unwrap().1, &expected);
            }
        }
        assert_eq!(s.history.undo.len(), depth + 1);
        let encoded = filmcraft_format::try_encode_with_history(&s.project, None, None, false).unwrap();
        assert_eq!(filmcraft_format::decode(&encoded).unwrap().project, *s.project);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, before);
    }
}

#[test]
fn locked_linked_delete_and_bad_agent_suffix_are_atomic() {
    let (mut s, seq, video, _) = delete_fixture(filmcraft_time::FrameRate::FPS_24, 24);
    let basis = s.execute("agent.snapshot", json!({})).unwrap();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    assert!(s.execute("agent.apply",json!({"token":basis["token"],"operations":[{"command":"edit.clear","params":{"clip":video[1].0}},{"command":"edit.clear","params":{"clip":u64::MAX}}]})).is_err());
    assert_eq!(s.project, before);
    assert_eq!(s.history.undo.len(), depth);
    Arc::make_mut(&mut s.project).sequence_mut(seq).unwrap().audio_tracks[0].locked = true;
    let before = s.project.clone();
    assert!(s.execute("edit.rippleDelete", json!({"clip":video[1].0})).is_err());
    assert_eq!(s.project, before);
    assert_eq!(s.history.undo.len(), depth);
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

#[test]
fn ordinary_single_side_moves_record_sync_intent_in_the_same_undo_at_three_rates() {
    use filmcraft_time::FrameRate;
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::new(60000, 1001), 60)] {
        for (offset_frames, sync_frames) in [(0, 0), (3, 0), (3, -3)] {
            for audio_only in [false, true] {
                for delta_frames in [-12, -1, 1, 12] {
                    let (mut s, seq, video, audio) = delete_fixture(rate, nominal);
                    let mut project = (*s.project).clone();
                    let q = project.sequence_mut(seq).unwrap();
                    for (index, (v, a)) in video.iter().zip(&audio).enumerate() {
                        let start = rate.tick_of(index as i64 * 4 * nominal);
                        q.find_item_mut(*v).unwrap().1.start = start;
                        q.find_item_mut(*a).unwrap().1.start = start;
                    }
                    let v = video[2];
                    let a = audio[2];
                    let baseline = rate.tick_of(offset_frames);
                    let initial = rate.tick_of(sync_frames);
                    q.find_item_mut(a).unwrap().1.start += baseline + initial;
                    s.project = Arc::new(project);
                    s.execute("poema.linkComponents",json!({"clips":[v.0,a.0],"id":format!("link_{}",v.0),"syncOffsets":{a.0.to_string():initial.0.to_string()},"provenance":{"fixture":"position sync"}})).unwrap();
                    let before = s.project.clone();
                    let depth = s.history.undo.len();
                    let old = ComponentLinks::read(&before, seq).unwrap().unwrap();
                    let group = old.groups.iter().find(|g| g.members.contains(&a.0.to_string())).unwrap();
                    assert_eq!(group.offsets[&a.0.to_string()], baseline.0.to_string());
                    let clip = if audio_only { a } else { v };
                    let (track, item) = before.sequence(seq).unwrap().find_item(clip).unwrap();
                    let delta = rate.tick_of(delta_frames);
                    s.execute(
                        "timeline.move",
                        json!({"moves":[{"clip":clip.0,"track":track.0,"time":(item.start+delta).0}],"insert":false,"copy":false,"linked":false}),
                    )
                    .unwrap();
                    let after = s.project.clone();
                    let next = ComponentLinks::read(&after, seq).unwrap().unwrap();
                    let actual = next.groups.iter().find(|g| g.id == group.id).unwrap();
                    assert_eq!(actual.offsets, group.offsets);
                    assert_eq!(actual.provenance, group.provenance);
                    assert_eq!(actual.members, group.members);
                    let signed = if audio_only { delta } else { -delta };
                    assert_eq!(actual.sync_offsets[&a.0.to_string()], (initial + signed).0.to_string());
                    let q = after.sequence(seq).unwrap();
                    let (_, picture) = q.find_item(v).unwrap();
                    let (_, sound) = q.find_item(a).unwrap();
                    assert_eq!(sound.start, picture.start + baseline + initial + signed);
                    assert_eq!(s.history.undo.len(), depth + 1);
                    s.execute("edit.undo", json!({})).unwrap();
                    assert_eq!(serde_json::to_vec(&*s.project).unwrap(), serde_json::to_vec(&*before).unwrap());
                    s.execute("edit.redo", json!({})).unwrap();
                    assert_eq!(serde_json::to_vec(&*s.project).unwrap(), serde_json::to_vec(&*after).unwrap());
                }
            }
        }
    }
}

#[test]
fn moving_a_whole_linked_pair_keeps_original_sync_and_ordinary_projects_keep_no_intent() {
    use filmcraft_time::FrameRate;
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::new(60000, 1001), 60)] {
        for ordinary in [false, true] {
            let (mut s, seq, video, audio) = delete_fixture(rate, nominal);
            let v = video[4];
            let a = audio[4];
            let mut p = (*s.project).clone();
            let q = p.sequence_mut(seq).unwrap();
            q.find_item_mut(v).unwrap().1.start = rate.tick_of(16 * nominal);
            q.find_item_mut(a).unwrap().1.start = rate.tick_of(16 * nominal);
            if ordinary {
                p.item_mut(seq).unwrap().metadata.remove(COMPONENT_LINKS_KEY);
            }
            s.project = Arc::new(p);
            let before = s.project.clone();
            let (track, item) = before.sequence(seq).unwrap().find_item(v).unwrap();
            s.execute(
                "timeline.move",
                json!({"moves":[{"clip":v.0,"track":track.0,"time":(item.start+rate.tick_of(1)).0}],"insert":false,"copy":false,"linked":true}),
            )
            .unwrap();
            let after = s.project.sequence(seq).unwrap();
            assert_eq!(after.find_item(v).unwrap().1.start - before.sequence(seq).unwrap().find_item(v).unwrap().1.start, rate.tick_of(1));
            assert_eq!(after.find_item(a).unwrap().1.start - before.sequence(seq).unwrap().find_item(a).unwrap().1.start, rate.tick_of(1));
            assert_eq!(s.project.item(seq).unwrap().metadata.get(COMPONENT_LINKS_KEY), before.item(seq).unwrap().metadata.get(COMPONENT_LINKS_KEY));
            s.execute("edit.undo", json!({})).unwrap();
            assert_eq!(serde_json::to_vec(&*s.project).unwrap(), serde_json::to_vec(&*before).unwrap());
        }
    }
}

fn stale_saved_sync_fixture(rate: filmcraft_time::FrameRate, nominal: i64) -> (Session, filmcraft_project::ItemId, ClipId, Vec<u8>) {
    use filmcraft_project::{SequenceHistory, SequenceVersion};
    let (mut s, seq, _video, audio) = delete_fixture(rate, nominal);
    let a = audio[4];
    let q = s.active_sequence().unwrap();
    let meta = json!({"schema":1,"project_id":"p_sync","sequence_id":"q_sync","root":{"version":1},"settings":{"width":q.settings.width,"height":q.settings.height,"fps":q.settings.frame_rate.as_f64()},"fields":["version"],"tracks":{},"assets":{},"links":{}});
    s.execute("poema.setSequenceMetadata", json!({"metadata":meta})).unwrap();
    let mut old = (*s.project).clone();
    old.sequence_mut(seq).unwrap().find_item_mut(a).unwrap().1.start += rate.tick_of(1);
    let old = Arc::new(old);
    let mut history = SequenceHistory::default();
    history
        .insert(SequenceVersion {
            project_id: "p_sync".into(),
            sequence_id: "q_sync".into(),
            native_sequence: seq,
            version: 1,
            signature: crate::poema_versions::signature(&old, seq).unwrap(),
            snapshot: old.clone(),
        })
        .unwrap();
    s.project = old;
    s.sequence_history = Arc::new(history);
    let bytes = filmcraft_format::try_encode_with_history(&s.project, None, Some(&s.sequence_history), false).unwrap();
    (s, seq, a, bytes)
}

#[test]
fn opening_an_old_stale_sync_file_repairs_only_live_intent_and_keeps_source_and_archive_bytes() {
    use filmcraft_time::FrameRate;
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::new(60000, 1001), 60)] {
        let (source, seq, a, bytes) = stale_saved_sync_fixture(rate, nominal);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("old-stale.fcproj");
        std::fs::write(&file, &bytes).unwrap();
        let mut opened = Session::default();
        opened.prefs.media_analysis.auto_transcribe = false;
        let empty = opened.project.clone();
        let result = opened.execute("file.open", json!({"path":file}));
        if !cfg!(unix) {
            assert!(result.unwrap_err().to_string().contains("managed file leases are not proved on this platform"));
            assert!(Arc::ptr_eq(&opened.project, &empty));
            assert_eq!(std::fs::read(&file).unwrap(), bytes);
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "platform refusal creates no lock or output file");
            assert!(opened.sequence_history.is_empty());
            continue;
        }
        let result = result.unwrap();
        assert_eq!(result["linkTimingRepairs"][0]["clips"], 1);
        assert!(opened.is_dirty());
        assert_eq!(opened.history.undo.len(), 0);
        assert_eq!(serde_json::to_vec(opened.project.sequence(seq).unwrap()).unwrap(), serde_json::to_vec(source.project.sequence(seq).unwrap()).unwrap());
        let links = ComponentLinks::read(&opened.project, seq).unwrap().unwrap();
        let group = links.groups.iter().find(|g| g.members.contains(&a.0.to_string())).unwrap();
        assert_eq!(group.sync_offsets[&a.0.to_string()], rate.tick_of(1).0.to_string());
        assert_eq!(serde_json::to_vec(&*opened.sequence_history).unwrap(), serde_json::to_vec(&*source.sequence_history).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
        let copy = dir.path().join("corrected.fcproj");
        opened.execute("file.saveCopy", json!({"path":copy})).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
        let mut reopened = Session::default();
        reopened.prefs.media_analysis.auto_transcribe = false;
        let reply = reopened.execute("file.open", json!({"path":copy})).unwrap();
        assert!(reply.get("linkTimingRepairs").is_none());
        assert!(!reopened.is_dirty());
        assert_eq!(ComponentLinks::read(&reopened.project, seq).unwrap().unwrap(), links);
        assert_eq!(serde_json::to_vec(&*reopened.sequence_history).unwrap(), serde_json::to_vec(&*source.sequence_history).unwrap());
    }
}

#[test]
fn restore_of_an_old_snapshot_carries_its_link_namespace_and_repairs_without_rewriting_the_archive() {
    use filmcraft_project::SequenceVersion;
    use filmcraft_time::FrameRate;
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::new(60000, 1001), 60)] {
        let (mut s, seq, a, _) = stale_saved_sync_fixture(rate, nominal);
        let archive = s.sequence_history.versions["p_sync|q_sync"][&1].clone();
        let saved = serde_json::to_vec(&*archive).unwrap();
        let mut p = (*s.project).clone();
        p.sequence_mut(seq).unwrap().find_item_mut(a).unwrap().1.start += rate.tick_of(1);
        let repairs = crate::poema_component_links::reconcile_saved_positions(&mut p).unwrap();
        assert_eq!(repairs.len(), 1);
        // The selected cut may not silently repair another cut's saved intent.
        let source = p.sequence(seq).unwrap().video_tracks[0].items[0].item;
        let other = p.new_sequence("Other saved cut", filmcraft_project::SequenceSettings { frame_rate: rate, ..Default::default() }, 1, 1, None);
        let native = p.alloc_id();
        let mut picture = p
            .make_track_item(
                source,
                filmcraft_project::TrackKind::Video,
                Tick::ZERO,
                filmcraft_time::TimeRange::new(Tick::ZERO, rate.tick_of(2 * nominal)),
                rate,
            )
            .unwrap();
        let mut sound = p
            .make_track_item(
                source,
                filmcraft_project::TrackKind::Audio,
                rate.tick_of(1),
                filmcraft_time::TimeRange::new(Tick::ZERO, rate.tick_of(2 * nominal)),
                rate,
            )
            .unwrap();
        picture.effects.clear();
        sound.effects.clear();
        picture.link = Some(native);
        sound.link = Some(native);
        let members = vec![picture.id.0.to_string(), sound.id.0.to_string()];
        let zero = members.iter().map(|id| (id.clone(), "0".to_owned())).collect();
        let links = ComponentLinks {
            schema: 1,
            groups: vec![filmcraft_project::ComponentLink {
                native: native.to_string(),
                id: "other_original".into(),
                members,
                offsets: zero,
                sync_offsets: Default::default(),
                provenance: json!({"fixture":"scoped restore"}),
            }],
        };
        let mut links = links;
        links.groups[0].sync_offsets = links.groups[0].offsets.clone();
        let other_q = p.sequence_mut(other).unwrap();
        other_q.video_tracks[0].items.push(picture);
        other_q.audio_tracks[0].items.push(sound);
        p.item_mut(other).unwrap().metadata.insert(COMPONENT_LINKS_KEY.into(), serde_json::to_string(&links).unwrap());
        let other_before = serde_json::to_vec(p.item(other).unwrap()).unwrap();
        let mut meta: Value = serde_json::from_str(&p.item(seq).unwrap().metadata[crate::poema_metadata::KEY]).unwrap();
        meta["root"]["version"] = json!(2);
        p.item_mut(seq).unwrap().metadata.insert(crate::poema_metadata::KEY.into(), serde_json::to_string(&meta).unwrap());
        s.project = Arc::new(p);
        let mut history = (*s.sequence_history).clone();
        history
            .insert(SequenceVersion {
                project_id: "p_sync".into(),
                sequence_id: "q_sync".into(),
                native_sequence: seq,
                version: 2,
                signature: crate::poema_versions::signature(&s.project, seq).unwrap(),
                snapshot: s.project.clone(),
            })
            .unwrap();
        s.sequence_history = Arc::new(history);
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let token = s.execute("agent.snapshot", json!({})).unwrap()["token"].clone();
        let reply = s
            .execute(
                "agent.restoreVersion",
                json!({"token":token,"sequence":seq.0,"version":1,"stamp":{"created":"2026-12-11T00:00:00Z","diff":{"author":"human","restored_from":1}}}),
            )
            .unwrap();
        assert_eq!(reply["linkTimingRepairs"][0]["clips"], 1);
        let links = ComponentLinks::read(&s.project, seq).unwrap().unwrap();
        let group = links.groups.iter().find(|g| g.members.contains(&a.0.to_string())).unwrap();
        assert_eq!(group.sync_offsets[&a.0.to_string()], rate.tick_of(1).0.to_string());
        assert_eq!(serde_json::to_vec(s.project.sequence(seq).unwrap()).unwrap(), serde_json::to_vec(archive.snapshot.sequence(seq).unwrap()).unwrap());
        assert_eq!(serde_json::to_vec(&*s.sequence_history.versions["p_sync|q_sync"][&1]).unwrap(), saved);
        assert_eq!(serde_json::to_vec(s.project.item(other).unwrap()).unwrap(), other_before);
        assert_eq!(s.history.undo.len(), depth + 1);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(serde_json::to_vec(&*s.project).unwrap(), serde_json::to_vec(&*before).unwrap());
        assert_eq!(serde_json::to_vec(&*s.sequence_history.versions["p_sync|q_sync"][&1]).unwrap(), saved);
    }
}

#[test]
fn old_position_repair_keeps_existing_zero_clamp_and_microsecond_settlement_intent() {
    use filmcraft_time::FrameRate;
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::new(60000, 1001), 60)] {
        for clamp in [false, true] {
            let (s, seq, _, audio) = delete_fixture(rate, nominal);
            let mut p = (*s.project).clone();
            let a = audio[0];
            if clamp {
                let mut links = ComponentLinks::read(&p, seq).unwrap().unwrap();
                let g = links.groups.iter_mut().find(|g| g.members.contains(&a.0.to_string())).unwrap();
                g.sync_offsets.insert(a.0.to_string(), (-rate.tick_of(3)).0.to_string());
                p.item_mut(seq).unwrap().metadata.insert(COMPONENT_LINKS_KEY.into(), serde_json::to_string(&links).unwrap());
            } else {
                p.sequence_mut(seq).unwrap().find_item_mut(a).unwrap().1.start += Tick(127008);
            }
            let before = serde_json::to_vec(&p).unwrap();
            assert!(crate::poema_component_links::reconcile_saved_positions(&mut p).unwrap().is_empty());
            assert_eq!(serde_json::to_vec(&p).unwrap(), before);
        }
    }
}

#[test]
fn keyboard_and_explicit_agent_moves_share_sync_but_only_people_add_protection() {
    use filmcraft_time::FrameRate;
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::new(60000, 1001), 60)] {
        for audio_only in [false, true] {
            for agent in [false, true] {
                for (command, frames) in [("timeline.nudgeLeft", -1), ("timeline.nudgeRight", 1), ("timeline.nudgeLeft5", -5), ("timeline.nudgeRight5", 5)] {
                    let (mut s, seq, video, audio) = delete_fixture(rate, nominal);
                    let v = video[4];
                    let a = audio[4];
                    let mut p = (*s.project).clone();
                    p.sequence_mut(seq).unwrap().find_item_mut(v).unwrap().1.start = rate.tick_of(16 * nominal);
                    p.sequence_mut(seq).unwrap().find_item_mut(a).unwrap().1.start = rate.tick_of(16 * nominal);
                    s.project = Arc::new(p);
                    let clip = if audio_only { a } else { v };
                    s.execute("sequence.linkedSelection", json!({"on":false})).unwrap();
                    s.execute("timeline.select", json!({"clips":[clip.0]})).unwrap();
                    let before = s.project.clone();
                    let depth = s.history.undo.len();
                    if agent {
                        let token = s.execute("agent.snapshot", json!({})).unwrap()["token"].clone();
                        let error = s.execute("agent.preview", json!({"token":token,"operations":[{"command":command,"params":{}}]})).unwrap_err();
                        assert!(error.to_string().contains("audited, in-memory edit operations"));
                        assert!(Arc::ptr_eq(&s.project, &before));
                        assert_eq!(s.history.undo.len(), depth);
                        let (track, item) = before.sequence(seq).unwrap().find_item(clip).unwrap();
                        let params = json!({"moves":[{"clip":clip.0,"track":track.0,"time":(item.start+rate.tick_of(frames)).0}],"insert":false,"linked":false,"copy":false});
                        let preview = s.execute("agent.preview", json!({"token":token,"operations":[{"command":"timeline.move","params":params}]})).unwrap();
                        assert!(Arc::ptr_eq(&s.project, &before));
                        s.execute("agent.commitPreview", json!({"token":token,"preview":preview["preview"]})).unwrap();
                    } else {
                        s.execute(command, json!({})).unwrap();
                    }
                    let links = ComponentLinks::read(&s.project, seq).unwrap().unwrap();
                    let g = links.groups.iter().find(|g| g.members.contains(&a.0.to_string())).unwrap();
                    let delta = rate.tick_of(frames);
                    assert_eq!(g.sync_offsets[&a.0.to_string()], if audio_only { delta } else { -delta }.0.to_string());
                    let q = s.project.sequence(seq).unwrap();
                    assert_eq!(q.find_item(clip).unwrap().1.start, before.sequence(seq).unwrap().find_item(clip).unwrap().1.start + delta);
                    for id in [v, a] {
                        let identity = q.find_item(id).unwrap().1.identity.as_ref().unwrap();
                        assert_eq!(identity.protection.as_deref() == Some("human"), !agent && id == clip);
                    }
                    assert_eq!(s.history.undo.len(), depth + 1);
                    s.execute("edit.undo", json!({})).unwrap();
                    assert_eq!(serde_json::to_vec(&*s.project).unwrap(), serde_json::to_vec(&*before).unwrap());
                }
            }
        }
    }
}

#[test]
fn ordinary_source_edits_keep_legacys_ruled_sign_parked_sound_and_one_undo() {
    use filmcraft_time::FrameRate;
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::new(60000, 1001), 60)] {
        for family in ["picture_slip", "picture_head", "picture_ripple_head", "picture_tail", "sound_slip", "sound_head", "sound_tail"] {
            for frames in [-1, 1] {
                for agent in [false, true] {
                    let (mut s, seq, video, audio) = delete_fixture(rate, nominal);
                    let v = video[4];
                    let a = audio[4];
                    let mut p = (*s.project).clone();
                    let q = p.sequence_mut(seq).unwrap();
                    q.find_item_mut(v).unwrap().1.start = rate.tick_of(16 * nominal);
                    q.find_item_mut(v).unwrap().1.source_in = rate.tick_of(2 * nominal);
                    q.find_item_mut(a).unwrap().1.start = rate.tick_of(16 * nominal + 9);
                    q.find_item_mut(a).unwrap().1.source_in = rate.tick_of(2 * nominal + 3);
                    q.find_item_mut(a).unwrap().1.duration -= rate.tick_of(3);
                    for track in &mut q.audio_tracks {
                        track.sync_lock = false;
                    }
                    s.project = Arc::new(p);
                    let initial = rate.tick_of(6);
                    s.execute("poema.linkComponents", json!({"clips":[v.0,a.0],"id":"source_policy","syncOffsets":{a.0.to_string():initial.0.to_string()},"provenance":{"fixture":"ruled source sign"}})).unwrap();
                    s.execute("sequence.linkedSelection", json!({"on":false})).unwrap();
                    let before = s.project.clone();
                    let depth = s.history.undo.len();
                    let sound = family.starts_with("sound");
                    let clip = if sound { a } else { v };
                    let command = if family.ends_with("slip") { "timeline.slip" } else { "timeline.trim" };
                    let params = if command == "timeline.slip" {
                        json!({"clip":clip.0,"deltaFrames":frames})
                    } else {
                        json!({"clip":clip.0,"edge":if family.ends_with("tail") {"out"} else {"in"},"mode":if family=="picture_ripple_head" {"ripple"} else {"regular"},"deltaFrames":frames,"linked":false})
                    };
                    if agent {
                        let token = s.execute("agent.snapshot", json!({})).unwrap()["token"].clone();
                        let operation = json!({"command":command,"params":params});
                        if command == "timeline.slip" {
                            assert!(
                                s.execute("agent.preview", json!({"token":token,"operations":[operation]}))
                                    .unwrap_err()
                                    .to_string()
                                    .contains("audited, in-memory edit operations")
                            );
                            assert_eq!(s.project, before);
                            assert_eq!(s.history.undo.len(), depth);
                            continue;
                        }
                        let preview = s.execute("agent.preview", json!({"token":token,"operations":[operation]})).unwrap();
                        assert_eq!(s.project, before);
                        s.execute("agent.commitPreview", json!({"token":token,"preview":preview["preview"]})).unwrap();
                    } else {
                        s.execute(command, params).unwrap();
                    }
                    let links = ComponentLinks::read(&s.project, seq).unwrap().unwrap();
                    let group = links.groups.iter().find(|g| g.id == "source_policy").unwrap();
                    let next = group.sync_offsets[&a.0.to_string()].parse::<i64>().unwrap();
                    let creates_drift = !sound && !family.ends_with("tail");
                    let expected = if creates_drift {
                        // Legacy stores six decimals, not a second badge sign.
                        let seconds = (initial.0 - rate.tick_of(frames).0) as f64 / 254016000000.0;
                        (seconds * 1_000_000.0).round() as i64 * 254016
                    } else {
                        initial.0
                    };
                    assert_eq!(next, expected, "{family} {frames} agent={agent}");
                    let q = s.project.sequence(seq).unwrap();
                    let picture = q.find_item(v).unwrap().1;
                    let bed = q.find_item(a).unwrap().1;
                    assert_eq!(bed.start.0, picture.start.0 + group.offsets[&a.0.to_string()].parse::<i64>().unwrap() + next);
                    if !sound {
                        assert_eq!(bed.start, before.sequence(seq).unwrap().find_item(a).unwrap().1.start);
                    }
                    assert_eq!(group.provenance, json!({"fixture":"ruled source sign"}));
                    assert_eq!(s.history.undo.len(), depth + 1);
                    s.execute("edit.undo", json!({})).unwrap();
                    assert_eq!(serde_json::to_vec(&*s.project).unwrap(), serde_json::to_vec(&*before).unwrap());
                }
            }
        }
    }
}

#[test]
fn coupled_roll_keeps_interior_sound_sync_and_carries_its_baseline_with_the_picture_head() {
    use filmcraft_time::FrameRate;
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::new(60000, 1001), 60)] {
        for frames in [-1, 1] {
            let (mut s, seq, video, audio) = delete_fixture(rate, nominal);
            let mut p = (*s.project).clone();
            let extra = ClipId(p.alloc_id());
            let q = p.sequence_mut(seq).unwrap();
            for id in [video[3], video[4], audio[3], audio[4]] {
                q.find_item_mut(id).unwrap().1.source_in = rate.tick_of(2 * nominal);
            }
            let mut interior = q.find_item(audio[4]).unwrap().1.clone();
            interior.id = extra;
            interior.start = rate.tick_of(9 * nominal);
            interior.source_in = rate.tick_of(3 * nominal);
            interior.duration = rate.tick_of(nominal);
            interior.link = None;
            interior.identity.as_mut().unwrap().id = "interior_sound".into();
            q.find_item_mut(audio[4]).unwrap().1.duration = rate.tick_of(nominal);
            q.audio_tracks[0].items.push(interior);
            s.project = Arc::new(p);
            s.execute("poema.linkComponents",json!({"clips":[video[4].0,audio[4].0,extra.0],"id":"partitioned","syncOffsets":{audio[4].0.to_string():"0",extra.0.to_string():"0"},"provenance":{"fixture":"coupled roll interior"}})).unwrap();
            let before = s.project.clone();
            let depth = s.history.undo.len();
            s.execute("timeline.roll", json!({"left":video[3].0,"right":video[4].0,"deltaFrames":frames})).unwrap();
            let links = ComponentLinks::read(&s.project, seq).unwrap().unwrap();
            let g = links.groups.iter().find(|g| g.id == "partitioned").unwrap();
            assert_eq!(g.sync_offsets[&audio[4].0.to_string()], "0");
            assert_eq!(g.sync_offsets[&extra.0.to_string()], "0");
            assert_eq!(g.offsets[&extra.0.to_string()], (rate.tick_of(nominal) - rate.tick_of(frames)).0.to_string());
            assert_eq!(s.project.sequence(seq).unwrap().find_item(extra).unwrap().1.start, rate.tick_of(9 * nominal));
            assert_eq!(s.project.sequence(seq).unwrap().find_item(extra).unwrap().1.source_in, rate.tick_of(3 * nominal));
            assert_eq!(s.history.undo.len(), depth + 1);
            s.execute("edit.undo", json!({})).unwrap();
            assert_eq!(s.project, before);
        }
    }
}
