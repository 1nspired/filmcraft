//! Picture framing and sequence frame overrides use native Motion, Session
//! clone/check, essential history and Undo. No host-rendered pose is installed.
use crate::{EngineError, Result, Session, commands::bad};
use filmcraft_geom::Vec2;
use filmcraft_project::{
    ClipId, FRAME_LAYOUT_KEY, FrameLayout, ItemId, ItemKind, Param, ParamValue, PicturePose, Project, REFRAME_KEY, Reframe, Sequence, TrackItem, TrackKind,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
const EDITORIAL: &str = "poema.editorial.v1";
const RF: &str = "poema.reframePicture";
const FRAME: &str = "poema.setPictureFrame";
const INITIALIZE: &str = "poema.initializePictureLayout";
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InitializeIntent {
    base_width: u32,
    base_height: u32,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReframeIntent {
    clip: u64,
    reframe: Option<Reframe>,
    base_width: u32,
    base_height: u32,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FrameIntent {
    width: Option<u32>,
    height: Option<u32>,
    base_width: u32,
    base_height: u32,
}
fn motion(pose: PicturePose) -> BTreeMap<String, Param> {
    [
        ("anchor", ParamValue::Vec2(Vec2::new(pose.anchor.0, pose.anchor.1))),
        ("position", ParamValue::Vec2(Vec2::new(pose.position.0, pose.position.1))),
        ("scale", ParamValue::Float(pose.scale)),
        ("scale_width", ParamValue::Float(100.0)),
        ("uniform_scale", ParamValue::Bool(true)),
        ("rotation", ParamValue::Float(0.0)),
        ("anti_flicker", ParamValue::Float(0.0)),
    ]
    .into_iter()
    .map(|(key, value)| (key.into(), Param::new(value)))
    .collect()
}
fn check_motion(c: &TrackItem, pose: PicturePose, command: &str) -> Result<()> {
    let effects: Vec<_> = c.effects.iter().filter(|e| e.effect == "motion").collect();
    let Some(e) = effects.first() else { return Err(bad(command, "picture has no Motion intrinsic")) };
    if effects.len() != 1
        || c.scale_to_frame
        || !e.enabled
        || !e.masks.is_empty()
        || e.post_fader
        || e.essential
        || e.layer.is_some()
        || e.params != motion(pose)
    {
        return Err(bad(command, "this native Motion needs a separate framing representation proof"));
    }
    Ok(())
}
fn install_motion(c: &mut TrackItem, pose: PicturePose, command: &str) -> Result<()> {
    let e = c.effect_mut("motion").ok_or_else(|| bad(command, "picture has no Motion intrinsic"))?;
    e.params = motion(pose);
    Ok(())
}
fn context(p: &Project, id: ItemId, base_width: u32, base_height: u32, command: &str) -> Result<(FrameLayout, Value, bool)> {
    let q = p.sequence(id).ok_or(EngineError::NoSequence)?;
    let item = p.item(id).ok_or(EngineError::NoSequence)?;
    let text = item.metadata.get(EDITORIAL).ok_or_else(|| bad(command, "framing needs a verified Poema sequence"))?;
    let meta: Value = serde_json::from_str(text).map_err(|_| bad(command, "invalid Poema sequence metadata"))?;
    if meta["schema"] != 1 || !meta["settings"].is_object() {
        return Err(bad(command, "framing needs verified sequence settings"));
    }
    let old = FrameLayout::read(p, id).map_err(|e| bad(command, e))?;
    // Saved null/falsy fields are not an active override. A clear still has to
    // remove that field, matching Poema's absence/null distinction exactly.
    let frame_override = meta["settings"].get("frame").is_some_and(Value::is_object);
    let layout = old.unwrap_or(FrameLayout { schema: 1, base_width, base_height, frame_override });
    layout.check().map_err(|e| bad(command, e))?;
    if (base_width, base_height) != (layout.base_width, layout.base_height) || frame_override != layout.frame_override {
        return Err(bad(command, "native frame layout and film base disagree"));
    }
    let frame = if frame_override { &meta["settings"]["frame"] } else { &meta["settings"] };
    if frame["width"].as_u64() != Some(u64::from(q.settings.width)) || frame["height"].as_u64() != Some(u64::from(q.settings.height)) {
        return Err(bad(command, "native sequence format needs explicit reconciliation"));
    }
    if !frame_override && (q.settings.width, q.settings.height) != (base_width, base_height) {
        return Err(bad(command, "stale film defaults need their own native import proof"));
    }
    Ok((layout, meta, old.is_some()))
}
fn save(p: &mut Project, id: ItemId, q: Sequence, layout: FrameLayout, meta: Value, command: &str) -> Result<()> {
    q.check().map_err(EngineError::Other)?;
    let item = p.item_mut(id).ok_or(EngineError::NoSequence)?;
    item.kind = ItemKind::Sequence(std::sync::Arc::new(q));
    item.metadata.insert(FRAME_LAYOUT_KEY.into(), serde_json::to_string(&layout).map_err(|e| bad(command, e.to_string()))?);
    // A semantic no-op must not reorder opaque editorial JSON or manufacture
    // a changed cut. Only actual setting changes replace this existing string.
    let same = item.metadata.get(EDITORIAL).and_then(|raw| serde_json::from_str::<Value>(raw).ok()).as_ref() == Some(&meta);
    if !same {
        item.metadata.insert(EDITORIAL.into(), serde_json::to_string(&meta).map_err(|e| bad(command, e.to_string()))?);
    }
    Ok(())
}
/// A newly placed picture has centred Motion at 100%, even when its source
/// dimensions differ from the canvas. Establish contain fit and its existing
/// layout representation together, before any saved pose or frame override.
/// Arbitrary existing Motion is never adopted or overwritten by this command.
pub(crate) fn initialize(s: &mut Session, params: &Value) -> Result<Value> {
    let i: InitializeIntent = serde_json::from_value(params.clone()).map_err(|e| bad(INITIALIZE, e.to_string()))?;
    let id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    s.edit("Initialize picture layout", move |p, _| {
        let (layout, meta, present) = context(p, id, i.base_width, i.base_height, INITIALIZE)?;
        if present || layout.frame_override {
            return Err(bad(INITIALIZE, "picture layout initialization needs an uninitialized base canvas"));
        }
        let mut q = p.sequence(id).ok_or(EngineError::NoSequence)?.clone();
        let mut poses = vec![];
        for track in &q.video_tracks {
            for c in &track.items {
                if track.locked || c.identity.is_none() || Reframe::read(c).map_err(|e| bad(INITIALIZE, e))?.is_some() {
                    return Err(bad(INITIALIZE, "picture layout initialization needs unlocked identified unposed pictures"));
                }
                let pose = layout.pose(p, &q, c, None).map_err(|e| bad(INITIALIZE, e))?;
                check_motion(c, PicturePose { scale: 100.0, ..pose }, INITIALIZE)?;
                poses.push((c.id, pose));
            }
        }
        for (clip, pose) in poses {
            install_motion(q.find_item_mut(clip).ok_or_else(|| bad(INITIALIZE, "picture disappeared"))?.1, pose, INITIALIZE)?;
        }
        save(p, id, q, layout, meta, INITIALIZE)?;
        Ok(json!({"layout":layout}))
    })
}
pub(crate) fn reframe(s: &mut Session, params: &Value) -> Result<Value> {
    let i: ReframeIntent = serde_json::from_value(params.clone()).map_err(|e| bad(RF, e.to_string()))?;
    if let Some(r) = i.reframe {
        r.check().map_err(|e| bad(RF, e))?;
    }
    let id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let (old, _, _) = context(&s.project, id, i.base_width, i.base_height, RF)?;
    let q = s.project.sequence(id).ok_or(EngineError::NoSequence)?;
    let (track, c) = q.find_item(ClipId(i.clip)).ok_or_else(|| bad(RF, "unknown picture clip"))?;
    if q.track(track).is_none_or(|t| t.kind != TrackKind::Video || t.locked) || c.identity.is_none() {
        return Err(bad(RF, "reframing needs an unlocked identified picture"));
    }
    let previous = Reframe::read(c).map_err(|e| bad(RF, e))?;
    check_motion(c, old.pose(&s.project, q, c, previous).map_err(|e| bad(RF, e))?, RF)?;
    if previous == i.reframe {
        return Ok(json!({"clip":i.clip,"reframe":i.reframe}));
    }
    s.edit("Reframe picture", move |p, _| {
        let (layout, meta, _) = context(p, id, i.base_width, i.base_height, RF)?;
        let mut q = p.sequence(id).ok_or(EngineError::NoSequence)?.clone();
        let (track, c) = q.find_item(ClipId(i.clip)).ok_or_else(|| bad(RF, "unknown picture clip"))?;
        if q.track(track).is_none_or(|t| t.kind != TrackKind::Video || t.locked) || c.identity.is_none() {
            return Err(bad(RF, "reframing needs an unlocked identified picture"));
        }
        check_motion(c, layout.pose(p, &q, c, Reframe::read(c).map_err(|e| bad(RF, e))?).map_err(|e| bad(RF, e))?, RF)?;
        let pose = layout.pose(p, &q, c, i.reframe).map_err(|e| bad(RF, e))?;
        let c = q.find_item_mut(ClipId(i.clip)).ok_or_else(|| bad(RF, "picture disappeared"))?.1;
        install_motion(c, pose, RF)?;
        let annotations = &mut c.identity.as_mut().ok_or_else(|| bad(RF, "picture identity disappeared"))?.annotations;
        if let Some(r) = i.reframe {
            annotations.insert(REFRAME_KEY.into(), serde_json::to_string(&r).map_err(|e| bad(RF, e.to_string()))?);
        } else {
            annotations.remove(REFRAME_KEY);
        }
        save(p, id, q, layout, meta, RF)?;
        Ok(json!({"clip":i.clip,"reframe":i.reframe}))
    })
}
pub(crate) fn frame(s: &mut Session, params: &Value) -> Result<Value> {
    let i: FrameIntent = serde_json::from_value(params.clone()).map_err(|e| bad(FRAME, e.to_string()))?;
    let size = match (i.width, i.height) {
        (None, None) => None,
        (Some(w), Some(h)) if (320..=7680).contains(&w) && (320..=7680).contains(&h) && w.is_multiple_of(2) && h.is_multiple_of(2) => Some((w, h)),
        _ => return Err(bad(FRAME, "frame needs two even dimensions in 320..7680, or neither to clear")),
    };
    let id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let (layout, meta, _) = context(&s.project, id, i.base_width, i.base_height, FRAME)?;
    let q = s.project.sequence(id).ok_or(EngineError::NoSequence)?;
    let needs_clear = size.is_none() && meta["settings"].get("frame").is_some();
    if !needs_clear
        && layout.frame_override == size.is_some()
        && size.unwrap_or((layout.base_width, layout.base_height)) == (q.settings.width, q.settings.height)
    {
        return Ok(json!({"frame":size.map(|(width,height)|json!({"width":width,"height":height}))}));
    }
    s.edit("Set sequence picture frame", move |p, _| {
        let (old, mut meta, _) = context(p, id, i.base_width, i.base_height, FRAME)?;
        let mut q = p.sequence(id).ok_or(EngineError::NoSequence)?.clone();
        for track in &q.video_tracks {
            for c in &track.items {
                check_motion(c, old.pose(p, &q, c, Reframe::read(c).map_err(|e| bad(FRAME, e))?).map_err(|e| bad(FRAME, e))?, FRAME)?;
            }
        }
        let layout = FrameLayout { frame_override: size.is_some(), ..old };
        let (w, h) = size.unwrap_or((layout.base_width, layout.base_height));
        q.settings.width = w;
        q.settings.height = h;
        let mut poses = vec![];
        for track in &q.video_tracks {
            for c in &track.items {
                poses.push((c.id, layout.pose(p, &q, c, Reframe::read(c).map_err(|e| bad(FRAME, e))?).map_err(|e| bad(FRAME, e))?));
            }
        }
        for (id, pose) in poses {
            install_motion(q.find_item_mut(id).ok_or_else(|| bad(FRAME, "picture disappeared"))?.1, pose, FRAME)?;
        }
        let settings = meta["settings"].as_object_mut().ok_or_else(|| bad(FRAME, "sequence settings disappeared"))?;
        if size.is_some() {
            settings.insert("frame".into(), json!({"width":w,"height":h}));
        } else {
            settings.remove("frame");
        }
        save(p, id, q, layout, meta, FRAME)?;
        Ok(json!({"frame":size.map(|(width,height)|json!({"width":width,"height":height}))}))
    })
}
