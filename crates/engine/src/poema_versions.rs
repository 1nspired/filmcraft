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
    item.metadata.remove(crate::poema_sequences::WALK_KEY);
    // Include media interpretation/settings, but not unrelated sequence edits or UI.
    let media: Vec<_> = project.items.values().filter(|i| !matches!(i.kind, ItemKind::Sequence(_))).collect();
    let bytes =
        crate::native_document::bounded_json(&(item, media, &project.settings, &project.luts, &project.source_graphics, &project.narrations, project.next_id))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}
fn sequence_record(item: &filmcraft_project::ProjectItem) -> Result<Value> {
    let text = item.metadata.get(crate::poema_sequences::RECORD_KEY).ok_or_else(|| bad(CMD, "sequence filing requires its initialized native catalog"))?;
    if text.len() > 32768 {
        return Err(bad(CMD, "sequence record exceeds its bound"));
    }
    let record: Value = serde_json::from_str(text).map_err(|e| bad(CMD, e.to_string()))?;
    if record["schema"] != 1 || !record["props"].is_object() {
        return Err(bad(CMD, "native sequence record is malformed"));
    }
    Ok(record)
}
fn without_filing(mut record: Value) -> Value {
    if let Some(props) = record["props"].as_object_mut() {
        props.remove("bin");
        props.remove("superseded");
    }
    record
}
fn same_record_except_filing(a: &filmcraft_project::ProjectItem, b: &filmcraft_project::ProjectItem) -> Result<bool> {
    if a.metadata.get(crate::poema_sequences::RECORD_KEY) == b.metadata.get(crate::poema_sequences::RECORD_KEY) {
        return Ok(true);
    }
    Ok(without_filing(sequence_record(a)?) == without_filing(sequence_record(b)?))
}
/// Archives keep their original full-item hashes. Only the current catalog's
/// bin/superseded fields may differ; all other bytes, media and allocator state
/// still pass through the original signature algorithm.
fn matches_archived_filing(project: &Project, id: ItemId, archived: &SequenceVersion) -> Result<bool> {
    if archived.signature == signature(project, id)? {
        return Ok(true);
    }
    if archived.native_sequence != id || archived.signature != signature(&archived.snapshot, id)? {
        return Err(bad(CMD, "immutable native archive signature is inconsistent"));
    }
    let current = project.item(id).ok_or_else(|| bad(CMD, "sequence missing"))?;
    let prior = archived.snapshot.item(id).ok_or_else(|| bad(CMD, "archived sequence missing"))?;
    if !same_record_except_filing(current, prior)? {
        return Ok(false);
    }
    let Some(original) = prior.metadata.get(crate::poema_sequences::RECORD_KEY) else { return Ok(false) };
    let mut normalized = project.clone();
    normalized.item_mut(id).ok_or_else(|| bad(CMD, "sequence missing"))?.metadata.insert(crate::poema_sequences::RECORD_KEY.into(), original.clone());
    Ok(archived.signature == signature(&normalized, id)?)
}
/// Bin filing belongs to the current catalog, like the catalog retained by
/// historical checkout. Adopting a held cut must keep that current filing.
fn retain_filing(current: &filmcraft_project::ProjectItem, selected: &mut filmcraft_project::ProjectItem) -> Result<()> {
    if current.metadata.get(crate::poema_sequences::RECORD_KEY) == selected.metadata.get(crate::poema_sequences::RECORD_KEY) {
        return Ok(());
    }
    if !current.metadata.contains_key(crate::poema_sequences::RECORD_KEY) || !selected.metadata.contains_key(crate::poema_sequences::RECORD_KEY) {
        return Err(bad(CMD, "held filing across an uninitialized catalog needs its import proof"));
    }
    let source = sequence_record(current)?;
    let mut target = sequence_record(selected)?;
    if source["project_id"] != target["project_id"] || source["sequence_id"] != target["sequence_id"] {
        return Err(bad(CMD, "held filing must retain its native editorial identity"));
    }
    let props = target["props"].as_object_mut().ok_or_else(|| bad(CMD, "native sequence props missing"))?;
    for key in ["bin", "superseded"] {
        props.remove(key);
        if let Some(value) = source["props"].get(key) {
            props.insert(key.into(), value.clone());
        }
    }
    selected.metadata.insert(crate::poema_sequences::RECORD_KEY.into(), serde_json::to_string(&target).map_err(|e| bad(CMD, e.to_string()))?);
    Ok(())
}
pub(crate) fn file_sequence(s: &mut Session, p: &Value) -> Result<Value> {
    const FILE: &str = "poema.fileSequence";
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Request {
        sequence: u64,
        project_id: String,
        sequence_id: String,
        to_bin: String,
    }
    crate::project_owner::writable(s)?;
    if crate::native_document::bounded_json(p)?.len() > 4096 {
        return Err(bad(FILE, "sequence filing request exceeds its bound"));
    }
    let r: Request = serde_json::from_value(p.clone()).map_err(|e| bad(FILE, e.to_string()))?;
    if r.to_bin.is_empty() || r.to_bin.len() > 160 || !r.to_bin.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b)) {
        return Err(bad(FILE, "sequence filing needs a bounded bin identifier"));
    }
    let id = ItemId(r.sequence);
    let a = required(&s.project, id)?;
    if a.project != r.project_id || a.alias != r.sequence_id {
        return Err(bad(FILE, "sequence filing must match its native editorial identity"));
    }
    let item = s.project.item(id).ok_or_else(|| bad(FILE, "sequence missing"))?;
    let mut record = sequence_record(item)?;
    if record["project_id"] != r.project_id || record["sequence_id"] != r.sequence_id {
        return Err(bad(FILE, "sequence filing catalog has a different native identity"));
    }
    let mut held = if item.metadata.get(HELD).is_some_and(|text| text != "null") { Some(pending(&s.project, id)?) } else { None };
    if let Some(held) = &held {
        if held.base != signature(&s.project, id)? {
            return Err(bad(FILE, "cut/media/allocator changed since proposal"));
        }
        let key = SequenceHistory::key(&a.project, &a.alias).map_err(|e| bad(FILE, e))?;
        let candidate =
            s.sequence_history.versions.get(&key).and_then(|versions| versions.get(&held.version)).ok_or_else(|| bad(FILE, "held native graph is missing"))?;
        let mut selected = candidate.snapshot.item(id).ok_or_else(|| bad(FILE, "held native sequence missing"))?.clone();
        retain_filing(item, &mut selected)?;
    }
    let props = record["props"].as_object_mut().ok_or_else(|| bad(FILE, "native sequence props missing"))?;
    props.insert("bin".into(), json!(r.to_bin));
    if r.to_bin.starts_with("b_mom_") {
        props.remove("superseded");
    }
    if sequence_record(item)? == record {
        return Ok(json!({"changed":false}));
    }
    let mut next = (*s.project).clone();
    next.item_mut(id)
        .ok_or_else(|| bad(FILE, "sequence missing"))?
        .metadata
        .insert(crate::poema_sequences::RECORD_KEY.into(), serde_json::to_string(&record).map_err(|e| bad(FILE, e.to_string()))?);
    if let Some(held) = &mut held {
        held.base = signature(&next, id)?;
        next.item_mut(id)
            .ok_or_else(|| bad(FILE, "sequence missing"))?
            .metadata
            .insert(HELD.into(), serde_json::to_string(held).map_err(|e| bad(FILE, e.to_string()))?);
    }
    preflight(&next, &s.sequence_history)?;
    s.edit("File Poema sequence", move |project, _| {
        *project = next;
        Ok(())
    })?;
    Ok(json!({"changed":true}))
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
    filmcraft_project::validate_audio_sync_state(project).map_err(|e| bad(CMD, e))?;
    history.validate_project(project).map_err(|e| bad(CMD, e))?;
    if !history.is_empty()
        && filmcraft_format::try_encode_with_history(project, None, Some(history), false).map_err(|e| bad(CMD, e.to_string()))?.len()
            > HISTORY_FILE_LIMIT - 131072
    {
        return Err(bad(CMD, "native history exceeds bounded project capacity"));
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
/// A parsed import seeds its first immutable cut directly at version zero.
/// The unobserved empty constructor must never become its historical v0.
pub(crate) fn capture_import_seed(original: &Session, next: &Arc<Project>, history: &mut SequenceHistory, id: ItemId) -> Result<()> {
    let a = required(next, id)?;
    let key = SequenceHistory::key(&a.project, &a.alias).map_err(|e| bad(CMD, e))?;
    if original.project.item(id).is_some()
        || a.version != 0
        || history.versions.contains_key(&key)
        || history.floors.contains_key(&key)
        || history.follow_records.contains_key(&key)
        || history.assembly_audits.contains_key(&key)
        || history.fit_pick_records.contains_key(&key)
        || next.item(id).is_none_or(|item| !item.metadata.contains_key(crate::poema_interchange::KEY))
    {
        return Err(bad(CMD, "import seed must be a newly created, unreserved version-zero namespace with native provenance"));
    }
    retain(history, next.clone(), &a)?;
    preflight(next, history)
}
/// A follow promises to keep the prior cut even before a held proposal has
/// established this namespace. Do not reuse a version after cut Undo.
pub(crate) fn captured_follows(s: &Session, next: &Arc<Project>, scopes: &[ItemId]) -> Result<Arc<SequenceHistory>> {
    captured_project(s, &s.project, next, scopes)
}
/// Existing cuts are compared with the actual read basis, before private media
/// imports change the catalog/allocator signature. Only newly created cuts use
/// their real private empty-v0 graph. The archived divergence check stays exact.
pub(crate) fn captured_project(s: &Session, creations: &Arc<Project>, next: &Arc<Project>, scopes: &[ItemId]) -> Result<Arc<SequenceHistory>> {
    for id in scopes {
        let basis = if s.project.sequence(*id).is_some() { &s.project } else { creations };
        let before = required(basis, *id)?;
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
            && !matches_archived_filing(basis, *id, prior)?
        {
            return Err(bad(CMD, "unversioned native changes diverged from the immutable prior version; no follow published"));
        }
    }
    let mut history = (*captured(s, next)?).clone();
    for id in scopes {
        let basis = if s.project.sequence(*id).is_some() { &s.project } else { creations };
        let before = required(basis, *id)?;
        let after = required(next, *id)?;
        if before.version != after.version {
            retain(&mut history, basis.clone(), &before)?;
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
        && !matches_archived_filing(&s.project, id, archived)?
    {
        return Err(bad(CMD, "current graph diverged from its immutable version; no hold published"));
    }
    if media_context(&standing.snapshot)? != media_context(&s.project)? {
        return Err(bad(CMD, "standing media/settings changed; their hold proof is not implemented"));
    }
    let now = s.project.item(id).ok_or_else(|| bad(CMD, "current sequence missing"))?;
    let prior = standing.snapshot.item(id).ok_or_else(|| bad(CMD, "standing sequence missing"))?;
    if now.name != prior.name || !same_record_except_filing(now, prior)? {
        return Err(bad(CMD, "catalog changes between standing and current cuts need their separate hold proof"));
    }
    let mut history = (*s.sequence_history).clone();
    retain(&mut history, s.project.clone(), &current)?;
    let mut live = (*s.project).clone();
    let mut selected = prior.clone();
    retain_filing(now, &mut selected)?;
    live.items.insert(id, selected);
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
        let mut item = archived.snapshot.item(archived.native_sequence).ok_or_else(|| bad(CMD, "held native sequence missing"))?.clone();
        retain_filing(s.project.item(id).ok_or_else(|| bad(CMD, "sequence missing"))?, &mut item)?;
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

/// A new finish supersedes its pending predecessor in the same checked batch.
/// The immutable candidate remains in history; this only clears its live pointer.
pub(crate) fn clear_held(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "poema.clearHeld";
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        sequence: u64,
    }
    crate::project_owner::writable(s)?;
    let request: Request = serde_json::from_value(p.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    let id = ItemId(request.sequence);
    let address = required(&s.project, id)?;
    let text = s.project.item(id).and_then(|item| item.metadata.get(HELD));
    if text.is_none_or(|text| text == "null") {
        return Ok(json!({"changed":false}));
    }
    let held = pending(&s.project, id)?;
    let key = SequenceHistory::key(&address.project, &address.alias).map_err(|e| bad(CMD, e))?;
    if s.sequence_history.versions.get(&key).is_none_or(|versions| !versions.contains_key(&held.version)) {
        return Err(bad(CMD, "held native graph is missing"));
    }
    s.edit("Clear superseded Poema finish", move |project, _| {
        project.item_mut(id).ok_or_else(|| bad(CMD, "sequence disappeared"))?.metadata.insert(HELD.into(), "null".into());
        Ok(())
    })?;
    Ok(json!({"changed":true}))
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
    // Film defaults follow the live project, like Poema's film-wide settings;
    // the archived sequence keeps its own exact clock and immutable cut.
    let mut project = (*v.snapshot).clone();
    project.poema_film_format = s.project.poema_film_format.clone();
    read.project = Arc::new(project);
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
// Historical selection reads an immutable native graph, never caller replacement JSON.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SelectVersion {
    token: String,
    sequence: u64,
    version: u64,
    #[serde(default)]
    stamp: Option<RestoreStamp>,
    #[serde(default)]
    catalog: Option<CatalogSeed>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogSeed {
    name: String,
    props: serde_json::Map<String, Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RestoreStamp {
    created: String,
    diff: Value,
}
fn document_title(item: &filmcraft_project::ProjectItem) -> Result<Option<String>> {
    let meta: Value = serde_json::from_str(item.metadata.get(crate::poema_metadata::KEY).ok_or_else(|| bad(CMD, "editorial metadata missing"))?)
        .map_err(|e| bad(CMD, e.to_string()))?;
    if !meta["fields"].as_array().is_some_and(|v| v.iter().any(|v| v == "name")) {
        return Ok(None);
    }
    let Some(record) = item.metadata.get(crate::poema_sequences::RECORD_KEY) else {
        return Ok(Some(item.name.clone()));
    };
    let record: Value = serde_json::from_str(record).map_err(|e| bad(CMD, e.to_string()))?;
    record["document_title"].as_str().map(|v| Some(v.to_owned())).ok_or_else(|| bad(CMD, "native document title missing"))
}
fn same_cut(a: &filmcraft_project::ProjectItem, b: &filmcraft_project::ProjectItem) -> Result<bool> {
    Ok(a.kind == b.kind && a.metadata.get(crate::poema_metadata::KEY) == b.metadata.get(crate::poema_metadata::KEY) && document_title(a)? == document_title(b)?)
}
// Project ids share one allocator. Restoring an old graph must neither reuse
// an id already live elsewhere nor leave the allocator behind restored ids.
fn sequence_owned_ids(q: &filmcraft_project::Sequence) -> std::collections::BTreeSet<u64> {
    let mut ids = std::collections::BTreeSet::new();
    ids.extend(q.markers.iter().map(|m| m.id.0));
    for track in q.all_tracks().chain(&q.submix_tracks) {
        ids.insert(track.id.0);
        for clip in &track.items {
            ids.insert(clip.id.0);
            ids.extend(clip.link.into_iter().chain(clip.group));
            ids.extend(clip.markers.iter().map(|m| m.id.0));
        }
        ids.extend(track.transitions.iter().map(|t| t.id.0));
    }
    for track in &q.caption_tracks {
        ids.insert(track.id.0);
        ids.extend(track.captions.iter().map(|c| c.id.0));
    }
    ids
}
fn historical_identity_check(project: &Project, id: ItemId, selected: &filmcraft_project::ProjectItem) -> Result<()> {
    let ItemKind::Sequence(q) = &selected.kind else {
        return Err(bad(CMD, "archived native target is not a sequence"));
    };
    let existing = project.sequence(id).map(sequence_owned_ids).unwrap_or_default();
    let wanted: std::collections::BTreeSet<_> = sequence_owned_ids(q).difference(&existing).copied().collect();
    let mut outside = std::collections::BTreeSet::new();
    let mut bins = vec![&project.root];
    while let Some(bin) = bins.pop() {
        outside.insert(bin.id.0);
        for child in &bin.children {
            match child {
                filmcraft_project::BinEntry::Bin(child) => bins.push(child),
                filmcraft_project::BinEntry::Item(id) => {
                    outside.insert(id.0);
                }
            }
        }
    }
    outside.extend(project.search_bins.iter().map(|b| b.id.0));
    outside.extend(project.transcripts.keys().chain(project.source_graphics.keys()).chain(project.narrations.keys()).map(|id| id.0));
    outside.extend(project.luts.iter().filter_map(|l| l.id.strip_prefix("lut")?.parse::<u64>().ok()));
    for (other, item) in &project.items {
        outside.insert(other.0);
        outside.insert(item.id.0);
        if *other == id {
            continue;
        }
        match &item.kind {
            ItemKind::Sequence(q) => outside.extend(sequence_owned_ids(q)),
            ItemKind::Media(m) => outside.extend(m.markers.iter().map(|m| m.id.0)),
            ItemKind::Subclip { parent, .. } => {
                outside.insert(parent.0);
            }
            _ => {}
        }
    }
    if !wanted.is_disjoint(&outside) {
        return Err(bad(CMD, "historical native identities collide with live state outside this sequence; remapping proof is required before restoration"));
    }
    Ok(())
}
pub(crate) fn check_identity(s: &mut Session, p: &Value) -> Result<Value> {
    let r: VersionRead = serde_json::from_value(p.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    let target = archived(s, &r)?;
    let selected = target.snapshot.item(target.native_sequence).ok_or_else(|| bad(CMD, "archived sequence missing"))?;
    let result = historical_identity_check(&s.project, ItemId(r.sequence), selected);
    Ok(
        json!({"protocol":1,"sequence":r.sequence.to_string(),"version":r.version,"revision":s.revision,"supported":result.is_ok(),"reason":result.err().map(|e|e.to_string())}),
    )
}
fn select_version(s: &mut Session, p: &Value, restore: bool) -> Result<Value> {
    const SELECT: &str = "agent.selectVersion";
    crate::agent_bridge::guard(s, p, SELECT)?;
    let r: SelectVersion = serde_json::from_value(p.clone()).map_err(|e| bad(SELECT, e.to_string()))?;
    let _ = &r.token;
    if restore != r.stamp.is_some() {
        return Err(bad(SELECT, "restore requires its bounded audit stamp; checkout never accepts a stamp"));
    }
    let id = ItemId(r.sequence);
    let a = required(&s.project, id)?;
    let key = SequenceHistory::key(&a.project, &a.alias).map_err(|e| bad(SELECT, e))?;
    let target = archived(s, &VersionRead { sequence: r.sequence, version: r.version })?;
    let current = s.project.item(id).ok_or_else(|| bad(SELECT, "current sequence missing"))?;
    if current.metadata.get(HELD).is_some_and(|v| v != "null") && pending(&s.project, id)?.version == r.version {
        return Err(bad(SELECT, "held proposal requires approve/discard; historical selection refused"));
    }
    let standing = archived(s, &VersionRead { sequence: r.sequence, version: a.version })?;
    let standing_item = standing.snapshot.item(standing.native_sequence).ok_or_else(|| bad(SELECT, "standing native sequence missing"))?;
    if !same_cut(current, standing_item)? {
        return Err(bad(SELECT, "current native cut has unarchived edits; checkpoint proof required before historical selection"));
    }
    if media_context(&s.project)? != media_context(&target.snapshot)? {
        return Err(bad(SELECT, "historical media/settings context changed; refusing instead of replacing current sources"));
    }
    let selected = target.snapshot.item(target.native_sequence).ok_or_else(|| bad(SELECT, "archived native sequence missing"))?;
    if let ItemKind::Sequence(q) = &selected.kind
        && q.video_tracks.iter().chain(&q.audio_tracks).flat_map(|t| &t.items).any(|c| target.snapshot.sequence(c.item).is_some())
    {
        return Err(bad(SELECT, "historical nested-sequence dependencies need their own restoration proof"));
    }
    historical_identity_check(&s.project, id, selected)?;
    let mut live = (*s.project).clone();
    if let Some(seed) = &r.catalog {
        if current.metadata.contains_key(crate::poema_sequences::RECORD_KEY) {
            return Err(bad(SELECT, "current native catalog is already initialized"));
        }
        let mut staged = Session::new(s.services.clone());
        staged.project = s.project.clone();
        staged.state = s.state.clone();
        let mut params = json!({"sequence":id.0,"projectId":a.project,"sequenceId":a.alias,"name":seed.name,"props":seed.props});
        if let Some(title) = document_title(current)? {
            params["documentTitle"] = json!(title);
        }
        crate::poema_sequences::record(&mut staged, &params)?;
        live = (*staged.project).clone();
    }
    if !restore && same_cut(current, selected)? {
        return Ok(json!({"protocol":1,"version":r.version,"changed":false,"revision":s.revision}));
    }
    if !current.metadata.contains_key(crate::poema_sequences::RECORD_KEY) && r.catalog.is_none() && document_title(current)? != document_title(selected)? {
        return Err(bad(SELECT, "historical document-title change needs native catalog initialization"));
    }
    let destination = live.item_mut(id).ok_or_else(|| bad(SELECT, "sequence missing"))?;
    destination.kind = selected.kind.clone();
    // Canonical timing belongs to the selected graph, not the cut it replaces.
    match selected.metadata.get(filmcraft_project::COMPONENT_LINKS_KEY) {
        Some(raw) => {
            destination.metadata.insert(filmcraft_project::COMPONENT_LINKS_KEY.into(), raw.clone());
        }
        None => {
            destination.metadata.remove(filmcraft_project::COMPONENT_LINKS_KEY);
        }
    }
    match selected.metadata.get(filmcraft_project::LINK_TIMING_AMBIGUITY_KEY) {
        Some(raw) => {
            destination.metadata.insert(filmcraft_project::LINK_TIMING_AMBIGUITY_KEY.into(), raw.clone());
        }
        None => {
            destination.metadata.remove(filmcraft_project::LINK_TIMING_AMBIGUITY_KEY);
        }
    }
    let mut meta: Value =
        serde_json::from_str(selected.metadata.get(crate::poema_metadata::KEY).ok_or_else(|| bad(SELECT, "archived editorial metadata missing"))?)
            .map_err(|e| bad(SELECT, e.to_string()))?;
    if !meta["root"].is_object()
        || !meta["fields"].is_array()
        || meta["root"]["version"].as_u64() != Some(r.version)
        || meta["project_id"].as_str() != Some(a.project.as_str())
        || meta["sequence_id"].as_str() != Some(a.alias.as_str())
    {
        return Err(bad(SELECT, "archived editorial identity/version is inconsistent"));
    }
    let version = if let Some(stamp) = r.stamp {
        if stamp.created.is_empty()
            || stamp.created.len() > 128
            || stamp.created.chars().any(char::is_control)
            || !stamp.diff.is_object()
            || !matches!(stamp.diff["author"].as_str(), Some("human" | "agent"))
            || (stamp.diff["author"] == "agent"
                && !stamp.diff["restore_reason"].as_str().is_some_and(|reason| !reason.trim().is_empty() && reason.len() <= 4096))
            || stamp.diff["restored_from"].as_u64() != Some(r.version)
            || crate::native_document::bounded_json(&stamp.diff)?.len() > 32768
        {
            return Err(bad(SELECT, "restore audit must name its original version and human or reasoned agent author within the metadata bound"));
        }
        let next = s.sequence_history.next_version(&key, a.version).map_err(|e| bad(SELECT, e))?;
        meta["root"]["version"] = json!(next);
        meta["root"]["created"] = json!(stamp.created);
        let agent = stamp.diff["author"] == "agent";
        meta["root"]["author"] = stamp.diff["author"].clone();
        if agent {
            meta["root"]["restored_from"] = json!(r.version);
        }
        meta["root"]["diff"] = stamp.diff;
        let fields = meta["fields"].as_array_mut().ok_or_else(|| bad(SELECT, "editorial fields missing"))?;
        for field in ["version", "created", "author", "diff"].into_iter().chain(agent.then_some("restored_from")) {
            if !fields.iter().any(|v| v == field) {
                fields.push(json!(field));
            }
        }
        next
    } else {
        r.version
    };
    destination.metadata.insert(
        crate::poema_metadata::KEY.into(),
        if restore {
            serde_json::to_string(&meta).map_err(|e| bad(SELECT, e.to_string()))?
        } else {
            selected.metadata.get(crate::poema_metadata::KEY).ok_or_else(|| bad(SELECT, "archived editorial metadata missing"))?.clone()
        },
    );
    // Name/bin/style are current catalog state, while an optional document title
    // belongs to the archived timeline. Keep pending pointers exactly as live.
    if let Some(text) = destination.metadata.get(crate::poema_sequences::RECORD_KEY) {
        let mut record: Value = serde_json::from_str(text).map_err(|e| bad(SELECT, e.to_string()))?;
        let title = document_title(selected)?.map(Value::String);
        let map = record.as_object_mut().ok_or_else(|| bad(SELECT, "sequence record missing"))?;
        map.remove("document_title");
        if let Some(title) = title {
            map.insert("document_title".into(), title);
        }
        destination.metadata.insert(crate::poema_sequences::RECORD_KEY.into(), serde_json::to_string(&record).map_err(|e| bad(SELECT, e.to_string()))?);
    }
    live.next_id =
        live.next_id.max(target.snapshot.next_id).max(live.max_id().checked_add(1).ok_or_else(|| bad(SELECT, "restored native identity space exhausted"))?);
    if live.next_id > Project::MAX_NEXT_ID {
        return Err(bad(SELECT, "restored native identity allocator exceeds its project bound"));
    }
    for item in live.sequences() {
        if let ItemKind::Sequence(q) = &item.kind {
            q.check().map_err(|e| bad(SELECT, e))?;
        }
    }
    let link_conflicts = crate::poema_component_links::saved_sequence_conflicts(&live, id)?;
    if live == *s.project {
        return Ok(json!({"protocol":1,"version":version,"changed":false,"revision":s.revision}));
    }
    let history = if restore { captured(s, &Arc::new(live.clone()))? } else { s.sequence_history.clone() };
    preflight(&live, &history)?;
    let result = crate::agent_bridge::commit_archived(
        s,
        p,
        if restore { "Restore native version" } else { "Checkout native version" },
        Arc::new(live),
        s.state.clone(),
        vec![],
    )?;
    s.sequence_history = history;
    s.fix_state();
    let mut reply = json!({"protocol":1,"version":version,"changed":true,"native":result});
    if !link_conflicts.is_empty() {
        reply["linkTimingUnresolved"] = json!(link_conflicts);
    }
    Ok(reply)
}
/// A legacy transfer supplies only an engine-created scoped preview. Reserve
/// holes from the imported floor, never overwrite an existing native version,
/// and run the unchanged history-selection checks in another private Session.
pub(crate) fn imported_selection(s: &Session, snapshot: Arc<Project>, params: &Value, restore: bool) -> Result<Session> {
    const IMPORT: &str = "agent.previewImportedVersion";
    let r: SelectVersion = serde_json::from_value(params.clone()).map_err(|e| bad(IMPORT, e.to_string()))?;
    let id = ItemId(r.sequence);
    let current = required(&s.project, id)?;
    let wanted = required(&snapshot, id)?;
    let key = SequenceHistory::key(&current.project, &current.alias).map_err(|e| bad(IMPORT, e))?;
    if wanted.project != current.project || wanted.alias != current.alias || wanted.version != r.version {
        return Err(bad(IMPORT, "imported version must retain its exact sequence identity and requested version"));
    }
    if s.sequence_history.floors.get(&key).is_none_or(|floor| r.version > *floor) {
        return Err(bad(IMPORT, "imported version must belong to the reserved legacy version floor"));
    }
    if s.sequence_history.versions.get(&key).is_some_and(|versions| versions.contains_key(&r.version)) {
        return Err(bad(IMPORT, "native versions are immutable; use the existing archived version"));
    }
    // A missing or dirty standing archive remains refused, exactly as for an
    // ordinary native history request. Import never manufactures a checkpoint.
    let standing = archived(s, &VersionRead { sequence: id.0, version: current.version })?;
    let live = s.project.item(id).ok_or_else(|| bad(IMPORT, "current sequence missing"))?;
    let prior = standing.snapshot.item(standing.native_sequence).ok_or_else(|| bad(IMPORT, "standing native sequence missing"))?;
    if !same_cut(live, prior)? {
        return Err(bad(IMPORT, "current native cut has unarchived edits; checkpoint proof required before historical selection"));
    }
    let mut outside = (*snapshot).clone();
    outside.items.insert(id, live.clone());
    outside.next_id = s.project.next_id;
    if outside != *s.project || snapshot.next_id < s.project.next_id {
        return Err(bad(IMPORT, "imported version changed state outside its scoped sequence"));
    }
    let mut history = (*s.sequence_history).clone();
    retain(&mut history, snapshot, &wanted)?;
    preflight(&s.project, &history)?;
    let mut staged = Session::new(s.services.clone());
    staged.agent_bridge.staging = true;
    staged.project = s.project.clone();
    staged.sequence_history = Arc::new(history);
    staged.state = s.state.clone();
    staged.media = s.media.clone();
    staged.prefs = s.prefs.clone();
    let read = crate::native_document::read(&mut staged, &Value::Null)?;
    let mut selection = params.clone();
    selection["token"] = read["token"].clone();
    select_version(&mut staged, &selection, restore)?;
    Ok(staged)
}
/// Select an immutable archived graph only inside an unpublished draft Session.
/// Sequence-only annotations without an existing historical selection proof stay
/// refused rather than pairing old audio/markers with today's aliases.
pub(crate) fn draft_source(s: &Session, sequence: ItemId, version: u64) -> Result<Session> {
    const CMD: &str = "agent.previewVersionDraft";
    let target = archived(s, &VersionRead { sequence: sequence.0, version })?;
    let live = s.project.item(sequence).ok_or_else(|| bad(CMD, "sequence missing"))?;
    let saved = target.snapshot.item(target.native_sequence).ok_or_else(|| bad(CMD, "archived sequence missing"))?;
    let annotations = |item: &filmcraft_project::ProjectItem| {
        let mut result = item.metadata.clone();
        for key in [crate::poema_metadata::KEY, crate::poema_sequences::RECORD_KEY, HELD, crate::poema_sequences::WALK_KEY] {
            result.remove(key);
        }
        result
    };
    if annotations(live) != annotations(saved) {
        return Err(bad(CMD, "historical sequence annotations differ; their complete private restore proof is required"));
    }
    let mut source = Session::new(s.services.clone());
    source.agent_bridge.staging = true;
    source.project = s.project.clone();
    source.sequence_history = s.sequence_history.clone();
    source.state = s.state.clone();
    source.media = s.media.clone();
    source.prefs = s.prefs.clone();
    let read = crate::native_document::read(&mut source, &Value::Null)?;
    checkout(&mut source, &json!({"token":read["token"],"sequence":sequence.0,"version":version}))?;
    // Historical selection is private. Never borrow the old foreground or UI.
    source.state = s.state.clone();
    Ok(source)
}

/// Retain a command-built legacy target only inside a normal historical draft.
/// Reuse every imported-selection and archive-selection guard, but keep the live
/// current project as the draft's publication basis and original editor state.
pub(crate) fn imported_draft_source(s: &Session, snapshot: Arc<Project>, params: &Value) -> Result<Session> {
    let selection: SelectVersion = serde_json::from_value(params.clone()).map_err(|e| bad("agent.previewImportedVersionDraft", e.to_string()))?;
    let mut source = imported_selection(s, snapshot, params, false)?;
    source.project = s.project.clone();
    source.state = s.state.clone();
    draft_source(&source, ItemId(selection.sequence), selection.version)
}

pub(crate) fn checkout(s: &mut Session, p: &Value) -> Result<Value> {
    select_version(s, p, false)
}
pub(crate) fn restore(s: &mut Session, p: &Value) -> Result<Value> {
    select_version(s, p, true)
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
