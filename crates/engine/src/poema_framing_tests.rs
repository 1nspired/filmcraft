//! Original synthetic framing fixtures by @1nspired.
use crate::Session;
use filmcraft_geom::Vec2;
use filmcraft_project::{ClipId, ClipIdentity, FrameLayout, ItemId, Reframe, SequenceSettings, TrackKind, resolve_auto_points};
use filmcraft_time::{FrameRate, TICKS_PER_SECOND, Tick, TimeRange};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
fn fixture() -> (Session, ItemId, Vec<ClipId>, u32, u32) {
    let mut s = Session::default();
    let (mut p, _) = crate::demo::demo_project(&s.media);
    let source = p.items.values().find(|i| i.name == "Bars and Tone").unwrap().id;
    let v = p.item(source).unwrap().as_media().unwrap().info.video.as_ref().unwrap();
    let (w, h) = (v.width, v.height);
    let q = p.new_sequence("Own synthetic framing", SequenceSettings { width: w, height: h, frame_rate: FrameRate::FPS_24, ..Default::default() }, 1, 1, None);
    let mut ids = vec![];
    for n in 0..2 {
        let mut c = p
            .make_track_item(
                source,
                TrackKind::Video,
                Tick(n * TICKS_PER_SECOND),
                TimeRange::new(Tick(n * TICKS_PER_SECOND), Tick(TICKS_PER_SECOND)),
                FrameRate::FPS_24,
            )
            .unwrap();
        for e in &mut c.effects {
            resolve_auto_points(e, (w, h), (w, h));
        }
        c.identity = Some(Box::new(ClipIdentity {
            id: format!("own-frame-{n}"),
            parent: None,
            protection: None,
            annotations: BTreeMap::new(),
            handoff_spans: vec![],
            handoff_offset: Tick::ZERO,
        }));
        ids.push(c.id);
        p.sequence_mut(q).unwrap().video_tracks[0].items.push(c);
    }
    p.item_mut(q).unwrap().metadata.insert("poema.editorial.v1".into(), json!({"schema":1,"settings":{"width":w,"height":h,"fps":24}}).to_string());
    s.project = Arc::new(p);
    s.state.active_sequence = Some(q);
    s.state.open_sequences = vec![q];
    (s, q, ids, w, h)
}
fn request(clip: ClipId, w: u32, h: u32, reframe: Value) -> Value {
    json!({"clip":clip.0,"baseWidth":w,"baseHeight":h,"reframe":reframe})
}
fn matrix(s: &Session, id: ItemId, clip: ClipId, w: u32, h: u32) -> filmcraft_geom::Affine {
    let q = s.project.sequence(id).unwrap();
    filmcraft_render::motion_matrix(q, q.find_item(clip).unwrap().1, (w, h), Some((1, 1)), Tick::ZERO)
}
fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-8, "{a} != {b}");
}
#[test]
fn right_bottom_punch_selects_the_exact_source_quadrant_and_undo_restores_everything() {
    let (mut s, q, clips, w, h) = fixture();
    let before = s.project.clone();
    let other = s.project.sequence(q).unwrap().find_item(clips[1]).unwrap().1.clone();
    let depth = s.history.undo.len();
    s.execute("poema.reframePicture", request(clips[0], w, h, json!({"scale":2,"x":1,"y":1}))).unwrap();
    let m = matrix(&s, q, clips[0], w, h);
    let a = m.apply(Vec2::new(f64::from(w) / 2.0, f64::from(h) / 2.0));
    let b = m.apply(Vec2::new(f64::from(w), f64::from(h)));
    near(a.x, 0.0);
    near(a.y, 0.0);
    near(b.x, f64::from(w));
    near(b.y, f64::from(h));
    assert_eq!(s.project.sequence(q).unwrap().find_item(clips[1]).unwrap().1, &other);
    assert_eq!(s.history.undo.len(), depth + 1);
    let after = s.project.clone();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, before);
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(s.project, after);
}
#[test]
fn override_pan_reaches_both_source_edges_and_reset_retains_inactive_intent() {
    let (mut s, q, clips, w, h) = fixture();
    let ranges: Vec<_> =
        s.project.sequence(q).unwrap().video_tracks[0].items.iter().map(|c| (c.id, c.start, c.duration, c.source_in, c.source_out())).collect();
    s.execute("poema.setPictureFrame", json!({"width":320,"height":640,"baseWidth":w,"baseHeight":h})).unwrap();
    for x in [-1, 1] {
        s.execute("poema.reframePicture", request(clips[0], w, h, json!({"scale":1,"x":x,"y":0.75}))).unwrap();
        let m = matrix(&s, q, clips[0], w, h);
        let point = m.apply(Vec2::new(if x < 0 { 0.0 } else { f64::from(w) }, 0.0));
        near(point.x, if x < 0 { 0.0 } else { 320.0 });
        near(point.y, 0.0);
    }
    s.execute("poema.setPictureFrame", json!({"baseWidth":w,"baseHeight":h})).unwrap();
    assert_eq!((s.project.sequence(q).unwrap().settings.width, s.project.sequence(q).unwrap().settings.height), (w, h));
    assert!(matrix(&s, q, clips[0], w, h).is_identity());
    assert_eq!(Reframe::read(s.project.sequence(q).unwrap().find_item(clips[0]).unwrap().1).unwrap(), Some(Reframe { scale: 1.0, x: 1.0, y: 0.75 }));
    assert_eq!(
        s.project.sequence(q).unwrap().video_tracks[0].items.iter().map(|c| (c.id, c.start, c.duration, c.source_in, c.source_out())).collect::<Vec<_>>(),
        ranges
    );
}
#[test]
fn clearing_an_unset_override_is_a_native_noop_and_bad_intent_never_installs() {
    let (mut s, q, clips, w, h) = fixture();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    s.execute("poema.setPictureFrame", json!({"baseWidth":w,"baseHeight":h})).unwrap();
    assert_eq!(s.project, before);
    assert_eq!(s.history.undo.len(), depth);
    for p in [
        request(clips[0], w, h, json!({"scale":3.1,"x":0,"y":0})),
        request(clips[0], w, h, json!({"scale":2,"x":1.1,"y":0})),
        request(clips[0], w, h, json!({"scale":1.2345,"x":0,"y":0})),
    ] {
        assert!(s.execute("poema.reframePicture", p).is_err());
        assert_eq!(s.project, before);
    }
    let t = s.project.sequence(q).unwrap().video_tracks[0].id;
    s.execute("timeline.setTrack", json!({"track":t.0,"locked":true})).unwrap();
    let locked = s.project.clone();
    assert!(s.execute("poema.reframePicture", request(clips[0], w, h, json!({"scale":2,"x":0,"y":0}))).is_err());
    assert_eq!(s.project, locked);
}
#[test]
fn pose_and_native_intent_survive_a_file_and_partial_raw_motion_is_not_overwritten() {
    let (mut s, q, clips, w, h) = fixture();
    s.execute("poema.reframePicture", request(clips[0], w, h, json!({"scale":1.333,"x":-0.25,"y":0.5}))).unwrap();
    let bytes = filmcraft_format::try_encode_with_history(&s.project, None, None, false).unwrap();
    let loaded = filmcraft_format::decode(&bytes).unwrap();
    assert_eq!(loaded.project, *s.project);
    assert!(FrameLayout::read(&loaded.project, q).unwrap().is_some());
    Arc::make_mut(&mut s.project)
        .sequence_mut(q)
        .unwrap()
        .find_item_mut(clips[0])
        .unwrap()
        .1
        .effect_mut("motion")
        .unwrap()
        .params
        .get_mut("rotation")
        .unwrap()
        .value = filmcraft_project::ParamValue::Float(12.0);
    let custom = s.project.clone();
    assert!(s.execute("poema.reframePicture", request(clips[0], w, h, Value::Null)).is_err());
    assert_eq!(s.project, custom);
}

