//! Synthetic clips and literal guest cues authored by @1nspired.
use crate::Session;
use filmcraft_project::{CaptionTrack, ClipId, ClipIdentity, ItemId, ProgramExtentPolicy, SequenceSettings, TrackId, TrackKind};
use filmcraft_time::{FrameRate, Tick, TimeRange};
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
enum Family {
    TrimOut,
    TrimIn,
    Range,
    Remove,
    Move,
    Insert,
    Lift,
    Blade,
    Disable,
    Enable,
}
struct Fixture {
    session: Session,
    sequence: ItemId,
    source: ItemId,
    guest: TrackId,
    clips: Vec<ClipId>,
    rate: FrameRate,
    nominal: i64,
}
impl Fixture {
    fn at(&self, seconds: f64) -> Tick {
        self.rate.tick_of((seconds * self.nominal as f64).round() as i64)
    }
    fn track(&self) -> &CaptionTrack {
        self.session.project.sequence(self.sequence).unwrap().caption_track(self.guest).unwrap()
    }
}
fn fixture(rate: FrameRate, nominal: i64, family: Family) -> Fixture {
    let mut session = Session::default();
    let (mut project, _) = crate::demo::demo_project(&session.media);
    let source = project.items.values().find(|item| item.name == "Bars and Tone").unwrap().id;
    let sequence =
        project.new_sequence("Caption carriage fixture", SequenceSettings { frame_rate: rate, width: 96, height: 64, ..Default::default() }, 1, 1, None);
    project.sequence_mut(sequence).unwrap().program_extent = Some(ProgramExtentPolicy::Poema);
    let mut clips = vec![];
    let mut cursor = Tick::ZERO;
    for i in 0..5 {
        // The reorder twin has an earlier shortened opening shot. This gives
        // the reported 20 / 25.5 / 5.5 s example without inventing a new cut.
        let seconds = if matches!(family, Family::Move) && i == 0 { 3 } else { 6 };
        let duration = rate.tick_of(seconds * nominal);
        let mut item = project.make_track_item(source, TrackKind::Video, cursor, TimeRange::new(Tick::ZERO, duration), rate).unwrap();
        item.identity = Some(Box::new(ClipIdentity {
            id: format!("own-caption-{}", item.id.0),
            parent: None,
            protection: None,
            annotations: Default::default(),
            handoff_spans: vec![],
            handoff_offset: Tick::ZERO,
        }));
        if matches!(family, Family::Enable) && i == 0 {
            item.enabled = false;
        }
        clips.push(item.id);
        project.sequence_mut(sequence).unwrap().video_tracks[0].items.push(item);
        cursor += duration;
    }
    session.project = Arc::new(project);
    session.state.active_sequence = Some(sequence);
    session.state.open_sequences = vec![sequence];
    let owned = session.execute("captions.newTrack", json!({"name":"Poema cues"})).unwrap()["track"].as_u64().unwrap();
    session.execute("poema.importCaptions", json!({"tracks":[{"track":owned,"cues":[]}]})).unwrap();
    let guest = TrackId(session.execute("captions.newTrack", json!({"name":"Guest translation","language":"fr"})).unwrap()["track"].as_u64().unwrap());
    session.execute("captions.setStyle", json!({"track":guest.0,"size":55,"color":"#ffcc00","anchor":"top"})).unwrap();
    for (i, seconds) in [14.0, 19.5, 26.5].into_iter().enumerate() {
        session
            .execute(
                "captions.add",
                json!({"track":guest.0,"time":rate.tick_of((seconds*nominal as f64) as i64).0,"durationSeconds":0.25,"text":format!("Guest's own words {i}")}),
            )
            .unwrap();
    }
    Fixture { session, sequence, source, guest, clips, rate, nominal }
}
fn native_request(f: &Fixture, family: Family) -> (&'static str, Value) {
    let track = f.session.project.sequence(f.sequence).unwrap().video_tracks[0].id;
    match family {
        Family::TrimOut => ("poema.trimProgramme", json!({"clip":f.clips[0].0,"sourceIn":"0","sourceOut":f.at(5.0).0.to_string()})),
        Family::TrimIn => ("poema.trimProgramme", json!({"clip":f.clips[0].0,"sourceIn":f.at(0.5).0.to_string(),"sourceOut":f.at(6.0).0.to_string()})),
        Family::Range | Family::Lift => {
            ("poema.exciseRange", json!({"start":f.at(1.0).0.to_string(),"end":f.at(2.0).0.to_string(),"ripple":matches!(family,Family::Range)}))
        }
        Family::Remove => ("poema.removePicture", json!({"clip":f.clips[0].0})),
        Family::Move => {
            let mut at = Tick::ZERO;
            let q = f.session.project.sequence(f.sequence).unwrap();
            let moves: Vec<_> = [4, 0, 1, 2, 3]
                .into_iter()
                .map(|i| {
                    let row = json!({"clip":f.clips[i].0,"track":track.0,"time":at.0});
                    at += q.find_item(f.clips[i]).unwrap().1.duration;
                    row
                })
                .collect();
            ("timeline.move", json!({"moves":moves,"linked":false,"insert":false,"copy":false}))
        }
        Family::Insert => (
            "poema.insertComponents",
            json!({"item":f.source.0,"video":true,"audio":false,"videoTrack":track.0,"position":1,"sourceIn":"0","sourceOut":f.at(1.0).0.to_string(),"durationFrames":f.nominal}),
        ),
        Family::Blade => ("timeline.razor", json!({"clip":f.clips[0].0,"time":f.at(3.0).0})),
        Family::Disable | Family::Enable => ("poema.configureClip", json!({"clip":f.clips[0].0,"enabled":matches!(family,Family::Enable)})),
    }
}
fn ordinary(f: &mut Fixture, family: Family) {
    let q = f.session.project.sequence(f.sequence).unwrap();
    let track = q.video_tracks[0].id;
    match family {
        Family::TrimOut | Family::TrimIn => {
            f.session.execute("timeline.trim",json!({"clip":f.clips[0].0,"edge":if matches!(family,Family::TrimOut){"out"}else{"in"},"mode":"ripple","deltaFrames":if matches!(family,Family::TrimOut){-f.nominal}else{f.nominal/2},"linked":false})).unwrap();
        }
        Family::Range | Family::Lift => {
            let range = TimeRange::new(f.at(1.0), f.at(1.0));
            f.session
                .edit_sequence("Ordinary range edit", |q, ctx, _| {
                    if matches!(family, Family::Range) {
                        filmcraft_edit::extract(q, &[track], range, ctx);
                    } else {
                        filmcraft_edit::lift(q, &[track], range, ctx);
                    }
                    Ok(())
                })
                .unwrap();
        }
        Family::Remove => {
            f.session.execute("edit.rippleDelete", json!({"clips":[f.clips[0].0],"linked":false})).unwrap();
        }
        Family::Move => {
            f.session
                .execute("timeline.move", json!({"moves":[{"clip":f.clips[4].0,"track":track.0,"time":0}],"linked":false,"insert":true,"copy":false}))
                .unwrap();
        }
        Family::Insert => {
            f.session
                .execute(
                    "timeline.place",
                    json!({"item":f.source.0,"track":track.0,"time":f.at(6.0).0,"sourceIn":0,"duration":f.at(1.0).0,"video":true,"audio":false,"insert":true}),
                )
                .unwrap();
        }
        Family::Blade => {
            f.session.execute("sequence.addEdit", json!({"time":f.at(3.0).0})).unwrap();
        }
        Family::Disable | Family::Enable => {
            f.session.state.selection = vec![f.clips[0]];
            f.session.execute("clip.enable", json!({"clips":[f.clips[0].0]})).unwrap();
        }
    }
}
fn check(family: Family, num: u32, den: u32, nominal: i64, agent: bool) {
    let rate = FrameRate::new(i64::from(num), i64::from(den));
    let mut f = fixture(rate, nominal, family);
    let mut reference = Fixture { session: Session::default(), sequence: f.sequence, source: f.source, guest: f.guest, clips: f.clips.clone(), rate, nominal };
    reference.session.project = f.session.project.clone();
    reference.session.media = f.session.media.clone();
    reference.session.state = f.session.state.clone();
    let before = f.session.project.clone();
    let cues = f.track().clone();
    let depth = f.session.history.undo.len();
    ordinary(&mut reference, family);
    let (command, params) = native_request(&f, family);
    if agent {
        let basis = f.session.execute("agent.snapshot", json!({})).unwrap();
        f.session.execute("agent.apply", json!({"token":basis["token"],"operations":[{"command":command,"params":params}]})).unwrap();
    } else {
        f.session.execute(command, params).unwrap();
    }
    assert_eq!(f.track(), reference.track(), "{family:?} {num}/{den} agent={agent}");
    let delta: f64 = match family {
        Family::TrimOut | Family::Range => -1.0,
        Family::TrimIn => -0.5,
        Family::Remove => -6.0,
        Family::Insert => 1.0,
        _ => 0.0,
    };
    let starts = if matches!(family, Family::Move) {
        vec![f.at(20.0), f.at(25.5), f.at(5.5)]
    } else {
        cues.captions.iter().map(|c| c.start + if delta < 0.0 { -f.at(-delta) } else { f.at(delta) }).collect()
    };
    for (i, old) in cues.captions.iter().enumerate() {
        let mut expected = old.clone();
        expected.start = starts[i];
        assert_eq!(*f.track().captions.iter().find(|c| c.id == old.id).unwrap(), expected);
    }
    assert_eq!(f.session.history.undo.len(), depth + 1);
    let after = f.session.project.clone();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("guest.fcproj");
    f.session.execute("file.saveCopy", json!({"path":path})).unwrap();
    let mut reopened = Session::default();
    reopened.execute("file.open", json!({"path":path})).unwrap();
    // Automatic framing uses NaN sentinels, so Project's floating-point
    // PartialEq is not reflexive. Compare every persisted field exactly, and
    // compare the literal guest track directly as well.
    assert_eq!(serde_json::to_vec(&*reopened.project).unwrap(), serde_json::to_vec(&*after).unwrap());
    assert_eq!(reopened.project.sequence(f.sequence).unwrap().caption_track(f.guest).unwrap(), f.track());
    f.session.execute("edit.undo", json!({})).unwrap();
    assert_eq!(serde_json::to_vec(&*f.session.project).unwrap(), serde_json::to_vec(&*before).unwrap());
    f.session.execute("edit.redo", json!({})).unwrap();
    assert_eq!(serde_json::to_vec(&*f.session.project).unwrap(), serde_json::to_vec(&*after).unwrap());
    println!(
        "FILMCRAFT CAPTION CARRIAGE native={} family={family:?} rate={num}/{den} agent={agent} ordinaryTwin=true cueFieldsExact=true undoReopen=true",
        option_env!("FILMCRAFT_SLICE_REV").unwrap_or("unstamped")
    );
}
macro_rules! cases {
    ($family:ident,$h24:ident,$a24:ident,$h23976:ident,$a23976:ident,$h5994:ident,$a5994:ident) => {
        #[test]
        fn $h24() {
            check(Family::$family, 24, 1, 24, false);
        }
        #[test]
        fn $a24() {
            check(Family::$family, 24, 1, 24, true);
        }
        #[test]
        fn $h23976() {
            check(Family::$family, 24000, 1001, 24, false);
        }
        #[test]
        fn $a23976() {
            check(Family::$family, 24000, 1001, 24, true);
        }
        #[test]
        fn $h5994() {
            check(Family::$family, 60000, 1001, 60, false);
        }
        #[test]
        fn $a5994() {
            check(Family::$family, 60000, 1001, 60, true);
        }
    };
}
cases!(TrimOut, trim_out_h24, trim_out_a24, trim_out_h23976, trim_out_a23976, trim_out_h5994, trim_out_a5994);
cases!(TrimIn, trim_in_h24, trim_in_a24, trim_in_h23976, trim_in_a23976, trim_in_h5994, trim_in_a5994);
cases!(Range, range_h24, range_a24, range_h23976, range_a23976, range_h5994, range_a5994);
cases!(Remove, remove_h24, remove_a24, remove_h23976, remove_a23976, remove_h5994, remove_a5994);
cases!(Move, move_h24, move_a24, move_h23976, move_a23976, move_h5994, move_a5994);
cases!(Insert, insert_h24, insert_a24, insert_h23976, insert_a23976, insert_h5994, insert_a5994);
cases!(Lift, lift_h24, lift_a24, lift_h23976, lift_a23976, lift_h5994, lift_a5994);
cases!(Blade, blade_h24, blade_a24, blade_h23976, blade_a23976, blade_h5994, blade_a5994);
cases!(Disable, disable_h24, disable_a24, disable_h23976, disable_a23976, disable_h5994, disable_a5994);
cases!(Enable, enable_h24, enable_a24, enable_h23976, enable_a23976, enable_h5994, enable_a5994);

