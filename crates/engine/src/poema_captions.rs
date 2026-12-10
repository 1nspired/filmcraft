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
fn same_cue_anchor(a: &Alias, b: &Alias) -> bool {
    let fields = |v: &Alias| v.fields.iter().filter(|k| k.as_str() != "fixes").cloned().collect::<BTreeSet<_>>();
    fields(a) == fields(b)
        && a.props.iter().filter(|(k, _)| k.as_str() != "fixes").eq(b.props.iter().filter(|(k, _)| k.as_str() != "fixes"))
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
                        && prior
                            .as_ref()
                            .and_then(|s| s.tracks.get(&row.track.to_string()))
                            .and_then(|m| m.get(&c.id.0.to_string()))
                            .is_some_and(|old| same_cue_anchor(old, &alias))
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
        let request = json!({"tracks":[{"track":track,"cues":[cue(0,2,"Person's corrected words")]}]});
        s.execute(CMD, request.clone()).unwrap();
        let before = s.project.clone();
        let original = s.active_sequence().unwrap().caption_track(TrackId(track)).unwrap().captions[0].clone();
        let depth = s.history.undo.len();
        let mut corrected = request;
        let c = &mut corrected["tracks"][0]["cues"][0];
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
