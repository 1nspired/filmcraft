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

pub(super) fn stale_saved_sync_fixture(rate: filmcraft_time::FrameRate, nominal: i64) -> (Session, filmcraft_project::ItemId, ClipId, Vec<u8>) {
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
fn opening_an_ambiguous_old_sync_file_reports_without_guessing_or_rewriting_source_and_archive() {
    use filmcraft_time::FrameRate;
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::new(30000, 1001), 30), (FrameRate::new(60000, 1001), 60)] {
        let (source, seq, a, bytes) = stale_saved_sync_fixture(rate, nominal);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("old-ambiguous.fcproj");
        std::fs::write(&file, &bytes).unwrap();
        let mut opened = Session::default();
        opened.prefs.media_analysis.auto_transcribe = false;
        let empty = opened.project.clone();
        let result = opened.execute("file.open", json!({"path":file}));
        if !cfg!(unix) {
            assert!(result.unwrap_err().to_string().contains("managed file leases are not proved on this platform"));
            assert!(Arc::ptr_eq(&opened.project, &empty));
            assert_eq!(std::fs::read(&file).unwrap(), bytes);
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
            assert!(opened.sequence_history.is_empty());
            continue;
        }
        let result = result.unwrap();
        assert_eq!(result["linkTimingUnresolved"][0]["clip"], a.0);
        assert_eq!(result["linkTimingUnresolved"][0]["code"], "LINK_TIMING_AMBIGUOUS");
        assert!(result.get("linkTimingRepairs").is_none());
        assert!(!opened.is_dirty());
        assert_eq!(opened.history.undo.len(), 0);
        assert_eq!(serde_json::to_vec(&*opened.project).unwrap(), serde_json::to_vec(&*source.project).unwrap());
        let links = ComponentLinks::read(&opened.project, seq).unwrap().unwrap();
        let group = links.groups.iter().find(|g| g.members.contains(&a.0.to_string())).unwrap();
        assert_eq!(group.sync_offsets[&a.0.to_string()], "0");
        assert_eq!(serde_json::to_vec(&*opened.sequence_history).unwrap(), serde_json::to_vec(&*source.sequence_history).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
        let copy = dir.path().join("unchanged-copy.fcproj");
        opened.execute("file.saveCopy", json!({"path":copy})).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
        let mut reopened = Session::default();
        reopened.prefs.media_analysis.auto_transcribe = false;
        let reply = reopened.execute("file.open", json!({"path":copy})).unwrap();
        assert_eq!(reply["linkTimingUnresolved"], result["linkTimingUnresolved"]);
        assert!(!reopened.is_dirty());
        assert_eq!(ComponentLinks::read(&reopened.project, seq).unwrap().unwrap(), links);
        assert_eq!(serde_json::to_vec(&*reopened.sequence_history).unwrap(), serde_json::to_vec(&*source.sequence_history).unwrap());
    }
}

#[test]
fn restore_of_an_ambiguous_old_snapshot_carries_its_namespace_and_reports_without_rewriting_the_archive() {
    use filmcraft_project::SequenceVersion;
    use filmcraft_time::FrameRate;
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::new(60000, 1001), 60)] {
        let (mut s, seq, a, _) = stale_saved_sync_fixture(rate, nominal);
        let archive = s.sequence_history.versions["p_sync|q_sync"][&1].clone();
        let saved = serde_json::to_vec(&*archive).unwrap();
        let mut p = (*s.project).clone();
        p.sequence_mut(seq).unwrap().find_item_mut(a).unwrap().1.start += rate.tick_of(1);
        let conflicts = crate::poema_component_links::saved_position_conflicts(&p).unwrap();
        assert_eq!(conflicts.len(), 1);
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
        assert_eq!(reply["linkTimingUnresolved"][0]["code"], "LINK_TIMING_AMBIGUOUS");
        let links = ComponentLinks::read(&s.project, seq).unwrap().unwrap();
        let group = links.groups.iter().find(|g| g.members.contains(&a.0.to_string())).unwrap();
        assert_eq!(group.sync_offsets[&a.0.to_string()], "0");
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
            assert!(crate::poema_component_links::saved_position_conflicts(&p).unwrap().is_empty());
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
fn ordinary_source_edits_match_legacy_sign_parked_sound_and_one_undo() {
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
                    s.execute("poema.linkComponents", json!({"clips":[v.0,a.0],"id":"source_policy","syncOffsets":{a.0.to_string():initial.0.to_string()},"provenance":{"fixture":"Legacy executor source sign"}})).unwrap();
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
                    assert_eq!(group.provenance, json!({"fixture":"Legacy executor source sign"}));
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

#[test]
fn every_project_edit_and_merged_edit_registers_timing_before_validation_and_history() {
    use filmcraft_time::FrameRate;
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::new(30000, 1001), 30), (FrameRate::new(60000, 1001), 60)] {
        let (mut s, seq, video, audio) = delete_fixture(rate, nominal);
        let before = s.project.clone();
        let frame = rate.tick_of(1);
        for index in 1..=21 {
            s.edit("Synthetic project-level placement", |p, _| {
                p.sequence_mut(seq).unwrap().find_item_mut(video[4]).unwrap().1.start += frame;
                Ok(())
            })
            .unwrap();
            let links = ComponentLinks::read(&s.project, seq).unwrap().unwrap();
            let g = links.groups.iter().find(|g| g.members.contains(&audio[4].0.to_string())).unwrap();
            assert_eq!(g.sync_offsets[&audio[4].0.to_string()], (-rate.tick_of(index)).0.to_string());
        }
        let after = s.project.clone();
        for _ in 0..21 {
            s.undo().unwrap();
        }
        assert_eq!(s.project, before);
        for _ in 0..21 {
            s.redo().unwrap();
        }
        assert_eq!(s.project, after);
        let depth = s.history.undo.len();
        for _ in 0..3 {
            s.edit_merged("Synthetic merged project placement", "sync-drag", |p, _| {
                p.sequence_mut(seq).unwrap().find_item_mut(video[4]).unwrap().1.start += frame;
                Ok(())
            })
            .unwrap();
        }
        assert_eq!(s.history.undo.len(), depth + 1);
        let links = ComponentLinks::read(&s.project, seq).unwrap().unwrap();
        let g = links.groups.iter().find(|g| g.members.contains(&audio[4].0.to_string())).unwrap();
        assert_eq!(g.sync_offsets[&audio[4].0.to_string()], (-rate.tick_of(24)).0.to_string());
        let merged = s.project.clone();
        s.undo().unwrap();
        assert_eq!(s.project, after);
        s.redo().unwrap();
        assert_eq!(s.project, merged);
    }
}