#[test]
fn foreign_caption_clock_fences_and_sync_lock_off_are_atomic_at_three_rates() {
    for (num, den, nominal) in [(24, 1, 24), (24000, 1001, 24), (60000, 1001, 60)] {
        let rate = FrameRate::new(num, den);
        for family in [Family::TrimIn, Family::TrimOut, Family::Range, Family::Remove, Family::Move, Family::Insert] {
            for agent in [false, true] {
                let mut f = fixture(rate, nominal, family);
                f.session.execute("captions.setTrack", json!({"track":f.guest.0,"locked":true})).unwrap();
                let before = f.session.project.clone();
                let depth = f.session.history.undo.len();
                let revision = f.session.revision;
                let (command, params) = native_request(&f, family);
                let error = if agent {
                    let basis = f.session.execute("agent.snapshot", json!({})).unwrap();
                    f.session.execute("agent.apply", json!({"token":basis["token"],"operations":[{"command":command,"params":params}]})).unwrap_err()
                } else {
                    f.session.execute(command, params).unwrap_err()
                };
                assert!(error.to_string().contains("Guest translation") && error.to_string().contains("locked"), "{family:?}: {error}");
                assert!(Arc::ptr_eq(&before, &f.session.project));
                assert_eq!(f.session.history.undo.len(), depth);
                assert_eq!(f.session.revision, revision);

                f.session.execute("captions.setTrack", json!({"track":f.guest.0,"locked":false,"syncLock":false})).unwrap();
                let guest = f.track().clone();
                let (command, params) = native_request(&f, family);
                if agent {
                    let basis = f.session.execute("agent.snapshot", json!({})).unwrap();
                    f.session.execute("agent.apply", json!({"token":basis["token"],"operations":[{"command":command,"params":params}]})).unwrap();
                } else {
                    f.session.execute(command, params).unwrap();
                }
                assert_eq!(*f.track(), guest, "sync-lock OFF keeps the person's independent clock: {family:?}");
            }
        }
    }
}