#[test]
fn repeated_native_frame_and_reframe_commands_do_not_allocate_undo_steps() {
    let (mut s, _, clips, w, h) = fixture();
    let rf = request(clips[0], w, h, json!({"scale":2,"x":0.25,"y":-0.5}));
    s.execute("poema.reframePicture", rf.clone()).unwrap();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    s.execute("poema.reframePicture", rf).unwrap();
    assert_eq!(s.project, before);
    assert_eq!(s.history.undo.len(), depth);
    let frame = json!({"width":320,"height":640,"baseWidth":w,"baseHeight":h});
    s.execute("poema.setPictureFrame", frame.clone()).unwrap();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    s.execute("poema.setPictureFrame", frame).unwrap();
    assert_eq!(s.project, before);
    assert_eq!(s.history.undo.len(), depth);
    let clear = request(clips[0], w, h, Value::Null);
    s.execute("poema.reframePicture", clear.clone()).unwrap();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    s.execute("poema.reframePicture", clear).unwrap();
    assert_eq!(s.project, before);
    assert_eq!(s.history.undo.len(), depth);
}

#[test]
fn non_dyadic_zoom_matches_the_requested_continuous_source_window() {
    let (mut s, q, clips, w, h) = fixture();
    let (scale, x, y) = (1.333, 0.25, -0.5);
    s.execute("poema.reframePicture", request(clips[0], w, h, json!({"scale":scale,"x":x,"y":y}))).unwrap();
    let inv = matrix(&s, q, clips[0], w, h).inverse().unwrap();
    let a = inv.apply(Vec2::ZERO);
    let b = inv.apply(Vec2::new(f64::from(w), f64::from(h)));
    let cw = f64::from(w) / scale;
    let ch = f64::from(h) / scale;
    let left = (f64::from(w) - cw) * (1.0 + x) / 2.0;
    let top = (f64::from(h) - ch) * (1.0 + y) / 2.0;
    near(a.x, left);
    near(a.y, top);
    near(b.x, left + cw);
    near(b.y, top + ch);
}

