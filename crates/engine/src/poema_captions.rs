//! Exact positive caption intervals, native text and bounded editorial evidence.
//! Geometry/text belong to Caption; basis values only refuse stale annotations.
use crate::{EngineError, Result, Session, commands::bad};
use filmcraft_project::{Caption, CaptionFormat, CaptionStyle, ClipId, TrackId};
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
#[derive(Serialize)]
struct Alias {
    fields: Vec<String>,
    props: BTreeMap<String, Value>,
    basis_start: String,
    basis_end: String,
    basis_text: String,
}
#[derive(Serialize)]
struct State {
    schema: u32,
    tracks: BTreeMap<String, BTreeMap<String, Alias>>,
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
pub(crate) fn import(s: &mut Session, params: &Value) -> Result<Value> {
    let r: Import = serde_json::from_value(params.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    if r.tracks.is_empty() || r.tracks.len() > 8 || r.tracks.iter().map(|t| t.cues.len()).sum::<usize>() > 2048 {
        return Err(bad(CMD, "need 1..8 tracks and at most 2048 caption items"));
    }
    let seq = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    s.edit("Import exact captions", move |p, _| {
        if p.item(seq).is_some_and(|i| i.metadata.contains_key(KEY)) {
            return Err(bad(CMD, "caption import needs a fresh editorial namespace"));
        }
        let mut state = State { schema: 1, tracks: BTreeMap::new() };
        let mut tracks = BTreeSet::new();
        for row in r.tracks {
            let tid = TrackId(row.track);
            let track = p.sequence(seq).and_then(|q| q.caption_track(tid)).ok_or_else(|| bad(CMD, "no such native caption track"))?;
            if !tracks.insert(tid)
                || !track.captions.is_empty()
                || track.format != CaptionFormat::Subtitle
                || track.style != CaptionStyle::default()
                || !track.enabled
                || track.locked
                || !track.sync_lock
                || !track.vtt_blocks.is_empty()
            {
                return Err(bad(CMD, "caption import needs unique empty default native subtitle tracks"));
            }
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
                    || keys.iter().any(|k| !["start", "end", "text", "asset", "conf", "low_conf"].contains(k))
                    || cue.props.keys().any(|k| !["asset", "conf", "low_conf"].contains(&k.as_str()) || !keys.contains(k.as_str()))
                    || keys.iter().filter(|k| !["start", "end", "text"].contains(k)).any(|k| !cue.props.contains_key(*k))
                {
                    return Err(bad(CMD, "need ordered positive literal caption intervals and exact known evidence fields"));
                }
                if cue.props.get("asset").is_some_and(|v| v.as_str().is_none_or(|s| s.is_empty() || s.len() > 160))
                    || cue.props.get("conf").is_some_and(|v| v.as_f64().is_none_or(|v| !v.is_finite() || !(0.0..=1.0).contains(&v)))
                    || cue.props.get("low_conf").is_some_and(|v| !v.is_boolean())
                {
                    return Err(bad(CMD, "invalid caption source/confidence evidence"));
                }
                previous = end;
                let id = ClipId(p.alloc_id());
                let text = literal(&cue.text);
                captions.push(Caption { id, start, duration: end - start, text: text.clone(), speaker: None, cue_id: None, settings: String::new() });
                aliases.insert(
                    id.0.to_string(),
                    Alias { fields: cue.fields, props: cue.props, basis_start: start.0.to_string(), basis_end: end.0.to_string(), basis_text: text },
                );
            }
            p.sequence_mut(seq).ok_or(EngineError::NoSequence)?.caption_track_mut(tid).ok_or_else(|| bad(CMD, "caption track disappeared"))?.captions =
                captions;
            state.tracks.insert(row.track.to_string(), aliases);
        }
        let raw = serde_json::to_string(&state).map_err(|e| bad(CMD, e.to_string()))?;
        if raw.len() > 256 * 1024 {
            return Err(bad(CMD, "caption evidence exceeds 256 KiB"));
        }
        p.item_mut(seq).ok_or(EngineError::NoSequence)?.metadata.insert(KEY.into(), raw);
        Ok(json!({"captions":state.tracks}))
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
}
