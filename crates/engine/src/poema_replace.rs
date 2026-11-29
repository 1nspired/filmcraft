//! Exact source replacement; record geometry, speed and original evidence stay native.
use crate::{Result, Session, commands::bad};
use filmcraft_project::{ClipId, ItemId, TrackItem, TrackKind};
use filmcraft_time::{FrameRate, Tick};
use serde::Deserialize;
use serde_json::{Value, json};
const CMD: &str = "poema.replacePicture";
const EDITORIAL: &str = "poema.editorial.v1";
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Intent {
    clip: u64,
    item: u64,
    source_in: String,
    source_out: String,
    mode: Mode,
}
#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Mode {
    Replace,
    Angle,
}
fn tick(value: &str) -> Result<Tick> {
    if value.len() > 32 {
        return Err(bad(CMD, "source tick string too long"));
    }
    let n = value.parse::<i64>().map_err(|_| bad(CMD, "source bounds must be decimal tick strings"))?;
    if !(0..=Tick::MAX.0).contains(&n) {
        return Err(bad(CMD, "source outside native range"));
    }
    Ok(Tick(n))
}
/// Used by both the explicit agent door and the existing human replacement commands.
/// Identity-less FilmCraft clips retain exactly their ordinary behavior.
pub(crate) fn carry(clip: &mut TrackItem, source_in: Tick, rate: Option<FrameRate>, human: bool, replace_editorial: bool) -> Result<bool> {
    let Some(identity) = clip.identity.as_mut() else { return Ok(false) };
    let delta = source_in.0.checked_sub(clip.source_in.0).ok_or_else(|| bad(CMD, "carrier delta overflow"))?;
    identity.offset_carrier(Tick(delta)).map_err(|e| bad(CMD, e))?;
    if identity.annotations.contains_key("poema.snapshotClock.v1") {
        let rate = rate.ok_or_else(|| bad(CMD, "replacement source clock unavailable"))?;
        let clock = json!({"schema":1,"num":rate.num,"den":rate.den});
        let prior: Value = serde_json::from_str(&identity.annotations["poema.snapshotClock.v1"]).map_err(|_| bad(CMD, "invalid source clock"))?;
        if prior != clock {
            identity.annotations.insert("poema.snapshotClock.v1".into(), clock.to_string());
        }
    }
    let Some(raw) = identity.annotations.get(EDITORIAL) else { return Ok(false) };
    let mut editorial: Value = serde_json::from_str(raw).map_err(|_| bad(CMD, "invalid editorial annotation"))?;
    let original = editorial.clone();
    if editorial["schema"] != 1 {
        return Err(bad(CMD, "unknown editorial annotation"));
    }
    if !replace_editorial {
        return Ok(editorial["fields"].as_array().is_some_and(|a| a.iter().any(|x| x == "name")));
    }
    let fields = editorial["fields"].as_array_mut().ok_or_else(|| bad(CMD, "editorial fields missing"))?;
    let keep_name = fields.iter().any(|x| x == "name");
    fields.retain(|x| x != "bite");
    for key in ["transcript_span", "rationale"] {
        if !fields.iter().any(|x| x == key) {
            fields.push(json!(key));
        }
    }
    if human {
        for key in ["author", "pinned"] {
            if !fields.iter().any(|x| x == key) {
                fields.push(json!(key));
            }
        }
    }
    let props = editorial["props"].as_object_mut().ok_or_else(|| bad(CMD, "editorial props missing"))?;
    props.remove("bite");
    props.insert("transcript_span".into(), Value::Null);
    if props.get("rationale").is_none_or(|v| v.is_null() || v == "") {
        props.insert("rationale".into(), Value::Null);
    }
    if human {
        props.insert("author".into(), json!("human"));
        identity.protection = Some("human".into());
    }
    if editorial != original {
        identity.annotations.insert(EDITORIAL.into(), editorial.to_string());
    }
    Ok(keep_name)
}
/// Adopt only aliases already registered in this Poema project's native catalog.
/// This runs inside the same clone-and-check as a human source replacement.
pub(crate) fn reconcile_human(project: &mut filmcraft_project::Project, before: &filmcraft_project::Project, sequence: ItemId, human: bool) -> Result<()> {
    if !human {
        return Ok(());
    }
    let Some(raw) = project.item(sequence).and_then(|i| i.metadata.get(EDITORIAL)) else { return Ok(()) };
    let mut meta: Value = serde_json::from_str(raw).map_err(|_| bad(CMD, "invalid native editorial aliases"))?;
    let Some(project_id) = meta.get("project_id").and_then(Value::as_str).map(str::to_owned) else { return Ok(()) };
    let Some(q) = project.sequence(sequence) else { return Ok(()) };
    let Some(old) = before.sequence(sequence) else { return Ok(()) };
    let changed: std::collections::BTreeSet<_> = q
        .all_tracks()
        .flat_map(|t| &t.items)
        .filter(|clip| {
            clip.identity.as_ref().is_some_and(|i| i.annotations.contains_key(EDITORIAL))
                && old.find_item(clip.id).is_some_and(|(_, prior)| prior.item != clip.item)
        })
        .map(|clip| clip.item)
        .collect();
    if changed.is_empty() {
        return Ok(());
    }
    if meta["schema"] != 1 {
        return Err(bad(CMD, "unknown native editorial aliases"));
    }
    for item in changed {
        let address = item.0.to_string();
        if meta["assets"].get(&address).and_then(Value::as_str).is_some() {
            continue;
        }
        let mut aliases = std::collections::BTreeSet::new();
        for row in project.items.values() {
            let Some(raw) = row.metadata.get(EDITORIAL) else { continue };
            let candidate: Value = serde_json::from_str(raw).map_err(|_| bad(CMD, "invalid native catalog aliases"))?;
            if candidate["schema"] == 1
                && candidate["project_id"] == project_id
                && let Some(alias) = candidate["assets"].get(&address).and_then(Value::as_str)
            {
                aliases.insert(alias.to_owned());
            }
        }
        if aliases.len() != 1 {
            return Err(bad(CMD, "Poema replacement source needs one registered native catalog alias"));
        }
        let alias = aliases.into_iter().next().ok_or_else(|| bad(CMD, "native source alias disappeared"))?;
        meta["assets"].as_object_mut().ok_or_else(|| bad(CMD, "native source alias table missing"))?.insert(address, Value::String(alias));
    }
    project.item_mut(sequence).ok_or_else(|| bad(CMD, "native sequence disappeared"))?.metadata.insert(EDITORIAL.into(), meta.to_string());
    Ok(())
}
pub(crate) fn set(s: &mut Session, p: &Value) -> Result<Value> {
    let i: Intent = serde_json::from_value(p.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    let source_in = tick(&i.source_in)?;
    let source_out = tick(&i.source_out)?;
    if source_out <= source_in {
        return Err(bad(CMD, "need positive source interval"));
    }
    let item = s.project.item(ItemId(i.item)).ok_or_else(|| bad(CMD, "unknown replacement source"))?.clone();
    let media = item.as_media().ok_or_else(|| bad(CMD, "need file picture"))?;
    if !matches!(media.media, filmcraft_project::MediaRef::File { .. }) || media.interpret.frame_rate.is_some() {
        return Err(bad(CMD, "need uninterpreted file picture"));
    }
    let video = media.info.video.as_ref().ok_or_else(|| bad(CMD, "source has no picture"))?;
    let still = media.info.kind == filmcraft_media::MediaKind::Still;
    let rate = if still { s.sequence_rate() } else { video.frame_rate };
    let human = !s.agent_bridge.staging;
    s.edit_sequence("Replace picture source", |q, ctx, _| {
        let (tid, clip) = q.find_item(ClipId(i.clip)).ok_or_else(|| bad(CMD, "unknown clip"))?;
        let track = q.track(tid).ok_or_else(|| bad(CMD, "unknown track"))?;
        if track.locked
            || track.kind != TrackKind::Video
            || (clip.link.is_some() && i.mode != Mode::Angle)
            || clip.group.is_some()
            || clip.reverse
            || clip.frame_hold.is_some()
            || clip.multicam.is_some()
        {
            return Err(bad(CMD, "need unlocked unlinked forward picture"));
        }
        let nominal = clip.source_out().0 - clip.source_end_offset.0 - clip.source_in.0;
        let residual = i128::from(source_out.0) - i128::from(source_in.0) - i128::from(nominal);
        if residual.abs() > i128::from(rate.frame_duration().0) {
            return Err(bad(CMD, "replacement source rounding exceeds one source frame; record duration and speed must stay unchanged"));
        }
        let end = (ctx.media_duration)(item.id);
        if source_in < (ctx.media_start)(item.id) || end.is_some_and(|end| source_out > end) || end.is_none() && !still {
            return Err(bad(CMD, "replacement exceeds available media or its duration is unavailable"));
        }
        let (_, clip) = q.find_item_mut(ClipId(i.clip)).ok_or_else(|| bad(CMD, "unknown clip"))?;
        let keep_name = carry(clip, source_in, Some(rate), human, i.mode == Mode::Replace)?;
        clip.item = item.id;
        if !keep_name {
            clip.name = item.name.clone();
        }
        clip.source_in = source_in;
        clip.set_source_out(source_out);
        q.check().map_err(crate::EngineError::Other)?;
        Ok(())
    })?;
    Ok(json!({"clip":i.clip,"item":i.item,"sourceIn":i.source_in,"sourceOut":i.source_out}))
}

#[cfg(test)]
mod tests {
    // Original synthetic metadata fixtures by @1nspired; no media files are read.
    use super::*;
    use filmcraft_project::{ClipIdentity, HandoffSpan, ItemKind, MediaRef, SequenceSettings};
    use filmcraft_time::{TICKS_PER_SECOND, TimeRange};
    use std::{collections::BTreeMap, sync::Arc};
    const CLOCK: &str = "poema.snapshotClock.v1";
    fn fixture(linked: bool) -> (Session, ClipId, ItemId) {
        let mut s = Session::default();
        let (mut p, _) = crate::demo::demo_project(&s.media);
        let sources: Vec<_> = p.items.values().filter(|i| i.has_video() && i.as_media().is_some()).map(|i| i.id).take(2).collect();
        for item in p.items.values_mut() {
            if let ItemKind::Media(m) = &mut item.kind {
                m.media = MediaRef::File { path: format!("synthetic-source-{}.mov", item.id.0) };
                if m.info.video.is_some() {
                    m.info.kind = filmcraft_media::MediaKind::Movie;
                }
            }
        }
        let rate = FrameRate::FPS_24;
        let q = p.new_sequence("Original source evidence", SequenceSettings { frame_rate: rate, ..Default::default() }, 1, 1, None);
        let range = TimeRange::new(Tick(2 * TICKS_PER_SECOND), Tick(2 * TICKS_PER_SECOND));
        let mut picture = p.make_track_item(sources[0], TrackKind::Video, Tick::ZERO, range, rate).unwrap();
        let mut sound = p.make_track_item(sources[0], TrackKind::Audio, Tick::ZERO, range, rate).unwrap();
        for effect in &mut picture.effects {
            filmcraft_project::resolve_auto_points(effect, (1920, 1080), (1920, 1080));
        }
        if linked {
            let id = p.next_id;
            p.next_id += 1;
            picture.link = Some(id);
            sound.link = Some(id);
        }
        let source_rate = p.item(sources[0]).unwrap().as_media().unwrap().info.video.as_ref().unwrap().frame_rate;
        picture.name = "Editorial picture name".into();
        picture.identity = Some(Box::new(ClipIdentity {
            id: "c_source".into(), parent: Some("original-parent".into()), protection: None,
            annotations: BTreeMap::from([
                (CLOCK.into(), json!({"schema":1,"num":source_rate.num,"den":source_rate.den}).to_string()),
                (EDITORIAL.into(), json!({"schema":1,"fields":["name","transcript_span","rationale","bite","author"],"props":{"name":"Editorial picture name","transcript_span":{"fixture":"old words"},"rationale":"Keep this context","bite":{"fixture":"old decision"},"author":"agent"}}).to_string())
            ]),
            handoff_spans: vec![HandoffSpan { carrier: "poema:sel_original poema:bite_original_part".into(), source_in: range.start, source_out: range.end() }], handoff_offset: Tick::ZERO,
        }));
        let id = picture.id;
        let sequence = p.sequence_mut(q).unwrap();
        sequence.video_tracks[0].items.push(picture);
        sequence.audio_tracks[0].items.push(sound);
        s.project = Arc::new(p);
        s.state.active_sequence = Some(q);
        (s, id, sources[1])
    }
    fn intent(clip: ClipId, item: ItemId, mode: &str) -> Value {
        json!({"clip":clip.0,"item":item.0,"sourceIn":(3*TICKS_PER_SECOND).to_string(),"sourceOut":(5*TICKS_PER_SECOND).to_string(),"mode":mode})
    }
    #[test]
    fn exact_picture_replacement_matches_independent_full_project_and_one_native_undo() {
        for (mode, linked, still) in [("replace", false, false), ("angle", false, false), ("angle", true, false), ("replace", false, true)] {
            let (mut s, id, item) = fixture(linked);
            if still {
                let ItemKind::Media(m) = &mut Arc::make_mut(&mut s.project).item_mut(item).unwrap().kind else { panic!("fixture media") };
                m.info.kind = filmcraft_media::MediaKind::Still;
                m.info.duration = Tick::ZERO;
                m.info.audio_streams.clear();
            }
            let before = s.project.clone();
            let q = s.state.active_sequence.unwrap();
            let rate = if still { s.sequence_rate() } else { s.project.item(item).unwrap().as_media().unwrap().info.video.as_ref().unwrap().frame_rate };
            let mut expected = (*before).clone();
            let c = expected.sequence_mut(q).unwrap().find_item_mut(id).unwrap().1;
            c.item = item;
            c.source_in = Tick(3 * TICKS_PER_SECOND);
            c.set_source_out(Tick(5 * TICKS_PER_SECOND));
            let identity = c.identity.as_mut().unwrap();
            identity.handoff_offset = Tick(TICKS_PER_SECOND);
            identity.annotations.insert(CLOCK.into(), json!({"schema":1,"num":rate.num,"den":rate.den}).to_string());
            if mode == "replace" {
                identity.protection = Some("human".into());
                identity.annotations.insert(EDITORIAL.into(), json!({"schema":1,"fields":["name","transcript_span","rationale","author","pinned"],"props":{"name":"Editorial picture name","transcript_span":null,"rationale":"Keep this context","author":"human"}}).to_string());
            }
            s.execute(CMD, intent(id, item, mode)).unwrap();
            assert_eq!(*s.project, expected, "{mode}/{linked}");
            assert_eq!(s.active_sequence().unwrap().audio_tracks, before.sequence(q).unwrap().audio_tracks, "linked sound stays on its original recording");
            s.execute("edit.undo", json!({})).unwrap();
            assert!(Arc::ptr_eq(&s.project, &before));
            s.execute("edit.redo", json!({})).unwrap();
            assert_eq!(*s.project, expected);
        }
    }
    #[test]
    fn source_replacement_rejects_bad_bounds_locked_linked_and_unproved_intents_atomically() {
        let (mut s, id, item) = fixture(false);
        let basis = s.project.clone();
        let p = intent(id, item, "replace");
        for (key, value) in [
            ("item", json!(u64::MAX)),
            ("sourceIn", json!("-1")),
            ("sourceOut", json!("999999999999999999999999999999999999")),
            ("sourceOut", json!((4 * TICKS_PER_SECOND).to_string())),
            ("mode", json!("guess")),
            ("extra", json!(true)),
        ] {
            let mut bad = p.clone();
            bad[key] = value;
            assert!(s.execute(CMD, bad).is_err(), "{key}");
            assert!(Arc::ptr_eq(&s.project, &basis));
        }
        for kind in ["lock", "link", "group", "reverse"] {
            let (mut s, id, item) = fixture(false);
            let q = s.state.active_sequence.unwrap();
            let track = &mut Arc::make_mut(&mut s.project).sequence_mut(q).unwrap().video_tracks[0];
            match kind {
                "lock" => track.locked = true,
                "link" => track.items[0].link = Some(900),
                "group" => track.items[0].group = Some(900),
                _ => track.items[0].reverse = true,
            }
            let before = s.project.clone();
            assert!(s.execute(CMD, intent(id, item, "replace")).is_err(), "{kind}");
            assert!(Arc::ptr_eq(&s.project, &before));
        }
    }
    #[test]
    fn guarded_source_replacement_is_one_private_commit_and_a_bad_suffix_never_publishes() {
        let (mut s, id, item) = fixture(false);
        let before = s.project.clone();
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        let op = json!({"command":CMD,"params":intent(id,item,"angle")});
        let preview = s.execute("agent.preview", json!({"token":read["token"],"operations":[op.clone()]})).unwrap();
        assert!(Arc::ptr_eq(&s.project, &before));
        let applied = s.execute("agent.commitPreview", json!({"token":read["token"],"preview":preview["preview"]})).unwrap();
        assert_eq!(applied["changed"], true);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(*s.project, *before);
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        assert!(s.execute("agent.preview", json!({"token":read["token"],"operations":[op,{"command":CMD,"params":{"clip":0}}]})).is_err());
        assert_eq!(*s.project, *before);
    }
    #[test]
    fn human_bin_replacement_adopts_only_a_registered_alias_in_the_same_undo() {
        for registered in [true, false] {
            let (mut s, id, item) = fixture(false);
            let q = s.state.active_sequence.unwrap();
            let prior = s.active_sequence().unwrap().video_tracks[0].items[0].item;
            let settings = s.active_sequence().unwrap().settings.clone();
            let metadata = json!({"schema":1,"project_id":"p_source","sequence_id":"q_source","root":{"version":1},"settings":{"width":settings.width,"height":settings.height,"fps":settings.frame_rate.as_f64()},"fields":["version"],"tracks":{},"assets":{prior.0.to_string():"A"},"links":{}});
            s.execute("poema.setSequenceMetadata", json!({"metadata":metadata})).unwrap();
            let p = Arc::make_mut(&mut s.project);
            let catalog = p.new_sequence("Source catalog", Default::default(), 0, 0, None);
            let aliases = if registered { json!({item.0.to_string():"B"}) } else { json!({}) };
            p.item_mut(catalog).unwrap().metadata.insert(EDITORIAL.into(), json!({"schema":1,"project_id":"p_source","assets":aliases}).to_string());
            let before = s.project.clone();
            let depth = s.history.undo.len();
            let result = s.execute("clip.replaceFromBin", json!({"clips":[id.0],"item":item.0}));
            if registered {
                result.unwrap();
                let meta: Value = serde_json::from_str(&s.project.item(q).unwrap().metadata[EDITORIAL]).unwrap();
                assert_eq!(meta["assets"][item.0.to_string()], "B");
                assert_eq!(s.history.undo.len(), depth + 1);
                assert_eq!(s.active_sequence().unwrap().audio_tracks, before.sequence(q).unwrap().audio_tracks);
                assert_eq!(s.active_sequence().unwrap().video_tracks[0].items[0].identity.as_ref().unwrap().handoff_offset, Tick(-2 * TICKS_PER_SECOND));
                s.execute("edit.undo", json!({})).unwrap();
                assert!(Arc::ptr_eq(&s.project, &before));
            } else {
                assert!(result.is_err());
                assert!(Arc::ptr_eq(&s.project, &before));
                assert_eq!(s.history.undo.len(), depth);
            }
        }
    }
    #[test]
    fn unchanged_carrier_preserves_annotation_bytes_and_does_not_invent_an_edit() {
        let (mut s, _, _) = fixture(false);
        let sequence = s.state.active_sequence.unwrap();
        let clip = &mut Arc::make_mut(&mut s.project).sequence_mut(sequence).unwrap().video_tracks[0].items[0];
        let identity = clip.identity.as_mut().unwrap();
        identity.annotations.insert("poema.snapshotClock.v1".into(), "{\"schema\":1,\"num\":24,\"den\":1}".into());
        identity.annotations.insert(EDITORIAL.into(), "{\"schema\":1,\"fields\":[\"name\",\"transcript_span\",\"rationale\",\"author\"],\"props\":{\"author\":\"agent\",\"rationale\":null,\"transcript_span\":null}}".into());
        let prior = clip.identity.clone();
        let source = clip.source_in;
        carry(clip, source, Some(FrameRate::FPS_24), false, true).unwrap();
        assert_eq!(clip.identity, prior);
    }
    #[test]
    fn source_frame_residue_stays_exact_without_changing_record_duration_or_speed() {
        let (base, _, item) = fixture(false);
        let frame = base.project.item(item).unwrap().as_media().unwrap().info.video.as_ref().unwrap().frame_rate.frame_duration();
        for residue in [-frame.0 / 2, 1, frame.0 / 2] {
            let (mut s, id, item) = fixture(false);
            let q = s.state.active_sequence.unwrap();
            let before = s.project.clone();
            let old = before.sequence(q).unwrap().find_item(id).unwrap().1.clone();
            let mut p = intent(id, item, "angle");
            p["sourceOut"] = json!((5 * TICKS_PER_SECOND + residue).to_string());
            s.execute(CMD, p).unwrap();
            let c = s.active_sequence().unwrap().find_item(id).unwrap().1;
            assert_eq!(c.source_out(), Tick(5 * TICKS_PER_SECOND + residue));
            assert_eq!(c.source_end_offset, Tick(residue));
            assert_eq!((c.start, c.duration, c.speed), (old.start, old.duration, old.speed));
            assert_eq!(c.identity.as_ref().unwrap().handoff_spans, old.identity.as_ref().unwrap().handoff_spans);
            let mut restored = (*s.project).clone();
            *restored.sequence_mut(q).unwrap().find_item_mut(id).unwrap().1 = old;
            assert_eq!(restored, *before);
            s.execute("edit.undo", json!({})).unwrap();
            assert!(Arc::ptr_eq(&s.project, &before));
        }
        let (mut s, id, item) = fixture(false);
        let before = s.project.clone();
        let mut p = intent(id, item, "angle");
        p["sourceOut"] = json!((5 * TICKS_PER_SECOND + frame.0 + 1).to_string());
        assert!(s.execute(CMD, p).is_err());
        assert!(Arc::ptr_eq(&s.project, &before));
    }
}