#[test]
fn keyboard_source_gestures_protect_direct_clips_and_keep_harness_with_exact_redo() {
    use filmcraft_time::FrameRate;
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::new(30000, 1001), 30), (FrameRate::new(60000, 1001), 60)] {
        for command in ["timeline.slipLeft", "timeline.slideRight"] {
            let (mut s, seq, video, _) = delete_fixture(rate, nominal);
            s.state.linked_selection = false;
            s.state.selection = vec![video[2]];
            let mut p = (*s.project).clone();
            p.sequence_mut(seq).unwrap().find_item_mut(video[2]).unwrap().1.identity.as_mut().unwrap().protection = Some("harness".into());
            s.project = Arc::new(p);
            let before = s.project.clone();
            let depth = s.history.undo.len();
            s.execute(command, json!({})).unwrap();
            let after = s.project.clone();
            let clip = s.active_sequence().unwrap().find_item(video[2]).unwrap().1;
            let identity = clip.identity.as_ref().unwrap();
            assert_eq!(identity.protection.as_deref(), Some("harness"));
            assert_eq!(identity.annotations["poema.humanProtection.v1"], "true");
            assert_eq!(s.history.undo.len(), depth + 1);
            s.execute("edit.undo", json!({})).unwrap();
            assert_eq!(s.project, before);
            s.execute("edit.redo", json!({})).unwrap();
            assert_eq!(s.project, after);
        }
    }
}

fn assert_split_roll(rate: filmcraft_time::FrameRate, nominal: i64, split_frames: i64, from_sound: bool, linked: bool, direction: i64, limited: bool) {
    let (mut s, seq, video, audio) = delete_fixture(rate, nominal);
    let frame = rate.tick_of(1);
    let split = rate.tick_of(split_frames);
    let mut project = (*s.project).clone();
    let q = project.sequence_mut(seq).unwrap();
    for track in q.all_tracks_mut() {
        for c in &mut track.items {
            c.source_in = rate.tick_of(nominal);
        }
    }
    q.find_item_mut(audio[3]).unwrap().1.duration += split;
    {
        let c = q.find_item_mut(audio[4]).unwrap().1;
        c.start += split;
        c.source_in += split;
        c.duration -= split;
    }
    if limited {
        let chosen = if from_sound { video[4] } else { audio[4] };
        if direction > 0 {
            q.find_item_mut(chosen).unwrap().1.duration = frame + frame;
        } else {
            // Generated media permits negative source clocks;
            // use real clip room: at least one frame remains.
            let chosen_left = if from_sound { video[3] } else { audio[3] };
            let end = {
                let c = q.find_item_mut(chosen_left).unwrap().1;
                c.duration = frame + frame;
                c.end()
            };
            q.find_item_mut(chosen).unwrap().1.start = end;
        }
    }
    s.project = Arc::new(project);
    for n in [3usize, 4] {
        s.execute("poema.linkComponents",json!({"clips":[video[n].0,audio[n].0],"id":format!("link_{}",video[n].0),"syncOffsets":{audio[n].0.to_string():rate.tick_of(6).0.to_string()},"provenance":{"fixture":"canonical split roll"}})).unwrap();
    }
    s.state.linked_selection = linked;
    let (left, right) = if from_sound { (audio[3], audio[4]) } else { (video[3], video[4]) };
    let before = s.project.clone();
    let depth = s.history.undo.len();
    let expected_delta = rate.tick_of(direction * if linked && limited { 1 } else { 3 });
    let preview = crate::commands::roll_delta(&s, left, right, rate.tick_of(direction * 3)).unwrap();
    assert_eq!(preview, expected_delta, "shared smaller limit");
    let reply = s.execute("timeline.roll", json!({"left":left.0,"right":right.0,"deltaFrames":direction*3})).unwrap();
    assert_eq!(reply["delta"], expected_delta.0);
    assert_eq!(reply["pairs"], if linked { 2 } else { 1 });
    let after = s.project.clone();
    let b = before.sequence(seq).unwrap();
    let a = after.sequence(seq).unwrap();
    for (l, r, is_sound) in [(video[3], video[4], false), (audio[3], audio[4], true)] {
        let moved = linked || from_sound == is_sound;
        let d = if moved { expected_delta } else { Tick::ZERO };
        let old_l = b.find_item(l).unwrap().1;
        let old_r = b.find_item(r).unwrap().1;
        let new_l = a.find_item(l).unwrap().1;
        let new_r = a.find_item(r).unwrap().1;
        assert_eq!(new_l.end(), old_l.end() + d);
        assert_eq!(new_r.start, old_r.start + d);
        assert_eq!(new_l.duration, old_l.duration + d);
        assert_eq!(new_r.duration, old_r.duration - d);
        assert_eq!(new_r.source_in, old_r.source_in + d);
    }
    if linked {
        assert_eq!(ComponentLinks::read(&after, seq).unwrap(), ComponentLinks::read(&before, seq).unwrap(), "linked J/L roll retains baseline and sync");
        assert_eq!(
            a.find_item(audio[4]).unwrap().1.start - a.find_item(video[4]).unwrap().1.start,
            b.find_item(audio[4]).unwrap().1.start - b.find_item(video[4]).unwrap().1.start
        );
    }
    assert_eq!(s.history.undo.len(), depth + 1);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, before);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(s.project, after);
}

