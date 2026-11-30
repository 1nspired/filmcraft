//! Essential native versions and undoable pending pointers. Never replacement JSON.
use crate::{Result, Session, commands::bad};
use filmcraft_project::{ItemId, ItemKind, Project, SequenceHistory, SequenceVersion};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub(crate) const HELD: &str = "poema.held.v1";
const CMD: &str = "poema.versions";
pub(crate) const HISTORY_FILE_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct Address {
    pub project: String,
    pub alias: String,
    pub sequence: ItemId,
    pub version: u64,
}
pub(crate) fn address(project: &Project, sequence: ItemId) -> Result<Option<Address>> {
    let item = project.item(sequence).filter(|i| matches!(i.kind, ItemKind::Sequence(_))).ok_or_else(|| bad(CMD, "sequence missing"))?;
    let Some(text) = item.metadata.get(crate::poema_metadata::KEY) else { return Ok(None) };
    if text.len() > 65536 {
        return Err(bad(CMD, "editorial metadata bound"));
    }
    let meta: Value = serde_json::from_str(text).map_err(|e| bad(CMD, e.to_string()))?;
    // Old native/editorial projects with no version remain unchanged.
    let Some(version) = meta["root"]["version"].as_u64() else { return Ok(None) };
    let project = meta["project_id"].as_str().ok_or_else(|| bad(CMD, "missing project alias"))?.to_owned();
    let alias = meta["sequence_id"].as_str().ok_or_else(|| bad(CMD, "missing sequence alias"))?.to_owned();
    SequenceHistory::key(&project, &alias).map_err(|e| bad(CMD, e))?;
    if version > filmcraft_project::MAX_EDITORIAL_VERSION {
        return Err(bad(CMD, "version bound"));
    }
    Ok(Some(Address { project, alias, sequence, version }))
}
fn required(project: &Project, sequence: ItemId) -> Result<Address> {
    address(project, sequence)?.ok_or_else(|| bad(CMD, "sequence has no native editorial version"))
}
pub(crate) fn signature(project: &Project, id: ItemId) -> Result<String> {
    let mut item = project.item(id).ok_or_else(|| bad(CMD, "sequence missing"))?.clone();
    item.metadata.remove(HELD);
    // Include media interpretation/settings, but not unrelated sequence edits or UI.
    let media: Vec<_> = project.items.values().filter(|i| !matches!(i.kind, ItemKind::Sequence(_))).collect();
    let bytes =
        crate::native_document::bounded_json(&(item, media, &project.settings, &project.luts, &project.source_graphics, &project.narrations, project.next_id))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}
