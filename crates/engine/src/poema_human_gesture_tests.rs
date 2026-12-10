//! Synthetic generator clips and carrier evidence authored by @1nspired.
//! Independent edit-algebra geometry, plus an explicit per-gesture target set.
use crate::Session;
use filmcraft_edit as edit;
use filmcraft_project::{ClipId, ClipIdentity, HandoffSpan, ItemId, ProgramExtentPolicy, Project, SequenceSettings, TrackKind};
use filmcraft_time::{FrameRate, TICKS_PER_SECOND, Tick, TimeRange};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Clone, Copy, Debug)]
enum Family {
    Roll,
    Slip,
    Slide,
    Razor,
    AddEdit,
    AddEditAll,
    InsertMove,
    VerticalMove,
    OverwriteMove,
}
struct Fixture {
    session: Session,
    sequence: ItemId,
    video: Vec<ClipId>,
    audio: Vec<ClipId>,
    rate: FrameRate,
    nominal: i64,
}
impl Fixture {
    fn at(&self, seconds: i64) -> Tick {
        self.rate.tick_of(seconds * self.nominal)
    }
    fn request(&mut self, family: Family, linked: bool) -> (&'static str, Value) {
        self.session.state.linked_selection = linked;
        let q = self.session.project.sequence(self.sequence).unwrap();
        match family {
            Family::Roll => ("timeline.roll", json!({"left":self.video[1].0,"right":self.video[2].0,"deltaFrames":1})),
            Family::Slip => ("timeline.slip", json!({"clip":self.video[1].0,"deltaFrames":1})),
            Family::Slide => ("timeline.slide", json!({"clip":self.video[1].0,"deltaFrames":1})),
            Family::Razor => ("timeline.razor", json!({"clip":self.video[1].0,"time":self.at(3).0})),
            Family::AddEdit => {
                self.session.state.selection = if linked { vec![self.video[1], self.audio[1]] } else { vec![self.video[1]] };
                ("sequence.addEdit", json!({"time":self.at(3).0}))
            }
            Family::AddEditAll => ("sequence.addEditAllTracks", json!({"time":self.at(3).0})),
            Family::InsertMove | Family::OverwriteMove => (
                "timeline.move",
                json!({"moves":[{"clip":self.video[3].0,"track":q.video_tracks[0].id.0,"time":self.at(if matches!(family,Family::InsertMove){2}else{1}).0}],"insert":matches!(family,Family::InsertMove)}),
            ),
            Family::VerticalMove => ("timeline.move", json!({"moves":[{"clip":self.video[1].0,"track":q.video_tracks[1].id.0,"time":self.at(2).0}]})),
        }
    }
}
fn fixture(rate: FrameRate, nominal: i64, managed: bool) -> Fixture {
    let mut session = Session::default();
    session.prefs.media_analysis.auto_transcribe = false;
    let (mut p, _) = crate::demo::demo_project(&session.media);
    let source = p.items.values().find(|i| i.name == "Bars and Tone").unwrap().id;
    let sequence = p.new_sequence("Human gesture fixture", SequenceSettings { frame_rate: rate, ..Default::default() }, 2, 2, None);
    p.sequence_mut(sequence).unwrap().program_extent = managed.then_some(ProgramExtentPolicy::Poema);
    let mut video = vec![];
    let mut audio = vec![];
    for i in 0..4 {
        let link = p.alloc_id();
        for kind in [TrackKind::Video, TrackKind::Audio] {
            let mut clip =
                p.make_track_item(source, kind, rate.tick_of(2 * i * nominal), TimeRange::new(rate.tick_of(nominal), rate.tick_of(2 * nominal)), rate).unwrap();
            clip.link = Some(link);
            clip.identity = Some(Box::new(ClipIdentity {
                id: format!("direct_{}", clip.id.0),
                parent: None,
                protection: None,
                annotations: BTreeMap::from([("fixture".into(), "preserve the editor's context".into())]),
                handoff_offset: Tick::ZERO,
                handoff_spans: vec![HandoffSpan {
                    carrier: format!("poema:sel_direct_{i} poema:bite_direct_{i}"),
                    source_in: clip.source_in,
                    source_out: clip.source_out(),
                }],
            }));
            let q = p.sequence_mut(sequence).unwrap();
            if kind == TrackKind::Video {
                video.push(clip.id);
                q.video_tracks[0].items.push(clip);
            } else {
                audio.push(clip.id);
                q.audio_tracks[0].items.push(clip);
            }
        }
    }
    let mut parked = p.make_track_item(source, TrackKind::Audio, rate.tick_of(20 * nominal), TimeRange::new(Tick::ZERO, rate.tick_of(nominal)), rate).unwrap();
    parked.identity = Some(Box::new(ClipIdentity {
        id: "parked_sound".into(),
        parent: None,
        protection: None,
        annotations: Default::default(),
        handoff_offset: Tick::ZERO,
        handoff_spans: vec![],
    }));
    let q = p.sequence_mut(sequence).unwrap();
    q.audio_tracks[1].sync_lock = false;
    q.audio_tracks[1].items.push(parked);
    q.check().unwrap();
    session.project = Arc::new(p);
    session.state.active_sequence = Some(sequence);
    session.state.open_sequences = vec![sequence];
    Fixture { session, sequence, video, audio, rate, nominal }
}
fn bytes(p: &Project) -> Vec<u8> {
    serde_json::to_vec(p).unwrap()
}