#[test]
fn canonical_split_rolls_follow_the_unique_partner_and_share_limits_undo_and_redo() {
    use filmcraft_time::FrameRate;
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::new(30000, 1001), 30), (FrameRate::new(60000, 1001), 60)] {
        for split_frames in [-3, 3] {
            for from_sound in [false, true] {
                for linked in [false, true] {
                    for direction in [-1, 1] {
                        for limited in [false, true] {
                            assert_split_roll(rate, nominal, split_frames, from_sound, linked, direction, limited);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn ordinary_split_rolls_keep_the_existing_rule_and_locked_partners_remain_skipped() {
    use filmcraft_time::FrameRate;
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::new(30000, 1001), 30), (FrameRate::new(60000, 1001), 60)] {
        for managed in [false, true] {
            for split_frames in [-3, 0, 3] {
                let (mut s, seq, video, audio) = delete_fixture(rate, nominal);
                let split = rate.tick_of(split_frames);
                let mut p = (*s.project).clone();
                let q = p.sequence_mut(seq).unwrap();
                for track in q.all_tracks_mut() {
                    for clip in &mut track.items {
                        clip.source_in = rate.tick_of(nominal);
                    }
                }
                q.find_item_mut(audio[3]).unwrap().1.duration += split;
                {
                    let c = q.find_item_mut(audio[4]).unwrap().1;
                    c.start += split;
                    c.source_in += split;
                    c.duration -= split;
                }
                if !managed {
                    p.item_mut(seq).unwrap().metadata.remove(COMPONENT_LINKS_KEY);
                }
                s.project = Arc::new(p);
                if managed {
                    for n in [3usize, 4] {
                        s.execute("poema.linkComponents",json!({"clips":[video[n].0,audio[n].0],"id":format!("link_{}",video[n].0),"syncOffsets":{audio[n].0.to_string():"0"},"provenance":{"fixture":"locked split"}})).unwrap();
                    }
                    Arc::make_mut(&mut s.project).sequence_mut(seq).unwrap().audio_tracks[0].locked = true;
                }
                let before = s.project.clone();
                let reply = s.execute("timeline.roll", json!({"left":video[3].0,"right":video[4].0,"deltaFrames":3})).unwrap();
                assert_eq!(reply["pairs"], if !managed && split_frames == 0 { 2 } else { 1 });
                let after = s.project.clone();
                if managed {
                    assert_eq!(after.sequence(seq).unwrap().audio_tracks[0], before.sequence(seq).unwrap().audio_tracks[0]);
                    let links = ComponentLinks::read(&after, seq).unwrap().unwrap();
                    let g = links.groups.iter().find(|g| g.members.contains(&audio[4].0.to_string())).unwrap();
                    assert_eq!(
                        g.sync_offsets[&audio[4].0.to_string()],
                        (-rate.tick_of(3)).0.to_string(),
                        "locked sound partner: existing picture-only head sign"
                    );
                }
                s.undo().unwrap();
                assert_eq!(s.project, before);
                s.redo().unwrap();
                assert_eq!(s.project, after);
            }
        }
    }
}

#[test]
fn split_rolls_carry_all_matching_tracks_at_the_smallest_limit_and_refuse_a_gap_atomically() {
    use filmcraft_project::{Track, TrackId, TrackKind};
    use filmcraft_time::FrameRate;
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::new(30000, 1001), 30), (FrameRate::new(60000, 1001), 60)] {
        for selected in 0..3 {
            for direction in [-1, 1] {
                for limited in [false, true] {
                    let (mut s, seq, video, audio) = delete_fixture(rate, nominal);
                    let mut p = (*s.project).clone();
                    let track_id = TrackId(p.alloc_id());
                    let extra_l = ClipId(p.alloc_id());
                    let extra_r = ClipId(p.alloc_id());
                    let q = p.sequence_mut(seq).unwrap();
                    for track in q.all_tracks_mut() {
                        for clip in &mut track.items {
                            clip.source_in = rate.tick_of(2 * nominal);
                        }
                    }
                    let mut l = q.find_item(audio[3]).unwrap().1.clone();
                    let mut r = q.find_item(audio[4]).unwrap().1.clone();
                    l.id = extra_l;
                    r.id = extra_r;
                    l.link = None;
                    r.link = None;
                    l.identity.as_mut().unwrap().id = format!("multi_{}", extra_l.0);
                    r.identity.as_mut().unwrap().id = format!("multi_{}", extra_r.0);
                    let split = rate.tick_of(5);
                    l.duration += split;
                    r.start += split;
                    r.source_in += split;
                    r.duration -= split;
                    if limited {
                        if direction > 0 {
                            r.duration = rate.tick_of(2);
                        } else {
                            l.duration = rate.tick_of(2);
                            r.start = l.end();
                        }
                    }
                    let mut track = Track::new(track_id, TrackKind::Audio, "Second linked recorder".into());
                    track.items = vec![l, r];
                    q.audio_tracks.push(track);
                    let split = rate.tick_of(-3);
                    q.find_item_mut(audio[3]).unwrap().1.duration += split;
                    {
                        let c = q.find_item_mut(audio[4]).unwrap().1;
                        c.start += split;
                        c.source_in += split;
                        c.duration -= split;
                    }
                    s.project = Arc::new(p);
                    for (v, a, extra) in [(video[3], audio[3], extra_l), (video[4], audio[4], extra_r)] {
                        s.execute("poema.linkComponents",json!({"clips":[v.0,a.0,extra.0],"id":format!("link_{}",v.0),"syncOffsets":{a.0.to_string():rate.tick_of(6).0.to_string(),extra.0.to_string():rate.tick_of(6).0.to_string()},"provenance":{"fixture":"multi-track J/L roll"}})).unwrap();
                    }
                    let pairs = [(video[3], video[4]), (audio[3], audio[4]), (extra_l, extra_r)];
                    let before = s.project.clone();
                    let depth = s.history.undo.len();
                    let d = rate.tick_of(direction * if limited { 1 } else { 3 });
                    let (left, right) = pairs[selected];
                    assert_eq!(crate::commands::roll_delta(&s, left, right, rate.tick_of(direction * 3)).unwrap(), d);
                    let reply = s.execute("timeline.roll", json!({"left":left.0,"right":right.0,"deltaFrames":direction*3})).unwrap();
                    assert_eq!(reply["pairs"], 3);
                    assert_eq!(reply["delta"], d.0);
                    let after = s.project.clone();
                    assert_eq!(ComponentLinks::read(&after, seq).unwrap(), ComponentLinks::read(&before, seq).unwrap());
                    for (l, r) in pairs {
                        let old = before.sequence(seq).unwrap();
                        let new = after.sequence(seq).unwrap();
                        assert_eq!(new.find_item(l).unwrap().1.end(), old.find_item(l).unwrap().1.end() + d);
                        assert_eq!(new.find_item(r).unwrap().1.start, old.find_item(r).unwrap().1.start + d);
                        assert_eq!(new.find_item(r).unwrap().1.source_in, old.find_item(r).unwrap().1.source_in + d);
                    }
                    assert_eq!(s.history.undo.len(), depth + 1);
                    s.undo().unwrap();
                    assert_eq!(s.project, before);
                    s.redo().unwrap();
                    assert_eq!(s.project, after);
                    s.undo().unwrap();
                    // One linked track's gap refuses the whole gesture, even if locked.
                    for locked in [false, true] {
                        let mut p = (*s.project).clone();
                        {
                            let q = p.sequence_mut(seq).unwrap();
                            q.find_item_mut(extra_r).unwrap().1.start += rate.tick_of(1);
                            q.track_mut(track_id).unwrap().locked = false;
                        }
                        s.project = Arc::new(p);
                        let group = ComponentLinks::read(&s.project, seq)
                            .unwrap()
                            .unwrap()
                            .groups
                            .into_iter()
                            .find(|g| g.members.contains(&extra_r.0.to_string()))
                            .unwrap();
                        s.execute("poema.linkComponents",json!({"clips":[video[4].0,audio[4].0,extra_r.0],"id":group.id,"syncOffsets":{audio[4].0.to_string():rate.tick_of(6).0.to_string(),extra_r.0.to_string():rate.tick_of(6).0.to_string()},"provenance":group.provenance})).unwrap();
                        Arc::make_mut(&mut s.project).sequence_mut(seq).unwrap().track_mut(track_id).unwrap().locked = locked;
                        let unchanged = s.project.clone();
                        let revision = s.revision;
                        let depth = s.history.undo.len();
                        let error = s.execute("timeline.roll", json!({"left":video[3].0,"right":video[4].0,"deltaFrames":1})).unwrap_err();
                        assert!(error.to_string().contains("no matching linked cut"));
                        assert_eq!(s.project, unchanged);
                        assert_eq!(s.revision, revision);
                        assert_eq!(s.history.undo.len(), depth);
                        s.project = before.clone();
                    }
                }
            }
        }
    }
}

#[test]
fn ambiguous_saved_alignment_carries_record_edits_without_inventing_registration() {
    let rate = filmcraft_time::FrameRate::FPS_24;
    let (mut s, seq, a, _) = stale_saved_sync_fixture(rate, 24);
    let before = s.project.clone();
    let links = ComponentLinks::read(&before, seq).unwrap();
    let depth = s.history.undo.len();
    s.state.linked_selection = false; // Joe: a one-sided move is an explicit link-OFF choice.
    s.edit("Synthetic recorded move", |p, _| {
        p.sequence_mut(seq).unwrap().find_item_mut(a).unwrap().1.start -= rate.tick_of(1);
        Ok(())
    })
    .unwrap();
    assert_eq!(ComponentLinks::read(&s.project, seq).unwrap(), links);
    assert_eq!(s.project.sequence(seq).unwrap().find_item(a).unwrap().1.start, before.sequence(seq).unwrap().find_item(a).unwrap().1.start - rate.tick_of(1));
    assert!(!crate::poema_component_links::saved_position_conflicts(&s.project).unwrap().is_empty());
    assert_eq!(s.history.undo.len(), depth + 1);
    let after = s.project.clone();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, before);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(s.project, after);
}

#[test]
fn retimed_pair_source_edits_keep_exact_registration_and_one_undo_redo() {
    use filmcraft_time::FrameRate;
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::new(30000, 1001), 30), (FrameRate::new(60000, 1001), 60)] {
        for speed in [0.5, 2.0] {
            for sound in [false, true] {
                for family in ["head", "slip", "tail"] {
                    for frames in [-1, 1] {
                        let (mut s, seq, video, audio) = delete_fixture(rate, nominal);
                        let selected = if sound { audio[4] } else { video[4] };
                        let mut p = (*s.project).clone();
                        {
                            let c = p.sequence_mut(seq).unwrap().find_item_mut(selected).unwrap().1;
                            c.speed = speed;
                            c.source_in = rate.tick_of(2 * nominal);
                        }
                        // Leave real record room for a negative regular head
                        // trim; extending into the previous clip clamps to zero.
                        for id in [video[4], audio[4]] {
                            p.sequence_mut(seq).unwrap().find_item_mut(id).unwrap().1.start += rate.tick_of(2 * nominal);
                        }
                        s.project = Arc::new(p);
                        s.state.linked_selection = false;
                        let before = s.project.clone();
                        let old = s.active_sequence().unwrap().find_item(selected).unwrap().1.clone();
                        s.execute(
                            if family == "slip" { "timeline.slip" } else { "timeline.trim" },
                            if family == "slip" {
                                json!({"clip":selected.0,"deltaFrames":frames})
                            } else {
                                json!({"clip":selected.0,"edge":if family=="head"{"in"}else{"out"},"mode":"regular","deltaFrames":frames,"linked":false})
                            },
                        )
                        .unwrap();
                        let after = s.project.clone();
                        let q = after.sequence(seq).unwrap();
                        let c = q.find_item(selected).unwrap().1;
                        let programme = rate.tick_of(frames);
                        let expected_source = if family == "slip" { programme } else { Tick((programme.0 as f64 * speed).round() as i64) };
                        assert_eq!(c.source_in, old.source_in + if family == "tail" { Tick::ZERO } else { expected_source });
                        let links = ComponentLinks::read(&after, seq).unwrap().unwrap();
                        let g = links.groups.iter().find(|g| g.members.contains(&audio[4].0.to_string())).unwrap();
                        let expected = if !sound && family != "tail" {
                            let d = if family == "slip" { programme.0 as f64 / speed } else { programme.0 as f64 };
                            let us = (d / 254016.0).round() as i64;
                            (-us * 254016).to_string()
                        } else {
                            "0".into()
                        };
                        assert_eq!(g.sync_offsets[&audio[4].0.to_string()], expected);
                        let v = q.find_item(video[4]).unwrap().1;
                        let a = q.find_item(audio[4]).unwrap().1;
                        let baseline: i64 = g.offsets[&audio[4].0.to_string()].parse().unwrap();
                        let sync: i64 = g.sync_offsets[&audio[4].0.to_string()].parse().unwrap();
                        assert_eq!(i128::from(a.start.0), i128::from(v.start.0) + i128::from(baseline) + i128::from(sync));
                        s.undo().unwrap();
                        assert_eq!(s.project, before);
                        s.redo().unwrap();
                        assert_eq!(s.project, after);
                    }
                }
            }
        }
    }
}