#[test]
fn a_guest_cue_across_a_moved_cut_refuses_by_name_without_an_undo_step() {
    for (num, den, nominal) in [(24, 1, 24), (24000, 1001, 24), (60000, 1001, 60)] {
        let mut f = fixture(FrameRate::new(num, den), nominal, Family::Move);
        let start = f.at(2.75);
        let duration = f.at(0.5);
        let cue = &mut Arc::make_mut(&mut f.session.project).sequence_mut(f.sequence).unwrap().caption_track_mut(f.guest).unwrap().captions[0];
        cue.start = start;
        cue.duration = duration;
        let before = f.session.project.clone();
        let depth = f.session.history.undo.len();
        let (command, params) = native_request(&f, Family::Move);
        let error = f.session.execute(command, params).unwrap_err();
        assert!(error.to_string().contains("Guest translation") && error.to_string().contains("across a moved cut"));
        assert!(Arc::ptr_eq(&before, &f.session.project));
        assert_eq!(f.session.history.undo.len(), depth);
    }
}

#[test]
fn range_and_generated_cue_replacement_keep_guest_captions_in_one_undo_and_reopen() {
    for (num, den, nominal) in [(24, 1, 24), (24000, 1001, 24), (60000, 1001, 60)] {
        for agent in [false, true] {
            let mut f = fixture(FrameRate::new(num, den), nominal, Family::Range);
            let owned = f.session.project.sequence(f.sequence).unwrap().caption_tracks.iter().find(|t| t.id != f.guest).unwrap().id;
            let cue = |start: Tick, end: Tick| json!({"start":start.0.to_string(),"end":end.0.to_string(),"text":"Generated source words","fields":["start","end","text","asset"],"props":{"asset":"own_source"}});
            f.session.execute("poema.replaceCaptions", json!({"tracks":[{"track":owned.0,"cues":[cue(f.at(15.0),f.at(15.25))]}]})).unwrap();
            let before = f.session.project.clone();
            let guest = f.track().clone();
            let depth = f.session.history.undo.len();
            let (command, params) = native_request(&f, Family::Range);
            let replacement = json!({"tracks":[{"track":owned.0,"cues":[cue(f.at(14.0),f.at(14.25))]}]});
            if agent {
                let basis = f.session.execute("agent.snapshot", json!({})).unwrap();
                f.session.execute("agent.apply", json!({"token":basis["token"],"operations":[{"command":command,"params":params},{"command":"poema.replaceCaptions","params":replacement}]})).unwrap();
            } else {
                f.session
                    .edit_group("Range with derived cues", |s| {
                        s.execute(command, params)?;
                        s.execute("poema.replaceCaptions", replacement)?;
                        Ok(())
                    })
                    .unwrap();
            }
            let mut expected = guest;
            for cue in &mut expected.captions {
                cue.start -= f.at(1.0);
            }
            assert_eq!(*f.track(), expected);
            let owned_cue = &f.session.project.sequence(f.sequence).unwrap().caption_track(owned).unwrap().captions[0];
            assert_eq!((owned_cue.start, owned_cue.end()), (f.at(14.0), f.at(14.25)));
            assert_eq!(owned_cue.text, "Generated source words");
            assert_eq!(f.session.history.undo.len(), depth + 1);
            let after = serde_json::to_vec(&*f.session.project).unwrap();
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("combined.fcproj");
            f.session.execute("file.saveCopy", json!({"path":path})).unwrap();
            let mut reopened = Session::default();
            reopened.execute("file.open", json!({"path":path})).unwrap();
            assert_eq!(serde_json::to_vec(&*reopened.project).unwrap(), after);
            f.session.execute("edit.undo", json!({})).unwrap();
            assert_eq!(serde_json::to_vec(&*f.session.project).unwrap(), serde_json::to_vec(&*before).unwrap());
            f.session.execute("edit.redo", json!({})).unwrap();
            assert_eq!(serde_json::to_vec(&*f.session.project).unwrap(), after);
        }
    }
}