/// The lower algebra knows no human policy; targets are independently named.
fn reference(f: &Fixture, family: Family, linked: bool, protect: bool) -> Project {
    let mut p = (*f.session.project).clone();
    let mut next = p.next_id;
    let mut ctx = edit::EditCtx {
        next_id: &mut next,
        media_duration: &|_| Some(Tick(10 * TICKS_PER_SECOND)),
        media_start: &|_| Tick::ZERO,
        min_duration: f.rate.frame_duration(),
    };
    let q = p.sequence_mut(f.sequence).unwrap();
    let frame = f.rate.frame_duration();
    let mut targets = BTreeSet::new();
    let mut main = vec![f.video[1]];
    if linked {
        main.push(f.audio[1]);
    }
    match family {
        Family::Roll => {
            edit::roll(q, f.video[1], f.video[2], frame, &mut ctx).unwrap();
            targets.extend([f.video[1], f.video[2]]);
            if linked {
                edit::roll(q, f.audio[1], f.audio[2], frame, &mut ctx).unwrap();
                targets.extend([f.audio[1], f.audio[2]]);
            }
        }
        Family::Slip => {
            for c in &main {
                edit::slip(q, *c, frame, &mut ctx).unwrap();
            }
            targets.extend(main);
        }
        Family::Slide => {
            edit::slide_items(q, &main, frame, &mut ctx).unwrap();
            targets.extend(f.video[..3].iter().copied());
            if linked {
                targets.extend(f.audio[..3].iter().copied());
            }
        }
        Family::Razor | Family::AddEdit => {
            targets.extend(main.iter().copied());
            targets.extend(edit::razor_items(q, &main, f.at(3), &mut ctx));
        }
        Family::AddEditAll => {
            targets.extend([f.video[1], f.audio[1]]);
            targets.extend(edit::razor(q, &[], f.at(3), &mut ctx));
        }
        Family::InsertMove | Family::OverwriteMove => {
            let at = f.at(if matches!(family, Family::InsertMove) { 2 } else { 1 });
            let mut moves = vec![(f.video[3], q.video_tracks[0].id, at)];
            targets.insert(f.video[3]);
            if linked {
                moves.push((f.audio[3], q.audio_tracks[0].id, at));
                targets.insert(f.audio[3]);
            }
            edit::move_items(q, &moves, matches!(family, Family::InsertMove), &mut ctx).unwrap();
            if matches!(family, Family::OverwriteMove) {
                targets.insert(f.video[0]);
                if linked {
                    targets.insert(f.audio[0]);
                }
                let mut aliases = vec![format!("direct_{}", f.video[1].0)];
                if linked {
                    aliases.push(format!("direct_{}", f.audio[1].0));
                }
                targets.extend(
                    q.all_tracks()
                        .flat_map(|t| &t.items)
                        .filter(|c| c.identity.as_ref().and_then(|i| i.parent.as_ref()).is_some_and(|id| aliases.contains(id)))
                        .map(|c| c.id),
                );
            }
        }
        Family::VerticalMove => {
            let track = q.video_tracks[1].id;
            edit::move_items(q, &[(f.video[1], track, f.at(2))], false, &mut ctx).unwrap();
            targets.insert(f.video[1]);
        }
    }
    if protect {
        for id in targets {
            let identity = q.find_item_mut(id).unwrap().1.identity.as_mut().unwrap();
            if identity.protection.as_deref().is_some_and(|role| role != "human") {
                identity.annotations.insert("poema.humanProtection.v1".into(), "true".into());
            } else {
                identity.protection = Some("human".into());
            }
        }
    }
    p.next_id = next;
    p
}
fn prove(family: Family, num: i64, den: i64, nominal: i64) {
    for linked in [false, true] {
        for (managed, staging) in [(true, false), (false, false), (true, true)] {
            let mut f = fixture(FrameRate::new(num, den), nominal, managed);
            let expected = reference(&f, family, linked, managed && !staging);
            let before = bytes(&f.session.project);
            let depth = f.session.history.undo.len();
            let (command, params) = f.request(family, linked);
            f.session.agent_bridge.staging = staging;
            f.session.execute(command, params).unwrap();
            f.session.agent_bridge.staging = false;
            assert_eq!(bytes(&f.session.project), bytes(&expected), "{family:?} {num}/{den} linked={linked} managed={managed} staging={staging}");
            assert_eq!(f.session.history.undo.len(), depth + 1);
            let after = bytes(&f.session.project);
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("gesture.fcproj");
            f.session.execute("file.saveCopy", json!({"path":path})).unwrap();
            let mut reopened = Session::default();
            reopened.execute("file.open", json!({"path":path})).unwrap();
            assert_eq!(bytes(&reopened.project), after);
            f.session.execute("edit.undo", json!({})).unwrap();
            assert_eq!(bytes(&f.session.project), before);
            f.session.execute("edit.redo", json!({})).unwrap();
            assert_eq!(bytes(&f.session.project), after);
        }
    }
}
macro_rules! family {
    ($a:ident,$b:ident,$c:ident,$family:expr) => {
        #[test]
        fn $a() {
            prove($family, 24, 1, 24);
        }
        #[test]
        fn $b() {
            prove($family, 24000, 1001, 24);
        }
        #[test]
        fn $c() {
            prove($family, 60000, 1001, 60);
        }
    };
}
family!(roll24, roll23976, roll5994, Family::Roll);
family!(slip24, slip23976, slip5994, Family::Slip);
family!(slide24, slide23976, slide5994, Family::Slide);
family!(razor24, razor23976, razor5994, Family::Razor);
family!(add_edit24, add_edit23976, add_edit5994, Family::AddEdit);
family!(add_edit_all24, add_edit_all23976, add_edit_all5994, Family::AddEditAll);
family!(insert_move24, insert_move23976, insert_move5994, Family::InsertMove);
family!(vertical_move24, vertical_move23976, vertical_move5994, Family::VerticalMove);
family!(overwrite_move24, overwrite_move23976, overwrite_move5994, Family::OverwriteMove);