#[test]
fn ambiguous_pairs_translate_without_registration_and_keep_marks_through_undo_redo_and_reopen() {
    use filmcraft_time::FrameRate;
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::new(30000, 1001), 30), (FrameRate::new(60000, 1001), 60)] {
        let (mut s, seq, a, _) = stale_saved_sync_fixture(rate, nominal);
        let links = ComponentLinks::read(&s.project, seq).unwrap().unwrap();
        let member = links.groups.iter().find(|g| g.members.contains(&a.0.to_string())).unwrap();
        let v = member.members.iter().map(|v| ClipId(v.parse().unwrap())).find(|id| *id != a).unwrap();
        let before = s.project.clone();
        let depth = s.history.undo.len();
        s.edit("Carry saved pair", |p, _| {
            for id in [v, a] {
                p.sequence_mut(seq).unwrap().find_item_mut(id).unwrap().1.start += rate.tick_of(5);
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(ComponentLinks::read(&s.project, seq).unwrap().unwrap(), links);
        for id in [v, a] {
            let mut expected = before.sequence(seq).unwrap().find_item(id).unwrap().1.clone();
            expected.start += rate.tick_of(5);
            assert_eq!(*s.project.sequence(seq).unwrap().find_item(id).unwrap().1, expected);
        }
        assert_eq!(s.history.undo.len(), depth + 1);
        let after = s.project.clone();
        assert!(!crate::poema_component_links::saved_position_conflicts(&after).unwrap().is_empty());
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, before);
        s.execute("edit.redo", json!({})).unwrap();
        assert_eq!(s.project, after);
        let bytes = filmcraft_format::try_encode_with_history(&s.project, None, Some(&s.sequence_history), false).unwrap();
        let loaded = filmcraft_format::decode(&bytes).unwrap();
        assert_eq!(loaded.project, *after);
        assert_eq!(loaded.history, *s.sequence_history);
        assert!(!crate::poema_component_links::saved_position_conflicts(&loaded.project).unwrap().is_empty());
        // Link ON still refuses an edit that changes only one source relationship.
        s.execute("sequence.linkedSelection", json!({"on":true})).unwrap();
        let frozen = s.project.clone();
        let depth = s.history.undo.len();
        let err = s
            .edit("Synthetic one-sided source edit with link ON", |p, _| {
                p.sequence_mut(seq).unwrap().find_item_mut(v).unwrap().1.source_in += rate.tick_of(1);
                Ok(())
            })
            .unwrap_err();
        assert!(err.to_string().contains("Register this linked pair"));
        assert_eq!(s.project, frozen);
        assert_eq!(s.history.undo.len(), depth);
        s.execute("poema.linkComponents", json!({"clips":[v.0,a.0],"id":member.id,"syncOffsets":{a.0.to_string():"0"},"provenance":member.provenance}))
            .unwrap();
        assert!(crate::poema_component_links::saved_position_conflicts(&s.project).unwrap().is_empty());
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, frozen);
    }
}