#[test]
fn an_explicit_null_frame_is_unset_and_clear_removes_its_presence_once() {
    let (mut s, q, clips, w, h) = fixture();
    let item = Arc::make_mut(&mut s.project).item_mut(q).unwrap();
    let mut meta: Value = serde_json::from_str(&item.metadata["poema.editorial.v1"]).unwrap();
    meta["settings"]["frame"] = Value::Null;
    item.metadata.insert("poema.editorial.v1".into(), meta.to_string());
    let before = s.project.clone();
    s.execute("poema.setPictureFrame", json!({"baseWidth":w,"baseHeight":h})).unwrap();
    let item = s.project.item(q).unwrap();
    let meta: Value = serde_json::from_str(&item.metadata["poema.editorial.v1"]).unwrap();
    assert!(meta["settings"].get("frame").is_none());
    let depth = s.history.undo.len();
    s.execute("poema.setPictureFrame", json!({"baseWidth":w,"baseHeight":h})).unwrap();
    assert_eq!(s.history.undo.len(), depth);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, before);
    s.execute("poema.reframePicture", request(clips[0], w, h, json!({"scale":2,"x":0.25,"y":0}))).unwrap();
    let item = s.project.item(q).unwrap();
    let meta: Value = serde_json::from_str(&item.metadata["poema.editorial.v1"]).unwrap();
    assert!(meta["settings"]["frame"].is_null());
    assert!(!FrameLayout::read(&s.project, q).unwrap().unwrap().frame_override);
}

// Original synthetic fresh-placement fixtures by @1nspired. No client media.
fn uninitialized_half_size() -> (Session, ItemId, Vec<ClipId>, u32, u32) {
    let (mut s, q, clips, sw, sh) = fixture();
    let (w, h) = (sw / 2, sh / 2);
    let p = Arc::make_mut(&mut s.project);
    let sequence = p.sequence_mut(q).unwrap();
    sequence.settings.width = w;
    sequence.settings.height = h;
    for c in &mut sequence.video_tracks[0].items {
        c.effect_mut("motion").unwrap().params.get_mut("position").unwrap().value =
            filmcraft_project::ParamValue::Vec2(Vec2::new(f64::from(w) / 2.0, f64::from(h) / 2.0));
    }
    p.item_mut(q).unwrap().metadata.insert("poema.editorial.v1".into(), json!({"schema":1,"settings":{"width":w,"height":h,"fps":24}}).to_string());
    (s, q, clips, w, h)
}