#[test]
fn prior_nonhuman_roles_survive_every_direct_family_with_an_independent_human_mark() {
    for (num, den, nominal) in [(24, 1, 24), (24000, 1001, 24), (60000, 1001, 60)] {
        for role in ["harness", "rulebook"] {
            for linked in [false, true] {
                for family in [
                    Family::Roll,
                    Family::Slip,
                    Family::Slide,
                    Family::Razor,
                    Family::AddEdit,
                    Family::AddEditAll,
                    Family::InsertMove,
                    Family::VerticalMove,
                    Family::OverwriteMove,
                ] {
                    let mut f = fixture(FrameRate::new(num, den), nominal, true);
                    for track in Arc::make_mut(&mut f.session.project).sequence_mut(f.sequence).unwrap().all_tracks_mut() {
                        for clip in &mut track.items {
                            clip.identity.as_mut().unwrap().protection = Some(role.into());
                        }
                    }
                    let before = bytes(&f.session.project);
                    let expected = reference(&f, family, linked, true);
                    let duration = f.session.project.sequence(f.sequence).unwrap().duration();
                    let depth = f.session.history.undo.len();
                    let (command, params) = f.request(family, linked);
                    f.session.execute(command, params).unwrap();
                    assert_eq!(bytes(&f.session.project), bytes(&expected), "{family:?} {role} {num}/{den} linked={linked}");
                    assert_eq!(f.session.history.undo.len(), depth + 1);
                    assert!(
                        f.session.project.sequence(f.sequence).unwrap().all_tracks().flat_map(|t| &t.items).all(|c| c
                            .identity
                            .as_ref()
                            .unwrap()
                            .protection
                            .as_deref()
                            == Some(role))
                    );
                    assert_eq!(f.session.project.sequence(f.sequence).unwrap().duration(), expected.sequence(f.sequence).unwrap().duration());
                    if role == "harness" {
                        assert_eq!(f.session.project.sequence(f.sequence).unwrap().duration(), duration);
                    }
                    let after = bytes(&f.session.project);
                    let dir = tempfile::tempdir().unwrap();
                    let path = dir.path().join("roles.fcproj");
                    f.session.execute("file.saveCopy", json!({"path":path})).unwrap();
                    let mut reopened = Session::default();
                    reopened.execute("file.open", json!({"path":path})).unwrap();
                    assert_eq!(bytes(&reopened.project), after);
                    f.session.execute("edit.undo", json!({})).unwrap();
                    assert_eq!(bytes(&f.session.project), before);
                    f.session.execute("edit.redo", json!({})).unwrap();
                    assert_eq!(bytes(&f.session.project), after);
                }
            }
        }
    }
}