#[test]
fn an_unresolved_mark_survives_a_zero_clamp_that_hides_the_geometric_mismatch() {
    let rate = filmcraft_time::FrameRate::FPS_24;
    let (mut s, seq, a, _) = stale_saved_sync_fixture(rate, 24);
    let mut p = (*s.project).clone();
    let mut links = ComponentLinks::read(&p, seq).unwrap().unwrap();
    let g = links.groups.iter_mut().find(|g| g.members.contains(&a.0.to_string())).unwrap();
    let group = g.native.clone();
    let v = g.members.iter().map(|id| ClipId(id.parse().unwrap())).find(|id| *id != a).unwrap();
    g.offsets.insert(a.0.to_string(), (-rate.tick_of(11 * 24).0).to_string());
    g.sync_offsets.insert(a.0.to_string(), "0".into());
    p.item_mut(seq).unwrap().metadata.insert(COMPONENT_LINKS_KEY.into(), serde_json::to_string(&links).unwrap());
    p.sequence_mut(seq).unwrap().find_item_mut(v).unwrap().1.start = rate.tick_of(10 * 24);
    p.sequence_mut(seq).unwrap().find_item_mut(a).unwrap().1.start = rate.tick_of(24);
    s.project = Arc::new(p);
    assert!(!crate::poema_component_links::saved_position_conflicts(&s.project).unwrap().is_empty());
    s.edit("Move pair to zero", |p, _| {
        for id in [v, a] {
            p.sequence_mut(seq).unwrap().find_item_mut(id).unwrap().1.start -= rate.tick_of(24);
        }
        Ok(())
    })
    .unwrap();
    assert!(filmcraft_project::link_timing_marks(&s.project, seq).unwrap().contains(&group));
    assert_eq!(s.project.sequence(seq).unwrap().find_item(a).unwrap().1.start, Tick::ZERO);
    assert!(!crate::poema_component_links::saved_position_conflicts(&s.project).unwrap().is_empty());
    let bytes = filmcraft_format::try_encode_with_history(&s.project, None, None, false).unwrap();
    let loaded = filmcraft_format::decode(&bytes).unwrap();
    assert_eq!(loaded.project, *s.project);
    assert!(!crate::poema_component_links::saved_position_conflicts(&loaded.project).unwrap().is_empty());
}