fn retain(history: &mut SequenceHistory, snapshot: Arc<Project>, a: &Address) -> Result<()> {
    let key = SequenceHistory::key(&a.project, &a.alias).map_err(|e| bad(CMD, e))?;
    if history.versions.get(&key).is_some_and(|v| v.contains_key(&a.version)) {
        return Ok(());
    }
    history
        .insert(SequenceVersion {
            project_id: a.project.clone(),
            sequence_id: a.alias.clone(),
            native_sequence: a.sequence,
            version: a.version,
            signature: signature(&snapshot, a.sequence)?,
            snapshot,
        })
        .map_err(|e| bad(CMD, e))
}
pub(crate) fn preflight(project: &Project, history: &SequenceHistory) -> Result<()> {
    history.validate_project(project).map_err(|e| bad(CMD, e))?;
    if !history.is_empty()
        && filmcraft_format::try_encode_with_history(project, None, Some(history), false).map_err(|e| bad(CMD, e.to_string()))?.len()
            > HISTORY_FILE_LIMIT - 131072
    {
        return Err(bad(CMD, "native history exceeds bounded project capacity; no edit published"));
    }
    Ok(())
}
/// Only guarded Poema publications advance editorial versions. Human edit semantics stay unchanged.
pub(crate) fn captured(s: &Session, next: &Arc<Project>) -> Result<Arc<SequenceHistory>> {
    let mut history = (*s.sequence_history).clone();
    for item in next.sequences() {
        let Some(a) = address(next, item.id)? else { continue };
        let prior = if s.project.sequence(item.id).is_some() { address(&s.project, item.id)? } else { None };
        if prior.as_ref().is_some_and(|p| p.project == a.project && p.alias == a.alias && p.version == a.version) {
            continue;
        }
        let key = SequenceHistory::key(&a.project, &a.alias).map_err(|e| bad(CMD, e))?;
        // Existing ordinary native version labels remain unchanged until a
        // proposal establishes immutable versions for this namespace. New cuts
        // in a proposal-bearing project join that same native archive.
        if !history.versions.contains_key(&key) && (prior.is_some() || s.sequence_history.versions.is_empty()) {
            continue;
        }
        if let Some(prior) = prior.filter(|p| p.project == a.project && p.alias == a.alias) {
            retain(&mut history, s.project.clone(), &prior)?;
        }
        if history.high_water(&key, 0) >= a.version && a.version != 0 {
            return Err(bad(CMD, "editorial version is already reserved; read native nextVersion"));
        }
        retain(&mut history, next.clone(), &a)?;
    }
    preflight(next, &history)?;
    Ok(Arc::new(history))
}
/// A follow promises to keep the prior cut even before a held proposal has
/// established this namespace. Do not reuse a version after cut Undo.
pub(crate) fn captured_follows(s: &Session, next: &Arc<Project>, scopes: &[ItemId]) -> Result<Arc<SequenceHistory>> {
    for id in scopes {
        let before = required(&s.project, *id)?;
        let after = required(next, *id)?;
        if before.project != after.project || before.alias != after.alias {
            return Err(bad(CMD, "follow scopes must retain their native editorial identity"));
        }
        if before.version == after.version {
            continue;
        }
        let key = SequenceHistory::key(&before.project, &before.alias).map_err(|e| bad(CMD, e))?;
        if after.version != s.sequence_history.next_version(&key, before.version).map_err(|e| bad(CMD, e))? {
            return Err(bad(CMD, "follow publication must allocate the exact next native editorial version"));
        }
        if let Some(prior) = s.sequence_history.versions.get(&key).and_then(|versions| versions.get(&before.version))
            && prior.signature != signature(&s.project, *id)?
        {
            return Err(bad(CMD, "unversioned native changes diverged from the immutable prior version; no follow published"));
        }
    }
    let mut history = (*captured(s, next)?).clone();
    for id in scopes {
        let before = required(&s.project, *id)?;
        let after = required(next, *id)?;
        if before.version != after.version {
            retain(&mut history, s.project.clone(), &before)?;
            retain(&mut history, next.clone(), &after)?;
        }
    }
    preflight(next, &history)?;
    Ok(Arc::new(history))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Read {
    sequence: u64,
}
pub(crate) fn info(s: &mut Session, p: &Value) -> Result<Value> {
    let r: Read = serde_json::from_value(p.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    let a = required(&s.project, ItemId(r.sequence))?;
    let key = SequenceHistory::key(&a.project, &a.alias).map_err(|e| bad(CMD, e))?;
    let versions: Vec<_> =
        s.sequence_history.versions.get(&key).into_iter().flat_map(|v| v.values()).map(|v| json!({"version":v.version,"signature":v.signature})).collect();
    Ok(
        json!({"protocol":1,"projectId":a.project,"sequenceId":a.alias,"sequence":r.sequence.to_string(),"currentVersion":a.version,"nextVersion":s.sequence_history.next_version(&key,a.version).map_err(|e|bad(CMD,e))?,"versions":versions}),
    )
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Floor {
    sequence: u64,
    floor: u64,
}
pub(crate) fn floor(s: &mut Session, p: &Value) -> Result<Value> {
    crate::project_owner::writable(s)?;
    if s.project_lease.is_some() || s.agent_bridge.staging {
        return Err(bad(CMD, "import floors only before managed publication, outside previews"));
    }
    let r: Floor = serde_json::from_value(p.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    let a = required(&s.project, ItemId(r.sequence))?;
    let key = SequenceHistory::key(&a.project, &a.alias).map_err(|e| bad(CMD, e))?;
    let mut history = (*s.sequence_history).clone();
    history.declare_floor(key, r.floor).map_err(|e| bad(CMD, e))?;
    preflight(&s.project, &history)?;
    if *s.sequence_history == history {
        return Ok(json!({"changed":false}));
    }
    s.sequence_history = Arc::new(history);
    s.bump();
    Ok(json!({"changed":true}))
}
#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    version: u64,
    base: String,
    props: Value,
}
fn pending(project: &Project, id: ItemId) -> Result<Pending> {
    let text = project.item(id).and_then(|i| i.metadata.get(HELD)).ok_or_else(|| bad(CMD, "no held proposal"))?;
    if text.len() > 32768 {
        return Err(bad(CMD, "held receipt bound"));
    }
    serde_json::from_str(text).map_err(|e| bad(CMD, e.to_string()))
}
fn receipt(p: &Value) -> Result<Value> {
    let props = p.get("receipt").filter(|v| v.is_object()).ok_or_else(|| bad(CMD, "need bounded held receipt"))?.clone();
    if serde_json::to_vec(&props).map_err(|e| bad(CMD, e.to_string()))?.len() > 16384
        || props.as_object().is_some_and(|v| v.keys().any(|k| !matches!(k.as_str(), "created" | "placed" | "slots" | "assembly")))
        || props["created"].as_str().is_none_or(|v| v.is_empty() || v.len() > 256)
        || props["placed"].as_u64().is_none_or(|v| v > filmcraft_project::MAX_EDITORIAL_VERSION)
        || props["slots"].as_u64().is_none_or(|v| v > filmcraft_project::MAX_EDITORIAL_VERSION)
        || !props["assembly"].is_boolean()
    {
        return Err(bad(CMD, "unknown or excessive held receipt"));
    }
    Ok(props)
}
fn media_context(project: &Project) -> Result<Vec<u8>> {
    let media: Vec<_> = project.items.values().filter(|i| !matches!(i.kind, ItemKind::Sequence(_))).collect();
    crate::native_document::bounded_json(&(media, &project.settings, &project.luts, &project.source_graphics, &project.narrations))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HoldCurrent {
    token: String,
    sequence: u64,
    version: u64,
    standing_version: u64,
    receipt: Value,
}
/// Hold an already published cut. The caller supplies addresses, never a graph.
pub(crate) fn hold_current(s: &mut Session, p: &Value) -> Result<Value> {
    crate::agent_bridge::guard(s, p, "agent.holdCurrent")?;
    let r: HoldCurrent = serde_json::from_value(p.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    let _ = (&r.token, &r.receipt);
    let id = ItemId(r.sequence);
    let current = required(&s.project, id)?;
    if current.version != r.version || r.standing_version >= current.version {
        return Err(bad(CMD, "hold needs the reviewed current version and an older immutable standing version"));
    }
    s.project.sequence(id).ok_or_else(|| bad(CMD, "current sequence missing"))?.check().map_err(crate::EngineError::Other)?;
    let props = receipt(p)?;
    let key = SequenceHistory::key(&current.project, &current.alias).map_err(|e| bad(CMD, e))?;
    let standing = s
        .sequence_history
        .versions
        .get(&key)
        .and_then(|v| v.get(&r.standing_version))
        .ok_or_else(|| bad(CMD, "standing version has no transferred immutable native graph"))?;
    let address = required(&standing.snapshot, standing.native_sequence)?;
    if standing.native_sequence != id || address.project != current.project || address.alias != current.alias || address.version != r.standing_version {
        return Err(bad(CMD, "standing graph has a different native editorial identity"));
    }
    if let Some(archived) = s.sequence_history.versions.get(&key).and_then(|v| v.get(&current.version))
        && archived.signature != signature(&s.project, id)?
    {
        return Err(bad(CMD, "current graph diverged from its immutable version; no hold published"));
    }
    if media_context(&standing.snapshot)? != media_context(&s.project)? {
        return Err(bad(CMD, "standing media/settings changed; their hold proof is not implemented"));
    }
    let now = s.project.item(id).ok_or_else(|| bad(CMD, "current sequence missing"))?;
    let prior = standing.snapshot.item(id).ok_or_else(|| bad(CMD, "standing sequence missing"))?;
    if now.name != prior.name || now.metadata.get(crate::poema_sequences::RECORD_KEY) != prior.metadata.get(crate::poema_sequences::RECORD_KEY) {
        return Err(bad(CMD, "catalog changes between standing and current cuts need their separate hold proof"));
    }
    let mut history = (*s.sequence_history).clone();
    retain(&mut history, s.project.clone(), &current)?;
    let mut live = (*s.project).clone();
    live.items.insert(id, prior.clone());
    live.sequence(id).ok_or_else(|| bad(CMD, "standing sequence missing"))?.check().map_err(crate::EngineError::Other)?;
    let held = Pending { version: current.version, base: signature(&live, id)?, props };
    live.item_mut(id)
        .ok_or_else(|| bad(CMD, "standing sequence disappeared"))?
        .metadata
        .insert(HELD.into(), serde_json::to_string(&held).map_err(|e| bad(CMD, e.to_string()))?);
    preflight(&live, &history)?;
    let result = crate::agent_bridge::commit_archived(s, p, "Hold published native finish", Arc::new(live), s.state.clone(), vec![])?;
    s.sequence_history = Arc::new(history);
    s.fix_state();
    Ok(json!({"protocol":1,"version":current.version,"standingVersion":r.standing_version,"native":result}))
}
pub(crate) fn hold(s: &mut Session, p: &Value, project: Arc<Project>, sequence: ItemId) -> Result<Value> {
    let before = required(&s.project, sequence)?;
    let candidate = required(&project, sequence)?;
    let key = SequenceHistory::key(&before.project, &before.alias).map_err(|e| bad(CMD, e))?;
    if candidate.project != before.project
        || candidate.alias != before.alias
        || candidate.version != s.sequence_history.next_version(&key, before.version).map_err(|e| bad(CMD, e))?
    {
        return Err(bad(CMD, "proposal must use exact next native version and same identity"));
    }
    let props = receipt(p)?;
    let pending = Pending { version: candidate.version, base: signature(&s.project, sequence)?, props };
    let mut history = (*s.sequence_history).clone();
    retain(&mut history, s.project.clone(), &before)?;
    retain(&mut history, project, &candidate)?;
    let mut live = (*s.project).clone();
    live.item_mut(sequence)
        .ok_or_else(|| bad(CMD, "sequence missing"))?
        .metadata
        .insert(HELD.into(), serde_json::to_string(&pending).map_err(|e| bad(CMD, e.to_string()))?);
    preflight(&live, &history)?;
    let result = crate::agent_bridge::commit_archived(s, p, "Hold native proposal", Arc::new(live), s.state.clone(), vec![])?;
    s.sequence_history = Arc::new(history);
    Ok(json!({"protocol":1,"version":candidate.version,"native":result}))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decide {
    token: String,
    sequence: u64,
}
pub(crate) fn decide(s: &mut Session, p: &Value, approve: bool) -> Result<Value> {
    crate::agent_bridge::guard(s, p, CMD)?;
    let r: Decide = serde_json::from_value(p.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    let _ = &r.token;
    let id = ItemId(r.sequence);
    let a = required(&s.project, id)?;
    let held = pending(&s.project, id)?;
    let key = SequenceHistory::key(&a.project, &a.alias).map_err(|e| bad(CMD, e))?;
    let archived = s.sequence_history.versions.get(&key).and_then(|v| v.get(&held.version)).ok_or_else(|| bad(CMD, "held native graph is missing"))?;
    if approve && held.base != signature(&s.project, id)? {
        return Err(bad(CMD, "cut/media/allocator changed since proposal; approval refused"));
    }
    let mut live = (*s.project).clone();
    if approve {
        let item = archived.snapshot.item(archived.native_sequence).ok_or_else(|| bad(CMD, "held native sequence missing"))?.clone();
        live.items.insert(id, item);
        live.next_id = live.next_id.max(archived.snapshot.next_id);
    }
    live.item_mut(id).ok_or_else(|| bad(CMD, "sequence missing"))?.metadata.insert(HELD.into(), "null".into());
    // This is an exact archived graph selection, not a new editorial version.
    preflight(&live, &s.sequence_history)?;
    let result = crate::agent_bridge::commit_archived(
        s,
        p,
        if approve { "Approve native proposal" } else { "Discard native proposal" },
        Arc::new(live),
        s.state.clone(),
        vec![],
    )?;
    Ok(json!({"protocol":1,"version":held.version,"approved":approve,"native":result}))
}
pub(crate) fn approve(s: &mut Session, p: &Value) -> Result<Value> {
    decide(s, p, true)
}
pub(crate) fn discard(s: &mut Session, p: &Value) -> Result<Value> {
    decide(s, p, false)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VersionRead {
    sequence: u64,
    version: u64,
}
fn archived(s: &Session, r: &VersionRead) -> Result<Arc<SequenceVersion>> {
    let a = required(&s.project, ItemId(r.sequence))?;
    let key = SequenceHistory::key(&a.project, &a.alias).map_err(|e| bad(CMD, e))?;
    let v = s
        .sequence_history
        .versions
        .get(&key)
        .and_then(|v| v.get(&r.version))
        .cloned()
        .ok_or_else(|| bad(CMD, "native version graph unavailable; original legacy versions are never read"))?;
    if signature(&v.snapshot, v.native_sequence)? != v.signature {
        return Err(bad(CMD, "native version signature mismatch"));
    }
    Ok(v)
}
fn reader(s: &Session, v: &SequenceVersion) -> Session {
    let mut read = Session::new(s.services.clone());
    read.project = v.snapshot.clone();
    read.state.active_sequence = Some(v.native_sequence);
    read.media = s.media.clone();
    read.prefs = s.prefs.clone();
    read
}
pub(crate) fn document(s: &mut Session, p: &Value) -> Result<Value> {
    let r: VersionRead = serde_json::from_value(p.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    let v = archived(s, &r)?;
    crate::native_document::read(&mut reader(s, &v), &Value::Null)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VersionRender {
    sequence: u64,
    version: u64,
    export: Value,
}
pub(crate) fn render(s: &mut Session, p: &Value) -> Result<Value> {
    let r: VersionRender = serde_json::from_value(p.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    let v = archived(s, &VersionRead { sequence: r.sequence, version: r.version })?;
    if !r.export.is_object() || r.export.get("wait").and_then(Value::as_bool) != Some(true) || r.export.get("sequence").is_some() {
        return Err(bad(CMD, "version render requires wait:true and its own archived sequence"));
    }
    crate::export_tools::export_media(&mut reader(s, &v), &r.export)
}
pub(crate) fn summary(s: &Session) -> Result<Value> {
    let bytes = serde_json::to_vec(&s.sequence_history).map_err(|e| bad(CMD, e.to_string()))?;
    let versions:Vec<_>=s.sequence_history.versions.values().flat_map(|v|v.values()).map(|v|json!({"projectId":v.project_id,"sequenceId":v.sequence_id,"sequence":v.native_sequence.0.to_string(),"version":v.version,"signature":v.signature})).collect();
    let mut summary = json!({"schema":1,"sha256":format!("{:x}",Sha256::digest(bytes)),"floors":s.sequence_history.floors,"versions":versions,"follows":s.sequence_history.follow_records});
    if !s.sequence_history.assembly_audits.is_empty() {
        summary["assemblyAudits"] = json!(s.sequence_history.assembly_audits);
    }
    if !s.sequence_history.fit_pick_records.is_empty() {
        summary["fitPicks"] = json!(s.sequence_history.fit_pick_records);
    }
    Ok(summary)
}