#[test]
fn carrier_human_intent_keeps_the_managed_role_and_ordinary_assignment_law() {
    for managed in [false, true] {
        for role in ["harness", "rulebook"] {
            let mut f = fixture(FrameRate::FPS_24, 24, managed);
            let q = Arc::make_mut(&mut f.session.project).sequence_mut(f.sequence).unwrap();
            let clip = q.audio_tracks[1].items[0].id;
            q.find_item_mut(clip).unwrap().1.identity.as_mut().unwrap().protection = Some(role.into());
            let before = bytes(&f.session.project);
            let duration = f.session.project.sequence(f.sequence).unwrap().duration();
            let mut identity = f.session.project.sequence(f.sequence).unwrap().find_item(clip).unwrap().1.identity.as_ref().unwrap().clone();
            identity.protection = Some("human".into());
            let snap = f.session.execute("agent.snapshot", json!({})).unwrap();
            let result = f
                .session
                .execute(
                    "agent.apply",
                    json!({"token":snap["token"],"operations":[{"command":"poema.setCarrier","params":{"clip":clip.0,"identity":identity}}]}),
                )
                .unwrap();
            let q = f.session.project.sequence(f.sequence).unwrap();
            let current = q.find_item(clip).unwrap().1.identity.as_ref().unwrap();
            assert_eq!(current.protection.as_deref(), Some(if managed { role } else { "human" }));
            assert_eq!(current.annotations.get("poema.humanProtection.v1").map(String::as_str), managed.then_some("true"));
            assert!(current.human_protected());
            assert_eq!(q.duration(), duration);
            let snap = f.session.execute("agent.snapshot", json!({})).unwrap();
            f.session.execute("agent.undo", json!({"token":snap["token"],"commit":result["commit"]})).unwrap();
            assert_eq!(bytes(&f.session.project), before);
        }
    }
}

#[test]
fn no_op_locked_and_refused_gestures_do_not_claim_human_edits() {
    for family in [Family::Roll, Family::Slip, Family::Slide, Family::Razor, Family::VerticalMove] {
        let mut f = fixture(FrameRate::FPS_24, 24, true);
        let (command, mut params) = f.request(family, true);
        if matches!(family, Family::Razor) {
            params["time"] = json!(f.at(2).0);
        } else if matches!(family, Family::VerticalMove) {
            params["moves"][0]["track"] = json!(f.session.project.sequence(f.sequence).unwrap().video_tracks[0].id.0);
        } else {
            params["deltaFrames"] = json!(0);
        }
        let before = bytes(&f.session.project);
        f.session.execute(command, params).unwrap();
        assert_eq!(bytes(&f.session.project), before);
        let (command, params) = f.request(family, true);
        for track in Arc::make_mut(&mut f.session.project).sequence_mut(f.sequence).unwrap().all_tracks_mut() {
            track.locked = true;
        }
        let before = bytes(&f.session.project);
        let depth = f.session.history.undo.len();
        // Razor's existing locked-track law is a successful zero-cut edit;
        // the other gestures refuse when every linked partner is locked.
        if matches!(family, Family::Razor) {
            assert_eq!(f.session.execute(command, params).unwrap(), json!({"cuts":0}));
            assert_eq!(f.session.history.undo.len(), depth + 1);
        } else {
            assert!(f.session.execute(command, params).is_err(), "{family:?}");
            assert_eq!(f.session.history.undo.len(), depth);
        }
        assert_eq!(bytes(&f.session.project), before);
    }
}

