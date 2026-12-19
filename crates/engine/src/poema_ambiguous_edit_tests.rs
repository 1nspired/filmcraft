//! Original synthetic ambiguity controls by @1nspired. No recording or client
//! file: host proofs additionally open files written by the frozen old reader.
use crate::{Session, poema_component_links_tests::stale_saved_sync_fixture};
use filmcraft_project::{ClipId, ComponentLinks, ItemId};
use filmcraft_time::FrameRate;
use serde_json::json;

fn subject(rate: FrameRate, nominal: i64) -> (Session, ItemId, ClipId, ClipId) {
    let (s, seq, audio, _) = stale_saved_sync_fixture(rate, nominal);
    let links = ComponentLinks::read(&s.project, seq).unwrap().unwrap();
    let g = links.groups.iter().find(|g| g.members.contains(&audio.0.to_string())).unwrap();
    let picture = g.members.iter().map(|v| ClipId(v.parse().unwrap())).find(|id| *id != audio).unwrap();
    (s, seq, picture, audio)
}

#[test]
fn unresolved_groups_refuse_rebuilds_but_allow_complete_unlinked_member_deletion() {
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::FPS_29_97, 30), (FrameRate::FPS_59_94, 60)] {
        for family in ["excise", "lift-range", "blade", "blade-no-identity", "lift", "remove", "replace", "registration"] {
            let (mut s, seq, video, audio) = subject(rate, nominal);
            if family == "blade-no-identity" {
                std::sync::Arc::make_mut(&mut s.project).sequence_mut(seq).unwrap().find_item_mut(video).unwrap().1.identity = None;
            }
            if matches!(family, "lift" | "remove") {
                s.state.linked_selection = false;
            }
            if family == "remove" {
                std::sync::Arc::make_mut(&mut s.project).sequence_mut(seq).unwrap().audio_tracks.iter_mut().for_each(|t| t.sync_lock = false);
            }
            let before = s.project.clone();
            let depth = s.history.undo.len();
            let at = before.sequence(seq).unwrap().find_item(video).unwrap().1.start;
            let result = match family {
                "excise" | "lift-range" => s.execute(
                    "poema.exciseRange",
                    json!({"start":(at+rate.tick_of(2)).0.to_string(),"end":(at+rate.tick_of(4)).0.to_string(),"ripple":family=="excise"}),
                ),
                "blade" | "blade-no-identity" => s.execute("timeline.razor", json!({"clip":video.0,"time":(at+rate.tick_of(2)).0})),
                "lift" => s.execute("edit.clear", json!({"clip":video.0})),
                "remove" => s.execute("timeline.delete", json!({"clips":[video.0],"ripple":true})),
                _ => s.edit("Unregistered rewrite", |p, _| {
                    if family == "replace" {
                        p.sequence_mut(seq).unwrap().find_item_mut(video).unwrap().1.item = ItemId(u64::MAX);
                    } else {
                        let mut links = ComponentLinks::read(p, seq).unwrap().unwrap();
                        let group = links.groups.iter_mut().find(|g| g.members.contains(&video.0.to_string())).unwrap();
                        group.id.push_str("_rebuilt");
                        p.item_mut(seq).unwrap().metadata.insert(filmcraft_project::COMPONENT_LINKS_KEY.into(), serde_json::to_string(&links).unwrap());
                    }
                    Ok(serde_json::Value::Null)
                }),
            };
            if matches!(family, "lift" | "remove") {
                // Joe's later delete ruling admits a COMPLETE member with
                // links OFF; this is not the source-fragment rebuild above.
                result.unwrap();
                let after = s.project.clone();
                assert!(after.sequence(seq).unwrap().find_item(video).is_none());
                let mut expected = before.sequence(seq).unwrap().find_item(audio).unwrap().1.clone();
                expected.link = None;
                assert_eq!(after.sequence(seq).unwrap().find_item(audio).unwrap().1, &expected);
                let mut links = ComponentLinks::read(&before, seq).unwrap().unwrap();
                links.groups.retain(|g| !g.members.contains(&video.0.to_string()));
                assert_eq!(ComponentLinks::read(&after, seq).unwrap().unwrap(), links);
                assert_eq!(s.history.undo.len(), depth + 1);
                s.undo().unwrap();
                assert_eq!(s.project, before);
                assert!(!crate::poema_component_links::saved_position_conflicts(&s.project).unwrap().is_empty());
                s.redo().unwrap();
                assert_eq!(s.project, after);
                let bytes = filmcraft_format::try_encode_with_history(&after, None, Some(&s.sequence_history), false).unwrap();
                assert_eq!(filmcraft_format::decode(&bytes).unwrap().project, *after);
                continue;
            }
            let error = result.unwrap_err().to_string();
            assert!(error.contains("Register this linked pair's sync or unlink it"), "{rate:?} {family}: {error}");
            assert_eq!(s.project, before, "{family}: complete graph unchanged");
            assert_eq!(s.history.undo.len(), depth);
            assert!(!crate::poema_component_links::saved_position_conflicts(&s.project).unwrap().is_empty());
        }
    }
}