#[test]
fn derived_caption_moves_defer_owned_sentences_but_carry_guests_during_private_geometry() {
    for (num, den, nominal) in [(24, 1, 24), (24000, 1001, 24), (60000, 1001, 60)] {
        for agent in [false, true] {
            let mut f = fixture(FrameRate::new(num, den), nominal, Family::TrimOut);
            let q = f.session.project.sequence(f.sequence).unwrap();
            let owned = q.caption_tracks.iter().find(|t| t.id != f.guest).unwrap().id;
            let track = q.video_tracks[0].id;
            let cue =
                |a: Tick, b: Tick, text: &str| json!({"start":a.0.to_string(),"end":b.0.to_string(),"text":text,"fields":["start","end","text"],"props":{}});
            f.session
                .execute("poema.replaceCaptions", json!({"tracks":[{"track":owned.0,"cues":[cue(f.at(4.75),f.at(6.25),"Owned sentence across the cut")]}]}))
                .unwrap();
            let before = f.session.project.clone();
            let guest = f.track().clone();
            let depth = f.session.history.undo.len();
            let moves: Vec<_> = f
                .clips
                .iter()
                .skip(1)
                .map(|id| json!({"clip":id.0,"track":track.0,"time":before.sequence(f.sequence).unwrap().find_item(*id).unwrap().1.start.0-f.at(1.0).0}))
                .collect();
            let operations = vec![
                json!({"command":"timeline.trim","params":{"clip":f.clips[0].0,"edge":"out","mode":"regular","delta":-f.at(1.0).0}}),
                json!({"command":"poema.moveProgramme","params":{"moves":moves,"linked":false,"insert":false,"copy":false}}),
                json!({"command":"poema.replaceCaptions","params":{"tracks":[{"track":owned.0,"cues":[cue(f.at(4.0),f.at(4.5),"Regenerated words")]}]}}),
            ];
            if agent {
                let basis = f.session.execute("agent.snapshot", json!({})).unwrap();
                f.session.execute("agent.apply", json!({"token":basis["token"],"operations":operations})).unwrap();
            } else {
                f.session
                    .edit_group("Picture and regenerated cues", |s| {
                        for op in operations {
                            s.execute(op["command"].as_str().unwrap(), op["params"].clone())?;
                        }
                        Ok(())
                    })
                    .unwrap();
            }
            let mut expected = guest;
            for cue in &mut expected.captions {
                cue.start -= f.at(1.0);
            }
            assert_eq!(*f.track(), expected);
            let managed = &f.session.project.sequence(f.sequence).unwrap().caption_track(owned).unwrap().captions[0];
            assert_eq!((managed.start, managed.end(), managed.text.as_str()), (f.at(4.0), f.at(4.5), "Regenerated words"));
            assert_eq!(f.session.history.undo.len(), depth + 1);
            let after = serde_json::to_vec(&*f.session.project).unwrap();
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("deferred-owned.fcproj");
            f.session.execute("file.saveCopy", json!({"path":path})).unwrap();
            let mut reopened = Session::default();
            reopened.execute("file.open", json!({"path":path})).unwrap();
            assert_eq!(serde_json::to_vec(&*reopened.project).unwrap(), after);
            f.session.execute("edit.undo", json!({})).unwrap();
            assert_eq!(serde_json::to_vec(&*f.session.project).unwrap(), serde_json::to_vec(&*before).unwrap());
            f.session.execute("edit.redo", json!({})).unwrap();
            assert_eq!(serde_json::to_vec(&*f.session.project).unwrap(), after);
        }
    }
}

