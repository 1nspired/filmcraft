//! Editorial aliases/annotations live in the native project and its undo.
//! These cannot replace native clip geometry, playback state or track topology.
use crate::{Result, Session, commands::bad};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(crate) const KEY: &str = "poema.editorial.v1";
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TrackMetadata {
    id: String,
    fields: Vec<String>,
    props: BTreeMap<String, Value>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Metadata {
    schema: u32,
    project_id: String,
    sequence_id: String,
    root: BTreeMap<String, Value>,
    settings: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    clock: Option<filmcraft_time::FrameRate>,
    fields: Vec<String>,
    tracks: BTreeMap<String, TrackMetadata>,
    /// Cross-kind presentation only. Within each kind the native lane order
    /// remains authoritative for compositing and mixing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    track_order: Option<Vec<String>>,
    assets: BTreeMap<String, String>,
    #[serde(default)]
    links: BTreeMap<String, Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    metadata: Metadata,
    #[serde(default)]
    sequence: Option<u64>,
}
fn identifier(value: &str) -> bool {
    !value.is_empty() && value.len() <= 160 && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
}
pub(crate) fn set(s: &mut Session, params: &Value) -> Result<Value> {
    let request: Request = serde_json::from_value(params.clone()).map_err(|e| bad("poema.setSequenceMetadata", e.to_string()))?;
    let meta = request.metadata;
    if meta.schema != 1
        || !identifier(&meta.project_id)
        || !identifier(&meta.sequence_id)
        || meta.fields.len() > 128
        || meta.tracks.len() > 256
        || meta.assets.len() > 4096
        || meta.links.len() > 4096
    {
        return Err(bad("poema.setSequenceMetadata", "invalid or excessive editorial metadata"));
    }
    for key in ["tracks", "settings", "duration", "link_groups", "chapter_markers"] {
        if meta.root.contains_key(key) {
            return Err(bad("poema.setSequenceMetadata", "native geometry/topology cannot be stored in root annotations"));
        }
    }
    let sequence =
        request.sequence.map(filmcraft_project::ItemId).or(s.state.active_sequence).ok_or_else(|| bad("poema.setSequenceMetadata", "no target sequence"))?;
    let q = s.project.sequence(sequence).ok_or_else(|| bad("poema.setSequenceMetadata", "target is not a sequence"))?;
    let frame = meta.settings.get("frame").filter(|v| !v.is_null()).unwrap_or(&meta.settings);
    let width = frame.get("width").and_then(Value::as_u64);
    let height = frame.get("height").and_then(Value::as_u64);
    let fps = meta.settings.get("fps").and_then(Value::as_f64);
    let rate_matches = match meta.clock {
        Some(rate) => rate.num > 0 && rate.den > 0 && rate == q.settings.frame_rate && fps.is_some_and(|f| f.is_finite() && (f - rate.as_f64()).abs() < 0.015),
        None => fps.is_some_and(|f| f.is_finite() && (f - (q.settings.frame_rate.num as f64) / (q.settings.frame_rate.den as f64)).abs() < 0.001),
    };
    if width != Some(u64::from(q.settings.width)) || height != Some(u64::from(q.settings.height)) || !rate_matches {
        return Err(bad("poema.setSequenceMetadata", "legacy frame representation must match native sequence settings"));
    }
    let mut aliases = std::collections::BTreeSet::new();
    for (key, track) in &meta.tracks {
        let id = key.parse::<u64>().map_err(|_| bad("poema.setSequenceMetadata", "invalid native track id"))?;
        if !identifier(&track.id)
            || !aliases.insert(&track.id)
            || !(q.video_tracks.iter().chain(&q.audio_tracks).any(|t| t.id.0 == id) || q.caption_tracks.iter().any(|t| t.id.0 == id))
            || track.fields.len() > 128
        {
            return Err(bad("poema.setSequenceMetadata", "invalid/duplicate track alias"));
        }
        for key in ["id", "kind", "clips", "items", "gain_db", "muted", "solo", "locked", "pan", "gain_curve", "pan_curve"] {
            if track.props.contains_key(key) {
                return Err(bad("poema.setSequenceMetadata", "native track state cannot be stored in annotations"));
            }
        }
    }
    for (key, alias) in &meta.assets {
        let id = key.parse::<u64>().map_err(|_| bad("poema.setSequenceMetadata", "invalid native item id"))?;
        if !identifier(alias) || s.project.item(filmcraft_project::ItemId(id)).is_none() {
            return Err(bad("poema.setSequenceMetadata", "unknown native asset or invalid alias"));
        }
    }
    if let Some(order) = &meta.track_order {
        let physical: Vec<_> = q.video_tracks.iter().chain(&q.audio_tracks).map(|t| t.id.0).chain(q.caption_tracks.iter().map(|t| t.id.0)).collect();
        if order.len() != physical.len() || order.iter().collect::<std::collections::BTreeSet<_>>() != aliases || meta.tracks.len() != physical.len() {
            return Err(bad("poema.setSequenceMetadata", "presentation order must name every native lane exactly once"));
        }
        for ids in [
            q.video_tracks.iter().map(|t| t.id.0).collect::<Vec<_>>(),
            q.audio_tracks.iter().map(|t| t.id.0).collect(),
            q.caption_tracks.iter().map(|t| t.id.0).collect(),
        ] {
            let expected: Vec<_> = ids.iter().filter_map(|id| meta.tracks.get(&id.to_string()).map(|t| t.id.as_str())).collect();
            let actual: Vec<_> = order.iter().map(String::as_str).filter(|alias| expected.contains(alias)).collect();
            if expected.len() != ids.len() || actual != expected {
                return Err(bad("poema.setSequenceMetadata", "presentation order cannot reorder native lanes within a kind"));
            }
        }
    }
    let value = serde_json::to_string(&meta).map_err(|e| bad("poema.setSequenceMetadata", e.to_string()))?;
    if value.len() > 64 * 1024 {
        return Err(bad("poema.setSequenceMetadata", "editorial metadata exceeds 64 KiB"));
    }
    let current = s.project.item(sequence).ok_or_else(|| bad("poema.setSequenceMetadata", "sequence missing"))?;
    if current.metadata.get(KEY) == Some(&value) {
        return Ok(json!({"changed":false}));
    }
    s.edit("Poema editorial metadata", |project, _| {
        let item = project.item_mut(sequence).ok_or_else(|| bad("poema.setSequenceMetadata", "sequence missing"))?;
        item.metadata.insert(KEY.to_owned(), value);
        Ok(())
    })?;
    Ok(json!({"changed":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn demo() -> Session {
        let mut s = Session::default();
        let (p, q) = crate::demo::demo_project(&s.media);
        s.project = std::sync::Arc::new(p);
        s.state.active_sequence = Some(q);
        s
    }
    fn request(s: &Session) -> Value {
        let q = s.active_sequence().unwrap();
        json!({"metadata":{"schema":1,"project_id":"p_fixture","sequence_id":"q_original","root":{"note":"editorial note"},"settings":{"width":q.settings.width,"height":q.settings.height,"fps":(q.settings.frame_rate.num as f64)/(q.settings.frame_rate.den as f64)},"fields":["note"],"tracks":{},"assets":{},"links":{}}})
    }
    #[test]
    fn cross_kind_presentation_order_is_native_undoable_but_cannot_reorder_physical_lanes() {
        let mut s = demo();
        s.execute("sequence.addTracks", json!({"video":1,"audio":0,"submix":0,"videoAfter":"last"})).unwrap();
        let q = s.active_sequence().unwrap();
        let mut p = request(&s);
        let mut order = Vec::new();
        for (kind, ids) in [
            ("v", q.video_tracks.iter().map(|t| t.id.0).collect::<Vec<_>>()),
            ("a", q.audio_tracks.iter().map(|t| t.id.0).collect()),
            ("cap", q.caption_tracks.iter().map(|t| t.id.0).collect()),
        ] {
            for (index, id) in ids.iter().enumerate() {
                let alias = format!("{kind}{}", index + 1);
                p["metadata"]["tracks"][id.to_string()] = json!({"id":alias,"fields":[],"props":{}});
                order.push(alias);
            }
        }
        order.rotate_left(q.video_tracks.len());
        p["metadata"]["track_order"] = json!(order);
        let before = s.project.clone();
        s.execute("poema.setSequenceMetadata", p.clone()).unwrap();
        let current = s.project.clone();
        let depth = s.history.undo.len();
        for invalid in [json!(["v1", "v1"]), json!(["missing"]), {
            let mut reversed = order.clone();
            let a = reversed.iter().position(|id| id == "v1").unwrap();
            let b = reversed.iter().position(|id| id == "v2").unwrap();
            reversed.swap(a, b);
            json!(reversed)
        }] {
            let mut bad = p.clone();
            bad["metadata"]["track_order"] = invalid;
            assert!(s.execute("poema.setSequenceMetadata", bad).is_err());
            assert!(std::sync::Arc::ptr_eq(&current, &s.project));
            assert_eq!(s.history.undo.len(), depth);
        }
        s.execute("edit.undo", json!({})).unwrap();
        assert!(std::sync::Arc::ptr_eq(&before, &s.project));
    }
    #[test]
    fn metadata_is_one_native_undo_and_repeating_it_is_a_noop() {
        let mut s = demo();
        let p = request(&s);
        let before = s.project.clone();
        let depth = s.history.undo.len();
        s.execute("poema.setSequenceMetadata", p.clone()).unwrap();
        assert_eq!(s.history.undo.len(), depth + 1);
        let revision = s.revision;
        assert_eq!(s.execute("poema.setSequenceMetadata", p).unwrap()["changed"], false);
        assert_eq!(s.revision, revision);
        assert_eq!(s.history.undo.len(), depth + 1);
        s.execute("edit.undo", json!({})).unwrap();
        assert!(std::sync::Arc::ptr_eq(&before, &s.project));
    }
    #[test]
    fn aliases_cannot_smuggle_geometry_or_mismatch_the_native_frame() {
        let mut s = demo();
        let before = s.project.clone();
        for key in ["tracks", "duration", "link_groups"] {
            let mut p = request(&s);
            p["metadata"]["root"][key] = json!([]);
            assert!(s.execute("poema.setSequenceMetadata", p).is_err());
            assert!(std::sync::Arc::ptr_eq(&before, &s.project));
        }
        let mut p = request(&s);
        p["metadata"]["settings"]["width"] = json!(1);
        assert!(s.execute("poema.setSequenceMetadata", p).is_err());
        assert!(std::sync::Arc::ptr_eq(&before, &s.project));
    }
}
