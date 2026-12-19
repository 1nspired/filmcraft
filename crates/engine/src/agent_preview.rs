//! Native previews are bounded, short-lived, session-owned prepared projects.
//! A client may approve a prepared result, never replace it with client JSON.
use crate::{EditorState, Result, Session, agent_bridge, commands::bad, native_document};
use filmcraft_project::{ItemId, Project, SequenceHistory};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

const MAX_PREVIEWS: usize = 8;
const LIFETIME: Duration = Duration::from_secs(60);
// A model turn can take ten minutes; renewed draft stages remain bounded by
// the same eight-slot pool, original project/revision/editor and Session lease.
const DRAFT_LIFETIME: Duration = Duration::from_secs(3600);
struct Prepared {
    basis: Weak<Project>,
    revision: u64,
    sequence: Option<ItemId>,
    scope: Option<ItemId>,
    editor: Vec<u8>,
    created: Instant,
    lifetime: Duration,
    draft: bool,
    project: Arc<Project>,
    state: EditorState,
    results: Vec<Value>,
    label: String,
    changed: bool,
    history: Option<Arc<SequenceHistory>>,
    history_basis: Weak<SequenceHistory>,
    restore_version: Option<u64>,
    media: Option<Arc<crate::MediaPool>>,
    human: Option<crate::poema_finish_records::HumanIntent>,
}
#[derive(Default)]
pub(crate) struct PreviewState {
    serial: u64,
    pending: BTreeMap<String, Prepared>,
}
impl PreviewState {
    pub(crate) fn discard_pending(&mut self) {
        // Never recycle an old preview identity in the same Session.
        self.pending.clear();
    }
}
fn editor_basis(s: &Session) -> Result<Vec<u8>> {
    // EditorState's persisted representation omits the clipboard. Guard it too:
    // committing a delayed preview must not overwrite intervening human state.
    native_document::bounded_json(&(&s.state, &s.state.clipboard, &s.prefs))
}
fn current(p: &Prepared, s: &Session) -> bool {
    p.created.elapsed() < p.lifetime
        && p.revision == s.revision
        && p.sequence == s.state.active_sequence
        && ((p.history.is_none() && p.restore_version.is_none()) || p.history_basis.upgrade().is_some_and(|h| Arc::ptr_eq(&h, &s.sequence_history)))
        && p.basis.upgrade().is_some_and(|project| Arc::ptr_eq(&project, &s.project))
}
pub(crate) fn preview(s: &mut Session, p: &Value) -> Result<Value> {
    preview_inner(s, p, None, false)
}
pub(crate) fn preview_sequence(s: &mut Session, p: &Value) -> Result<Value> {
    agent_bridge::guard(s, p, "agent.previewSequence")?;
    if p.as_object().is_none_or(|p| p.keys().any(|k| !matches!(k.as_str(), "token" | "label" | "operations" | "sequence" | "humanGesture"))) {
        return Err(bad("agent.previewSequence", "need only active read ticket, explicit sequence, label and operations"));
    }
    let sequence =
        p.get("sequence").and_then(Value::as_u64).map(ItemId).ok_or_else(|| bad("agent.previewSequence", "need an exact unsigned native sequence id"))?;
    preview_inner(s, p, Some(sequence), false)
}
pub(crate) fn preview_project(s: &mut Session, p: &Value) -> Result<Value> {
    preview_inner(s, p, None, true)
}
fn preview_inner(s: &mut Session, p: &Value, scope: Option<ItemId>, project_scope: bool) -> Result<Value> {
    agent_bridge::guard(s, p, "agent.preview")?;
    // Project-wide audited commands can change several sequence versions in
    // one edit. Explicit archives retain those graphs without fake follow rows
    // or weakening the sequence-scoped outside-state fence.
    let archives = if !project_scope && scope.is_none() {
        p.get("archiveScopes")
            .map(|value| {
                let rows = value.as_array().filter(|v| v.len() <= 64).ok_or_else(|| bad("agent.preview", "need at most 64 archive sequence addresses"))?;
                let mut seen = std::collections::BTreeSet::new();
                rows.iter()
                    .map(|value| {
                        let id = ItemId(value.as_u64().ok_or_else(|| bad("agent.preview", "archive scope needs an exact unsigned sequence address"))?);
                        if !seen.insert(id) {
                            return Err(bad("agent.preview", "archive scopes must be unique"));
                        }
                        Ok(id)
                    })
                    .collect::<Result<Vec<_>>>()
            })
            .transpose()?
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let human = p.get("humanGesture").map(crate::poema_finish_records::HumanIntent::checked).transpose()?;
    if project_scope && human.is_some() {
        return Err(bad("agent.previewProject", "Human finish capture requires one explicit sequence."));
    }
    let project = s.project.clone();
    let revision = s.revision;
    let sequence = s.state.active_sequence;
    s.agent_bridge.previews.pending.retain(|_, p| {
        p.created.elapsed() < p.lifetime
            && p.revision == revision
            && p.sequence == sequence
            && p.basis.upgrade().is_some_and(|basis| Arc::ptr_eq(&basis, &project))
    });
    if s.agent_bridge.previews.pending.len() >= MAX_PREVIEWS {
        return Err(bad("agent.preview", "eight previews pending; discard one or wait for expiry"));
    }
    let editor = editor_basis(s)?;
    let (mut staged, results, label) = if project_scope {
        crate::agent_follow::stage(s, p)?
    } else {
        match scope {
            Some(sequence) => agent_bridge::stage_sequence(s, p, sequence)?,
            None => agent_bridge::stage(s, p)?,
        }
    };
    if !archives.is_empty() {
        for id in &archives {
            let before = crate::poema_versions::address(&s.project, *id)?
                .ok_or_else(|| bad("agent.preview", "archive scope needs native editorial identity/version"))?;
            let after = crate::poema_versions::address(&staged.project, *id)?
                .ok_or_else(|| bad("agent.preview", "archive scope needs native editorial identity/version"))?;
            if before.version == after.version {
                return Err(bad("agent.preview", "archive scope requires a changed editorial version"));
            }
        }
        staged.sequence_history = crate::poema_versions::captured_follows(s, &staged.project, &archives)?;
    }
    let cut_changed = native_document::bounded_json(&project)? != native_document::bounded_json(&staged.project)?
        && !crate::poema_audio_fades::same_project_up_to_envelope_layout(&project, &staged.project)?
        && !crate::poema_program_transitions::cancelled_allocator_only(&project, &staged.project, p)?;
    let history = (project_scope || !archives.is_empty()).then(|| staged.sequence_history.clone());
    let changed = cut_changed || history.as_ref().is_some_and(|h| **h != *s.sequence_history);
    let document = native_document::read(&mut staged, &Value::Null)?;
    let store = &mut s.agent_bridge.previews;
    store.serial = store.serial.checked_add(1).ok_or_else(|| bad("agent.preview", "preview counter exhausted"))?;
    let id = format!("preview-{}-{}", s.agent_bridge.owner, store.serial);
    let reply = json!({"protocol":1,"preview":id,"expiresInMs":60000,"document":document,"changed":changed,"results":results});
    // Validate the entire envelope before retaining a prepared project.
    native_document::bounded_json(&reply)?;
    store.pending.insert(
        id,
        Prepared {
            human,
            basis: Arc::downgrade(&project),
            revision,
            sequence,
            scope,
            editor,
            created: Instant::now(),
            lifetime: LIFETIME,
            draft: false,
            project: staged.project,
            state: staged.state,
            results,
            label,
            changed,
            history,
            history_basis: Arc::downgrade(&s.sequence_history),
            restore_version: None,
            media: project_scope.then(|| staged.media.clone()),
        },
    );
    Ok(reply)
}
/// Extend an engine-owned private sequence draft. The client submits only
/// audited commands and a retained preview id, never a replacement project.
pub(crate) fn preview_draft(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "agent.previewDraft";
    agent_bridge::guard(s, p, CMD)?;
    if p.as_object().is_none_or(|p| p.keys().any(|k| !matches!(k.as_str(), "token" | "label" | "operations" | "sequence" | "basePreview"))) {
        return Err(bad(CMD, "need original read ticket, exact sequence, audited operations and optional draft preview id"));
    }
    let scope = p.get("sequence").and_then(Value::as_u64).map(ItemId).ok_or_else(|| bad(CMD, "need exact sequence address"))?;
    let project = s.project.clone();
    let revision = s.revision;
    let sequence = s.state.active_sequence;
    s.agent_bridge.previews.pending.retain(|_, draft| {
        draft.created.elapsed() < draft.lifetime
            && draft.revision == revision
            && draft.sequence == sequence
            && draft.basis.upgrade().is_some_and(|basis| Arc::ptr_eq(&basis, &project))
    });
    if s.agent_bridge.previews.pending.len() >= MAX_PREVIEWS {
        return Err(bad(CMD, "eight previews pending; discard an unused preview"));
    }
    let editor = editor_basis(s)?;
    let mut restore_version = None;
    let mut private_history = None;
    let (mut staged, results, label) = if let Some(parent) = p.get("basePreview") {
        let id = parent.as_str().ok_or_else(|| bad(CMD, "draft preview id must be a string"))?;
        let parent = s.agent_bridge.previews.pending.get(id).ok_or_else(|| bad(CMD, "draft preview expired, discarded or unknown"))?;
        if !parent.draft || parent.scope != Some(scope) || !current(parent, s) || parent.editor != editor {
            return Err(bad(CMD, "draft scope, original project or editor state changed"));
        }
        restore_version = parent.restore_version;
        private_history = parent.history.clone();
        let mut source = Session::new(s.services.clone());
        source.agent_bridge.staging = true;
        source.project = parent.project.clone();
        source.state = parent.state.clone();
        source.sequence_history = private_history.clone().unwrap_or_else(|| s.sequence_history.clone());
        source.media = s.media.clone();
        source.prefs = s.prefs.clone();
        agent_bridge::stage_sequence(&source, p, scope)?
    } else {
        agent_bridge::stage_sequence(s, p, scope)?
    };
    let changed = native_document::bounded_json(&project)? != native_document::bounded_json(&staged.project)?;
    let document = native_document::read(&mut staged, &Value::Null)?;
    let store = &mut s.agent_bridge.previews;
    store.serial = store.serial.checked_add(1).ok_or_else(|| bad(CMD, "preview counter exhausted"))?;
    let id = format!("preview-{}-{}", s.agent_bridge.owner, store.serial);
    let reply = json!({"protocol":1,"preview":id,"expiresInMs":3600000,"document":document,"changed":changed,"results":results});
    native_document::bounded_json(&reply)?;
    store.pending.insert(
        id,
        Prepared {
            human: None,
            basis: Arc::downgrade(&project),
            revision,
            sequence,
            scope: Some(scope),
            editor,
            created: Instant::now(),
            lifetime: DRAFT_LIFETIME,
            draft: true,
            project: staged.project,
            state: staged.state,
            results,
            label,
            changed,
            history: private_history,
            history_basis: Arc::downgrade(&s.sequence_history),
            restore_version,
            media: None,
        },
    );
    Ok(reply)
}
/// Begin a private restore from the Session's immutable version archive. Its
/// id is not a cut writer: commit requires the final append-only agent stamp.
pub(crate) fn preview_version_draft(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "agent.previewVersionDraft";
    agent_bridge::guard(s, p, CMD)?;
    if p.as_object().is_none_or(|p| p.keys().any(|k| !matches!(k.as_str(), "token" | "sequence" | "version"))) {
        return Err(bad(CMD, "only original ticket, sequence and archived version are accepted"));
    }
    let scope = p["sequence"].as_u64().map(ItemId).ok_or_else(|| bad(CMD, "need exact sequence address"))?;
    let version = p["version"].as_u64().ok_or_else(|| bad(CMD, "need exact archived version"))?;
    let project = s.project.clone();
    let revision = s.revision;
    let sequence = s.state.active_sequence;
    s.agent_bridge.previews.pending.retain(|_, draft| current_parts(draft, &project, revision, sequence));
    if s.agent_bridge.previews.pending.len() >= MAX_PREVIEWS {
        return Err(bad(CMD, "eight previews pending; discard an unused preview"));
    }
    let editor = editor_basis(s)?;
    let mut staged = crate::poema_versions::draft_source(s, scope, version)?;
    let changed = native_document::bounded_json(&project)? != native_document::bounded_json(&staged.project)?;
    let document = native_document::read(&mut staged, &Value::Null)?;
    let store = &mut s.agent_bridge.previews;
    store.serial = store.serial.checked_add(1).ok_or_else(|| bad(CMD, "preview counter exhausted"))?;
    let id = format!("preview-{}-{}", s.agent_bridge.owner, store.serial);
    let reply = json!({"protocol":1,"preview":id,"expiresInMs":3600000,"document":document,"changed":changed,"results":[]});
    native_document::bounded_json(&reply)?;
    store.pending.insert(
        id,
        Prepared {
            human: None,
            basis: Arc::downgrade(&project),
            revision,
            sequence,
            scope: Some(scope),
            editor,
            created: Instant::now(),
            lifetime: DRAFT_LIFETIME,
            draft: true,
            project: staged.project,
            state: staged.state,
            results: vec![],
            label: "Poema historical draft".into(),
            changed,
            history: None,
            history_basis: Arc::downgrade(&s.sequence_history),
            restore_version: Some(version),
            media: None,
        },
    );
    Ok(reply)
}
/// Seal a command-created legacy target into one ordinary checked history
/// selection. A caller cannot submit project JSON or alter the sealed result.
pub(crate) fn preview_imported_version(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "agent.previewImportedVersion";
    agent_bridge::guard(s, p, CMD)?;
    if p.as_object().is_none_or(|p| p.keys().any(|k| !matches!(k.as_str(), "token" | "preview" | "sequence" | "version" | "action" | "stamp" | "catalog"))) {
        return Err(bad(CMD, "only original ticket, scoped preview, imported version and history selection are accepted"));
    }
    let source = p["preview"].as_str().ok_or_else(|| bad(CMD, "need a command-created preview"))?;
    let scope = p["sequence"].as_u64().map(ItemId).ok_or_else(|| bad(CMD, "need exact sequence address"))?;
    let restore = match p["action"].as_str() {
        Some("checkout") => false,
        Some("restore") => true,
        _ => return Err(bad(CMD, "need checkout or restore")),
    };
    let (target, editor) = {
        let prepared = s.agent_bridge.previews.pending.get(source).ok_or_else(|| bad(CMD, "unknown, discarded or consumed source preview"))?;
        if !current(prepared, s)
            || prepared.editor != editor_basis(s)?
            || prepared.scope != Some(scope)
            || prepared.draft
            || prepared.history.is_some()
            || prepared.restore_version.is_some()
            || !prepared.history_basis.upgrade().is_some_and(|history| Arc::ptr_eq(&history, &s.sequence_history))
        {
            return Err(bad(CMD, "source preview expired or its project, editor, history or sequence scope changed"));
        }
        (prepared.project.clone(), prepared.editor.clone())
    };
    let mut selection = p.clone();
    let object = selection.as_object_mut().ok_or_else(|| bad(CMD, "history selection missing"))?;
    object.remove("preview");
    object.remove("action");
    let mut staged = crate::poema_versions::imported_selection(s, target, &selection, restore)?;
    let version = crate::poema_versions::address(&staged.project, scope)?.ok_or_else(|| bad(CMD, "selected version missing"))?.version;
    let project = s.project.clone();
    let history = s.sequence_history.clone();
    let revision = s.revision;
    let sequence = s.state.active_sequence;
    let changed = *staged.project != *project || *staged.sequence_history != *history;
    let document = native_document::read(&mut staged, &Value::Null)?;
    let store = &mut s.agent_bridge.previews;
    let serial = store.serial.checked_add(1).ok_or_else(|| bad(CMD, "preview counter exhausted"))?;
    let id = format!("preview-{}-{serial}", s.agent_bridge.owner);
    let results = vec![json!({"importedVersion":p["version"],"version":version,"action":p["action"]})];
    let reply = json!({"protocol":1,"preview":id,"expiresInMs":60000,"document":document,"changed":changed,"version":version,"sourceVersion":p["version"],"results":results});
    native_document::bounded_json(&reply)?;
    // Only private preview bookkeeping changes after all fallible checks. The
    // live project/history/Undo remain untouched until normal commitPreview.
    store.serial = serial;
    store.pending.remove(source);
    store.pending.insert(
        id,
        Prepared {
            human: None,
            basis: Arc::downgrade(&project),
            revision,
            sequence,
            scope: Some(scope),
            editor,
            created: Instant::now(),
            lifetime: LIFETIME,
            draft: false,
            project: staged.project,
            state: staged.state,
            results,
            label: if restore { "Restore imported version" } else { "Checkout imported version" }.into(),
            changed,
            history: Some(staged.sequence_history),
            history_basis: Arc::downgrade(&history),
            restore_version: None,
            media: None,
        },
    );
    Ok(reply)
}

/// A missing legacy version may become an ordinary private historical draft,
/// never a live selection or an early immutable-archive publication.
pub(crate) fn preview_imported_version_draft(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "agent.previewImportedVersionDraft";
    agent_bridge::guard(s, p, CMD)?;
    if p.as_object().is_none_or(|p| p.keys().any(|k| !matches!(k.as_str(), "token" | "preview" | "sequence" | "version"))) {
        return Err(bad(CMD, "need original ticket, command-created scoped preview and exact historical address"));
    }
    let source = p["preview"].as_str().ok_or_else(|| bad(CMD, "need command-created preview"))?;
    let scope = p["sequence"].as_u64().map(ItemId).ok_or_else(|| bad(CMD, "need exact sequence address"))?;
    let version = p["version"].as_u64().ok_or_else(|| bad(CMD, "need exact imported version"))?;
    let prepared = s.agent_bridge.previews.pending.get(source).ok_or_else(|| bad(CMD, "unknown, discarded or consumed source preview"))?;
    let editor = editor_basis(s)?;
    if !current(prepared, s)
        || prepared.editor != editor
        || prepared.scope != Some(scope)
        || prepared.draft
        || prepared.history.is_some()
        || prepared.restore_version.is_some()
        || !prepared.history_basis.upgrade().is_some_and(|history| Arc::ptr_eq(&history, &s.sequence_history))
    {
        return Err(bad(CMD, "source preview or its project, editor, history or sequence scope changed"));
    }
    let mut selection = p.clone();
    selection.as_object_mut().ok_or_else(|| bad(CMD, "selection missing"))?.remove("preview");
    let mut staged = crate::poema_versions::imported_draft_source(s, prepared.project.clone(), &selection)?;
    let document = native_document::read(&mut staged, &Value::Null)?;
    let changed = *staged.project != *s.project;
    let store = &mut s.agent_bridge.previews;
    let serial = store.serial.checked_add(1).ok_or_else(|| bad(CMD, "preview counter exhausted"))?;
    let id = format!("preview-{}-{serial}", s.agent_bridge.owner);
    let reply = json!({"protocol":1,"preview":id,"expiresInMs":3600000,"document":document,"changed":changed,"results":[]});
    native_document::bounded_json(&reply)?;
    store.serial = serial;
    store.pending.remove(source);
    store.pending.insert(
        id,
        Prepared {
            human: None,
            basis: Arc::downgrade(&s.project),
            revision: s.revision,
            sequence: s.state.active_sequence,
            scope: Some(scope),
            editor,
            created: Instant::now(),
            lifetime: DRAFT_LIFETIME,
            draft: true,
            project: staged.project,
            state: staged.state,
            results: vec![],
            label: "Poema imported historical draft".into(),
            changed,
            history: Some(staged.sequence_history),
            history_basis: Arc::downgrade(&s.sequence_history),
            restore_version: Some(version),
            media: None,
        },
    );
    Ok(reply)
}
fn current_parts(p: &Prepared, project: &Arc<Project>, revision: u64, sequence: Option<ItemId>) -> bool {
    p.created.elapsed() < p.lifetime && p.revision == revision && p.sequence == sequence && p.basis.upgrade().is_some_and(|basis| Arc::ptr_eq(&basis, project))
}
fn checked_restore_stamp(s: &Session, p: &Prepared) -> Result<()> {
    let Some(version) = p.restore_version else { return Ok(()) };
    let scope = p.scope.ok_or_else(|| bad("agent.commitPreview", "historical draft scope missing"))?;
    let root = crate::poema_versions::address(&s.project, scope)?.ok_or_else(|| bad("agent.commitPreview", "current version missing"))?;
    let item = p.project.item(scope).ok_or_else(|| bad("agent.commitPreview", "historical sequence missing"))?;
    let meta: Value =
        serde_json::from_str(item.metadata.get(crate::poema_metadata::KEY).ok_or_else(|| bad("agent.commitPreview", "historical metadata missing"))?)
            .map_err(|e| bad("agent.commitPreview", e.to_string()))?;
    let reason = meta["root"]["diff"]["restore_reason"].as_str();
    let candidate = crate::poema_versions::address(&p.project, scope)?.ok_or_else(|| bad("agent.commitPreview", "restored version missing"))?;
    let created = meta["root"]["created"].as_str();

    if candidate.project != root.project
        || candidate.alias != root.alias
        || !created.is_some_and(|v| !v.is_empty() && v.len() <= 128 && !v.chars().any(char::is_control))
        || !meta["fields"]
            .as_array()
            .is_some_and(|fields| ["version", "created", "author", "diff", "restored_from"].iter().all(|key| fields.iter().any(|v| v.as_str() == Some(*key))))
        || meta["root"]["version"].as_u64().is_none_or(|v| v <= root.version)
        || meta["root"]["author"] != "agent"
        || meta["root"]["diff"]["author"] != "agent"
        || meta["root"]["restored_from"].as_u64() != Some(version)
        || meta["root"]["diff"]["restored_from"].as_u64() != Some(version)
        || !reason.is_some_and(|r| !r.trim().is_empty() && r.len() <= 4096)
    {
        return Err(bad("agent.commitPreview", "historical draft needs its final new-version agent stamp and editor-grounded restore reason"));
    }
    Ok(())
}
pub(crate) fn commit(s: &mut Session, p: &Value) -> Result<Value> {
    agent_bridge::guard(s, p, "agent.commitPreview")?;
    let id = p["preview"].as_str().ok_or_else(|| bad("agent.commitPreview", "need preview id"))?;
    // No replacement operations/project may be submitted after policy approval.
    if p.as_object().is_none_or(|p| p.keys().any(|k| k != "preview" && k != "token")) {
        return Err(bad("agent.commitPreview", "commit accepts only preview id and original read ticket"));
    }
    let prepared = s.agent_bridge.previews.pending.get(id).ok_or_else(|| bad("agent.commitPreview", "unknown, discarded or consumed preview"))?;
    if !current(prepared, s) || prepared.editor != editor_basis(s)? {
        return Err(bad("agent.commitPreview", "preview expired or project/editor state changed; prepare again"));
    }
    checked_restore_stamp(s, prepared)?;
    let history = if prepared.restore_version.is_some() {
        if let Some(history) = &prepared.history {
            let mut source = Session::new(s.services.clone());
            source.project = s.project.clone();
            source.sequence_history = history.clone();
            Some(crate::poema_versions::captured(&source, &prepared.project)?)
        } else {
            None
        }
    } else {
        prepared.history.clone()
    };
    let prepared = s.agent_bridge.previews.pending.remove(id).ok_or_else(|| bad("agent.commitPreview", "preview no longer available"))?;
    if !prepared.changed {
        return Ok(json!({"changed":false,"revision":s.revision,"results":prepared.results}));
    }
    let mut result = if let Some(history) = history {
        // Every fallible check has run in the private stage. Audit-only changes
        // preserve any existing cut Undo owner, and never add a fake cut edit.
        let cut_changed = native_document::bounded_json(&prepared.project)? != native_document::bounded_json(&s.project)?;
        let result = if cut_changed {
            agent_bridge::commit_archived(s, p, &prepared.label, prepared.project, prepared.state, prepared.results)?
        } else {
            let before = s.project.clone();
            let revision = s.revision;
            s.bump();
            agent_bridge::retain_owned_after_monitor(s, &before, revision);
            json!({"revision":s.revision,"results":prepared.results})
        };
        s.sequence_history = history;
        result
    } else {
        agent_bridge::commit_prepared(s, p, &prepared.label, prepared.project, prepared.state, prepared.results)?
    };
    // All fallible publication checks have succeeded. Adopt private imported
    // sources and path permissions together with the accepted project; a
    // rejected/discarded/expired stage drops its own decoder cache.
    if let Some(media) = prepared.media {
        s.media = media;
    }
    result["changed"] = json!(true);
    Ok(result)
}
pub(crate) fn hold(s: &mut Session, p: &Value) -> Result<Value> {
    agent_bridge::guard(s, p, "agent.holdPreview")?;
    if p.as_object().is_none_or(|p| p.keys().any(|k| !matches!(k.as_str(), "token" | "preview" | "receipt"))) {
        return Err(bad("agent.holdPreview", "only native preview identity and held receipt accepted"));
    }
    let id = p["preview"].as_str().ok_or_else(|| bad("agent.holdPreview", "need preview id"))?;
    let prepared = s.agent_bridge.previews.pending.get(id).ok_or_else(|| bad("agent.holdPreview", "unknown or consumed preview"))?;
    if !current(prepared, s) || prepared.editor != editor_basis(s)? || !prepared.changed {
        return Err(bad("agent.holdPreview", "proposal expired, unchanged or basis changed"));
    }
    let scope = prepared.scope.ok_or_else(|| bad("agent.holdPreview", "held proposals require explicit sequence scope"))?;
    let project = prepared.project.clone();
    let result = crate::poema_versions::hold(s, p, project, scope)?;
    s.agent_bridge.previews.pending.remove(id);
    Ok(result)
}
pub(crate) fn discard(s: &mut Session, p: &Value) -> Result<Value> {
    let id = p["preview"].as_str().ok_or_else(|| bad("agent.discardPreview", "need preview id"))?;
    Ok(json!({"discarded":s.agent_bridge.previews.pending.remove(id).is_some()}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn demo() -> Session {
        let mut s = Session::default();
        let (project, sequence) = crate::demo::demo_project(&s.media);
        s.project = Arc::new(project);
        s.state.active_sequence = Some(sequence);
        s
    }
    fn prepare(s: &mut Session) -> (Value, Value) {
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        let c = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
        let preview = s
            .execute(
                "agent.preview",
                json!({"token":basis["token"],"operations":[{"command":"timeline.trim","params":{"clip":c,"edge":"out","deltaFrames":-1}}]}),
            )
            .unwrap();
        (basis, preview)
    }
    #[test]
    fn preview_is_invisible_commit_is_one_edit_and_replay_is_refused() {
        let mut s = demo();
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let revision = s.revision;
        let (_, events, _lease) = s.command_journal.subscribe().unwrap();
        let (basis, preview) = prepare(&mut s);
        assert!(Arc::ptr_eq(&before, &s.project));
        assert_eq!(s.revision, revision);
        assert_eq!(s.history.undo.len(), depth);
        assert!(events.try_recv().is_err());
        let params = json!({"token":basis["token"],"preview":preview["preview"]});
        let result = s.execute("agent.commitPreview", params.clone()).unwrap();
        assert_eq!(result["changed"], true);
        assert_eq!(s.history.undo.len(), depth + 1);
        assert_eq!(events.try_recv().unwrap()["command"], "agent.commitPreview");
        assert!(events.try_recv().is_err());
        assert!(s.execute("agent.commitPreview", params).is_err());
        s.execute("edit.undo", json!({})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.project));
    }
    #[test]
    fn state_expiry_capacity_foreign_and_replacement_guards_are_atomic() {
        let mut s = demo();
        let before = s.project.clone();
        let revision = s.revision;
        let (basis, preview) = prepare(&mut s);
        let params = json!({"token":basis["token"],"preview":preview["preview"]});
        let mut replacement = params.clone();
        replacement["operations"] = json!([]);
        assert!(s.execute("agent.commitPreview", replacement).is_err());
        let mut other = demo();
        assert!(other.execute("agent.commitPreview", params.clone()).is_err());
        s.state.linked_selection = !s.state.linked_selection;
        assert!(s.execute("agent.commitPreview", params.clone()).is_err());
        s.state.linked_selection = !s.state.linked_selection;
        let id = preview["preview"].as_str().unwrap();
        s.agent_bridge.previews.pending.get_mut(id).unwrap().created = Instant::now() - LIFETIME;
        assert!(s.execute("agent.commitPreview", params).is_err());
        for _ in 0..MAX_PREVIEWS {
            prepare(&mut s);
        }
        let c = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
        assert!(
            s.execute(
                "agent.preview",
                json!({"token":basis["token"],"operations":[{"command":"timeline.trim","params":{"clip":c,"edge":"out","deltaFrames":-1}}]})
            )
            .is_err()
        );
        assert!(Arc::ptr_eq(&before, &s.project));
        assert_eq!(s.revision, revision);
    }

    #[test]
    fn discard_noop_and_failed_stage_have_no_edit_footprint() {
        let mut s = demo();
        let before = s.project.clone();
        let revision = s.revision;
        let depth = s.history.undo.len();
        let (_, events, _lease) = s.command_journal.subscribe().unwrap();
        let (basis, preview) = prepare(&mut s);
        assert_eq!(s.execute("agent.discardPreview", json!({"preview":preview["preview"]})).unwrap()["discarded"], true);
        assert!(s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":preview["preview"]})).is_err());
        let c = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
        let unchanged =
            s.execute("agent.preview", json!({"token":basis["token"],"operations":[{"command":"poema.configureClip","params":{"clip":c}}]})).unwrap();
        assert_eq!(unchanged["changed"], false);
        assert_eq!(s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":unchanged["preview"]})).unwrap()["changed"], false);
        for command in ["file.saveAs", "clip.updateMetadata", "does.not.exist"] {
            assert!(s.execute("agent.preview", json!({"token":basis["token"],"operations":[{"command":command,"params":{}}]})).is_err());
        }
        assert!(s.execute("agent.preview", json!({"token":basis["token"],"operations":[{"command":"timeline.trim","params":{"clip":c,"edge":"out","deltaFrames":-1}},{"command":"timeline.trim","params":{"clip":u64::MAX,"edge":"out","deltaFrames":-1}}]})).is_err());
        assert!(Arc::ptr_eq(&before, &s.project));
        assert_eq!(s.revision, revision);
        assert_eq!(s.history.undo.len(), depth);
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn human_edit_or_document_change_invalidates_a_prepared_result() {
        let mut s = demo();
        let (basis, preview) = prepare(&mut s);
        let c = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
        s.execute("timeline.trim", json!({"clip":c,"edge":"out","deltaFrames":-1})).unwrap();
        let edited = s.project.clone();
        let depth = s.history.undo.len();
        assert!(s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":preview["preview"]})).is_err());
        assert!(Arc::ptr_eq(&edited, &s.project));
        assert_eq!(s.history.undo.len(), depth);
        let (basis, preview) = prepare(&mut s);
        s.project = Arc::new((*s.project).clone());
        assert!(s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":preview["preview"]})).is_err());
    }
    // Original private-draft engine fixtures by @1nspired.
    fn draft(s: &mut Session, basis: &Value, parent: Option<&Value>, delta: i64) -> Result<Value> {
        let clip = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
        let mut p = json!({"token":basis["token"],"sequence":s.state.active_sequence.unwrap().0,
            "operations":[{"command":"timeline.trim","params":{"clip":clip,"edge":"out","mode":"regular","deltaFrames":delta}}]});
        if let Some(parent) = parent {
            p["basePreview"] = parent["preview"].clone();
        }
        s.execute("agent.previewDraft", p)
    }
    #[test]
    fn draft_extends_native_clones_and_publishes_one_owned_edit() {
        let mut s = demo();
        let before = native_document::bounded_json(&s.project).unwrap();
        let editor = editor_basis(&s).unwrap();
        let undo = s.history.undo.len();
        let (_, events, _lease) = s.command_journal.subscribe().unwrap();
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        let first = draft(&mut s, &basis, None, -1).unwrap();
        let second = draft(&mut s, &basis, Some(&first), -2).unwrap();
        assert_eq!(native_document::bounded_json(&s.project).unwrap(), before);
        assert_eq!(editor_basis(&s).unwrap(), editor);
        assert_eq!(s.history.undo.len(), undo);
        assert!(events.try_recv().is_err());
        let expected = s.agent_bridge.previews.pending[second["preview"].as_str().unwrap()].project.clone();
        let result = s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":second["preview"]})).unwrap();
        assert_eq!(native_document::bounded_json(&s.project).unwrap(), native_document::bounded_json(&expected).unwrap());
        assert_eq!(s.history.undo.len(), undo + 1);
        assert_eq!(events.try_recv().unwrap()["command"], "agent.commitPreview");
        assert!(events.try_recv().is_err());
        let current = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.undo", json!({"token":current["token"],"commit":result["commit"]})).unwrap();
        assert_eq!(native_document::bounded_json(&s.project).unwrap(), before);
        assert_eq!(editor_basis(&s).unwrap(), editor);
        assert!(s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":second["preview"]})).is_err());
    }
    #[test]
    fn draft_amend_and_cancel_retain_native_parent_without_any_live_prefix() {
        let mut s = demo();
        let before = native_document::bounded_json(&s.project).unwrap();
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        let first = draft(&mut s, &basis, None, -1).unwrap();
        let second = draft(&mut s, &basis, Some(&first), -2).unwrap();
        s.execute("agent.discardPreview", json!({"preview":second["preview"]})).unwrap();
        assert_eq!(native_document::bounded_json(&s.project).unwrap(), before);
        let replacement = draft(&mut s, &basis, Some(&first), -3).unwrap();
        let expected = s.agent_bridge.previews.pending[replacement["preview"].as_str().unwrap()].project.clone();
        assert_ne!(
            native_document::bounded_json(&expected).unwrap(),
            native_document::bounded_json(&s.agent_bridge.previews.pending[first["preview"].as_str().unwrap()].project).unwrap()
        );
        s.execute("agent.discardPreview", json!({"preview":replacement["preview"]})).unwrap();
        s.execute("agent.discardPreview", json!({"preview":first["preview"]})).unwrap();
        assert!(s.agent_bridge.previews.pending.is_empty());
        assert_eq!(native_document::bounded_json(&s.project).unwrap(), before);
    }
    #[test]
    fn draft_failed_child_stale_scope_and_foreign_inputs_do_not_publish_or_destroy_parent() {
        let mut s = demo();
        let original = s.state.active_sequence;
        s.execute("file.newSequence", json!({"name":"Unrelated fixture sequence"})).unwrap();
        let other = s.state.active_sequence.unwrap();
        s.state.active_sequence = original;
        let before = native_document::bounded_json(&s.project).unwrap();
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        let first = draft(&mut s, &basis, None, -1).unwrap();
        let id = first["preview"].as_str().unwrap();
        let parent = s.agent_bridge.previews.pending[id].project.clone();
        let seq = s.state.active_sequence.unwrap().0;
        for p in [
            json!({"token":basis["token"],"sequence":seq,"basePreview":first["preview"],"operations":[{"command":"file.newProject","params":{}}]}),
            json!({"token":basis["token"],"sequence":0,"basePreview":first["preview"],"operations":[]}),
            json!({"token":basis["token"],"sequence":other.0,"basePreview":first["preview"],"operations":[]}),
            json!({"token":basis["token"],"sequence":seq,"basePreview":"foreign","operations":[]}),
            json!({"token":basis["token"],"sequence":seq,"basePreview":first["preview"],"project":{},"operations":[]}),
        ] {
            assert!(s.execute("agent.previewDraft", p).is_err());
        }
        assert_eq!(native_document::bounded_json(&s.agent_bridge.previews.pending[id].project).unwrap(), native_document::bounded_json(&parent).unwrap());
        assert_eq!(native_document::bounded_json(&s.project).unwrap(), before);
        let (_, ordinary) = prepare(&mut s);
        assert!(draft(&mut s, &basis, Some(&ordinary), -1).is_err());
        s.state.linked_selection = !s.state.linked_selection;
        assert!(draft(&mut s, &basis, Some(&first), -1).is_err());
        assert!(s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":first["preview"]})).is_err());
        s.state.linked_selection = !s.state.linked_selection;
        assert_eq!(native_document::bounded_json(&s.project).unwrap(), before);
        let c = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
        s.execute("timeline.trim", json!({"clip":c,"edge":"out","deltaFrames":-1})).unwrap();
        let edited = native_document::bounded_json(&s.project).unwrap();
        assert!(draft(&mut s, &basis, Some(&first), -1).is_err());
        assert!(s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":first["preview"]})).is_err());
        assert_eq!(native_document::bounded_json(&s.project).unwrap(), edited);
    }
    #[test]
    fn draft_lifetime_handles_a_slow_turn_and_keeps_the_same_eight_slot_bound() {
        let mut s = demo();
        let before = native_document::bounded_json(&s.project).unwrap();
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        let first = draft(&mut s, &basis, None, -1).unwrap();
        let id = first["preview"].as_str().unwrap();
        s.agent_bridge.previews.pending.get_mut(id).unwrap().created = Instant::now() - LIFETIME - LIFETIME;
        let child = draft(&mut s, &basis, Some(&first), -1).unwrap();
        assert_eq!(native_document::bounded_json(&s.project).unwrap(), before);
        s.execute("agent.discardPreview", json!({"preview":child["preview"]})).unwrap();
        for _ in 1..MAX_PREVIEWS {
            draft(&mut s, &basis, None, -1).unwrap();
        }
        assert!(draft(&mut s, &basis, None, -1).is_err());
        s.agent_bridge.previews.pending.get_mut(id).unwrap().created = Instant::now() - DRAFT_LIFETIME;
        assert!(s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":first["preview"]})).is_err());
        assert_eq!(native_document::bounded_json(&s.project).unwrap(), before);
    }
}

#[cfg(test)]
mod scoped_tests {
    use super::*;
    use filmcraft_project::{ClipId, ItemKind, TrackKind};
    use filmcraft_time::Tick;

    fn fixture() -> (Session, ItemId, ItemId, ClipId, ClipId) {
        let mut s = Session::default();
        let (project, active) = crate::demo::demo_project(&s.media);
        s.project = Arc::new(project);
        s.state.active_sequence = Some(active);
        let q = s.project.sequence(active).unwrap();
        let mut clip = q.video_tracks[0].items[0].clone();
        let first = clip.id;
        let settings = q.settings.clone();
        let project = Arc::make_mut(&mut s.project);
        let other = project.new_sequence("Separate scoped fixture", settings, 1, 1, None);
        clip.id = ClipId(project.alloc_id());
        clip.start = Tick::ZERO;
        clip.identity = Some(serde_json::from_value(json!({"id":"scoped_instance","handoffSpans":[{"carrier":"poema:sel_scoped poema:bite_scoped","sourceIn":clip.source_in.0,"sourceOut":clip.source_out().0}]})).unwrap());
        let second = clip.id;
        Arc::make_mut(match &mut project.items.get_mut(&other).unwrap().kind {
            ItemKind::Sequence(q) => q,
            _ => panic!("fixture sequence"),
        })
        .video_tracks[0]
            .items
            .push(clip.clone());
        s.state.selection = vec![first];
        s.state.project_selection = vec![clip.item];
        s.state.playheads.insert(active, Tick(123));
        s.state.playheads.insert(other, Tick(456));
        s.state.source_item = Some(clip.item);
        s.state.source_playhead = Tick(789);
        s.state.source_history = vec![clip.item];
        s.state.open_sequences = vec![active, other];
        s.state.clipboard = vec![(TrackKind::Video, 0, clip)];
        s.state.linked_selection = false;
        s.execute("agent.snapshot", json!({})).unwrap();
        (s, active, other, first, second)
    }
    fn scoped(s: &mut Session, sequence: ItemId, clip: ClipId) -> (Value, Value) {
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        let p = s.execute("agent.previewSequence", json!({"token":read["token"],"sequence":sequence.0,"operations":[{"command":"timeline.trim","params":{"clip":clip.0,"edge":"out","mode":"regular","deltaFrames":-1}}]})).unwrap();
        (read, p)
    }
    #[test]
    fn scoped_preview_owns_only_the_requested_project_sequence_and_restores_all_editor_state() {
        let (mut s, active, other, _, clip) = fixture();
        let before = s.project.clone();
        let editor = editor_basis(&s).unwrap();
        let depth = s.history.undo.len();
        let (_, events, _lease) = s.command_journal.subscribe().unwrap();
        let (basis, preview) = scoped(&mut s, other, clip);
        assert!(Arc::ptr_eq(&before, &s.project));
        assert_eq!(editor_basis(&s).unwrap(), editor);
        assert_eq!(preview["document"]["activeSequence"], active.0.to_string());
        assert_eq!(preview["changed"], true);
        assert!(events.try_recv().is_err());
        // Independent native reference: alter just the one record/source tail
        // on a separate full project; no preview/output supplies this geometry.
        let mut expected = (*before).clone();
        let q = Arc::make_mut(match &mut expected.items.get_mut(&other).unwrap().kind {
            ItemKind::Sequence(q) => q,
            _ => panic!("fixture sequence"),
        });
        let frame = q.settings.frame_rate.frame_duration();
        q.video_tracks[0].items[0].duration -= frame;
        let result = s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":preview["preview"]})).unwrap();
        assert_eq!(native_document::bounded_json(&s.project).unwrap(), native_document::bounded_json(&expected).unwrap());
        assert_eq!(editor_basis(&s).unwrap(), editor);
        assert_eq!(s.history.undo.len(), depth + 1);
        assert_eq!(events.try_recv().unwrap()["command"], "agent.commitPreview");
        assert!(events.try_recv().is_err());
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.undo", json!({"token":read["token"],"commit":result["commit"]})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.project));
        assert_eq!(editor_basis(&s).unwrap(), editor);
        assert_eq!(events.try_recv().unwrap()["command"], "agent.undo");
        assert!(events.try_recv().is_err());
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.redo", json!({"token":read["token"],"commit":result["commit"]})).unwrap();
        assert_eq!(native_document::bounded_json(&s.project).unwrap(), native_document::bounded_json(&expected).unwrap());
        assert_eq!(editor_basis(&s).unwrap(), editor);
        assert_eq!(events.try_recv().unwrap()["command"], "agent.redo");
        s.execute("edit.undo", json!({})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.project));
        assert_eq!(events.try_recv().unwrap()["command"], "edit.undo");
        assert!(events.try_recv().is_err());
    }
    #[test]
    fn scoped_preview_retains_active_ticket_guard_while_another_sequence_is_read() {
        let (mut s, active, other, first, clip) = fixture();
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        let watcher = s.execute("agent.snapshot", json!({"sequence":other.0})).unwrap();
        assert_ne!(read["token"], watcher["token"]);
        let ops = json!([{"command":"timeline.trim","params":{"clip":first.0,"edge":"out","deltaFrames":-1}}]);
        assert!(s.execute("agent.apply", json!({"token":watcher["token"],"operations":ops})).is_err());
        assert!(s.execute("agent.previewSequence", json!({"token":watcher["token"],"sequence":active.0,"operations":ops})).is_err());
        let (_, p) = scoped(&mut s, other, clip);
        assert_eq!(s.execute("agent.snapshot", json!({})).unwrap()["token"], read["token"]);
        let reply = s.execute("agent.commitPreview", json!({"token":read["token"],"preview":p["preview"]})).unwrap();
        assert_eq!(reply["changed"], true);
        assert_eq!(s.state.active_sequence, Some(active));
    }
    #[test]
    fn scoped_preview_hostile_scope_and_invalid_suffix_never_publish_a_prefix() {
        let (mut s, _, other, first, clip) = fixture();
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        let before = s.project.clone();
        let editor = editor_basis(&s).unwrap();
        let rev = s.revision;
        let depth = s.history.undo.len();
        let (_, events, _lease) = s.command_journal.subscribe().unwrap();
        let good = json!({"command":"timeline.trim","params":{"clip":clip.0,"edge":"out","deltaFrames":-1}});
        for sequence in [json!(null), json!(-1), json!(1.5), json!("1"), json!(u64::MAX), json!(s.active_sequence().unwrap().video_tracks[0].items[0].item.0)] {
            assert!(s.execute("agent.previewSequence", json!({"token":read["token"],"sequence":sequence,"operations":[good]})).is_err());
        }
        for bad_op in [
            json!({"command":"timeline.trim","params":{"clip":first.0,"edge":"out","deltaFrames":-1}}),
            json!({"command":"file.saveAs","params":{"path":"forbidden"}}),
            json!({"command":"does.not.exist","params":{}}),
        ] {
            assert!(s.execute("agent.previewSequence", json!({"token":read["token"],"sequence":other.0,"operations":[good,bad_op]})).is_err());
        }
        assert!(s.execute("agent.previewSequence", json!({"token":read["token"],"sequence":other.0,"operations":[good],"project":{}})).is_err());
        assert!(s.execute("agent.previewSequence", json!({"token":read["token"],"sequence":other.0,"operations":vec![good;257]})).is_err());
        assert!(Arc::ptr_eq(&before, &s.project));
        assert_eq!(editor_basis(&s).unwrap(), editor);
        assert_eq!(s.revision, rev);
        assert_eq!(s.history.undo.len(), depth);
        assert!(events.try_recv().is_err());
    }
    #[test]
    fn scoped_preview_noop_discard_editor_change_and_replay_keep_existing_guards() {
        let (mut s, _, other, _, clip) = fixture();
        let before = s.project.clone();
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        let noop = s.execute("agent.previewSequence", json!({"token":read["token"],"sequence":other.0,"operations":[{"command":"timeline.trim","params":{"clip":clip.0,"edge":"out","deltaFrames":0}}]})).unwrap();
        assert_eq!(noop["changed"], false);
        assert_eq!(s.execute("agent.commitPreview", json!({"token":read["token"],"preview":noop["preview"]})).unwrap()["changed"], false);
        let (basis, p) = scoped(&mut s, other, clip);
        s.state.selection.clear();
        assert!(s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":p["preview"]})).is_err());
        s.execute("agent.discardPreview", json!({"preview":p["preview"]})).unwrap();
        assert!(s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":p["preview"]})).is_err());
        let (basis, p) = scoped(&mut s, other, clip);
        let params = json!({"token":basis["token"],"preview":p["preview"]});
        s.execute("agent.commitPreview", params.clone()).unwrap();
        assert!(s.execute("agent.commitPreview", params).is_err());
        s.execute("edit.undo", json!({})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.project));
    }
    #[test]
    fn scoped_preview_shares_capacity_expiry_foreign_and_replacement_guards() {
        let (mut s, _, other, _, clip) = fixture();
        let before = s.project.clone();
        let (basis, p) = scoped(&mut s, other, clip);
        let params = json!({"token":basis["token"],"preview":p["preview"]});
        let (mut foreign, _, _, _, _) = fixture();
        assert!(foreign.execute("agent.commitPreview", params.clone()).is_err());
        let mut replacement = params.clone();
        replacement["sequence"] = json!(other.0);
        assert!(s.execute("agent.commitPreview", replacement).is_err());
        let id = p["preview"].as_str().unwrap();
        s.agent_bridge.previews.pending.get_mut(id).unwrap().created = Instant::now() - LIFETIME;
        assert!(s.execute("agent.commitPreview", params).is_err());
        for _ in 0..MAX_PREVIEWS {
            scoped(&mut s, other, clip);
        }
        let request = json!({"token":basis["token"],"sequence":other.0,"operations":[{"command":"timeline.trim","params":{"clip":clip.0,"edge":"out","deltaFrames":-1}}]});
        assert!(s.execute("agent.previewSequence", request.clone()).is_err());
        // The original active preview shares the same global eight-slot bound.
        assert!(s.execute("agent.preview", request).is_err());
        s.agent_bridge.previews.discard_pending();
        assert!(Arc::ptr_eq(&before, &s.project));
    }
    #[test]
    fn scoped_preview_refuses_shared_media_changes_after_a_valid_sequence_prefix() {
        let (mut s, _, other, _, clip) = fixture();
        let audio = s.project.items.iter().find_map(|(id, item)| item.as_media().filter(|m| m.info.has_audio()).map(|_| *id)).unwrap();
        let operation = json!({"command":"clip.audioChannels","params":{"items":[audio.0],"format":"mono"}});
        // Prove the ordinary engine command really changes the shared item;
        // a malformed/no-op command would not exercise this scope boundary.
        let (mut direct, _, _, _, _) = fixture();
        let original_media = native_document::bounded_json(direct.project.item(audio).unwrap()).unwrap();
        direct.execute("clip.audioChannels", operation["params"].clone()).unwrap();
        assert_ne!(native_document::bounded_json(direct.project.item(audio).unwrap()).unwrap(), original_media);
        let before = s.project.clone();
        let editor = editor_basis(&s).unwrap();
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        let depth = s.history.undo.len();
        let (_, events, _lease) = s.command_journal.subscribe().unwrap();
        let result = s.execute("agent.previewSequence", json!({"token":read["token"],"sequence":other.0,"operations":[{"command":"timeline.trim","params":{"clip":clip.0,"edge":"out","deltaFrames":-1}},operation]}));
        assert!(result.unwrap_err().to_string().contains("outside the requested sequence"));
        assert!(Arc::ptr_eq(&before, &s.project));
        assert_eq!(editor_basis(&s).unwrap(), editor);
        assert_eq!(s.history.undo.len(), depth);
        assert!(events.try_recv().is_err());
    }
}

pub(crate) fn human_intent(s: &Session, p: &Value) -> Option<crate::poema_finish_records::HumanIntent> {
    let prepared = s.agent_bridge.previews.pending.get(p["preview"].as_str()?)?;
    if !current(prepared, s) {
        return None;
    }
    let mut intent = prepared.human.clone()?;
    intent.sequence = prepared.scope.or(prepared.sequence).map(|id| id.0);
    Some(intent)
}