#[test]
fn guarded_agent_moves_and_razors_do_not_become_human_edits() {
    for family in [Family::InsertMove, Family::Razor] {
        let mut f = fixture(FrameRate::FPS_24, 24, true);
        // The existing guarded move law permits explicit overwrite placements;
        // insert/link traversal stays outside its audited door.
        let (command, params) = if matches!(family, Family::InsertMove) {
            let q = f.session.project.sequence(f.sequence).unwrap();
            (
                "timeline.move",
                json!({"moves":[{"clip":f.video[1].0,"track":q.video_tracks[1].id.0,"time":f.at(2).0}],"linked":false,"insert":false,"copy":false}),
            )
        } else {
            f.request(family, false)
        };
        let before = bytes(&f.session.project);
        let snap = f.session.execute("agent.snapshot", json!({})).unwrap();
        let preview = f.session.execute("agent.preview", json!({"token":snap["token"],"operations":[{"command":command,"params":params}]})).unwrap();
        assert_eq!(bytes(&f.session.project), before);
        f.session.execute("agent.commitPreview", json!({"token":snap["token"],"preview":preview["preview"]})).unwrap();
        assert!(
            f.session
                .project
                .sequence(f.sequence)
                .unwrap()
                .all_tracks()
                .flat_map(|t| &t.items)
                .all(|c| c.identity.as_ref().is_none_or(|i| i.protection.is_none()))
        );
        f.session.execute("edit.undo", json!({})).unwrap();
        assert_eq!(bytes(&f.session.project), before);
    }
}

fn canonical(f: &mut Fixture) {
    let q = f.session.project.sequence(f.sequence).unwrap();
    let groups:Vec<_>=(0..4).map(|i|{
        let v=f.video[i].0.to_string();let a=f.audio[i].0.to_string();
        json!({"native":q.find_item(f.video[i]).unwrap().1.link.unwrap().to_string(),"id":format!("fixture_link_{i}"),"members":[v,a],"offsets":{v.clone():"0",a.clone():"0"},"sync_offsets":{v:"0",a:"0"},"provenance":{"source":"fixture"}})
    }).collect();
    Arc::make_mut(&mut f.session.project)
        .items
        .get_mut(&f.sequence)
        .unwrap()
        .metadata
        .insert(filmcraft_project::COMPONENT_LINKS_KEY.into(), json!({"schema":1,"groups":groups}).to_string());
    filmcraft_project::ComponentLinks::read(&f.session.project, f.sequence).unwrap().unwrap();
}

#[test]
fn canonical_linked_gestures_protect_their_actual_partners_and_keep_existing_split_refusal() {
    for (num, den, nominal) in [(24, 1, 24), (24000, 1001, 24), (60000, 1001, 60)] {
        for family in [Family::Roll, Family::Slip, Family::Slide, Family::InsertMove, Family::VerticalMove] {
            let mut f = fixture(FrameRate::new(num, den), nominal, true);
            canonical(&mut f);
            let expected = reference(&f, family, true, true);
            let before = bytes(&f.session.project);
            let (command, params) = f.request(family, true);
            f.session.execute(command, params).unwrap();
            assert_eq!(bytes(&f.session.project), bytes(&expected));
            filmcraft_project::ComponentLinks::read(&f.session.project, f.sequence).unwrap().unwrap();
            f.session.execute("edit.undo", json!({})).unwrap();
            assert_eq!(bytes(&f.session.project), before);
        }
        let mut f = fixture(FrameRate::new(num, den), nominal, true);
        canonical(&mut f);
        let before = bytes(&f.session.project);
        let depth = f.session.history.undo.len();
        let (command, params) = f.request(Family::Razor, true);
        let error = f.session.execute(command, params).unwrap_err();
        assert_eq!(error.to_string(), "native link has no canonical intent; use the proved component link command");
        assert_eq!(bytes(&f.session.project), before);
        assert_eq!(f.session.history.undo.len(), depth);
    }
}