#[test]
fn an_earlier_range_carries_an_intact_ambiguous_pair_without_rebuilding_its_registration() {
    use filmcraft_time::FrameRate;
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::new(30000, 1001), 30), (FrameRate::new(60000, 1001), 60)] {
        let (mut s, seq, a, _) = stale_saved_sync_fixture(rate, nominal);
        let old = ComponentLinks::read(&s.project, seq).unwrap().unwrap();
        let group = old.groups.iter().find(|g| g.members.contains(&a.0.to_string())).unwrap();
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let delta = rate.tick_of(5);
        s.execute("poema.exciseRange", json!({"start":"0","end":delta.0.to_string(),"ripple":true})).unwrap();
        let after = s.project.clone();
        assert_eq!(ComponentLinks::read(&after, seq).unwrap().unwrap().groups.iter().find(|g| g.native == group.native), Some(group));
        for member in &group.members {
            let id = ClipId(member.parse().unwrap());
            let mut expected = before.sequence(seq).unwrap().find_item(id).unwrap().1.clone();
            expected.start -= delta;
            assert_eq!(*after.sequence(seq).unwrap().find_item(id).unwrap().1, expected);
        }
        assert!(!crate::poema_component_links::saved_position_conflicts(&after).unwrap().is_empty());
        assert_eq!(s.history.undo.len(), depth + 1);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, before);
        s.execute("edit.redo", json!({})).unwrap();
        assert_eq!(s.project, after);
    }
}