#[test]
fn unresolved_tail_and_coupled_head_or_slip_keep_registration_and_roundtrip_exactly() {
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::FPS_29_97, 30), (FrameRate::FPS_59_94, 60)] {
        for family in ["picture-tail", "sound-tail", "head", "ripple-head", "slip"] {
            let (mut s, seq, video, audio) = subject(rate, nominal);
            s.state.linked_selection = family != "picture-tail" && family != "sound-tail";
            let before = s.project.clone();
            let links = ComponentLinks::read(&before, seq).unwrap().unwrap();
            let depth = s.history.undo.len();
            let selected = if family == "sound-tail" { audio } else { video };
            let tail = family.ends_with("tail");
            s.execute(if family == "slip" { "timeline.slip" } else { "timeline.trim" }, if family == "slip" {
                json!({"clip":selected.0,"deltaFrames":1})
            } else {
                json!({"clip":selected.0,"edge":if tail{"out"}else{"in"},"mode":if family=="ripple-head"{"ripple"}else{"regular"},"deltaFrames":if tail{-1}else{1},"linked":!tail})
            }).unwrap();
            let after = s.project.clone();
            assert_eq!(ComponentLinks::read(&after, seq).unwrap().unwrap(), links);
            for id in [video, audio] {
                let old = before.sequence(seq).unwrap().find_item(id).unwrap().1;
                let new = after.sequence(seq).unwrap().find_item(id).unwrap().1;
                assert_eq!(new.source_in, old.source_in + if tail { filmcraft_time::Tick::ZERO } else { rate.tick_of(1) });
                assert_eq!(new.duration, old.duration + if family == "slip" || tail && id != selected { filmcraft_time::Tick::ZERO } else { -rate.tick_of(1) });
            }
            assert!(!crate::poema_component_links::saved_position_conflicts(&after).unwrap().is_empty());
            assert_eq!(s.history.undo.len(), depth + 1);
            s.undo().unwrap();
            assert_eq!(s.project, before);
            s.redo().unwrap();
            assert_eq!(s.project, after);
            let bytes = filmcraft_format::try_encode_with_history(&after, None, Some(&s.sequence_history), false).unwrap();
            let reopened = filmcraft_format::decode(&bytes).unwrap();
            assert_eq!(reopened.project, *after);
            assert!(!crate::poema_component_links::saved_position_conflicts(&reopened.project).unwrap().is_empty());
        }
    }
}

#[test]
fn link_off_keeps_ambiguous_registration_while_one_member_changes_source() {
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::FPS_29_97, 30), (FrameRate::FPS_59_94, 60)] {
        for sound in [false, true] {
            for slip in [false, true] {
                let (mut s, seq, video, audio) = subject(rate, nominal);
                let selected = if sound { audio } else { video };
                s.execute("sequence.linkedSelection", json!({"on":false})).unwrap();
                let before = s.project.clone();
                let registration = ComponentLinks::read(&before, seq).unwrap();
                let depth = s.history.undo.len();
                s.execute(
                    if slip { "timeline.slip" } else { "timeline.trim" },
                    if slip {
                        json!({"clip":selected.0,"deltaFrames":1})
                    } else {
                        json!({"clip":selected.0,"edge":"in","mode":"regular","deltaFrames":1,"linked":false})
                    },
                )
                .unwrap();
                let after = s.project.clone();
                assert_eq!(ComponentLinks::read(&after, seq).unwrap(), registration);
                assert_eq!(
                    after.sequence(seq).unwrap().find_item(selected).unwrap().1.source_in,
                    before.sequence(seq).unwrap().find_item(selected).unwrap().1.source_in + rate.tick_of(1)
                );
                assert!(!crate::poema_component_links::saved_position_conflicts(&after).unwrap().is_empty());
                assert_eq!(s.history.undo.len(), depth + 1);
                s.undo().unwrap();
                assert_eq!(s.project, before);
                s.redo().unwrap();
                assert_eq!(s.project, after);
                let bytes = filmcraft_format::try_encode_with_history(&after, None, Some(&s.sequence_history), false).unwrap();
                assert_eq!(filmcraft_format::decode(&bytes).unwrap().project, *after);
            }
        }
    }
}

#[test]
fn complete_ambiguous_pair_deletion_keeps_its_registration_in_undo() {
    for (rate, nominal) in [(FrameRate::FPS_24, 24), (FrameRate::new(24000, 1001), 24), (FrameRate::FPS_29_97, 30), (FrameRate::FPS_59_94, 60)] {
        for range in [false, true] {
            let (mut s, seq, video, audio) = subject(rate, nominal);
            // Model the old sound HEAD trim: retain its tail inside programme.
            let q = std::sync::Arc::make_mut(&mut s.project).sequence_mut(seq).unwrap();
            let picture_end = q.find_item(video).unwrap().1.end();
            let sound = q.find_item_mut(audio).unwrap().1;
            let cut = sound.end() - picture_end;
            sound.duration -= cut;
            sound.source_in += cut;
            let before = s.project.clone();
            let depth = s.history.undo.len();
            let q = before.sequence(seq).unwrap();
            let a = q.find_item(video).unwrap().1;
            let b = q.find_item(audio).unwrap().1;
            if range {
                s.execute("poema.exciseRange", json!({"start":a.start.min(b.start).0.to_string(),"end":a.end().max(b.end()).0.to_string(),"ripple":true}))
                    .unwrap();
            } else {
                s.execute("edit.clear", json!({"clips":[video.0,audio.0]})).unwrap();
            }
            let after = s.project.clone();
            assert!(after.sequence(seq).unwrap().find_item(video).is_none());
            assert!(after.sequence(seq).unwrap().find_item(audio).is_none());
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
