//! Atomic multi-sequence follow publications. The audit is essential state,
//! deliberately outside cut Undo, just like Poema's project-level follows.
use crate::{Result, Session, agent_bridge, commands::bad, poema_versions};
use filmcraft_project::{ItemId, SequenceHistory};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Arc};
const CMD: &str = "agent.previewProject";
/// The most operations one prepared publication stages, across all its scopes.
/// A whole multicam ceremony or toasts session is laid as one preview and one
/// Undo. A mixed session measured about 6.75 operations per second of session
/// (1,354 for 200 s, 3,240 for 480 s), so a 1,200 s ceremony needs about 8,100;
/// this bound is twice that.
pub(crate) const MAX_PREVIEW_OPERATIONS: usize = 16_384;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scope {
    sequence: u64,
    operations: Vec<Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Append {
    sequence: u64,
    entries: Vec<Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Creation {
    name: String,
    frame: Value,
    /// Explicit new-cut activation is part of this prepared publication.
    #[serde(default)]
    activate: bool,
    #[serde(default)]
    metadata: Option<Value>,
    #[serde(default)]
    record: Option<Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AssemblyAudit {
    sequence: u64,
    version: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    token: String,
    #[serde(default)]
    label: Option<String>,
    scopes: Vec<Scope>,
    #[serde(default)]
    follow_appends: Vec<Append>,
    /// Whole caller publications retain immutable cuts without inventing a
    /// follow-audit entry. Each address must also have a real edit scope.
    #[serde(default)]
    archive_scopes: Vec<u64>,
    /// A parsed document's first public cut is populated v0, not an empty v0.
    #[serde(default)]
    import_seeds: Vec<u64>,
    /// Creation runs on the same private clone BEFORE the explicit scopes.
    /// Empty preflight previews may omit aliases, but no live prefix is sent.
    #[serde(default)]
    creations: Vec<Creation>,
    #[serde(default)]
    assembly_audits: Vec<AssemblyAudit>,
    /// Undoable editor audition state, applied only in this explicit project
    /// transaction, never as an escape from a sequence-scoped command batch.
    #[serde(default)]
    audio_sync: Option<Value>,
    /// Durable choice rows publish atomically with the sequence, outside cut Undo.
    #[serde(default)]
    fit_pick_appends: Vec<Append>,
    /// Raw streamed catalog import only: no ingest, proxies or transcription.
    #[serde(default)]
    media_imports: Vec<String>,
}
pub(crate) fn stage(s: &Session, p: &Value) -> Result<(Session, Vec<Value>, String)> {
    let r: Request = serde_json::from_value(p.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    let label = r.label.unwrap_or_else(|| "Poema follows a ruling".into());
    if r.token.is_empty()
        || label.is_empty()
        || label.len() > 256
        || r.scopes.len() > 64
        || r.follow_appends.len() > 64
        || r.archive_scopes.len() > 64
        || r.import_seeds.len() > 1
        || r.creations.len() > 1
        || r.assembly_audits.len() > 1
        || r.fit_pick_appends.len() > 1
        || r.media_imports.len() > 24
        || r.scopes.iter().map(|q| q.operations.len()).sum::<usize>() > MAX_PREVIEW_OPERATIONS
        || r.scopes.is_empty()
            && r.follow_appends.is_empty()
            && r.creations.is_empty()
            && r.assembly_audits.is_empty()
            && r.fit_pick_appends.is_empty()
            && r.media_imports.is_empty()
    {
        return Err(bad(CMD, "need bounded scopes or follow appends and an explicit read ticket"));
    }
    let mut staged = Session::new(s.services.clone());
    staged.agent_bridge.staging = true;
    staged.project = s.project.clone();
    staged.sequence_history = s.sequence_history.clone();
    staged.state = s.state.clone();
    staged.media = if r.media_imports.is_empty() { s.media.clone() } else { Arc::new(s.media.private_imports()) };
    staged.prefs = s.prefs.clone();
    let mut results = Vec::new();
    let mut created_sequences = BTreeSet::new();
    let mut paths = BTreeSet::new();
    for path in r.media_imports {
        if path.is_empty()
            || path.len() > 4096
            || path.contains('\0')
            || !std::path::Path::new(&path).is_absolute()
            || !paths.insert(path.clone())
            || !filmcraft_media::is_importable(std::path::Path::new(&path))
            || staged.services.reader(&path).is_none()
        {
            return Err(bad(CMD, "media imports need bounded unique absolute streamed media paths"));
        }
        let item = crate::commands::import_streamed(&mut staged, &path, None)?;
        results.push(json!({"item":item.0,"path":path}));
    }
    for creation in r.creations {
        let made = staged.execute("poema.createSequence", json!({"name":creation.name,"frame":creation.frame,"activate":creation.activate}))?;
        let id = made["sequence"].as_u64().ok_or_else(|| bad(CMD, "native creation returned no sequence"))?;
        created_sequences.insert(id);
        if creation.metadata.is_some() != creation.record.is_some() {
            return Err(bad(CMD, "created sequence aliases and record must be initialized together"));
        }
        if let Some(metadata) = creation.metadata {
            staged.execute("poema.setSequenceMetadata", json!({"sequence":id,"metadata":metadata}))?;
        }
        if let Some(mut record) = creation.record {
            let record = record.as_object_mut().ok_or_else(|| bad(CMD, "created sequence record must be an object"))?;
            if record.contains_key("sequence") {
                return Err(bad(CMD, "created record cannot redirect its native sequence"));
            }
            record.insert("sequence".into(), json!(id));
            staged.execute("poema.setSequenceRecord", Value::Object(record.clone()))?;
        }
    }
    // Preserve the actual empty-v0 graph of a newly created sequence, rather
    // than fabricating it from the later populated cut or a Node document.
    let initial = staged.project.clone();
    let mut archive_basis = Session::new(s.services.clone());
    archive_basis.agent_bridge.staging = true;
    archive_basis.project = initial;
    archive_basis.sequence_history = s.sequence_history.clone();
    let mut seen = BTreeSet::new();
    for scope in r.scopes {
        if !seen.insert(scope.sequence) || scope.operations.is_empty() {
            return Err(bad(CMD, "scopes must be unique existing sequences with nonempty audited operations"));
        }
        let (next, rows, _) = agent_bridge::stage_publication_scope(
            &staged,
            &json!({"label":label,"operations":scope.operations}),
            ItemId(scope.sequence),
            MAX_PREVIEW_OPERATIONS,
        )?;
        staged = next;
        results.extend(rows);
    }
    if let Some(state) = r.audio_sync {
        let sequence = state.get("sequence").and_then(Value::as_u64).ok_or_else(|| bad(CMD, "audio audition needs its explicit edited sequence"))?;
        if !seen.contains(&sequence) {
            return Err(bad(CMD, "audio audition must belong to an explicit nonempty edit scope"));
        }
        results.push(staged.execute("poema.setAudioSyncState", state)?);
    }
    let mut archived = BTreeSet::new();
    for id in r.archive_scopes {
        if !seen.contains(&id) || !archived.insert(id) {
            return Err(bad(CMD, "archive scopes must be unique members of the explicit edit scopes"));
        }
    }
    for id in &archived {
        let before =
            poema_versions::address(&archive_basis.project, ItemId(*id))?.ok_or_else(|| bad(CMD, "archive scope needs native editorial identity/version"))?;
        let after = poema_versions::address(&staged.project, ItemId(*id))?.ok_or_else(|| bad(CMD, "archive scope needs native editorial identity/version"))?;
        if before.version == after.version {
            return Err(bad(CMD, "archive scope requires a changed editorial version"));
        }
    }
    let addressed: Vec<_> =
        r.follow_appends.iter().map(|append| ItemId(append.sequence)).chain(archived.into_iter().map(ItemId)).collect::<BTreeSet<_>>().into_iter().collect();
    let mut history = (*if created_sequences.is_empty() {
        poema_versions::captured_follows(s, &staged.project, &addressed)?
    } else {
        poema_versions::captured_project(s, &archive_basis.project, &staged.project, &addressed)?
    })
    .clone();
    for id in r.import_seeds {
        if !created_sequences.contains(&id) || !seen.contains(&id) || addressed.contains(&ItemId(id)) {
            return Err(bad(CMD, "import seeds must identify their own new, edited creation, outside follow/archive scopes"));
        }
        // captured() may already retain a new namespace when other versions
        // exist. Remove only that exact newly-generated first entry, then let
        // the seed validator check the original namespace and final graph.
        let a = poema_versions::address(&staged.project, ItemId(id))?.ok_or_else(|| bad(CMD, "import seed identity missing"))?;
        let key = SequenceHistory::key(&a.project, &a.alias).map_err(|e| bad(CMD, e))?;
        if !s.sequence_history.versions.contains_key(&key) {
            history.versions.remove(&key);
        }
        poema_versions::capture_import_seed(s, &staged.project, &mut history, ItemId(id))?;
    }
    seen.clear();
    for append in r.follow_appends {
        if !seen.insert(append.sequence) || append.entries.is_empty() {
            return Err(bad(CMD, "follow namespaces must be unique with nonempty entries"));
        }
        let id = ItemId(append.sequence);
        let address = poema_versions::address(&staged.project, id)?.ok_or_else(|| bad(CMD, "follow needs native editorial identity/version"))?;
        let key = SequenceHistory::key(&address.project, &address.alias).map_err(|e| bad(CMD, e))?;
        SequenceHistory::validate_follow_entries(&append.entries).map_err(|e| bad(CMD, e))?;
        if append.entries.iter().any(|entry| entry["version"].as_u64() != Some(address.version)) {
            return Err(bad(CMD, "new follow entries must name the staged editorial version"));
        }
        let mut prior = if let Some(prior) = history.follow_records.get(&key) {
            prior.clone()
        } else {
            let item = s.project.item(id).ok_or_else(|| bad(CMD, "follow sequence is not an existing cut"))?;
            match item.metadata.get(crate::poema_sequences::RECORD_KEY) {
                None => Vec::new(),
                Some(text) => {
                    let record: Value = serde_json::from_str(text).map_err(|e| bad(CMD, e.to_string()))?;
                    match record["props"].get("follows") {
                        None => Vec::new(),
                        Some(entries) => serde_json::from_value(entries.clone()).map_err(|e| bad(CMD, e.to_string()))?,
                    }
                }
            }
        };
        SequenceHistory::validate_follow_entries(&prior).map_err(|e| bad(CMD, e))?;
        let mut keys: BTreeSet<String> = prior.iter().filter_map(|e| e["key"].as_str().map(str::to_owned)).collect();
        for entry in append.entries {
            if !keys.insert(entry["key"].as_str().unwrap_or_default().to_owned()) {
                return Err(bad(CMD, "follow already recorded; read the current native audit"));
            }
            prior.push(entry);
        }
        if prior.len() > 300 {
            prior.drain(..prior.len() - 300);
        }
        history.follow_records.insert(key, prior);
    }
    for append in r.fit_pick_appends {
        let id = ItemId(append.sequence);
        if !addressed.contains(&id) || staged.project.sequence(id) == s.project.sequence(id) || append.entries.is_empty() || append.entries.len() > 1 {
            return Err(bad(CMD, "a fit-pick receipt requires one real edited sequence and one row"));
        }
        let address = poema_versions::address(&staged.project, id)?.ok_or_else(|| bad(CMD, "fit pick needs native editorial identity/version"))?;
        let key = SequenceHistory::key(&address.project, &address.alias).map_err(|e| bad(CMD, e))?;
        SequenceHistory::validate_fit_pick_entries(&key, &append.entries).map_err(|e| bad(CMD, e))?;
        if append.entries.iter().any(|row| row["result"]["version"].as_u64() != Some(address.version)) {
            return Err(bad(CMD, "fit-pick receipt must name the staged editorial version"));
        }
        let prior = history.fit_pick_records.entry(key.clone()).or_default();
        if append.entries.iter().any(|row| prior.iter().any(|old| old["id"] == row["id"])) {
            return Err(bad(CMD, "fit pick already recorded; recover its existing receipt without replay"));
        }
        prior.extend(append.entries);
        SequenceHistory::validate_fit_pick_entries(&key, prior).map_err(|e| bad(CMD, e))?;
    }
    for audit in r.assembly_audits {
        let id = ItemId(audit.sequence);
        let address = poema_versions::address(&staged.project, id)?.ok_or_else(|| bad(CMD, "assembly audit needs native editorial identity"))?;
        let item = staged.project.item(id).ok_or_else(|| bad(CMD, "assembly sequence missing"))?;
        let record: Value = serde_json::from_str(item.metadata.get(crate::poema_sequences::RECORD_KEY).ok_or_else(|| bad(CMD, "assembly catalog missing"))?)
            .map_err(|e| bad(CMD, e.to_string()))?;
        if !record["props"]["style"]["assembly"].is_object() {
            return Err(bad(CMD, "assembly audit requires a single-song assembly catalog"));
        }
        let key = SequenceHistory::key(&address.project, &address.alias).map_err(|e| bad(CMD, e))?;
        if history.versions.get(&key).and_then(|versions| versions.get(&audit.version)).is_none_or(|version| version.native_sequence != id)
            || history.assembly_audits.get(&key).is_some_and(|old| old.version > audit.version)
        {
            return Err(bad(CMD, "assembly audit must name a retained native version without regressing its publication"));
        }
        history
            .assembly_audits
            .insert(key, filmcraft_project::AssemblyAudit { version: audit.version, file: format!("assembly_{}_v{}.json", address.alias, audit.version) });
    }
    poema_versions::preflight(&staged.project, &history)?;
    staged.sequence_history = Arc::new(history);
    Ok((staged, results, label))
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_project::{ClipId, ItemKind};
    fn fixture() -> (Session, ItemId, ItemId, ClipId, ClipId) {
        let mut s = Session::default();
        let (p, a) = crate::demo::demo_project(&s.media);
        s.project = Arc::new(p);
        s.state.active_sequence = Some(a);
        let q = s.project.sequence(a).unwrap();
        let mut clip = q.video_tracks[0].items[0].clone();
        let c = clip.id;
        let settings = q.settings.clone();
        let p = Arc::make_mut(&mut s.project);
        let b = p.new_sequence("Second independent cut", settings, 1, 1, None);
        clip.id = ClipId(p.alloc_id());
        let d = clip.id;
        Arc::make_mut(match &mut p.items.get_mut(&b).unwrap().kind {
            ItemKind::Sequence(q) => q,
            _ => panic!("fixture"),
        })
        .video_tracks[0]
            .items
            .push(clip);
        for (id, alias) in [(a, "q_a"), (b, "q_b")] {
            p.items
                .get_mut(&id)
                .unwrap()
                .metadata
                .insert(crate::poema_metadata::KEY.into(), json!({"schema":1,"project_id":"p_fixture","sequence_id":alias,"root":{"version":1}}).to_string());
        }
        s.state.selection = vec![c];
        s.state.open_sequences = vec![a, b];
        (s, a, b, c, d)
    }
    fn trim(c: ClipId) -> Value {
        json!({"command":"timeline.trim","params":{"clip":c.0,"edge":"out","deltaFrames":-1}})
    }
    fn entry(key: &str) -> Value {
        json!({"key":key,"action":"flagged","version":1,"change":"same legacy ruling"})
    }
    fn request(s: &mut Session, scopes: Value, appends: Value) -> Value {
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        json!({"token":basis["token"],"scopes":scopes,"followAppends":appends})
    }
    #[test]
    fn multiple_cuts_commit_once_and_audit_survives_owned_undo_redo_and_file_roundtrip() {
        let (mut s, a, b, c, d) = fixture();
        let before = s.project.clone();
        let state = crate::native_document::bounded_json(&s.state).unwrap();
        let depth = s.history.undo.len();
        let rev = s.revision;
        let (_, events, _lease) = s.command_journal.subscribe().unwrap();
        let p = request(
            &mut s,
            json!([{"sequence":a.0,"operations":[trim(c)]},{"sequence":b.0,"operations":[trim(d)]}]),
            json!([{"sequence":a.0,"entries":[entry("c|sort:moved")]},{"sequence":b.0,"entries":[entry("d|moment:rejected")]}]),
        );
        let preview = s.execute(CMD, p.clone()).unwrap();
        assert!(Arc::ptr_eq(&before, &s.project));
        assert!(s.sequence_history.follow_records.is_empty());
        assert_eq!(s.revision, rev);
        assert_eq!(s.history.undo.len(), depth);
        assert!(events.try_recv().is_err());
        let result = s.execute("agent.commitPreview", json!({"token":p["token"],"preview":preview["preview"]})).unwrap();
        let after = s.project.clone();
        for (q, clip) in [(a, c), (b, d)] {
            let original = before.sequence(q).unwrap();
            let actual = s.project.sequence(q).unwrap();
            assert_eq!(actual.video_tracks[0].items[0].id, clip);
            assert_eq!(actual.video_tracks[0].items[0].duration, original.video_tracks[0].items[0].duration - original.settings.frame_rate.frame_duration());
        }
        assert_eq!(s.history.undo.len(), depth + 1);
        assert_eq!(crate::native_document::bounded_json(&s.state).unwrap(), state);
        assert_eq!(events.try_recv().unwrap()["command"], "agent.commitPreview");
        let history = s.sequence_history.clone();
        assert_eq!(history.follow_records.len(), 2);
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.undo", json!({"token":read["token"],"commit":result["commit"]})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.project));
        assert_eq!(*s.sequence_history, *history);
        assert_eq!(events.try_recv().unwrap()["command"], "agent.undo");
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.redo", json!({"token":read["token"],"commit":result["commit"]})).unwrap();
        assert!(Arc::ptr_eq(&after, &s.project));
        assert_eq!(*s.sequence_history, *history);
        assert_eq!(events.try_recv().unwrap()["command"], "agent.redo");
        assert!(events.try_recv().is_err());
        let bytes = filmcraft_format::try_encode_with_history(&s.project, None, Some(&s.sequence_history), false).unwrap();
        let decoded = filmcraft_format::decode(&bytes).unwrap();
        assert_eq!(decoded.project, *s.project);
        assert_eq!(decoded.history, *history);
    }
    #[test]
    fn invalid_suffix_duplicate_cross_scope_history_race_and_metadata_overflow_are_atomic() {
        let (mut s, a, b, c, d) = fixture();
        let before = s.project.clone();
        let history = s.sequence_history.clone();
        let rev = s.revision;
        let depth = s.history.undo.len();
        for scopes in [
            json!([{"sequence":a.0,"operations":[trim(c)]},{"sequence":b.0,"operations":[trim(c)]}]),
            json!([{"sequence":a.0,"operations":[trim(c)]},{"sequence":a.0,"operations":[trim(c)]}]),
            json!([{"sequence":b.0,"operations":[trim(d),{"command":"file.saveAs","params":{"path":"forbidden"}}]}]),
        ] {
            let p = request(&mut s, scopes, json!([]));
            assert!(s.execute(CMD, p).is_err());
        }
        for entries in [
            json!([{"key":"x","action":"replace","version":1}]),
            json!([entry("x"), entry("x")]),
            json!([{"key":"x","action":"removed","version":2}]),
            json!([{"key":"x","action":"flagged","version":1,"change":"x".repeat(32768)}]),
        ] {
            let p = request(&mut s, json!([{"sequence":a.0,"operations":[trim(c)]}]), json!([{"sequence":b.0,"entries":entries}]));
            assert!(s.execute(CMD, p).is_err());
        }
        assert!(Arc::ptr_eq(&before, &s.project));
        assert!(Arc::ptr_eq(&history, &s.sequence_history));
        assert_eq!(s.revision, rev);
        assert_eq!(s.history.undo.len(), depth);
        let p = request(&mut s, json!([]), json!([{"sequence":a.0,"entries":[entry("x")]}]));
        let preview = s.execute(CMD, p.clone()).unwrap();
        s.sequence_history = Arc::new((*history).clone());
        assert!(s.execute("agent.commitPreview", json!({"token":p["token"],"preview":preview["preview"]})).is_err());
        assert!(Arc::ptr_eq(&before, &s.project));
        assert_eq!(s.history.undo.len(), depth);
    }
    #[test]
    fn audit_only_has_no_cut_undo_and_rejects_repeated_ruling_after_undo() {
        let (mut s, a, _, c, _) = fixture();
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        let done = s.execute("agent.apply", json!({"token":read["token"],"operations":[trim(c)]})).unwrap();
        let depth = s.history.undo.len();
        let cut = s.project.clone();
        let p = request(&mut s, json!([]), json!([{"sequence":a.0,"entries":[entry("once")]}]));
        let preview = s.execute(CMD, p.clone()).unwrap();
        let result = s.execute("agent.commitPreview", json!({"token":p["token"],"preview":preview["preview"]})).unwrap();
        assert_eq!(result["changed"], true);
        assert!(result.get("commit").is_none());
        assert!(Arc::ptr_eq(&cut, &s.project));
        assert_eq!(s.history.undo.len(), depth);
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.undo", json!({"token":read["token"],"commit":done["commit"]})).unwrap();
        assert_eq!(s.sequence_history.follow_records["p_fixture|q_a"], [entry("once")]);
        let p = request(&mut s, json!([]), json!([{"sequence":a.0,"entries":[entry("once")]}]));
        assert!(s.execute(CMD, p).is_err());
    }
    // Original synthetic policy rows by @1nspired, no external film data.
    fn fit_pick_row(id: &str) -> Value {
        json!({"schema":2,"id":id,"via":"candidate-pick","kind":"pick","op":"fit_window","class":"taste","train":true,
            "source":{"timeline_id":"q_a"},"proposal":{"sequence":"q_a","version":1,"candidates":[{"in":0,"out":1}]},
            "result":{"version":2,"chosen":0},"before":[{}],"after":[{}],"provenance":{"by":"human"}})
    }
    fn fit_pick_request(s: &mut Session, a: ItemId, c: ClipId, row: Value) -> Value {
        let settings = &s.project.sequence(a).unwrap().settings;
        let metadata = json!({"schema":1,"project_id":"p_fixture","sequence_id":"q_a","root":{"version":2},"fields":["version"],
            "settings":{"width":settings.width,"height":settings.height,"fps":settings.frame_rate.as_f64()},"tracks":{},"assets":{},"links":{}});
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        json!({"token":read["token"],"scopes":[{"sequence":a.0,"operations":[trim(c),
            {"command":"poema.setSequenceMetadata","params":{"metadata":metadata}}]}],
            "archiveScopes":[a.0],"fitPickAppends":[{"sequence":a.0,"entries":[row]}]})
    }
    #[test]
    fn fit_pick_cut_and_durable_receipt_commit_once_and_receipt_survives_undo_and_reopen() {
        let (mut s, a, _, c, _) = fixture();
        let original = s.project.clone();
        let row = fit_pick_row("fr_own_choice");
        let request = fit_pick_request(&mut s, a, c, row.clone());
        let preview = s.execute(CMD, request.clone()).unwrap();
        assert_eq!(s.project, original);
        assert!(s.sequence_history.fit_pick_records.is_empty());
        let commit = s.execute("agent.commitPreview", json!({"token":request["token"],"preview":preview["preview"]})).unwrap();
        let key = "p_fixture|q_a";
        assert_eq!(s.sequence_history.fit_pick_records[key].as_slice(), std::slice::from_ref(&row));
        let edited = s.project.clone();
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.undo", json!({"token":read["token"],"commit":commit["commit"]})).unwrap();
        assert_eq!(s.project, original);
        assert_eq!(s.sequence_history.fit_pick_records[key].as_slice(), std::slice::from_ref(&row));
        s.execute("edit.redo", json!({})).unwrap();
        assert_eq!(s.project, edited);
        let bytes = filmcraft_format::try_encode_with_history(&s.project, None, Some(&s.sequence_history), true).unwrap();
        let loaded = filmcraft_format::decode(&bytes).unwrap();
        assert_eq!(loaded.project, *edited);
        assert_eq!(loaded.history.fit_pick_records[key], [row]);
        assert_eq!(loaded.history, *s.sequence_history);
    }
    #[test]
    fn fit_pick_receipts_refuse_foreign_duplicate_and_record_only_changes_atomically() {
        let (mut s, a, _, c, _) = fixture();
        let original = s.project.clone();
        let history = s.sequence_history.clone();
        let mut row = fit_pick_row("fr_own_choice");
        row["source"]["timeline_id"] = json!("q_foreign");
        let bad = fit_pick_request(&mut s, a, c, row);
        assert!(s.execute(CMD, bad).is_err());
        assert_eq!(s.project, original);
        assert_eq!(s.sequence_history, history);
        let request = fit_pick_request(&mut s, a, c, fit_pick_row("fr_own_choice"));
        let preview = s.execute(CMD, request.clone()).unwrap();
        s.execute("agent.commitPreview", json!({"token":request["token"],"preview":preview["preview"]})).unwrap();
        let edited = s.project.clone();
        let audit = s.sequence_history.clone();
        let duplicate = fit_pick_request(&mut s, a, c, fit_pick_row("fr_own_choice"));
        assert!(s.execute(CMD, duplicate).is_err());
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        assert!(s.execute(CMD, json!({"token":read["token"],"scopes":[{"sequence":a.0,"operations":[]}],"fitPickAppends":[{"sequence":a.0,"entries":[fit_pick_row("fr_other")]}]})).is_err());
        assert_eq!(s.project, edited);
        assert_eq!(s.sequence_history, audit);
    }
}

#[cfg(test)]
mod imported_audit_tests {
    use super::*;
    #[test]
    fn first_append_seeds_imported_native_audit_once_and_retains_last_three_hundred() {
        let mut s = Session::default();
        let (p, q) = crate::demo::demo_project(&s.media);
        s.project = Arc::new(p);
        s.state.active_sequence = Some(q);
        let old: Vec<_> = (0..300).map(|n| json!({"key":format!("old-{n}"),"action":"flagged","version":1,"ts":"original saved timestamp"})).collect();
        let p = Arc::make_mut(&mut s.project);
        let item = p.items.get_mut(&q).unwrap();
        item.metadata
            .insert(crate::poema_metadata::KEY.into(), json!({"schema":1,"project_id":"p_seed","sequence_id":"q_seed","root":{"version":1}}).to_string());
        item.metadata.insert(
            crate::poema_sequences::RECORD_KEY.into(),
            json!({"schema":1,"project_id":"p_seed","sequence_id":"q_seed","props":{"follows":old}}).to_string(),
        );
        let row = json!({"key":"new","action":"flagged","version":1,"change":"exact new ruling"});
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        let preview = s.execute(CMD, json!({"token":read["token"],"scopes":[],"followAppends":[{"sequence":q.0,"entries":[row]}]})).unwrap();
        s.execute("agent.commitPreview", json!({"token":read["token"],"preview":preview["preview"]})).unwrap();
        let actual = &s.sequence_history.follow_records["p_seed|q_seed"];
        assert_eq!(actual.len(), 300);
        assert_eq!(&actual[..299], &old[1..]);
        assert_eq!(actual[299], row);
        assert!(s.history.undo.is_empty());
        // Even if a stale presentation record exists, subsequent appends use the
        // essential native audit and cannot resurrect the dropped original entry.
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        let row2 = json!({"key":"new-2","action":"removed","version":1});
        let preview = s.execute(CMD, json!({"token":read["token"],"scopes":[],"followAppends":[{"sequence":q.0,"entries":[row2]}]})).unwrap();
        s.execute("agent.commitPreview", json!({"token":read["token"],"preview":preview["preview"]})).unwrap();
        let actual = &s.sequence_history.follow_records["p_seed|q_seed"];
        assert_eq!(&actual[..298], &old[2..]);
        assert_eq!(actual[298], row);
        assert_eq!(actual[299], row2);
    }
}

#[cfg(test)]
mod version_tests {
    use super::*;
    // Original synthetic whole-caller archive fixture by @1nspired, using
    // FilmCraft's own generated demonstration source.
    fn archive_fixture() -> (Session, ItemId, filmcraft_project::ClipId, Value) {
        let mut s = Session::default();
        let (p, q) = crate::demo::demo_project(&s.media);
        s.project = Arc::new(p);
        s.state.active_sequence = Some(q);
        let seq = s.project.sequence(q).unwrap();
        let clip = seq.video_tracks[0].items[0].id;
        let settings = &seq.settings;
        let meta = json!({"schema":1,"project_id":"p_archive","sequence_id":"q_archive","root":{"version":1},"fields":["version"],"settings":{"width":settings.width,"height":settings.height,"fps":settings.frame_rate.as_f64()},"tracks":{},"assets":{},"links":{}});
        Arc::make_mut(&mut s.project).items.get_mut(&q).unwrap().metadata.insert(crate::poema_metadata::KEY.into(), meta.to_string());
        (s, q, clip, meta)
    }
    #[test]
    fn explicit_archive_scopes_keep_both_cuts_and_undone_numbers_without_a_fake_follow() {
        let (mut s, q, clip, mut meta) = archive_fixture();
        let before = s.project.clone();
        let depth = s.history.undo.len();
        meta["root"]["version"] = json!(2);
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        let preview=s.execute(CMD,json!({"token":read["token"],"scopes":[{"sequence":q.0,"operations":[{"command":"timeline.trim","params":{"clip":clip.0,"edge":"out","deltaFrames":-1}},{"command":"poema.setSequenceMetadata","params":{"metadata":meta}}]}],"archiveScopes":[q.0]})).unwrap();
        assert_eq!(s.project, before);
        assert!(s.sequence_history.is_empty());
        assert_eq!(s.history.undo.len(), depth);
        let commit = s.execute("agent.commitPreview", json!({"token":read["token"],"preview":preview["preview"]})).unwrap();
        let after = s.project.clone();
        assert!(s.sequence_history.follow_records.is_empty());
        let versions = &s.sequence_history.versions["p_archive|q_archive"];
        assert_eq!(*versions[&1].snapshot, *before);
        assert_eq!(*versions[&2].snapshot, *after);
        assert_eq!(s.history.undo.len(), depth + 1);
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.undo", json!({"token":read["token"],"commit":commit["commit"]})).unwrap();
        assert_eq!(s.project, before);
        let info = s.execute("poema.versionInfo", json!({"sequence":q.0})).unwrap();
        assert_eq!(info["currentVersion"], 1);
        assert_eq!(info["nextVersion"], 3);
        let bytes = filmcraft_format::try_encode_with_history(&s.project, None, Some(&s.sequence_history), false).unwrap();
        let loaded = filmcraft_format::decode(&bytes).unwrap();
        assert_eq!(loaded.project, *before);
        assert_eq!(loaded.history, *s.sequence_history);
        s.execute("timeline.trim", json!({"clip":clip.0,"edge":"out","deltaFrames":-1})).unwrap();
        let changed = s.project.clone();
        meta["root"]["version"] = json!(3);
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        assert!(s.execute(CMD,json!({"token":read["token"],"scopes":[{"sequence":q.0,"operations":[{"command":"poema.setSequenceMetadata","params":{"metadata":meta}}]}],"archiveScopes":[q.0]})).unwrap_err().to_string().contains("unversioned native changes diverged"));
        assert_eq!(s.project, changed);
    }
    #[test]
    fn archive_scopes_refuse_duplicates_and_foreign_addresses_without_publishing_a_prefix() {
        let (mut s, q, clip, _) = archive_fixture();
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let revision = s.revision;
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        assert!(s.execute(CMD,json!({"token":read["token"],"scopes":[{"sequence":q.0,"operations":[{"command":"timeline.trim","params":{"clip":clip.0,"edge":"out","deltaFrames":-1}}]}],"archiveScopes":[q.0]})).unwrap_err().to_string().contains("requires a changed editorial version"));
        for scopes in [vec![q.0, q.0], vec![u64::MAX], vec![q.0, u64::MAX]] {
            let read = s.execute("agent.snapshot", json!({})).unwrap();
            assert!(s.execute(CMD,json!({"token":read["token"],"scopes":[{"sequence":q.0,"operations":[{"command":"timeline.trim","params":{"clip":clip.0,"edge":"out","deltaFrames":-1}}]}],"archiveScopes":scopes})).is_err());
            assert_eq!(s.project, before);
            assert!(s.sequence_history.is_empty());
            assert_eq!(s.history.undo.len(), depth);
            assert_eq!(s.revision, revision);
        }
    }
    #[test]
    fn follow_keeps_both_native_graphs_and_reserves_undone_version_numbers() {
        let mut s = Session::default();
        let (p, q) = crate::demo::demo_project(&s.media);
        s.project = Arc::new(p);
        s.state.active_sequence = Some(q);
        let seq = s.project.sequence(q).unwrap();
        let clip = seq.video_tracks[0].items[0].id;
        let settings = seq.settings.clone();
        let meta = json!({"schema":1,"project_id":"p_versions","sequence_id":"q_versions","root":{"version":1},"fields":["version"],"settings":{"width":settings.width,"height":settings.height,"fps":settings.frame_rate.as_f64()},"tracks":{},"assets":{},"links":{}});
        Arc::make_mut(&mut s.project).items.get_mut(&q).unwrap().metadata.insert(crate::poema_metadata::KEY.into(), meta.to_string());
        let before = s.project.clone();
        for (field, value) in [("project_id", "p_foreign"), ("sequence_id", "q_foreign")] {
            let mut foreign = meta.clone();
            foreign[field] = json!(value);
            let read = s.execute("agent.snapshot", json!({})).unwrap();
            let refused=s.execute(CMD,json!({"token":read["token"],"scopes":[{"sequence":q.0,"operations":[{"command":"poema.setSequenceMetadata","params":{"metadata":foreign}}]}],"followAppends":[{"sequence":q.0,"entries":[{"key":"foreign","action":"flagged","version":1}]}]})).unwrap_err();
            assert!(refused.to_string().contains("retain their native editorial identity"));
            assert!(Arc::ptr_eq(&before, &s.project));
            assert!(s.sequence_history.is_empty());
            assert!(s.history.undo.is_empty());
        }
        let mut next = meta;
        next["root"]["version"] = json!(2);
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        let preview=s.execute(CMD,json!({"token":read["token"],"scopes":[{"sequence":q.0,"operations":[{"command":"timeline.trim","params":{"clip":clip.0,"edge":"out","deltaFrames":-1}},{"command":"poema.setSequenceMetadata","params":{"metadata":next}}]}],"followAppends":[{"sequence":q.0,"entries":[{"key":"remove-one","action":"removed","version":2}]}]})).unwrap();
        let done = s.execute("agent.commitPreview", json!({"token":read["token"],"preview":preview["preview"]})).unwrap();
        let after = s.project.clone();
        let versions = &s.sequence_history.versions["p_versions|q_versions"];
        assert_eq!(*versions[&1].snapshot, *before);
        assert_eq!(*versions[&2].snapshot, *after);
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.undo", json!({"token":read["token"],"commit":done["commit"]})).unwrap();
        let info = s.execute("poema.versionInfo", json!({"sequence":q.0})).unwrap();
        assert_eq!(info["currentVersion"], 1);
        assert_eq!(info["nextVersion"], 3);
        assert_eq!(s.sequence_history.follow_records["p_versions|q_versions"][0]["version"], 2);
        let bytes = filmcraft_format::try_encode_with_history(&s.project, None, Some(&s.sequence_history), false).unwrap();
        let loaded = filmcraft_format::decode(&bytes).unwrap();
        assert_eq!(loaded.project, *before);
        assert_eq!(loaded.history, *s.sequence_history);
    }
}

#[cfg(test)]
mod media_import_tests {
    use super::*;
    // Original synthetic IEEE-float silence, generated in memory by @1nspired.
    #[test]
    fn streamed_catalog_is_private_until_commit_and_late_bad_import_discards_the_prefix() {
        let path = std::env::temp_dir().join(format!("fc-private-catalog-{}.wav", agent_bridge::fresh_owner()));
        let mut bytes = crate::previews::wav_header_f32(48, 48000).unwrap().to_vec();
        bytes.resize(bytes.len() + 48 * 2 * 4, 0);
        std::fs::write(&path, &bytes).unwrap();
        let mut s = Session::new(Arc::new(crate::FsServices));
        let before = s.project.clone();
        let state = crate::native_document::bounded_json(&s.state).unwrap();
        let depth = s.history.undo.len();
        let (_, events, _lease) = s.command_journal.subscribe().unwrap();
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        let args = json!({"token":read["token"],"scopes":[],"mediaImports":[path]});
        let preview = s.execute(CMD, args.clone()).unwrap();
        assert_eq!(s.project, before);
        assert_eq!(s.history.undo.len(), depth);
        assert!(events.try_recv().is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        for imports in [
            json!([path, path]),
            json!([path, path.with_file_name("missing-private-catalog.wav")]),
            json!([path, "relative.wav"]),
            json!([path, "/tmp/not-media.fcproj"]),
        ] {
            let mut bad = args.clone();
            bad["mediaImports"] = imports;
            assert!(s.execute(CMD, bad).is_err());
            assert_eq!(s.project, before);
            assert_eq!(s.history.undo.len(), depth);
            assert!(events.try_recv().is_err());
        }
        let result = s.execute("agent.commitPreview", json!({"token":read["token"],"preview":preview["preview"]})).unwrap();
        assert_eq!(s.project.items.len(), before.items.len() + 1);
        assert_eq!(s.history.undo.len(), depth + 1);
        assert_eq!(crate::native_document::bounded_json(&s.state).unwrap(), state);
        assert_eq!(events.try_recv().unwrap()["command"], "agent.commitPreview");
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.undo", json!({"token":read["token"],"commit":result["commit"]})).unwrap();
        assert_eq!(s.project, before);
        assert_eq!(events.try_recv().unwrap()["command"], "agent.undo");
        assert!(events.try_recv().is_err());
        std::fs::remove_file(path).unwrap();
    }
}

// Original synthetic IEEE-float audio and tracked in-memory readers by @1nspired.
#[cfg(test)]
mod preview_media_tests {
    use super::*;
    use filmcraft_media::{SharedReader, reader::MemReader};
    use std::sync::{Mutex, Weak};

    struct Files {
        bytes: Arc<[u8]>,
        opened: Mutex<Vec<Weak<dyn filmcraft_media::reader::ByteReader>>>,
    }
    impl crate::Services for Files {
        fn read_file(&self, _path: &str) -> std::io::Result<Vec<u8>> {
            Err(std::io::Error::other("synthetic fixture requires streamed reads"))
        }
        fn write_file(&self, _path: &str, _data: &[u8]) -> std::io::Result<()> {
            Err(std::io::Error::other("synthetic fixture is read only"))
        }
        fn file_size(&self, _path: &str) -> std::io::Result<u64> {
            Ok(self.bytes.len() as u64)
        }
        fn read_range(&self, _path: &str, offset: u64, len: usize) -> std::io::Result<Vec<u8>> {
            let start = usize::try_from(offset).unwrap_or(self.bytes.len()).min(self.bytes.len());
            let end = start.saturating_add(len).min(self.bytes.len());
            Ok(self.bytes[start..end].to_vec())
        }
        fn reader(&self, _path: &str) -> Option<std::io::Result<SharedReader>> {
            let reader: SharedReader = Arc::new(MemReader(self.bytes.clone()));
            self.opened.lock().unwrap().push(Arc::downgrade(&reader));
            Some(Ok(reader))
        }
    }
    impl Files {
        fn retained_readers(&self) -> usize {
            self.opened.lock().unwrap().iter().filter(|r| r.strong_count() > 0).count()
        }
    }
    fn fixture() -> (Session, Arc<Files>, String) {
        let mut bytes = crate::previews::wav_header_f32(2, 48000).unwrap().to_vec();
        for sample in [0.25_f32, -0.5, -0.25, 0.5] {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        let files = Arc::new(Files { bytes: bytes.into(), opened: Mutex::default() });
        let s = Session::new(files.clone());
        let path = std::env::temp_dir().join("preview-media-child").join("..").join("preview-media.wav").to_string_lossy().into_owned();
        s.media.add_stored_paths([path.clone()], None);
        assert_ne!(s.media.follow(&path).unwrap(), path, "stored path has an independently observable normalized policy");
        (s, files, path)
    }
    fn request(s: &mut Session, path: &str) -> Value {
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        json!({"token":read["token"],"scopes":[],"mediaImports":[path]})
    }
    #[test]
    fn discarded_and_stale_project_imports_release_readers_without_relaxing_live_paths() {
        for stale in [false, true] {
            let (mut s, files, path) = fixture();
            let policy = s.media.follow(&path).unwrap();
            let project = s.project.clone();
            let args = request(&mut s, &path);
            let preview = s.execute(CMD, args.clone()).unwrap();
            assert!(files.retained_readers() > 0, "the pending preview owns its streamed decoder");
            assert_eq!(s.media.follow(&path).unwrap(), policy, "a preview must not allow a stored live path");
            if stale {
                s.state.linked_selection = !s.state.linked_selection;
                assert!(s.execute("agent.commitPreview", json!({"token":args["token"],"preview":preview["preview"]})).is_err());
                assert_eq!(s.media.follow(&path).unwrap(), policy);
            }
            s.execute("agent.discardPreview", json!({"preview":preview["preview"]})).unwrap();
            assert_eq!(files.retained_readers(), 0, "discard releases every imported streamed reader");
            assert!(Arc::ptr_eq(&s.project, &project));
            assert!(s.history.undo.is_empty());
        }
    }
    #[test]
    fn a_late_project_stage_error_releases_imported_readers_and_preserves_live_path_policy() {
        let (mut s, files, path) = fixture();
        let policy = s.media.follow(&path).unwrap();
        let project = s.project.clone();
        let mut args = request(&mut s, &path);
        args["scopes"] = json!([{"sequence":u64::MAX,"operations":[{"command":"timeline.trim","params":{"clip":1,"edge":"out","deltaFrames":-1}}]}]);
        assert!(s.execute(CMD, args).is_err());
        assert!(files.opened.lock().unwrap().len() > 1, "the failure follows an actual streamed import");
        assert_eq!(files.retained_readers(), 0, "a rejected suffix must drop the staged streamed decoder");
        assert_eq!(s.media.follow(&path).unwrap(), policy);
        assert!(Arc::ptr_eq(&s.project, &project));
        assert!(s.history.undo.is_empty());
    }
    #[test]
    fn accepted_project_import_adopts_its_decoder_and_path_with_one_edit_and_undo() {
        let (mut s, files, path) = fixture();
        let before = s.project.clone();
        let args = request(&mut s, &path);
        let preview = s.execute(CMD, args.clone()).unwrap();
        let imported = preview["results"][0]["item"].as_u64().unwrap();
        let committed = s.execute("agent.commitPreview", json!({"token":args["token"],"preview":preview["preview"]})).unwrap();
        assert_eq!(s.media.follow(&path).unwrap(), path);
        assert_eq!(s.history.undo.len(), 1);
        let opened = files.opened.lock().unwrap().len();
        let source = s.media.full_res_source(&s.project, ItemId(imported), &*s.services).unwrap();
        assert_eq!(files.opened.lock().unwrap().len(), opened, "commit adopts the already opened source");
        assert_eq!(source.audio(0, 2, 48000).unwrap().channels, vec![vec![0.25, -0.25], vec![-0.5, 0.5]]);
        drop(source);
        assert!(files.retained_readers() > 0);
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.undo", json!({"token":read["token"],"commit":committed["commit"]})).unwrap();
        assert_eq!(s.project, before);
    }
}