#[test]
fn initialize_fits_every_unposed_picture_and_one_undo_restores_the_entire_fresh_project() {
    let (mut s, q, clips, w, h) = uninitialized_half_size();
    let before = s.project.clone();
    let depth = s.history.undo.len();
    let revision = s.revision;
    let (_, events, _subscription) = s.command_journal.subscribe().unwrap();
    let params = json!({"baseWidth":w,"baseHeight":h});
    s.execute("poema.initializePictureLayout", params.clone()).unwrap();
    assert_eq!(s.history.undo.len(), depth + 1);
    assert_eq!(events.try_recv().unwrap()["command"], "poema.initializePictureLayout");
    assert!(events.try_recv().is_err());
    assert!(s.revision > revision);
    for &clip in &clips {
        let m = matrix(&s, q, clip, w * 2, h * 2);
        let a = m.apply(Vec2::ZERO);
        let b = m.apply(Vec2::new(f64::from(w * 2), f64::from(h * 2)));
        near(a.x, 0.0);
        near(a.y, 0.0);
        near(b.x, f64::from(w));
        near(b.y, f64::from(h));
        let c = s.project.sequence(q).unwrap().find_item(clip).unwrap().1;
        assert!(Reframe::read(c).unwrap().is_none());
        let old = before.sequence(q).unwrap().find_item(clip).unwrap().1;
        let mut physical = old.clone();
        physical.effects = c.effects.clone();
        assert_eq!(&physical, c);
    }
    assert!(!FrameLayout::read(&s.project, q).unwrap().unwrap().frame_override);
    assert_eq!(s.project.item(q).unwrap().metadata["poema.editorial.v1"], before.item(q).unwrap().metadata["poema.editorial.v1"]);
    let after = s.project.clone();
    let bytes = filmcraft_format::try_encode_with_history(&s.project, None, None, false).unwrap();
    assert_eq!(filmcraft_format::decode(&bytes).unwrap().project, *after);
    assert!(s.execute("poema.initializePictureLayout", params).is_err());
    assert_eq!(s.project, after);
    assert_eq!(s.history.undo.len(), depth + 1);
    assert!(events.try_recv().is_err());
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, before);
    assert_eq!(events.try_recv().unwrap()["command"], "edit.undo");
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(s.project, after);
    assert_eq!(events.try_recv().unwrap()["command"], "edit.redo");
}

#[test]
fn late_hostile_picture_and_ordinary_projects_cannot_initialize_or_leave_a_partial_fit() {
    for fault in 0..8 {
        let (mut s, q, clips, w, h) = uninitialized_half_size();
        let p = Arc::make_mut(&mut s.project);
        match fault {
            0 => {
                p.item_mut(q).unwrap().metadata.remove("poema.editorial.v1");
            }
            1 => {
                p.sequence_mut(q).unwrap().video_tracks[0].locked = true;
            }
            2 => {
                p.sequence_mut(q).unwrap().find_item_mut(clips[1]).unwrap().1.identity = None;
            }
            3 => {
                p.sequence_mut(q).unwrap().find_item_mut(clips[1]).unwrap().1.effect_mut("motion").unwrap().params.get_mut("rotation").unwrap().value =
                    filmcraft_project::ParamValue::Float(12.0);
            }
            4 => {
                p.sequence_mut(q).unwrap().find_item_mut(clips[1]).unwrap().1.scale_to_frame = true;
            }
            5 => {
                p.sequence_mut(q)
                    .unwrap()
                    .find_item_mut(clips[1])
                    .unwrap()
                    .1
                    .identity
                    .as_mut()
                    .unwrap()
                    .annotations
                    .insert(filmcraft_project::REFRAME_KEY.into(), json!({"scale":2,"x":0,"y":0}).to_string());
            }
            6 => {
                p.sequence_mut(q).unwrap().settings.par = (2, 1);
            }
            _ => {}
        }
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let revision = s.revision;
        let (_, events, _subscription) = s.command_journal.subscribe().unwrap();
        let mut params = json!({"baseWidth":w,"baseHeight":h});
        if fault == 7 {
            params["unproved"] = json!(true);
        }
        assert!(s.execute("poema.initializePictureLayout", params).is_err(), "fault {fault}");
        assert_eq!(s.project, before, "fault {fault}");
        assert_eq!(s.history.undo.len(), depth, "fault {fault}");
        assert_eq!(s.revision, revision, "fault {fault}");
        assert!(events.try_recv().is_err(), "fault {fault}");
    }
}