#[test]
fn explicit_caption_selection_moves_only_selected_cues_and_preserves_cross_cut_unselected_cues() {
    for (num, den, nominal) in [(24, 1, 24), (24000, 1001, 24), (60000, 1001, 60)] {
        let mut f = fixture(FrameRate::new(num, den), nominal, Family::TrimOut);
        let selected: Vec<_> = f.track().captions.iter().map(|c| c.id.0).collect();
        f.session
            .execute("captions.add", json!({"track":f.guest.0,"time":f.at(5.25).0,"durationSeconds":1.0,"text":"Unselected words across the first cut"}))
            .unwrap();
        let before = f.session.project.clone();
        let guest = f.track().clone();
        let depth = f.session.history.undo.len();
        let q = before.sequence(f.sequence).unwrap();
        let moves: Vec<_> = f
            .clips
            .iter()
            .skip(1)
            .map(|id| json!({"clip":id.0,"track":q.video_tracks[0].id.0,"time":q.find_item(*id).unwrap().1.start.0+f.at(1.0).0}))
            .collect();
        f.session.execute("timeline.move", json!({"moves":moves,"captions":selected,"linked":false})).unwrap();
        let mut expected = guest;
        for cue in &mut expected.captions {
            if selected.contains(&cue.id.0) {
                cue.start += f.at(1.0);
            }
        }
        expected.sort();
        assert_eq!(*f.track(), expected);
        for (i, id) in f.clips.iter().enumerate() {
            let was = q.find_item(*id).unwrap().1;
            let now = f.session.project.sequence(f.sequence).unwrap().find_item(*id).unwrap().1;
            assert_eq!(now.start, was.start + if i == 0 { Tick::ZERO } else { f.at(1.0) });
            assert_eq!(now.duration, was.duration);
        }
        assert_eq!(f.session.history.undo.len(), depth + 1);
        let after = serde_json::to_vec(&*f.session.project).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("selected-caption-move.fcproj");
        f.session.execute("file.saveCopy", json!({"path":path})).unwrap();
        let mut reopened = Session::default();
        reopened.execute("file.open", json!({"path":path})).unwrap();
        assert_eq!(serde_json::to_vec(&*reopened.project).unwrap(), after);
        f.session.execute("edit.undo", json!({})).unwrap();
        assert_eq!(serde_json::to_vec(&*f.session.project).unwrap(), serde_json::to_vec(&*before).unwrap());
        f.session.execute("edit.redo", json!({})).unwrap();
        assert_eq!(serde_json::to_vec(&*f.session.project).unwrap(), after);
    }
}
