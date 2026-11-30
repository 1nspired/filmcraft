//! Film defaults and empty-sequence clocks are one ordinary native edit.
//! An occupied canvas change remains refused until all render doors share it.
use crate::{Result, Session, commands::bad};
use filmcraft_project::{FRAME_LAYOUT_KEY, FrameLayout, PoemaFilmFormat, SequenceHistory};
use filmcraft_time::FrameRate;
use serde::Deserialize;
use serde_json::{Value, json};

const CMD: &str = "poema.setFilmFormat";
const META: &str = "poema.editorial.v1";
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    before: PoemaFilmFormat,
    after: PoemaFilmFormat,
    sequence_settings: Value,
    at: String,
    fps_requested: bool,
}
fn rate(fps: f64) -> Result<FrameRate> {
    for base in [24, 30, 60] {
        if (fps - base as f64 * 1000.0 / 1001.0).abs() < 0.015 {
            return Ok(FrameRate::new(base * 1000, 1001));
        }
    }
    if fps.fract() == 0.0 && (1.0..=120.0).contains(&fps) {
        return Ok(FrameRate::new(fps as i64, 1));
    }
    Err(bad(CMD, "unsupported native film clock"))
}
fn occupied(q: &filmcraft_project::Sequence) -> bool {
    q.video_tracks.iter().chain(&q.audio_tracks).any(|t| !t.items.is_empty()) || q.caption_tracks.iter().any(|t| !t.captions.is_empty())
}
pub(crate) fn set(s: &mut Session, params: &Value) -> Result<Value> {
    crate::project_owner::writable(s)?;
    if crate::native_document::bounded_json(params)?.len() > 96 * 1024 {
        return Err(bad(CMD, "film format request exceeds its bound"));
    }
    let r: Request = serde_json::from_value(params.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    let before = r.before.resolve().map_err(|e| bad(CMD, e))?;
    let after = r.after.resolve().map_err(|e| bad(CMD, e))?;
    let settings = r.sequence_settings.as_object().ok_or_else(|| bad(CMD, "need sequence settings"))?;
    if r.before.project_id != r.after.project_id
        || s.project.poema_film_format.as_ref().is_some_and(|current| current != &r.before)
        || settings.len() > 64
        || settings.get("frame").is_some_and(|v| !v.is_null())
        || settings.get("fps").and_then(Value::as_f64) != Some(after.fps)
        || settings.get("width").and_then(Value::as_u64) != Some(u64::from(after.width))
        || settings.get("height").and_then(Value::as_u64) != Some(u64::from(after.height))
        || r.at.len() > 40
        || chrono::DateTime::parse_from_rfc3339(&r.at).is_err()
    {
        return Err(bad(CMD, "film defaults, identity, sequence settings or server clock disagree"));
    }
    let size_changed = (before.width, before.height) != (after.width, after.height);
    if size_changed
        && s.sequence_history
            .versions
            .values()
            .flat_map(|v| v.values())
            .any(|version| version.snapshot.sequences().any(|item| version.snapshot.sequence(item.id).is_some_and(occupied)))
    {
        return Err(bad(CMD, "occupied film canvas in essential archives needs its native historical-render proof; no format was changed"));
    }
    if size_changed && (!(320..=7680).contains(&after.width) || !(320..=7680).contains(&after.height)) {
        return Err(bad(CMD, "new film size needs dimensions in 320..7680"));
    }
    let clock = rate(after.fps)?;
    let mut changed = vec![];
    let mut kept = vec![];
    let mut seen = std::collections::BTreeSet::new();
    for item in s.project.sequences() {
        let q = s.project.sequence(item.id).ok_or_else(|| bad(CMD, "sequence disappeared"))?;
        let raw = item.metadata.get(META).ok_or_else(|| bad(CMD, "all film sequences need verified editorial aliases"))?;
        let mut meta: Value = serde_json::from_str(raw).map_err(|_| bad(CMD, "invalid sequence aliases"))?;
        let alias = meta["sequence_id"].as_str().filter(|a| !a.is_empty()).ok_or_else(|| bad(CMD, "missing sequence alias"))?.to_owned();
        if meta["schema"] != 1 || meta["project_id"].as_str() != Some(&r.after.project_id) || !seen.insert(alias.clone()) || !meta["settings"].is_object() {
            return Err(bad(CMD, "foreign or repeated sequence aliases"));
        }
        let occupied = occupied(q);
        if occupied && size_changed {
            return Err(bad(CMD, "occupied film canvas changes need their native playback/export/history proof; no format was changed"));
        }
        let old = &meta["settings"];
        if old["fps"].as_f64() == Some(after.fps)
            && old["width"].as_u64() == Some(u64::from(after.width))
            && old["height"].as_u64() == Some(u64::from(after.height))
        {
            continue;
        }
        if occupied {
            if r.fps_requested && old["fps"].as_f64() != Some(after.fps) {
                kept.push(json!({"sequence":item.id.0.to_string(),"id":alias,"fps":old["fps"]}));
            }
            continue;
        }
        if !q.video_tracks.iter().chain(&q.audio_tracks).all(|t| t.transitions.is_empty())
            || !q.program_transitions.is_empty()
            || !q.audio_crossfades.is_empty()
        {
            return Err(bad(CMD, "empty sequence transitions need a reclocking proof"));
        }
        let current = meta["root"]["version"].as_u64().ok_or_else(|| bad(CMD, "empty sequence has no editorial version"))?;
        let key = SequenceHistory::key(&r.after.project_id, &alias).map_err(|e| bad(CMD, e))?;
        let version = s.sequence_history.next_version(&key, current).map_err(|e| bad(CMD, e))?;
        let from = meta["settings"]["fps"].clone();
        meta["settings"] = r.sequence_settings.clone();
        meta["clock"] = serde_json::to_value(clock).map_err(|e| bad(CMD, e.to_string()))?;
        let root = meta["root"].as_object_mut().ok_or_else(|| bad(CMD, "invalid sequence root"))?;
        root.insert("version".into(), json!(version));
        root.insert("created".into(), json!(r.at));
        root.insert("author".into(), json!("agent"));
        root.insert("diff".into(), Value::Null);
        let fields = meta["fields"].as_array_mut().ok_or_else(|| bad(CMD, "invalid sequence field order"))?;
        for key in ["settings", "version", "created", "author", "diff"] {
            if !fields.iter().any(|v| v == key) {
                fields.push(json!(key));
            }
        }
        changed.push((item.id, alias, from, version, meta));
    }
    if changed.is_empty() && r.before == r.after {
        return Ok(json!({"changed":false,"reclocked":[],"kept":kept}));
    }
    let receipt =
        changed.iter().map(|(id, alias, from, version, _)| json!({"sequence":id.0.to_string(),"id":alias,"from":from,"version":version})).collect::<Vec<_>>();
    s.edit("Set film defaults and empty sequence clocks", move |p, _| {
        p.poema_film_format = Some(r.after);
        for (id, _, _, _, meta) in changed {
            let q = p.sequence_mut(id).ok_or_else(|| bad(CMD, "empty sequence disappeared"))?;
            q.settings.width = after.width;
            q.settings.height = after.height;
            q.settings.frame_rate = clock;
            q.check().map_err(|e| bad(CMD, e))?;
            let item = p.item_mut(id).ok_or_else(|| bad(CMD, "empty sequence disappeared"))?;
            if item.metadata.contains_key(FRAME_LAYOUT_KEY) {
                item.metadata.insert(
                    FRAME_LAYOUT_KEY.into(),
                    serde_json::to_string(&FrameLayout { schema: 1, base_width: after.width, base_height: after.height, frame_override: false })
                        .map_err(|e| bad(CMD, e.to_string()))?,
                );
            }
            item.metadata.insert(META.into(), serde_json::to_string(&meta).map_err(|e| bad(CMD, e.to_string()))?);
        }
        FrameLayout::validate_project(p).map_err(|e| bad(CMD, e))?;
        PoemaFilmFormat::validate_project(p).map_err(|e| bad(CMD, e))?;
        Ok(json!({"changed":true,"reclocked":receipt,"kept":kept}))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_project::{ItemId, SequenceSettings};
    use std::sync::Arc;

    fn fixture(occupied: bool) -> (Session, ItemId, ItemId) {
        let mut s = Session::default();
        let (mut p, first) = crate::demo::demo_project(&s.media);
        if !occupied {
            let q = p.sequence_mut(first).unwrap();
            for track in q.video_tracks.iter_mut().chain(&mut q.audio_tracks) {
                track.items.clear();
                track.transitions.clear();
            }
        }
        let size = p.sequence(first).unwrap().settings.clone();
        let existing = p.sequences().find(|item| item.id != first).map(|item| item.id);
        let second = existing.unwrap_or_else(|| p.new_sequence("Other empty clock", Default::default(), 1, 1, None));
        for (id, alias) in [(first, "q_first"), (second, "q_empty")] {
            let q = p.sequence(id).unwrap();
            let settings = json!({"fps":q.settings.frame_rate.as_f64(),"width":q.settings.width,"height":q.settings.height});
            let meta = json!({"schema":1,"project_id":"p_own_format","sequence_id":alias,"root":{"version":0,"custom":"kept"},"settings":settings,"fields":["version","custom","settings","tracks"],"tracks":{},"assets":{},"links":{}});
            p.item_mut(id).unwrap().metadata.insert(META.into(), meta.to_string());
        }
        // Both old clocks can differ from the requested film clock.
        p.sequence_mut(second).unwrap().settings = SequenceSettings { frame_rate: FrameRate::new(25, 1), ..size };
        let item = p.item_mut(second).unwrap();
        let mut meta: Value = serde_json::from_str(&item.metadata[META]).unwrap();
        meta["settings"] = json!({"fps":25,"width":p.sequence(first).unwrap().settings.width,"height":p.sequence(first).unwrap().settings.height});
        p.item_mut(second).unwrap().metadata.insert(META.into(), meta.to_string());
        s.project = Arc::new(p);
        s.state.active_sequence = Some(first);
        (s, first, second)
    }
    fn request(s: &Session, fps: f64) -> Value {
        let q = s.active_sequence().unwrap();
        let before = json!({"fps":q.settings.frame_rate.as_f64(),"width":q.settings.width,"height":q.settings.height});
        let mut after = before.clone();
        after["fps"] = json!(fps);
        json!({"before":{"project_id":"p_own_format","settings":before.to_string()},"after":{"project_id":"p_own_format","settings":after.to_string()},"sequenceSettings":after,"at":"2026-11-30T00:00:00Z","fpsRequested":true})
    }
    #[test]
    fn occupied_clock_and_picture_are_unchanged_while_empty_clocks_share_one_undo() {
        let (mut s, first, second) = fixture(true);
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let (_, events, _sub) = s.command_journal.subscribe().unwrap();
        let r = request(&s, 23.976);
        let out = s.execute(CMD, r).unwrap();
        assert_eq!(out["reclocked"].as_array().unwrap().len(), 1);
        assert_eq!(out["kept"].as_array().unwrap().len(), 1);
        assert_eq!(s.project.item(first), before.item(first));
        assert_eq!(s.project.sequence(second).unwrap().settings.frame_rate, FrameRate::new(24000, 1001));
        assert!(s.project.poema_film_format.is_some());
        assert_eq!(s.history.undo.len(), depth + 1);
        assert_eq!(events.try_recv().unwrap()["command"], CMD);
        assert!(events.try_recv().is_err());
        s.execute("edit.undo", json!({})).unwrap();
        assert!(Arc::ptr_eq(&s.project, &before));
        assert_eq!(events.try_recv().unwrap()["command"], "edit.undo");
        assert!(events.try_recv().is_err());
    }
    #[test]
    fn all_empty_canvases_reclock_together_but_an_occupied_canvas_refuses_without_a_prefix() {
        for occupied in [false, true] {
            let (mut s, _, _) = fixture(occupied);
            let mut r = request(&s, 59.94);
            let mut settings: Value = serde_json::from_str(r["after"]["settings"].as_str().unwrap()).unwrap();
            settings["width"] = json!(1280);
            settings["height"] = json!(720);
            r["after"]["settings"] = json!(settings.to_string());
            r["sequenceSettings"] = settings;
            let before = s.project.clone();
            let depth = s.history.undo.len();
            let rev = s.revision;
            let (_, events, _sub) = s.command_journal.subscribe().unwrap();
            if occupied {
                assert!(s.execute(CMD, r).unwrap_err().to_string().contains("occupied film canvas"));
                assert!(Arc::ptr_eq(&s.project, &before));
                assert_eq!(s.history.undo.len(), depth);
                assert_eq!(s.revision, rev);
                assert!(events.try_recv().is_err());
            } else {
                s.execute(CMD, r).unwrap();
                for item in s.project.sequences() {
                    let q = s.project.sequence(item.id).unwrap();
                    assert_eq!((q.settings.width, q.settings.height, q.settings.frame_rate), (1280, 720, FrameRate::new(60000, 1001)));
                }
                assert_eq!(s.history.undo.len(), depth + 1);
                s.execute("edit.undo", json!({})).unwrap();
                assert!(Arc::ptr_eq(&s.project, &before));
            }
        }
    }
    #[test]
    fn invalid_foreign_stale_and_exhausted_requests_preserve_the_entire_project_and_journal() {
        let (mut s, _, second) = fixture(true);
        let r = request(&s, 30.0);
        let mut cases = vec![];
        for key in ["before", "after"] {
            let mut value = r.clone();
            value[key]["project_id"] = json!("foreign");
            cases.push(value);
        }
        let mut value = r.clone();
        value["sequenceSettings"]["fps"] = json!(24);
        cases.push(value);
        let mut value = r.clone();
        value["at"] = json!("invalid date");
        cases.push(value);
        let mut value = r.clone();
        value["unknown"] = json!(true);
        cases.push(value);
        let mut value = r.clone();
        value["sequenceSettings"]["frame"] = json!({"width":1080,"height":1920});
        cases.push(value);
        for value in cases {
            let before = s.project.clone();
            let revision = s.revision;
            let depth = s.history.undo.len();
            let (_, events, _sub) = s.command_journal.subscribe().unwrap();
            assert!(s.execute(CMD, value).is_err());
            assert!(Arc::ptr_eq(&s.project, &before));
            assert_eq!(s.revision, revision);
            assert_eq!(s.history.undo.len(), depth);
            assert!(events.try_recv().is_err());
        }
        let key = SequenceHistory::key("p_own_format", "q_empty").unwrap();
        Arc::make_mut(&mut s.sequence_history).declare_floor(key, filmcraft_project::MAX_EDITORIAL_VERSION).unwrap();
        let before = s.project.clone();
        assert!(s.execute(CMD, r).unwrap_err().to_string().contains("counter exhausted"));
        assert!(Arc::ptr_eq(&s.project, &before));
        assert_eq!(s.project.sequence(second).unwrap().settings.frame_rate, FrameRate::new(25, 1));
    }

    #[test]
    fn an_empty_current_cut_does_not_hide_an_occupied_essential_archive() {
        let (mut s, first, _) = fixture(false);
        let (archived, archived_id, _) = fixture(true);
        assert_eq!(first, archived_id);
        let mut graph = (*archived.project).clone();
        let item = graph.item_mut(first).unwrap();
        let mut meta: Value = serde_json::from_str(&item.metadata[META]).unwrap();
        meta["root"]["version"] = json!(1);
        item.metadata.insert(META.into(), meta.to_string());
        let signature = crate::poema_versions::signature(&graph, first).unwrap();
        Arc::make_mut(&mut s.sequence_history)
            .insert(filmcraft_project::SequenceVersion {
                project_id: "p_own_format".into(),
                sequence_id: "q_first".into(),
                native_sequence: first,
                version: 1,
                signature,
                snapshot: Arc::new(graph),
            })
            .unwrap();
        let item = Arc::make_mut(&mut s.project).item_mut(first).unwrap();
        let mut meta: Value = serde_json::from_str(&item.metadata[META]).unwrap();
        meta["root"]["version"] = json!(2);
        item.metadata.insert(META.into(), meta.to_string());
        crate::poema_versions::preflight(&s.project, &s.sequence_history).unwrap();
        let mut r = request(&s, 30.0);
        let mut settings: Value = serde_json::from_str(r["after"]["settings"].as_str().unwrap()).unwrap();
        settings["width"] = json!(1280);
        settings["height"] = json!(720);
        r["after"]["settings"] = json!(settings.to_string());
        r["sequenceSettings"] = settings;
        let before = s.project.clone();
        let history = s.sequence_history.clone();
        let depth = s.history.undo.len();
        let revision = s.revision;
        let (_, events, _sub) = s.command_journal.subscribe().unwrap();
        assert!(s.execute(CMD, r).unwrap_err().to_string().contains("essential archives"));
        assert!(Arc::ptr_eq(&s.project, &before));
        assert!(Arc::ptr_eq(&s.sequence_history, &history));
        assert_eq!(s.history.undo.len(), depth);
        assert_eq!(s.revision, revision);
        assert!(events.try_recv().is_err());
    }
    #[test]
    fn project_format_preview_retains_first_and_new_clocks_without_a_fake_follow() {
        let (mut s, first, second) = fixture(true);
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let history = s.sequence_history.clone();
        let params = request(&s, 23.976);
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        let preview =
            s.execute("agent.preview", json!({"token":basis["token"],"operations":[{"command":CMD,"params":params}],"archiveScopes":[second.0]})).unwrap();
        assert!(Arc::ptr_eq(&s.project, &before));
        assert!(Arc::ptr_eq(&s.sequence_history, &history));
        assert_eq!(s.history.undo.len(), depth);
        let committed = s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":preview["preview"]})).unwrap();
        assert_eq!(s.project.item(first), before.item(first));
        let key = SequenceHistory::key("p_own_format", "q_empty").unwrap();
        let versions = &s.sequence_history.versions[&key];
        assert_eq!(versions.keys().copied().collect::<Vec<_>>(), vec![0, 1]);
        assert_eq!(versions[&0].snapshot.sequence(second).unwrap().settings.frame_rate, FrameRate::new(25, 1));
        assert_eq!(versions[&1].snapshot.sequence(second).unwrap().settings.frame_rate, FrameRate::new(24000, 1001));
        assert!(s.sequence_history.follow_records.is_empty());
        assert_eq!(s.history.undo.len(), depth + 1);
        let undo_basis = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.undo", json!({"token":undo_basis["token"],"commit":committed["commit"]})).unwrap();
        assert!(Arc::ptr_eq(&s.project, &before));
        assert!(s.sequence_history.versions[&key].contains_key(&1));
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        let original = s.project.clone();
        let revision = s.revision;
        let (_, events, _sub) = s.command_journal.subscribe().unwrap();
        let next = request(&s, 30.0);
        for scopes in [json!([second.0, second.0]), json!([u64::MAX]), json!([first.0]), json!([second.0.to_string()]), json!(null)] {
            assert!(s.execute("agent.preview", json!({"token":basis["token"],"operations":[{"command":CMD,"params":next}],"archiveScopes":scopes})).is_err());
            assert!(Arc::ptr_eq(&s.project, &original));
            assert_eq!(s.revision, revision);
            assert!(events.try_recv().is_err());
        }
    }
}