#[test]
fn unlinking_one_sound_of_an_ambiguous_group_keeps_survivors_registered_and_flagged() {
    use filmcraft_time::FrameRate;
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::new(30000, 1001), 30), (FrameRate::new(60000, 1001), 60)] {
        let (mut s, seq, a, _) = stale_saved_sync_fixture(rate, nominal);
        let mut p = (*s.project).clone();
        let mut links = ComponentLinks::read(&p, seq).unwrap().unwrap();
        let group = links.groups.iter_mut().find(|g| g.members.contains(&a.0.to_string())).unwrap();
        let original_group = group.clone();
        let q = p.sequence(seq).unwrap();
        let extra = q.audio_tracks[1].items[0].clone();
        let picture = group
            .members
            .iter()
            .filter_map(|id| q.find_item(ClipId(id.parse().unwrap())))
            .find(|(t, _)| q.track(*t).unwrap().kind == filmcraft_project::TrackKind::Video)
            .unwrap()
            .1;
        group.members.push(extra.id.0.to_string());
        group.offsets.insert(extra.id.0.to_string(), (extra.start - picture.start).0.to_string());
        group.sync_offsets.insert(extra.id.0.to_string(), "0".into());
        p.sequence_mut(seq).unwrap().find_item_mut(extra.id).unwrap().1.link = Some(group.native.parse().unwrap());
        p.item_mut(seq).unwrap().metadata.insert(COMPONENT_LINKS_KEY.into(), serde_json::to_string(&links).unwrap());
        crate::poema_component_links::store_marks(&mut p, seq, &std::collections::BTreeSet::from([original_group.native.clone()])).unwrap();
        ComponentLinks::read(&p, seq).unwrap().unwrap().check(p.sequence(seq).unwrap()).unwrap();
        s.project = Arc::new(p);
        let before = s.project.clone();
        let depth = s.history.undo.len();
        s.execute("poema.unlinkComponents", json!({"clips":[extra.id.0]})).unwrap();
        let after = s.project.clone();
        assert_eq!(ComponentLinks::read(&after, seq).unwrap().unwrap().groups.iter().find(|g| g.native == original_group.native), Some(&original_group));
        assert_eq!(after.sequence(seq).unwrap().find_item(extra.id).unwrap().1.link, None);
        assert!(!crate::poema_component_links::saved_position_conflicts(&after).unwrap().is_empty());
        assert_eq!(s.history.undo.len(), depth + 1);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, before);
        s.execute("edit.redo", json!({})).unwrap();
        assert_eq!(s.project, after);
    }
}

