//! Fork-only essential state is not an upstream schema migration. The mandatory
//! format discriminator makes an unchanged upstream reader refuse clearly,
//! before serde could ignore any audible or ownership state.
use super::{FORMAT_ID, FormatError, Loaded, MIGRATIONS, Project, ProjectView, SequenceHistory, Value, generator};
use serde::{Deserialize, Serialize};
pub(super) const TAG: &str = "filmcraft.project+poema (requires Poema extension support)";
// v11 remains reserved for the unreleased draft. Film defaults require v16.
const VERSION: u32 = 16;
const MAX_ENTRIES: usize = 100_000;
const MAX_DEPTH: usize = 96;
const MANAGED_BYTES: usize = 4 * 1024 * 1024;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    path: Vec<String>,
    value: Value,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Extension {
    version: u32,
    state: Vec<Entry>,
    #[serde(default)]
    history: SequenceHistory,
}
fn has_carrier_mapping(value: &Value, depth: usize) -> Result<bool, FormatError> {
    if depth > MAX_DEPTH {
        return Err(error("Poema extension exceeds structural bounds"));
    }
    match value {
        Value::Object(obj) => {
            if obj.get("id").is_some_and(Value::is_string) && obj.contains_key("handoffOffset") {
                return Ok(true);
            }
            for child in obj.values() {
                if has_carrier_mapping(child, depth + 1)? {
                    return Ok(true);
                }
            }
        }
        Value::Array(values) => {
            for child in values {
                if has_carrier_mapping(child, depth + 1)? {
                    return Ok(true);
                }
            }
        }
        _ => {}
    }
    Ok(false)
}
fn has_component_links(project: &Project) -> bool {
    project.items.values().any(|item| item.metadata.contains_key(filmcraft_project::COMPONENT_LINKS_KEY))
}
fn has_framing(project: &Project) -> bool {
    project.items.iter().any(|(&id, item)| {
        item.metadata.contains_key(filmcraft_project::FRAME_LAYOUT_KEY)
            || project.sequence(id).is_some_and(|q| {
                q.all_tracks().any(|t| t.items.iter().any(|c| c.identity.as_ref().is_some_and(|i| i.annotations.contains_key(filmcraft_project::REFRAME_KEY))))
            })
    })
}
fn has_scratch(project: &Project) -> bool {
    project.sequences().any(|item| {
        item.as_sequence().is_some_and(|q| {
            q.all_tracks().any(|t| {
                t.items.iter().any(|c| {
                    c.effects.iter().any(|e| e.effect == "clip_audio_window")
                        || c.identity.as_ref().is_some_and(|i| i.annotations.contains_key("poema.scratchIsolation.v1"))
                })
            })
        })
    })
}
fn error(s: impl Into<String>) -> FormatError {
    FormatError::Corrupt(s.into())
}
fn has_walk(project: &Project) -> bool {
    project.items.values().any(|i| i.metadata.contains_key("poema.walk.v1"))
}
fn has_unresolved_timing(project: &Project) -> bool {
    project.items.values().any(|i| i.metadata.contains_key(filmcraft_project::LINK_TIMING_AMBIGUITY_KEY))
}
fn has_camera_program(project: &Project) -> bool {
    project.items.values().any(|i| i.metadata.contains_key("poema.cameraProgram.v1"))
}
fn has_audio_sync(project: &Project) -> bool {
    !project.poema_audio_sync.is_empty()
        || project.items.values().any(|i| {
            i.metadata.get("poema.editorial.v1").and_then(|raw| serde_json::from_str::<Value>(raw).ok()).is_some_and(|v| v.get("track_order").is_some())
        })
}
fn audio_sync_address(path: &[String]) -> bool {
    path.len() == 1 && path[0] == "poema_audio_sync"
}
fn programme_field(path: &[String]) -> bool {
    path.len() == 5
        && path[0] == "items"
        && path[1].parse::<u64>().is_ok()
        && path[2] == "kind"
        && path[3] == "Sequence"
        && matches!(path[4].as_str(), "program_transitions" | "audio_crossfades")
}
fn field(key: &str, parent: &str, value: &Value) -> bool {
    key == "poema_film_format" && parent.is_empty()
        || matches!(key, "source_end_offset" | "program_extent" | "stereo_balance" | "mono_source" | "offset_intents" | "in_handle" | "out_handle")
        || key == "identity" && value.get("id").is_some_and(Value::is_string)
        || parent == "metadata" && key.starts_with("poema.")
        || parent == "lanes" && matches!(key, "volume.offset" | "pan.offset")
        || key == "interp" && value == "Cubic"
        || key == "effect" && matches!(value.as_str(), Some("clip_audio_fades" | "clip_audio_window"))
}
fn extract(node: &mut Value, path: &mut Vec<String>, entries: &mut Vec<Entry>, depth: usize) -> Result<(), FormatError> {
    if depth > MAX_DEPTH || entries.len() > MAX_ENTRIES {
        return Err(error("Poema extension exceeds structural bounds"));
    }
    let parent = path.last().cloned().unwrap_or_default();
    match node {
        Value::Object(obj) => {
            let keys: Vec<_> = obj.keys().cloned().collect();
            for key in keys {
                path.push(key.clone());
                if obj.get(&key).is_some_and(|v| field(&key, &parent, v) || programme_field(path)) {
                    let value = obj.remove(&key).ok_or_else(|| error("extension field disappeared"))?;
                    // Keep a neutral enum/effect placeholder in the upstream core;
                    // its exact value exists only in the mandatory extension.
                    if key == "interp" {
                        obj.insert(key.clone(), Value::String("Linear".into()));
                    }
                    if key == "effect" {
                        obj.insert(key.clone(), Value::String("poema.extension.required".into()));
                    }
                    if entries.len() >= MAX_ENTRIES {
                        return Err(error("too many Poema extension entries"));
                    }
                    entries.push(Entry { path: path.clone(), value });
                } else if let Some(child) = obj.get_mut(&key) {
                    extract(child, path, entries, depth + 1)?;
                }
                path.pop();
            }
        }
        Value::Array(a) => {
            for (i, child) in a.iter_mut().enumerate() {
                path.push(i.to_string());
                extract(child, path, entries, depth + 1)?;
                path.pop();
            }
        }
        _ => {}
    }
    Ok(())
}
fn restore(core: &mut Value, entries: &[Entry]) -> Result<(), FormatError> {
    if entries.len() > MAX_ENTRIES {
        return Err(error("too many Poema extension entries"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for entry in entries {
        let Some(key) = entry.path.last() else { return Err(error("empty extension path")) };
        let parent = entry.path.iter().rev().nth(1).map(String::as_str).unwrap_or("");
        if entry.path.len() > MAX_DEPTH
            || !audio_sync_address(&entry.path) && !(entry.path.len() == 1 && key == "poema_film_format") && entry.path.first().is_none_or(|p| p != "items")
            || !(audio_sync_address(&entry.path) || field(key, parent, &entry.value) || programme_field(&entry.path))
            || !seen.insert(entry.path.clone())
        {
            return Err(error("invalid or duplicate Poema extension address"));
        }
        let mut node = &mut *core;
        for segment in entry.path.iter().take(entry.path.len() - 1) {
            node = match node {
                Value::Object(o) => o.get_mut(segment),
                Value::Array(a) => segment.parse::<usize>().ok().and_then(|i| a.get_mut(i)),
                _ => None,
            }
            .ok_or_else(|| error("Poema extension target missing"))?;
        }
        let obj = node.as_object_mut().ok_or_else(|| error("Poema extension target is not an object"))?;
        if obj.contains_key(key) && !matches!(key.as_str(), "interp" | "effect") {
            return Err(error("Poema extension duplicates upstream state"));
        }
        obj.insert(key.clone(), entry.value.clone());
    }
    Ok(())
}
pub(super) fn encode(project: &Project, view: Option<&ProjectView>, history: Option<&SequenceHistory>, pretty: bool) -> Result<Vec<u8>, FormatError> {
    filmcraft_project::validate_audio_sync_state(project).map_err(error)?;
    filmcraft_project::validate_walk_state(project).map_err(error)?;
    history.cloned().unwrap_or_default().validate_project(project).map_err(error)?;
    filmcraft_project::AudioWindow::validate_project(project).map_err(error)?;
    if let Some(history) = history {
        for versions in history.versions.values() {
            for version in versions.values() {
                filmcraft_project::validate_audio_sync_state(&version.snapshot).map_err(error)?;
                filmcraft_project::validate_walk_state(&version.snapshot).map_err(error)?;
                filmcraft_project::AudioWindow::validate_project(&version.snapshot).map_err(error)?;
            }
        }
    }
    filmcraft_project::PoemaFilmFormat::validate_project(project).map_err(error)?;
    for version in history.into_iter().flat_map(|h| h.versions.values()).flat_map(|v| v.values()) {
        filmcraft_project::PoemaFilmFormat::validate_project(&version.snapshot).map_err(error)?;
    }
    let bytes = craft_fcproj_format::encode(project, view, generator(), false);
    let mut envelope = serde_json::from_slice::<Value>(&bytes).map_err(|e| error(format!("shared project encoding failed: {e}")))?;
    let mut state = Vec::new();
    let core = envelope.get_mut("project").ok_or_else(|| error("encoded project missing"))?;
    if let Some(value) = core.as_object_mut().and_then(|o| o.remove("poema_film_format")) {
        state.push(Entry { path: vec!["poema_film_format".into()], value });
    }
    if let Some(items) = core.get_mut("items") {
        extract(items, &mut vec!["items".into()], &mut state, 0)?;
    }
    if let Some(value) = core.as_object_mut().and_then(|o| o.remove("poema_audio_sync")) {
        state.push(Entry { path: vec!["poema_audio_sync".into()], value });
    }
    let history = history.cloned().unwrap_or_default();
    if !state.is_empty() || !history.is_empty() {
        let version =
            if project.poema_film_format.is_some() || history.versions.values().flat_map(|v| v.values()).any(|v| v.snapshot.poema_film_format.is_some()) {
                VERSION
            } else if has_unresolved_timing(project) || history.versions.values().flat_map(|v| v.values()).any(|v| has_unresolved_timing(&v.snapshot)) {
                15
            } else if has_camera_program(project) || history.versions.values().flat_map(|v| v.values()).any(|v| has_camera_program(&v.snapshot)) {
                14
            } else if has_walk(project) || history.versions.values().flat_map(|v| v.values()).any(|v| has_walk(&v.snapshot)) {
                13
            } else if has_audio_sync(project) || history.versions.values().flat_map(|v| v.values()).any(|v| has_audio_sync(&v.snapshot)) {
                12
            } else if !history.fit_pick_records.is_empty() {
                10
            } else if has_scratch(project) || history.versions.values().flat_map(|v| v.values()).any(|v| has_scratch(&v.snapshot)) {
                9
            } else if history.assembly_audits.is_empty() {
                7
            } else {
                8
            };
        let extension = Extension { version, state, history };
        let extension = serde_json::to_value(extension).map_err(|e| error(e.to_string()))?;
        envelope["format"] = Value::String(TAG.into());
        envelope["poema_extension"] = extension;
    }
    let bytes = if pretty { serde_json::to_vec_pretty(&envelope) } else { serde_json::to_vec(&envelope) }.map_err(|e| error(e.to_string()))?;
    if envelope.get("poema_extension").is_some() && bytes.len() > MANAGED_BYTES {
        return Err(error("managed Poema file exceeds 4 MiB"));
    }
    Ok(bytes)
}
fn from_value(mut envelope: Value, found: u32, old: bool) -> Result<Loaded, FormatError> {
    let mut history = SequenceHistory::default();
    let mut extension_version = 0;
    let mut required_state = Vec::new();
    if let Some(raw) = envelope.as_object_mut().and_then(|o| o.remove("poema_extension")) {
        // v1 had no carrier-clock mapping. Its migration is the model's explicit
        // zero default; a mislabeled v2 field must never be accepted as v1.
        if raw.get("version").and_then(Value::as_u64) == Some(1) && has_carrier_mapping(&raw, 0)? {
            return Err(error("Poema extension v1 cannot carry source-replacement offsets; version 2 is required"));
        }
        if raw.get("version").and_then(Value::as_u64).is_some_and(|v| v < 3) && raw.get("history").is_some_and(|h| h.get("follow_records").is_some()) {
            return Err(error("native ruling audit requires Poema extension version 3"));
        }
        if raw.get("version").and_then(Value::as_u64).is_some_and(|v| v < 8) && raw.get("history").is_some_and(|h| h.get("assembly_audits").is_some()) {
            return Err(error("native assembly audit requires Poema extension version 8"));
        }
        if raw.get("version").and_then(Value::as_u64).is_some_and(|v| v < 10) && raw.get("history").is_some_and(|h| h.get("fit_pick_records").is_some()) {
            return Err(error("native fit-pick receipts require Poema extension version 10"));
        }
        let extension: Extension = serde_json::from_value(raw).map_err(|e| error(format!("invalid Poema extension: {e}")))?;
        if !(1..=VERSION).contains(&extension.version) || extension.version == 11 {
            return Err(error(format!("Poema extension v{} requires a newer Poema FilmCraft build", extension.version)));
        }
        if extension.version < 12 && extension.state.iter().any(|e| audio_sync_address(&e.path)) {
            return Err(error("native audio auditions require Poema extension version 12"));
        }
        restore(envelope.get_mut("project").ok_or_else(|| error("project missing"))?, &extension.state)?;
        extension_version = extension.version;
        required_state = extension.state;
        history = extension.history;
    } else if old {
        if let Some(raw) = envelope.as_object_mut().and_then(|o| o.remove("history")) {
            if raw.get("follow_records").is_some() {
                return Err(error("legacy schema numbers cannot carry the native ruling audit; Poema extension version 3 is required"));
            }
            if raw.get("assembly_audits").is_some() {
                return Err(error("legacy schema numbers cannot carry the native assembly audit; Poema extension version 8 is required"));
            }
            if raw.get("fit_pick_records").is_some() {
                return Err(error("legacy schema numbers cannot carry native fit-pick receipts; Poema extension version 10 is required"));
            }
            history = serde_json::from_value(raw).map_err(|e| error(format!("corrupt legacy Poema history: {e}")))?;
        }
    } else {
        return Err(error("mandatory Poema extension missing"));
    }
    envelope["format"] = Value::String(FORMAT_ID.into());
    // Legacy fork migrations 15→22 only added optional/defaulted fields; apply
    // upstream's real migrations from the last shared schema, never reuse its
    // later numbers for Poema meanings.
    if old {
        envelope["schema_version"] = Value::from(15);
        envelope = craft_fcproj_format::migrate_with(MIGRATIONS, envelope, 15)?;
    }
    let env: craft_fcproj_format::EnvelopeIn<Project> = serde_json::from_value(envelope).map_err(|e| error(e.to_string()))?;
    let retained = serde_json::to_value(&env.project).map_err(|e| error(e.to_string()))?;
    for entry in required_state {
        let mut node = &retained;
        for segment in &entry.path {
            node = match node {
                Value::Object(o) => o.get(segment),
                Value::Array(a) => segment.parse::<usize>().ok().and_then(|i| a.get(i)),
                _ => None,
            }
            .ok_or_else(|| error("Poema extension state was not retained"))?;
        }
        if node != &entry.value {
            return Err(error("Poema extension state changed during decoding"));
        }
    }
    let mut loaded = super::loaded(env, found);
    let has_format =
        loaded.project.poema_film_format.is_some() || history.versions.values().flat_map(|v| v.values()).any(|v| v.snapshot.poema_film_format.is_some());
    if has_format != (extension_version == 16) {
        return Err(error("native film format requires Poema extension version 16"));
    }
    filmcraft_project::PoemaFilmFormat::validate_project(&loaded.project).map_err(error)?;
    for version in history.versions.values().flat_map(|v| v.values()) {
        filmcraft_project::PoemaFilmFormat::validate_project(&version.snapshot).map_err(error)?;
    }
    if extension_version < 12 && (has_audio_sync(&loaded.project) || history.versions.values().flat_map(|v| v.values()).any(|v| has_audio_sync(&v.snapshot))) {
        return Err(error("native audio auditions require Poema extension version 12"));
    }
    if extension_version < 13 && (has_walk(&loaded.project) || history.versions.values().flat_map(|v| v.values()).any(|v| has_walk(&v.snapshot))) {
        return Err(error("native trip state requires Poema extension version 13"));
    }
    if extension_version < 14
        && (has_camera_program(&loaded.project) || history.versions.values().flat_map(|v| v.values()).any(|v| has_camera_program(&v.snapshot)))
    {
        return Err(error("native camera-program relationships require Poema extension version 14"));
    }
    if extension_version < 15
        && (has_unresolved_timing(&loaded.project) || history.versions.values().flat_map(|v| v.values()).any(|v| has_unresolved_timing(&v.snapshot)))
    {
        return Err(error("unresolved linked timing requires Poema extension version 15"));
    }
    filmcraft_project::validate_walk_state(&loaded.project).map_err(error)?;
    filmcraft_project::validate_audio_sync_state(&loaded.project).map_err(error)?;
    for versions in history.versions.values() {
        for version in versions.values() {
            filmcraft_project::validate_audio_sync_state(&version.snapshot).map_err(error)?;
            filmcraft_project::validate_walk_state(&version.snapshot).map_err(error)?;
        }
    }
    // Detect the feature only at typed Project metadata addresses. Ruling words
    // and opaque provenance may name the key without enabling any link state.
    if extension_version < 4
        && (has_component_links(&loaded.project) || history.versions.values().flat_map(|v| v.values()).any(|v| has_component_links(&v.snapshot)))
    {
        return Err(error("canonical link intent requires Poema extension version 4"));
    }
    let has_programme = |p: &Project| p.sequences().any(|item| item.as_sequence().is_some_and(|q| !q.program_transitions.is_empty()));
    if extension_version < 6 && (has_programme(&loaded.project) || history.versions.values().flat_map(|v| v.values()).any(|v| has_programme(&v.snapshot))) {
        return Err(error("native programme transitions require Poema extension version 6"));
    }
    let has_crossfades = |p: &Project| p.sequences().any(|item| item.as_sequence().is_some_and(|q| !q.audio_crossfades.is_empty()));
    if extension_version < 7 && (has_crossfades(&loaded.project) || history.versions.values().flat_map(|v| v.values()).any(|v| has_crossfades(&v.snapshot))) {
        return Err(error("native audio crossfades require Poema extension version 7"));
    }
    if extension_version < 9 && (has_scratch(&loaded.project) || history.versions.values().flat_map(|v| v.values()).any(|v| has_scratch(&v.snapshot))) {
        return Err(error("native scratch windows require Poema extension version 9"));
    }
    filmcraft_project::AudioWindow::validate_project(&loaded.project).map_err(error)?;
    for versions in history.versions.values() {
        for version in versions.values() {
            filmcraft_project::AudioWindow::validate_project(&version.snapshot).map_err(error)?;
        }
    }
    filmcraft_project::AudioCrossfade::validate_project(&loaded.project).map_err(error)?;
    for versions in history.versions.values() {
        for version in versions.values() {
            filmcraft_project::AudioCrossfade::validate_project(&version.snapshot).map_err(error)?;
        }
    }
    filmcraft_project::ProgramTransition::validate_project(&loaded.project).map_err(error)?;
    for versions in history.versions.values() {
        for version in versions.values() {
            filmcraft_project::ProgramTransition::validate_project(&version.snapshot).map_err(error)?;
        }
    }
    filmcraft_project::ComponentLinks::validate_project(&loaded.project).map_err(error)?;
    if extension_version < 5 && (has_framing(&loaded.project) || history.versions.values().flat_map(|v| v.values()).any(|v| has_framing(&v.snapshot))) {
        return Err(error("native picture framing requires Poema extension version 5"));
    }
    for versions in history.versions.values() {
        for version in versions.values() {
            filmcraft_project::ComponentLinks::validate_project(&version.snapshot).map_err(error)?;
        }
    }
    loaded.history = history;
    loaded.poema_migrated = old;
    Ok(loaded)
}
fn legacy_marker(envelope: &Value) -> bool {
    if envelope.get("history").is_some() {
        return true;
    }
    fn walk(v: &Value, depth: usize) -> bool {
        if depth > MAX_DEPTH {
            return false;
        }
        match v {
            Value::Object(o) => o.iter().any(|(k, v)| {
                matches!(k.as_str(), "source_end_offset" | "program_extent" | "stereo_balance" | "mono_source" | "offset_intents")
                    || k == "identity" && v.get("id").is_some_and(Value::is_string)
                    || k == "interp" && v == "Cubic"
                    || k == "effect" && matches!(v.as_str(), Some("clip_audio_fades" | "clip_audio_window"))
                    || k.starts_with("poema.")
                    || walk(v, depth + 1)
            }),
            Value::Array(a) => a.iter().any(|v| walk(v, depth + 1)),
            _ => false,
        }
    }
    walk(&envelope["project"], 0)
}
pub(super) fn decode(bytes: &[u8]) -> Result<Loaded, FormatError> {
    let envelope: Value = serde_json::from_slice(bytes).map_err(|e| error(e.to_string()))?;
    if envelope["project"].get("poema_audio_sync").is_some() {
        return Err(error("native audio audition state must live in the mandatory Poema extension version 12"));
    }
    let tag = envelope["format"].as_str();
    let found = envelope["schema_version"].as_u64();
    if tag == Some(TAG) {
        if envelope.get("history").is_some() {
            return Err(error("history must live in the mandatory Poema extension"));
        }
        if bytes.len() > MANAGED_BYTES {
            return Err(error("managed Poema file exceeds 4 MiB"));
        }
        let found = craft_fcproj_format::detect_version(&serde_json::json!({"format":FORMAT_ID,"schema_version":found}))?;
        craft_fcproj_format::check_supported(found)?;
        return from_value(envelope, found, false);
    }
    if envelope["project"].get("poema_film_format").is_some() {
        return Err(error("native film format requires the mandatory Poema extension version 16"));
    }
    if tag == Some(FORMAT_ID) && found.is_some_and(|v| (16..=22).contains(&v)) && legacy_marker(&envelope) {
        return legacy(bytes);
    }
    if envelope.get("poema_extension").is_some() {
        return Err(error("Poema extension requires its mandatory format tag"));
    }
    let (env, found) = craft_fcproj_format::decode::<Project>(bytes)?;
    Ok(super::loaded(env, found))
}
pub(super) fn legacy(bytes: &[u8]) -> Result<Loaded, FormatError> {
    if bytes.len() > MANAGED_BYTES {
        return Err(error("legacy Poema file exceeds 4 MiB"));
    }
    let envelope: Value = serde_json::from_slice(bytes).map_err(|e| error(e.to_string()))?;
    if envelope["format"] != FORMAT_ID {
        return Err(error("one-time Poema reader requires a legacy FilmCraft envelope"));
    }
    let found =
        envelope["schema_version"].as_u64().filter(|n| (16..=22).contains(n)).ok_or_else(|| error("one-time Poema reader requires fork schema v16..v22"))?
            as u32;
    from_value(envelope, found, true)
}