#[test]
fn initialized_layout_accepts_the_existing_frame_and_pose_commands_without_changing_their_noops() {
    let (mut s, q, clips, w, h) = uninitialized_half_size();
    let params = json!({"baseWidth":w,"baseHeight":h});
    let fresh = s.project.clone();
    s.execute("poema.setPictureFrame", params.clone()).unwrap();
    assert_eq!(s.project, fresh);
    assert!(FrameLayout::read(&s.project, q).unwrap().is_none());
    s.execute("poema.initializePictureLayout", params).unwrap();
    let initialized = s.project.clone();
    s.execute("poema.setPictureFrame", json!({"width":320,"height":640,"baseWidth":w,"baseHeight":h})).unwrap();
    s.execute("poema.reframePicture", request(clips[0], w, h, json!({"scale":1.333,"x":-0.25,"y":0.5}))).unwrap();
    assert!(FrameLayout::read(&s.project, q).unwrap().unwrap().frame_override);
    let posed = s.project.clone();
    let depth = s.history.undo.len();
    s.execute("poema.setPictureFrame", json!({"width":320,"height":640,"baseWidth":w,"baseHeight":h})).unwrap();
    s.execute("poema.reframePicture", request(clips[0], w, h, json!({"scale":1.333,"x":-0.25,"y":0.5}))).unwrap();
    assert_eq!(s.project, posed);
    assert_eq!(s.history.undo.len(), depth);
    s.execute("edit.undo", json!({})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, initialized);
}

#[test]
fn guarded_fill_covers_only_the_new_picture_and_undo_restores_the_cut() {
    let (mut s, q, clips, w, h) = fixture();
    s.execute("poema.setPictureFrame", json!({"width":3848,"height":1776,"baseWidth":w,"baseHeight":h})).unwrap();
    let before = s.project.clone();
    let source = before.sequence(q).unwrap().find_item(clips[0]).unwrap().1.item;
    let token = s.execute("agent.snapshot", json!({})).unwrap()["token"].clone();
    let place = json!({"command":"timeline.place","params":{"item":source.0,"track":"V1","time":2*TICKS_PER_SECOND,"sourceIn":0,"duration":TICKS_PER_SECOND,"video":true,"audio":false}});
    let (preview, _, _) = crate::agent_bridge::stage(&s, &json!({"operations":[place]})).unwrap();
    let id = preview.project.sequence(q).unwrap().video_tracks[0].items[2].id;
    for params in [json!({}), json!({"clips":[clips[0].0]}), json!({"clips":[id.0, clips[1].0]})] {
        let operations = json!([place, {"command":"clip.fillFrame","params":params}]);
        assert!(s.execute("agent.apply", json!({"token":token,"operations":operations})).is_err());
        assert_eq!(s.project, before);
    }
    let operations = json!([place, {"command":"clip.fillFrame","params":{"clips":[id.0]}}]);
    s.execute("agent.apply", json!({"token":token,"operations":operations})).unwrap();
    let items = &s.project.sequence(q).unwrap().video_tracks[0].items;
    assert_eq!(items[..2], before.sequence(q).unwrap().video_tracks[0].items);
    assert_eq!(items[2].effect("motion").unwrap().params, items[0].effect("motion").unwrap().params);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project, before);
}