#[test]
fn ambiguous_link_off_whole_member_delete_is_not_a_guessed_registration() {
    use filmcraft_time::FrameRate;
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::new(30000, 1001), 30), (FrameRate::new(60000, 1001), 60)] {
        for sound in [false, true] {
            for door in ["edit.clear", "timeline.delete"] {
                for explicit in [false, true] {
                    let (mut s, seq, audio, _) = stale_saved_sync_fixture(rate, nominal);
                    let prior = ComponentLinks::read(&s.project, seq).unwrap().unwrap();
                    let group = prior.groups.iter().find(|g| g.members.contains(&audio.0.to_string())).unwrap();
                    let picture = group.members.iter().map(|m| ClipId(m.parse().unwrap())).find(|id| *id != audio).unwrap();
                    let selected = if sound { audio } else { picture };
                    let kept = if sound { picture } else { audio };
                    s.state.linked_selection = explicit;
                    let before = s.project.clone();
                    let depth = s.history.undo.len();
                    let mut params = json!({"clip":selected.0});
                    if explicit {
                        params["linked"] = json!(false);
                    }
                    s.execute(door, params).unwrap();
                    let after = s.project.clone();
                    assert!(after.sequence(seq).unwrap().find_item(selected).is_none());
                    let mut expected = before.sequence(seq).unwrap().find_item(kept).unwrap().1.clone();
                    expected.link = None;
                    assert_eq!(after.sequence(seq).unwrap().find_item(kept).unwrap().1, &expected);
                    let mut expected_links = prior.clone();
                    expected_links.groups.retain(|g| g.id != group.id);
                    assert_eq!(ComponentLinks::read(&after, seq).unwrap().unwrap(), expected_links);
                    assert_eq!(s.history.undo.len(), depth + 1);
                    s.undo().unwrap();
                    assert_eq!(s.project, before);
                    assert!(!crate::poema_component_links::saved_position_conflicts(&s.project).unwrap().is_empty());
                    s.redo().unwrap();
                    assert_eq!(s.project, after);
                    let bytes = filmcraft_format::try_encode_with_history(&after, None, Some(&s.sequence_history), false).unwrap();
                    assert_eq!(filmcraft_format::decode(&bytes).unwrap().project, *after);
                }
            }
        }
    }
}

#[test]
fn an_explicit_link_off_clear_does_not_change_unmanaged_selection_behavior() {
    let (mut s, _, _, _) = fixture();
    let sequence = s.state.active_sequence.unwrap();
    let q = s.project.sequence(sequence).unwrap();
    let picture = q.video_tracks[0].items[0].id;
    let audio = q.audio_tracks[0].items[0].id;
    let mut p = (*s.project).clone();
    for id in [picture, audio] {
        p.sequence_mut(sequence).unwrap().find_item_mut(id).unwrap().1.link = Some(922);
    }
    s.project = Arc::new(p);
    assert!(!s.project.item(sequence).unwrap().metadata.contains_key(COMPONENT_LINKS_KEY));
    s.state.linked_selection = true;
    s.execute("edit.clear", json!({"clip":picture.0,"linked":false})).unwrap();
    assert!(s.project.sequence(sequence).unwrap().find_item(picture).is_none());
    assert!(s.project.sequence(sequence).unwrap().find_item(audio).is_none());
}

#[test]
fn deleting_one_ambiguous_sound_keeps_every_surviving_registration_and_flag() {
    use filmcraft_time::FrameRate;
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::new(30000, 1001), 30), (FrameRate::new(60000, 1001), 60)] {
        for remove_extra in [false, true] {
            let (mut s, seq, audio, _) = stale_saved_sync_fixture(rate, nominal);
            let mut p = (*s.project).clone();
            let mut links = ComponentLinks::read(&p, seq).unwrap().unwrap();
            let group = links.groups.iter_mut().find(|g| g.members.contains(&audio.0.to_string())).unwrap();
            let q = p.sequence(seq).unwrap();
            let extra = q.audio_tracks[1].items[0].clone();
            let picture = group.members.iter().map(|id| ClipId(id.parse().unwrap())).find(|id| *id != audio).unwrap();
            let picture_start = q.find_item(picture).unwrap().1.start;
            group.members.push(extra.id.0.to_string());
            group.offsets.insert(extra.id.0.to_string(), (extra.start - picture_start).0.to_string());
            group.sync_offsets.insert(extra.id.0.to_string(), "0".into());
            let original = group.clone();
            p.sequence_mut(seq).unwrap().find_item_mut(extra.id).unwrap().1.link = Some(group.native.parse().unwrap());
            p.item_mut(seq).unwrap().metadata.insert(COMPONENT_LINKS_KEY.into(), serde_json::to_string(&links).unwrap());
            crate::poema_component_links::store_marks(&mut p, seq, &std::collections::BTreeSet::from([original.native.clone()])).unwrap();
            s.project = Arc::new(p);
            let before = s.project.clone();
            let selected = if remove_extra { extra.id } else { audio };
            s.execute("edit.clear", json!({"clip":selected.0,"linked":false})).unwrap();
            let after = s.project.clone();
            let mut expected = original.clone();
            expected.members.retain(|id| id != &selected.0.to_string());
            expected.offsets.remove(&selected.0.to_string());
            expected.sync_offsets.remove(&selected.0.to_string());
            assert_eq!(ComponentLinks::read(&after, seq).unwrap().unwrap().groups.iter().find(|g| g.native == original.native), Some(&expected));
            assert_eq!(
                after.item(seq).unwrap().metadata.get(filmcraft_project::LINK_TIMING_AMBIGUITY_KEY),
                before.item(seq).unwrap().metadata.get(filmcraft_project::LINK_TIMING_AMBIGUITY_KEY)
            );
            assert!(!crate::poema_component_links::saved_position_conflicts(&after).unwrap().is_empty());
            s.undo().unwrap();
            assert_eq!(s.project, before);
            s.redo().unwrap();
            assert_eq!(s.project, after);
            let bytes = filmcraft_format::try_encode_with_history(&after, None, Some(&s.sequence_history), false).unwrap();
            assert_eq!(filmcraft_format::decode(&bytes).unwrap().project, *after);
        }
    }
}
