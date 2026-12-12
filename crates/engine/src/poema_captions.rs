//! Exact positive caption intervals, native text and bounded editorial evidence.
//! Geometry/text belong to Caption; basis values only refuse stale annotations.
use crate::{EngineError, Result, Session, commands::bad};
use filmcraft_project::{Caption, CaptionFormat, CaptionStyle, ClipId, ItemId, Project, Sequence, TrackId};
use filmcraft_time::Tick;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
const CMD: &str = "poema.importCaptions";
pub(crate) const KEY: &str = "poema.captionItems.v1";
const PICTURE_KEY: &str = "poema.captionPicture.v1";
// Export can distinguish saved cues from cues left behind by a picture edit.
// IDs of clip instances are deliberately absent: copying a cut keeps its basis.
fn picture_basis(q: &Sequence) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"poema.captionPicture.v1\0");
    hash.update(q.settings.frame_rate.num.to_le_bytes());
    hash.update(q.settings.frame_rate.den.to_le_bytes());
    let clips = q.video_tracks.first().map(|t| t.items.as_slice()).unwrap_or_default();
    hash.update((clips.len() as u64).to_le_bytes());
    for c in clips {
        hash.update(c.item.0.to_le_bytes());
        for value in [c.start.0, c.duration.0, c.source_in.0, c.source_end_offset.0] {
            hash.update(value.to_le_bytes());
        }
        hash.update(c.speed.to_le_bytes());
        hash.update([u8::from(c.enabled)]);
    }
    format!("{:x}", hash.finalize())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cue {
    start: String,
    end: String,
    text: String,
    fields: Vec<String>,
    props: BTreeMap<String, Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Track {
    track: u64,
    cues: Vec<Cue>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Import {
    tracks: Vec<Track>,
}
#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Alias {
    fields: Vec<String>,
    props: BTreeMap<String, Value>,
    basis_start: String,
    basis_end: String,
    basis_text: String,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct State {
    schema: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin: Option<String>,
    tracks: BTreeMap<String, BTreeMap<String, Alias>>,
}
fn same_alias(a: &Alias, b: &Alias) -> bool {
    let fields: BTreeSet<_> = a.fields.iter().collect();
    fields.len() == a.fields.len()
        && fields == b.fields.iter().collect::<BTreeSet<_>>()
        && a.props == b.props
        && a.basis_start == b.basis_start
        && a.basis_end == b.basis_end
        && a.basis_text == b.basis_text
}
fn tick(v: &str) -> Result<Tick> {
    let n = v.parse::<i64>().map_err(|_| bad(CMD, "need canonical caption tick strings"))?;
    if n.to_string() != v || !(0..=Tick::MAX.0).contains(&n) {
        return Err(bad(CMD, "caption exceeds supported time bounds"));
    }
    Ok(Tick(n))
}
fn literal(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

pub(crate) fn owned_tracks(project: &Project, sequence: ItemId) -> Result<BTreeSet<TrackId>> {
    let Some(raw) = project.item(sequence).and_then(|item| item.metadata.get(KEY)) else { return Ok(BTreeSet::new()) };
    let state: State = serde_json::from_str(raw).map_err(|_| bad(CMD, "invalid existing caption evidence"))?;
    if state.schema != 1 || state.origin.as_deref().is_some_and(|s| s != "poema-caption-v1") {
        return Err(bad(CMD, "unknown caption evidence schema"));
    }
    state
        .tracks
        .keys()
        .map(|id| id.parse::<u64>().ok().filter(|n| n.to_string() == *id).map(TrackId).ok_or_else(|| bad(CMD, "invalid caption evidence track")))
        .collect()
}

pub(crate) fn ripple_foreign(project: &Project, sequence: ItemId, q: &mut Sequence, at: Tick, delta: Tick, ctx: &mut filmcraft_edit::EditCtx) -> Result<()> {
    let owned = owned_tracks(project, sequence)?;
    for track in q.caption_tracks.iter_mut().filter(|t| t.sync_lock && !owned.contains(&t.id)) {
        if track.locked {
            let mut probe = track.clone();
            filmcraft_edit::captions::ripple_track(&mut probe, at, delta, ctx);
            if probe != *track {
                return Err(EngineError::Other(format!("Caption track \"{}\" is locked. Unlock it before this ripple edit.", track.name)));
            }
        } else {
            filmcraft_edit::captions::ripple_track(track, at, delta, ctx);
        }
    }
    Ok(())
}
/// Clip deletion already owns caption extraction. Carry only the evidence clock
/// and surviving identities with that native result; never change cue words,
/// styles or foreign tracks. An unproved prior namespace stays unproved without
/// preventing the person's edit.
pub(crate) fn reconcile_deletion(project: &mut Project, before: &Project, sequence: ItemId) -> Result<()> {
    let Some(raw) = before.item(sequence).and_then(|item| item.metadata.get(KEY)) else { return Ok(()) };
    if raw.len() > 256 * 1024 {
        return Ok(());
    }
    let Ok(mut state) = serde_json::from_str::<State>(raw) else { return Ok(()) };
    if state.schema != 1 || state.origin.as_deref().is_some_and(|s| s != "poema-caption-v1") || state.tracks.len() > 8 {
        return Ok(());
    }
    let prior = before.sequence(sequence).ok_or(EngineError::NoSequence)?;
    let current = project.sequence(sequence).ok_or(EngineError::NoSequence)?;
    let mut changed = false;
    for (id, aliases) in &mut state.tracks {
        let Ok(number) = id.parse::<u64>() else { continue };
        if number.to_string() != *id {
            continue;
        }
        let (Some(old), Some(now)) = (prior.caption_track(TrackId(number)), current.caption_track(TrackId(number))) else { continue };
        let old_by_id: BTreeMap<_, _> = old.captions.iter().map(|cue| (cue.id, cue)).collect();
        if old.captions.len() > 2048
            || aliases.len() != old.captions.len()
            || old.captions.iter().any(|cue| {
                aliases.get(&cue.id.0.to_string()).is_none_or(|a| a.basis_start != cue.start.0.to_string() || a.basis_end != cue.end().0.to_string())
            })
            || now.captions.iter().any(|cue| {
                old_by_id.get(&cue.id).is_none_or(|old| {
                    let mut expected = (**old).clone();
                    expected.start = cue.start;
                    expected.duration = cue.duration;
                    expected != *cue
                })
            })
        {
            continue;
        }
        let surviving: BTreeSet<_> = now.captions.iter().map(|cue| cue.id.0.to_string()).collect();
        let mut next = aliases.clone();
        next.retain(|id, _| surviving.contains(id));
        for cue in &now.captions {
            if let Some(alias) = next.get_mut(&cue.id.0.to_string()) {
                alias.basis_start = cue.start.0.to_string();
                alias.basis_end = cue.end().0.to_string();
            }
        }
        if next != *aliases {
            *aliases = next;
            changed = true;
        }
    }
    if changed {
        let Ok(raw) = serde_json::to_string(&state) else { return Ok(()) };
        if raw.len() <= 256 * 1024 {
            project.item_mut(sequence).ok_or(EngineError::NoSequence)?.metadata.insert(KEY.into(), raw);
        }
    }
    Ok(())
}
pub(crate) fn import(s: &mut Session, params: &Value) -> Result<Value> {
    write(s, params, false)
}
pub(crate) fn replace(s: &mut Session, params: &Value) -> Result<Value> {
    write(s, params, true)
}
fn write(s: &mut Session, params: &Value, replace: bool) -> Result<Value> {
    let r: Import = serde_json::from_value(params.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    if r.tracks.is_empty() || r.tracks.len() > 8 || r.tracks.iter().map(|t| t.cues.len()).sum::<usize>() > 2048 {
        return Err(bad(CMD, "need 1..8 tracks and at most 2048 caption items"));
    }
    let seq = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let mut candidate = (*s.project).clone();
    let output = (|| {
        let p = &mut candidate;
        let prior: Option<State> = p
            .item(seq)
            .and_then(|i| i.metadata.get(KEY))
            .map(|raw| serde_json::from_str(raw).map_err(|_| bad(CMD, "invalid existing caption evidence")))
            .transpose()?;
        if replace {
            let old = prior.as_ref().ok_or_else(|| bad(CMD, "replacement needs native caption evidence"))?;
            let wanted: BTreeSet<_> = r.tracks.iter().map(|t| t.track.to_string()).collect();
            if old.schema != 1
                || old.origin.as_deref().is_some_and(|s| s != "poema-caption-v1")
                || old.tracks.keys().cloned().collect::<BTreeSet<_>>() != wanted
                || p.sequence(seq).is_none_or(|q| !wanted.is_subset(&q.caption_tracks.iter().map(|t| t.id.0.to_string()).collect::<BTreeSet<_>>()))
            {
                return Err(bad(CMD, "replacement needs the complete known caption namespace"));
            }
        }
        if !replace && prior.is_some() {
            return Err(bad(CMD, "caption import needs a fresh editorial namespace"));
        }
        let mut state = State { schema: 1, origin: prior.as_ref().and_then(|v| v.origin.clone()), tracks: BTreeMap::new() };
        let mut tracks = BTreeSet::new();
        for row in r.tracks {
            let tid = TrackId(row.track);
            let track = p.sequence(seq).and_then(|q| q.caption_track(tid)).ok_or_else(|| bad(CMD, "no such native caption track"))?;
            if !tracks.insert(tid)
                || (!replace && !track.captions.is_empty())
                || track.format != CaptionFormat::Subtitle
                || (!replace && track.style != CaptionStyle::default())
                || track.language != "en"
                || !track.enabled
                || track.locked
                || !track.sync_lock
                || !track.vtt_blocks.is_empty()
            {
                return Err(bad(CMD, "caption import needs unique empty default native subtitle tracks"));
            }
            let existing = track.captions.clone();
            let mut previous = Tick::ZERO;
            let mut captions = vec![];
            let mut aliases = BTreeMap::new();
            for cue in row.cues {
                let start = tick(&cue.start)?;
                let end = tick(&cue.end)?;
                let keys: BTreeSet<_> = cue.fields.iter().map(String::as_str).collect();
                if start < previous
                    || end <= start
                    || cue.text.is_empty()
                    || cue.text.len() > 8192
                    || cue.text.contains('\0')
                    || cue.text.contains("{\\")
                    || keys.len() != cue.fields.len()
                    || !["start", "end", "text"].iter().all(|k| keys.contains(k))
                    || keys.iter().any(|k| !["start", "end", "text", "asset", "conf", "low_conf", "fixes"].contains(k))
                    || cue.props.keys().any(|k| !["asset", "conf", "low_conf", "fixes"].contains(&k.as_str()) || !keys.contains(k.as_str()))
                    || keys.iter().filter(|k| !["start", "end", "text"].contains(k)).any(|k| !cue.props.contains_key(*k))
                {
                    return Err(bad(CMD, "need ordered positive literal caption intervals and exact known evidence fields"));
                }
                if cue.props.get("asset").is_some_and(|v| v.as_str().is_none_or(|s| s.is_empty() || s.len() > 160))
                    || cue.props.get("conf").is_some_and(|v| v.as_f64().is_none_or(|v| !v.is_finite() || !(0.0..=1.0).contains(&v)))
                    || cue.props.get("low_conf").is_some_and(|v| !v.is_boolean())
                    || cue.props.get("fixes").is_some_and(|v| {
                        v.as_array().is_none_or(|ids| {
                            ids.len() > 2048
                                || ids.iter().any(|id| id.as_str().is_none_or(|id| id.is_empty() || id.len() > 160))
                                || ids.iter().filter_map(Value::as_str).collect::<BTreeSet<_>>().len() != ids.len()
                        })
                    })
                {
                    return Err(bad(CMD, "invalid caption source/confidence evidence"));
                }
                previous = end;
                let text = literal(&cue.text);
                let alias =
                    Alias { fields: cue.fields, props: cue.props, basis_start: start.0.to_string(), basis_end: end.0.to_string(), basis_text: text.clone() };
                let same = existing.iter().find(|c| {
                    c.start == start
                        && c.end() == end
                        && c.text == text
                        && c.speaker.is_none()
                        && c.cue_id.is_none()
                        && c.settings.is_empty()
                        && prior.as_ref().and_then(|s| s.tracks.get(&row.track.to_string())).and_then(|m| m.get(&c.id.0.to_string())).is_some()
                });
                let alias = same
                    .and_then(|c| prior.as_ref()?.tracks.get(&row.track.to_string())?.get(&c.id.0.to_string()))
                    .filter(|old| same_alias(old, &alias))
                    .cloned()
                    .unwrap_or(alias);
                let id = same.map(|c| c.id).unwrap_or_else(|| ClipId(p.alloc_id()));
                captions.push(Caption { id, start, duration: end - start, text: text.clone(), speaker: None, cue_id: None, settings: String::new() });
                aliases.insert(id.0.to_string(), alias);
            }
            p.sequence_mut(seq).ok_or(EngineError::NoSequence)?.caption_track_mut(tid).ok_or_else(|| bad(CMD, "caption track disappeared"))?.captions =
                captions;
            state.tracks.insert(row.track.to_string(), aliases);
        }
        if replace && prior.as_ref().is_some_and(|old| old.tracks != state.tracks) {
            state.origin = Some("poema-caption-v1".into());
        }
        let raw = serde_json::to_string(&state).map_err(|e| bad(CMD, e.to_string()))?;
        if raw.len() > 256 * 1024 {
            return Err(bad(CMD, "caption evidence exceeds 256 KiB"));
        }
        p.item_mut(seq).ok_or(EngineError::NoSequence)?.metadata.insert(KEY.into(), raw);
        let basis = picture_basis(p.sequence(seq).ok_or(EngineError::NoSequence)?);
        p.item_mut(seq).ok_or(EngineError::NoSequence)?.metadata.insert(PICTURE_KEY.into(), basis);
        Ok(json!({"captions":state.tracks}))
    })()?;
    if candidate == *s.project {
        return Ok(output);
    }
    s.edit(if replace { "Replace derived captions" } else { "Import exact captions" }, move |p, _| {
        *p = candidate;
        Ok(output)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    fn fixture() -> (Session, u64) {
        let mut s = Session::default();
        let (mut p, q) = crate::demo::demo_project(&s.media);
        p.sequence_mut(q).unwrap().caption_tracks.clear();
        s.project = Arc::new(p);
        s.state.active_sequence = Some(q);
        let made = s.execute("captions.newTrack", json!({})).unwrap();
        (s, made["track"].as_u64().unwrap())
    }
    fn cue(start: i64, end: i64, text: &str) -> Value {
        json!({"start":start.to_string(),"end":end.to_string(),"text":text,"fields":["start","end","text","asset","conf","low_conf"],"props":{"asset":"own_source","conf":0.4,"low_conf":true}})
    }
    #[test]
    fn captions_keep_subframe_time_literal_unicode_and_evidence_through_format_undo() {
        let (mut s, track) = fixture();
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let start = 254016000;
        let end = 508032000;
        let text = "<i>Literal</i> &amp; & 中文 🎬\nSecond line";
        let (_, events, _subscription) = s.command_journal.subscribe().unwrap();
        s.execute(CMD, json!({"tracks":[{"track":track,"cues":[cue(start,end,text)]}]})).unwrap();
        let q = s.active_sequence().unwrap();
        let c = &q.caption_track(TrackId(track)).unwrap().captions[0];
        assert_eq!(c.start, Tick(start));
        assert_eq!(c.end(), Tick(end));
        assert!(c.duration < q.frame_rate().frame_duration());
        assert_eq!(c.plain_lines(), text.lines().map(String::from).collect::<Vec<_>>());
        let state: Value = serde_json::from_str(&s.project.item(s.state.active_sequence.unwrap()).unwrap().metadata[KEY]).unwrap();
        assert_eq!(state["tracks"][track.to_string()][c.id.0.to_string()]["props"]["conf"], 0.4);
        assert_eq!(s.history.undo.len(), depth + 1);
        assert_eq!(events.try_recv().unwrap()["command"], CMD);
        assert!(events.try_recv().is_err());
        let bytes = filmcraft_format::try_encode_with_history(&s.project, None, None, false).unwrap();
        assert_eq!(filmcraft_format::decode(&bytes).unwrap().project, *s.project);
        s.execute("edit.undo", json!({})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.project));
        assert_eq!(events.try_recv().unwrap()["command"], "edit.undo");
    }
    #[test]
    fn captions_bad_suffix_cannot_publish_valid_prefix_or_consume_ids() {
        let (mut s, track) = fixture();
        let before = s.project.clone();
        let revision = s.revision;
        let depth = s.history.undo.len();
        let (_, events, _subscription) = s.command_journal.subscribe().unwrap();
        for bad in [
            cue(1, 1, "zero"),
            cue(-1, 2, "negative"),
            cue(1, 4, "overlap"),
            cue(3, 4, ""),
            json!({"start":"03","end":"4","text":"Bad canonical","fields":["start","end","text"],"props":{}}),
            json!({"start":"3","end":"4","text":"Hidden clock","fields":["start","end","text"],"props":{"start":5}}),
        ] {
            assert!(s.execute(CMD, json!({"tracks":[{"track":track,"cues":[cue(0,2,"valid prefix"),bad]}]})).is_err());
            assert!(Arc::ptr_eq(&before, &s.project));
            assert_eq!(s.revision, revision);
            assert_eq!(s.history.undo.len(), depth);
            assert!(events.try_recv().is_err());
        }
    }
    #[test]
    fn captions_unknown_track_duplicate_tracks_and_existing_namespace_refuse_atomically() {
        let (mut s, track) = fixture();
        for tracks in [
            json!([{"track":track,"cues":[cue(0,1,"valid")]},{"track":track,"cues":[]}]),
            json!([{"track":track,"cues":[cue(0,1,"valid")]},{"track":u64::MAX,"cues":[]}]),
        ] {
            let before = s.project.clone();
            assert!(s.execute(CMD, json!({"tracks":tracks})).is_err());
            assert!(Arc::ptr_eq(&before, &s.project));
        }
        let request = json!({"tracks":[{"track":track,"cues":[cue(0,1,"once")]}]});
        s.execute(CMD, request.clone()).unwrap();
        let before = s.project.clone();
        assert!(s.execute(CMD, request).is_err());
        assert!(Arc::ptr_eq(&before, &s.project));
    }
    #[test]
    fn captions_evidence_text_and_capacity_bounds_refuse_without_mutation() {
        let (mut s, track) = fixture();
        let mut bad_conf = cue(0, 1, "bad confidence");
        bad_conf["props"]["conf"] = json!(1.1);
        let mut bad_flag = cue(0, 1, "bad flag");
        bad_flag["props"]["low_conf"] = json!("true");
        for row in [bad_conf, bad_flag, cue(0, 1, &"x".repeat(8193)), cue(0, 1, "null\0text"), cue(0, 1, r"{\an8}Unproved formatting")] {
            let before = s.project.clone();
            assert!(s.execute(CMD, json!({"tracks":[{"track":track,"cues":[row]}]})).is_err());
            assert!(Arc::ptr_eq(&before, &s.project));
        }
        let before = s.project.clone();
        let cues: Vec<_> = (0..2049).map(|i| cue(i * 2, i * 2 + 1, "capacity")).collect();
        assert!(s.execute(CMD, json!({"tracks":[{"track":track,"cues":cues}]})).is_err());
        assert!(Arc::ptr_eq(&before, &s.project));
    }
    #[test]
    fn derived_caption_replacement_preserves_unchanged_ids_and_undo_restores_all_evidence() {
        let (mut s, track) = fixture();
        let request = json!({"tracks":[{"track":track,"cues":[cue(0,2,"first"),cue(4,6,"second")]}]});
        s.execute(CMD, request.clone()).unwrap();
        let before = s.project.clone();
        let ids: Vec<_> = s.active_sequence().unwrap().caption_track(TrackId(track)).unwrap().captions.iter().map(|c| c.id).collect();
        let depth = s.history.undo.len();
        s.execute("poema.replaceCaptions", request.clone()).unwrap();
        let mut reordered = request;
        for cue in reordered["tracks"][0]["cues"].as_array_mut().unwrap() {
            cue["fields"].as_array_mut().unwrap().reverse();
        }
        s.execute("poema.replaceCaptions", reordered).unwrap();
        assert_eq!(*s.project, *before);
        assert_eq!(s.history.undo.len(), depth);
        s.execute("poema.replaceCaptions", json!({"tracks":[{"track":track,"cues":[cue(0,2,"first"),cue(4,8,"changed")]}]})).unwrap();
        let captions = &s.active_sequence().unwrap().caption_track(TrackId(track)).unwrap().captions;
        assert_eq!(captions[0].id, ids[0]);
        assert_ne!(captions[1].id, ids[1]);
        assert_eq!(captions[1].end(), Tick(8));
        assert_eq!(s.history.undo.len(), depth + 1);
        let bytes = filmcraft_format::try_encode_with_history(&s.project, None, None, false).unwrap();
        assert_eq!(filmcraft_format::decode(&bytes).unwrap().project, *s.project);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(*s.project, *before);
    }
    #[test]
    fn derived_captions_can_be_empty_then_regenerated_and_bad_suffix_is_atomic() {
        let (mut s, track) = fixture();
        s.execute(CMD, json!({"tracks":[{"track":track,"cues":[cue(0,2,"first")]}]})).unwrap();
        let before = s.project.clone();
        let revision = s.revision;
        for request in [json!({"tracks":[{"track":track,"cues":[cue(0,2,"valid"),cue(2,2,"bad")]}]}), json!({"tracks":[{"track":track+1,"cues":[]}]})] {
            assert!(s.execute("poema.replaceCaptions", request).is_err());
            assert!(Arc::ptr_eq(&s.project, &before));
            assert_eq!(s.revision, revision);
        }
        s.execute("poema.replaceCaptions", json!({"tracks":[{"track":track,"cues":[]}]})).unwrap();
        assert!(s.active_sequence().unwrap().caption_track(TrackId(track)).unwrap().captions.is_empty());
        let seq = s.state.active_sequence.unwrap();
        let state: Value = serde_json::from_str(&s.project.item(seq).unwrap().metadata[KEY]).unwrap();
        assert_eq!(state["origin"], "poema-caption-v1");
        s.execute("poema.replaceCaptions", json!({"tracks":[{"track":track,"cues":[cue(0,2,"again")]}]})).unwrap();
        assert_eq!(s.active_sequence().unwrap().caption_track(TrackId(track)).unwrap().captions[0].plain_lines(), vec!["again"]);
    }

    // Synthetic caption tracks authored by @1nspired; no imported client text/media.
    #[test]
    fn replacement_preserves_human_styles_and_extra_track_through_undo_and_file_reopen() {
        let (mut s, track) = fixture();
        s.execute(CMD, json!({"tracks":[{"track":track,"cues":[cue(0,2,"first"),cue(4,6,"second")]}]})).unwrap();
        s.execute("captions.setStyle", json!({"track":track,"size":55,"color":"#ffcc00","anchor":"top","align":"left"})).unwrap();
        let extra = s.execute("captions.newTrack", json!({"name":"Human translation","language":"fr","format":"CEA-608"})).unwrap()["track"].as_u64().unwrap();
        s.execute("captions.add", json!({"track":extra,"text":"Human-only cue","durationSeconds":1.0})).unwrap();
        s.execute("captions.setStyle", json!({"track":extra,"size":44,"background":true,"align":"right"})).unwrap();
        s.execute("captions.setTrack", json!({"track":extra,"enabled":false,"locked":true,"syncLock":false})).unwrap();
        let before = s.project.clone();
        let managed = s.active_sequence().unwrap().caption_track(TrackId(track)).unwrap().clone();
        let foreign = serde_json::to_vec(s.active_sequence().unwrap().caption_track(TrackId(extra)).unwrap()).unwrap();
        let order: Vec<_> = s.active_sequence().unwrap().caption_tracks.iter().map(|t| t.id).collect();
        let depth = s.history.undo.len();
        let (_, events, _subscription) = s.command_journal.subscribe().unwrap();
        let replacement = json!({"tracks":[{"track":track,"cues":[cue(0,2,"first"),cue(4,8,"regenerated")]}]});
        s.execute("poema.replaceCaptions", replacement.clone()).unwrap();
        let q = s.active_sequence().unwrap();
        let changed = q.caption_track(TrackId(track)).unwrap();
        assert_eq!(changed.style, managed.style);
        assert_eq!(changed.captions[0].id, managed.captions[0].id);
        assert_ne!(changed.captions[1].id, managed.captions[1].id);
        assert_eq!(changed.captions[1].plain_lines(), vec!["regenerated"]);
        assert_eq!(changed.captions[1].end(), Tick(8));
        assert_eq!(serde_json::to_vec(q.caption_track(TrackId(extra)).unwrap()).unwrap(), foreign);
        assert_eq!(q.caption_tracks.iter().map(|t| t.id).collect::<Vec<_>>(), order);
        assert_eq!(s.history.undo.len(), depth + 1);
        assert_eq!(events.try_recv().unwrap()["command"], "poema.replaceCaptions");
        assert!(events.try_recv().is_err());
        let after = s.project.clone();
        let state: Value = serde_json::from_str(&s.project.item(s.state.active_sequence.unwrap()).unwrap().metadata[KEY]).unwrap();
        assert_eq!(state["tracks"].as_object().unwrap().keys().collect::<Vec<_>>(), vec![&track.to_string()]);
        s.execute("poema.replaceCaptions", replacement).unwrap();
        assert_eq!(*s.project, *after);
        assert_eq!(s.history.undo.len(), depth + 1);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("caption-copy.fcproj");
        s.execute("file.saveCopy", json!({"path":path})).unwrap();
        let mut reopened = Session::default();
        reopened.execute("file.open", json!({"path":path})).unwrap();
        assert_eq!(*reopened.project, *after);
        assert_eq!(serde_json::to_vec(reopened.active_sequence().unwrap().caption_track(TrackId(extra)).unwrap()).unwrap(), foreign);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(*s.project, *before);
        s.execute("edit.redo", json!({})).unwrap();
        assert_eq!(*s.project, *after);
    }

    #[test]
    fn replacement_requires_all_and_only_evidenced_tracks_even_with_extra_tracks() {
        let (mut s, first) = fixture();
        let second = s.execute("captions.newTrack", json!({})).unwrap()["track"].as_u64().unwrap();
        s.execute(CMD, json!({"tracks":[{"track":first,"cues":[cue(0,2,"first")]},{"track":second,"cues":[cue(0,2,"second")]}]})).unwrap();
        let extra = s.execute("captions.newTrack", json!({})).unwrap()["track"].as_u64().unwrap();
        let before = s.project.clone();
        let revision = s.revision;
        let depth = s.history.undo.len();
        let (_, events, _subscription) = s.command_journal.subscribe().unwrap();
        for tracks in [
            json!([{"track":first,"cues":[]}]),
            json!([{"track":first,"cues":[]},{"track":second,"cues":[]},{"track":extra,"cues":[]}]),
            json!([{"track":first,"cues":[]},{"track":second,"cues":[]},{"track":first,"cues":[]}]),
            json!([{"track":first,"cues":[cue(0,2,"valid prefix")]},{"track":second,"cues":[cue(2,2,"bad suffix")]}]),
        ] {
            assert!(s.execute("poema.replaceCaptions", json!({"tracks":tracks})).is_err());
            assert!(Arc::ptr_eq(&before, &s.project));
            assert_eq!(s.revision, revision);
            assert_eq!(s.history.undo.len(), depth);
            assert!(events.try_recv().is_err());
        }
        s.execute("captions.deleteTrack", json!({"track":second})).unwrap();
        let deleted = s.project.clone();
        assert!(s.execute("poema.replaceCaptions", json!({"tracks":[{"track":first,"cues":[]},{"track":second,"cues":[]}]})).is_err());
        assert!(Arc::ptr_eq(&deleted, &s.project));
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(*s.project, *before);
        s.execute("poema.replaceCaptions", json!({"tracks":[{"track":first,"cues":[]},{"track":second,"cues":[]}]})).unwrap();
        assert!(s.active_sequence().unwrap().caption_track(TrackId(first)).unwrap().captions.is_empty());
        assert!(s.active_sequence().unwrap().caption_track(TrackId(second)).unwrap().captions.is_empty());
        assert_eq!(s.active_sequence().unwrap().caption_tracks.len(), 3);
    }

    #[test]
    fn fresh_caption_import_still_requires_default_style_on_its_target_only() {
        let (mut s, track) = fixture();
        s.execute("captions.setStyle", json!({"track":track,"size":55})).unwrap();
        let before = s.project.clone();
        let request = json!({"tracks":[{"track":track,"cues":[cue(0,2,"generated")]}]});
        assert!(s.execute(CMD, request.clone()).is_err());
        assert!(Arc::ptr_eq(&before, &s.project));
        s.execute("captions.setStyle", json!({"track":track,"reset":true})).unwrap();
        let extra = s.execute("captions.newTrack", json!({"language":"fr"})).unwrap()["track"].as_u64().unwrap();
        s.execute("captions.setStyle", json!({"track":extra,"size":55})).unwrap();
        let foreign = s.active_sequence().unwrap().caption_track(TrackId(extra)).unwrap().clone();
        s.execute(CMD, request).unwrap();
        assert_eq!(*s.active_sequence().unwrap().caption_track(TrackId(extra)).unwrap(), foreign);
    }

    #[test]
    fn transcript_fix_evidence_keeps_an_unchanged_cue_id_in_one_undo_and_reopen() {
        let (mut s, track) = fixture();
        let request = json!({"tracks":[{"track":track,"cues":[cue(0,2,"Heard words")]}]});
        s.execute(CMD, request.clone()).unwrap();
        let id = s.active_sequence().unwrap().caption_track(TrackId(track)).unwrap().captions[0].id;
        s.execute("captions.setText", json!({"caption":id.0,"text":"Person's corrected words"})).unwrap();
        let before = s.project.clone();
        let original = s.active_sequence().unwrap().caption_track(TrackId(track)).unwrap().captions[0].clone();
        let depth = s.history.undo.len();
        let mut corrected = request;
        let c = &mut corrected["tracks"][0]["cues"][0];
        c["text"] = json!("Person's corrected words");
        c["props"]["conf"] = json!(1.0);
        c["props"]["low_conf"] = json!(false);
        c["fields"].as_array_mut().unwrap().push(json!("fixes"));
        c["props"]["fixes"] = json!(["fix_person_1", "fix_person_2"]);
        s.execute("poema.replaceCaptions", corrected.clone()).unwrap();
        assert_eq!(s.active_sequence().unwrap().caption_track(TrackId(track)).unwrap().captions[0], original);
        let state: Value = serde_json::from_str(&s.project.item(s.state.active_sequence.unwrap()).unwrap().metadata[KEY]).unwrap();
        assert_eq!(state["tracks"][track.to_string()][original.id.0.to_string()]["props"]["fixes"], json!(["fix_person_1", "fix_person_2"]));
        assert_eq!(s.history.undo.len(), depth + 1);
        let after = s.project.clone();
        s.execute("poema.replaceCaptions", corrected).unwrap();
        assert_eq!(*s.project, *after);
        assert_eq!(s.history.undo.len(), depth + 1);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("caption-fixes.fcproj");
        s.execute("file.saveCopy", json!({"path":path})).unwrap();
        let mut reopened = Session::default();
        reopened.execute("file.open", json!({"path":path})).unwrap();
        assert_eq!(*reopened.project, *after);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(*s.project, *before);
        s.execute("edit.redo", json!({})).unwrap();
        assert_eq!(*s.project, *after);
    }

    #[test]
    fn invalid_transcript_fix_evidence_refuses_without_publishing_a_valid_prefix() {
        let (mut s, track) = fixture();
        s.execute(CMD, json!({"tracks":[{"track":track,"cues":[cue(0,2,"before")]}]})).unwrap();
        let before = s.project.clone();
        let revision = s.revision;
        let depth = s.history.undo.len();
        let (_, events, _subscription) = s.command_journal.subscribe().unwrap();
        for fixes in [json!("fix"), json!([""]), json!(["fix", "fix"]), json!([17]), json!(["x".repeat(161)]), json!(vec!["x"; 2049])] {
            let mut bad = cue(4, 6, "invalid suffix");
            bad["fields"].as_array_mut().unwrap().push(json!("fixes"));
            bad["props"]["fixes"] = fixes;
            assert!(s.execute("poema.replaceCaptions", json!({"tracks":[{"track":track,"cues":[cue(0,2,"valid prefix"),bad]}]})).is_err());
            assert!(Arc::ptr_eq(&s.project, &before));
            assert_eq!(s.revision, revision);
            assert_eq!(s.history.undo.len(), depth);
            assert!(events.try_recv().is_err());
        }
    }
}

#[cfg(test)]
mod deletion_tests {
    use super::*;
    use filmcraft_project::{ProgramExtentPolicy, SequenceSettings, TrackKind};
    use filmcraft_time::{FrameRate, TICKS_PER_SECOND, TimeRange};
    use std::sync::Arc;

    fn fixture(rate: FrameRate, nominal: i64) -> (Session, ItemId, Vec<ClipId>, TrackId, TrackId) {
        let mut session = Session::default();
        session.prefs.media_analysis.auto_transcribe = false;
        let (mut project, _) = crate::demo::demo_project(&session.media);
        let source = project.items.values().find(|item| item.name == "Bars and Tone").unwrap().id;
        let sequence =
            project.new_sequence("Own caption deletion", SequenceSettings { frame_rate: rate, width: 96, height: 64, ..Default::default() }, 1, 0, None);
        project.sequence_mut(sequence).unwrap().program_extent = Some(ProgramExtentPolicy::Poema);
        let mut clips = vec![];
        for i in 0..3 {
            let span = rate.tick_of(6 * nominal);
            let mut item = project.make_track_item(source, TrackKind::Video, Tick(span.0 * i), TimeRange::new(Tick::ZERO, span), rate).unwrap();
            // This clock/evidence fixture needs no automatic-motion NaN sentinels.
            item.effects.clear();
            clips.push(item.id);
            project.sequence_mut(sequence).unwrap().video_tracks[0].items.push(item);
        }
        session.project = Arc::new(project);
        session.state.active_sequence = Some(sequence);
        session.state.open_sequences = vec![sequence];
        let own = TrackId(session.execute("captions.newTrack", json!({"name":"Poema captions"})).unwrap()["track"].as_u64().unwrap());
        session.execute("poema.importCaptions", json!({"tracks":[{"track":own.0,"cues":[]}]})).unwrap();
        let cues: Vec<_> = [1,7,13].into_iter().map(|seconds| {
            let start=rate.tick_of(seconds*nominal);let end=start+rate.tick_of(nominal);
            json!({"start":start.0.to_string(),"end":end.0.to_string(),"text":format!("Own words {seconds}"),"fields":["start","end","text","asset","conf"],"props":{"asset":"own-source","conf":0.9}})
        }).collect();
        session.execute("poema.replaceCaptions", json!({"tracks":[{"track":own.0,"cues":cues}]})).unwrap();
        let cue = session.project.sequence(sequence).unwrap().caption_track(own).unwrap().captions[1].id;
        session.execute("captions.setText", json!({"caption":cue.0,"text":"The person's own corrected words"})).unwrap();
        session.execute("captions.setStyle", json!({"track":own.0,"size":55})).unwrap();
        let guest = TrackId(session.execute("captions.newTrack", json!({"name":"Own guest translation","language":"fr"})).unwrap()["track"].as_u64().unwrap());
        session.execute("captions.add", json!({"track":guest.0,"time":rate.tick_of(8*nominal).0,"durationSeconds":0.25,"text":"Guest's own words"})).unwrap();
        (session, sequence, clips, own, guest)
    }
    #[test]
    fn caption_picture_basis_is_saved_until_cues_are_replaced() {
        let (mut session, sequence, clips, own, _) = fixture(FrameRate::new(24, 1), 24);
        let mut empty = session.project.sequence(sequence).unwrap().clone();
        empty.video_tracks.clear();
        assert_eq!(picture_basis(&empty), "eb7b7801b674c1605ea54b59c564730769d2f4be6536b51a3adee05fcb86f232");
        let basis = session.project.item(sequence).unwrap().metadata[PICTURE_KEY].clone();
        assert_eq!(basis, picture_basis(session.project.sequence(sequence).unwrap()));
        session.execute("timeline.delete", json!({"clips":[clips[0].0],"ripple":false})).unwrap();
        assert_eq!(session.project.item(sequence).unwrap().metadata[PICTURE_KEY], basis);
        let changed = picture_basis(session.project.sequence(sequence).unwrap());
        assert_ne!(changed, basis);
        session.execute("poema.replaceCaptions", json!({"tracks":[{"track":own.0,"cues":[]}]})).unwrap();
        assert_eq!(session.project.item(sequence).unwrap().metadata[PICTURE_KEY], changed);
        session.execute("edit.undo", json!({})).unwrap();
        assert_eq!(session.project.item(sequence).unwrap().metadata[PICTURE_KEY], basis);
    }
    #[test]
    fn caption_evidence_follows_person_deletion_with_words_guest_undo_and_reopen() {
        for (num, den, nominal) in [(24, 1, 24), (24000, 1001, 24), (60000, 1001, 60)] {
            let rate = FrameRate::new(num, den);
            for command in ["timeline.delete", "edit.rippleDelete"] {
                let (mut session, sequence, clips, own, guest) = fixture(rate, nominal);
                let before = session.project.clone();
                let depth = session.history.undo.len();
                let basis = before.item(sequence).unwrap().metadata[PICTURE_KEY].clone();
                let raw = &before.item(sequence).unwrap().metadata[KEY];
                let state: State = serde_json::from_str(raw).unwrap();
                let request = if command == "timeline.delete" { json!({"clips":[clips[0].0],"ripple":true}) } else { json!({"clip":clips[0].0}) };
                session.execute(command, request).unwrap();
                let after = session.project.clone();
                assert_eq!(after.item(sequence).unwrap().metadata[PICTURE_KEY], basis);
                assert_ne!(picture_basis(after.sequence(sequence).unwrap()), basis);
                let q = after.sequence(sequence).unwrap();
                let next: State = serde_json::from_str(&after.item(sequence).unwrap().metadata[KEY]).unwrap();
                assert_eq!(next.origin, state.origin);
                assert_eq!(q.caption_track(own).unwrap().style, before.sequence(sequence).unwrap().caption_track(own).unwrap().style);
                let prior = &before.sequence(sequence).unwrap().caption_track(own).unwrap().captions;
                let now = &q.caption_track(own).unwrap().captions;
                assert_eq!(now.len(), 2);
                assert_eq!(next.tracks[&own.0.to_string()].len(), 2);
                for (cue, old) in now.iter().zip(&prior[1..]) {
                    let mut expected = old.clone();
                    expected.start -= rate.tick_of(6 * nominal);
                    assert_eq!(*cue, expected);
                    let a = &next.tracks[&own.0.to_string()][&cue.id.0.to_string()];
                    let old = &state.tracks[&own.0.to_string()][&cue.id.0.to_string()];
                    assert_eq!(a.basis_start, cue.start.0.to_string());
                    assert_eq!(a.basis_end, cue.end().0.to_string());
                    assert_eq!(a.basis_text, old.basis_text);
                    assert_eq!(a.fields, old.fields);
                    assert_eq!(a.props, old.props);
                }
                assert_eq!(now[0].text, "The person's own corrected words");
                assert_ne!(next.tracks[&own.0.to_string()][&now[0].id.0.to_string()].basis_text, now[0].text);
                let mut guest_expected = before.sequence(sequence).unwrap().caption_track(guest).unwrap().clone();
                guest_expected.captions[0].start -= rate.tick_of(6 * nominal);
                assert_eq!(*q.caption_track(guest).unwrap(), guest_expected);
                assert!(!next.tracks.contains_key(&guest.0.to_string()));
                assert_eq!(session.history.undo.len(), depth + 1);
                let bytes = filmcraft_format::try_encode_with_history(&after, None, None, false).unwrap();
                assert_eq!(serde_json::to_vec(&filmcraft_format::decode(&bytes).unwrap().project).unwrap(), serde_json::to_vec(&*after).unwrap());
                session.execute("edit.undo", json!({})).unwrap();
                assert_eq!(serde_json::to_vec(&*session.project).unwrap(), serde_json::to_vec(&*before).unwrap());
                session.execute("edit.redo", json!({})).unwrap();
                assert_eq!(serde_json::to_vec(&*session.project).unwrap(), serde_json::to_vec(&*after).unwrap());
            }
        }
    }
    #[test]
    fn deletion_does_not_bless_stale_evidence_or_prevent_the_persons_edit() {
        let (mut session, sequence, clips, own, _) = fixture(FrameRate::new(24, 1), 24);
        session
            .edit("Own stale evidence control", |p, _| {
                let raw = &p.item(sequence).unwrap().metadata[KEY];
                let mut state: State = serde_json::from_str(raw).unwrap();
                state.tracks.get_mut(&own.0.to_string()).unwrap().values_mut().next().unwrap().basis_start = TICKS_PER_SECOND.to_string() + "0";
                p.item_mut(sequence).unwrap().metadata.insert(KEY.into(), serde_json::to_string(&state).unwrap());
                Ok(())
            })
            .unwrap();
        let before = session.project.clone();
        let raw = before.item(sequence).unwrap().metadata[KEY].clone();
        session.execute("edit.rippleDelete", json!({"clip":clips[0].0})).unwrap();
        assert_eq!(session.project.item(sequence).unwrap().metadata[KEY], raw);
        assert_eq!(session.project.sequence(sequence).unwrap().video_tracks[0].items.len(), 2);
        session.execute("edit.undo", json!({})).unwrap();
        assert_eq!(serde_json::to_vec(&*session.project).unwrap(), serde_json::to_vec(&*before).unwrap());
    }
    #[test]
    fn ordinary_caption_delete_keeps_the_existing_native_law_without_evidence() {
        let (mut session, sequence, clips, _, _) = fixture(FrameRate::new(24, 1), 24);
        session
            .edit("Own ordinary project control", |p, _| {
                p.item_mut(sequence).unwrap().metadata.remove(KEY);
                Ok(())
            })
            .unwrap();
        let before = session.project.clone();
        let mut expected = before.sequence(sequence).unwrap().clone();
        filmcraft_edit::ripple_delete_items(&mut expected, &[clips[0]]).unwrap();
        session.execute("edit.rippleDelete", json!({"clip":clips[0].0})).unwrap();
        assert_eq!(*session.project.sequence(sequence).unwrap(), expected);
        assert!(!session.project.item(sequence).unwrap().metadata.contains_key(KEY));
    }
}
