//! Exact native gesture facts. The bounded journal retains shared snapshots;
//! it never changes a project, its Undo graph, permissions or file format.
use crate::{EditorState, Result, Session, commands::bad};
use filmcraft_project::{ClipId, ItemId, ProgramExtentPolicy, Project, SequenceHistory};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
const CMD: &str = "poema.finishGesture";
const META: &str = "poema.editorial.v1";

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HumanIntent {
    pub verb: String,
    pub direct: Vec<u64>,
    #[serde(default)]
    pub sequence: Option<u64>,
}
impl HumanIntent {
    pub(crate) fn checked(value: &Value) -> Result<Self> {
        let intent: Self = serde_json::from_value(value.clone()).map_err(|e| bad(CMD, e.to_string()))?;
        if intent.direct.len() > 256
            || !matches!(
                intent.verb.as_str(),
                "trim_head"
                    | "trim_tail"
                    | "roll"
                    | "slip"
                    | "slide"
                    | "blade"
                    | "move"
                    | "remove"
                    | "ripple_delete"
                    | "lift"
                    | "insert"
                    | "retime"
                    | "replace"
                    | "fade"
                    | "compound"
            )
        {
            return Err(bad(CMD, "Unsupported human gesture."));
        }
        Ok(intent)
    }
}
#[derive(Clone)]
pub(crate) struct Frozen {
    pub project: Arc<Project>,
    pub history: Arc<SequenceHistory>,
    pub state: EditorState,
    pub revision: u64,
}
impl Frozen {
    fn capture(s: &Session) -> Self {
        Self { project: s.project.clone(), history: s.sequence_history.clone(), state: s.state.clone(), revision: s.revision }
    }
    fn document(&self, live: &Session) -> Result<Value> {
        // These tickets exist only in this disposable read Session. They cannot
        // authorize a live edit, and never rotate the live owner's tickets.
        let mut frozen = Session::new(live.services.clone());
        frozen.project = self.project.clone();
        frozen.sequence_history = self.history.clone();
        frozen.state = self.state.clone();
        frozen.revision = self.revision;
        frozen.media = live.media.clone();
        frozen.prefs = live.prefs.clone();
        crate::native_document::read(&mut frozen, &Value::Null)
    }
}
pub(crate) struct Opening {
    before: Frozen,
    intent: HumanIntent,
    kind: &'static str,
}
#[derive(Clone)]
pub(crate) struct Receipt {
    pub ordinal: u64,
    pub id: String,
    pub command: String,
    pub kind: String,
    pub verb: String,
    pub sequence: ItemId,
    pub project_id: String,
    pub sequence_id: String,
    pub at_ms: u64,
    pub before: Frozen,
    pub after: Frozen,
    pub direct_before: Vec<ClipId>,
    pub direct_after: Vec<ClipId>,
    pub before_hash: String,
    pub after_hash: String,
}
fn address(project: &Project, sequence: ItemId) -> Option<(String, String)> {
    let value: Value = serde_json::from_str(project.item(sequence)?.metadata.get(META)?).ok()?;
    Some((value["project_id"].as_str()?.to_owned(), value["sequence_id"].as_str()?.to_owned()))
}
fn verb(s: &Session, command: &str, p: &Value) -> Option<HumanIntent> {
    let verb = match command {
        "edit.undo" | "agent.undo" => "undo",
        "edit.redo" | "agent.redo" => "redo",
        "timeline.trim" => {
            if p["edge"].as_str() == Some("in") {
                "trim_head"
            } else {
                "trim_tail"
            }
        }
        "timeline.roll" => "roll",
        "timeline.slip" => "slip",
        "timeline.slide" => "slide",
        "timeline.razor" => "blade",
        "timeline.move" if p["copy"].as_bool() == Some(true) => "insert",
        "timeline.move" => "move",
        "timeline.delete" => "remove",
        "edit.rippleDelete" => "ripple_delete",
        "edit.clear" => "lift",
        "agent.commitPreview" => {
            if let Some(intent) = crate::agent_preview::human_intent(s, p) {
                return Some(intent);
            }
            "publication"
        }
        "agent.apply" => "publication",
        v if v.starts_with("timeline.nudge") => "move",
        v if v.starts_with("timeline.slip") => "slip",
        v if v.starts_with("timeline.slide") => "slide",
        _ => return None,
    };
    let mut ids: BTreeSet<u64> = p["moves"].as_array().into_iter().flatten().filter_map(|r| r["clip"].as_u64()).collect();
    if let Some(id) = p["clip"].as_u64() {
        ids.insert(id);
    }
    for id in p["clips"].as_array().into_iter().flatten().filter_map(Value::as_u64) {
        ids.insert(id);
    }
    if ids.is_empty() {
        ids.extend(s.state.selection.iter().map(|c| c.0));
    }
    let linked = p["linked"].as_bool().unwrap_or(s.state.linked_selection);
    if linked && let Some(q) = s.active_sequence() {
        let links: BTreeSet<_> = ids.iter().filter_map(|id| q.find_item(ClipId(*id)).and_then(|(_, c)| c.link)).collect();
        ids.extend(q.all_tracks().flat_map(|t| t.items.iter()).filter(|c| c.link.is_some_and(|id| links.contains(&id))).map(|c| c.id.0));
    }
    Some(HumanIntent { verb: verb.into(), direct: ids.into_iter().collect(), sequence: None })
}
pub(crate) fn opening(s: &Session, command: &str, p: &Value) -> Option<Opening> {
    if s.agent_bridge.staging || s.project_lease.is_none() {
        return None;
    }
    let intent = verb(s, command, p)?;
    let sequence = intent.sequence.map(ItemId).or(s.state.active_sequence)?;
    if s.project.sequence(sequence)?.program_extent != Some(ProgramExtentPolicy::Poema) {
        return None;
    }
    let mut before = Frozen::capture(s);
    before.state.active_sequence = Some(sequence);
    let kind = match intent.verb.as_str() {
        "undo" => "undo",
        "redo" => "redo",
        "publication" => "publication",
        _ => "edit",
    };
    Some(Opening { before, intent, kind })
}
fn fingerprint(p: &Project) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(crate::native_document::project_bytes(p)?)))
}
fn ancestor(c: &filmcraft_project::TrackItem, old: &BTreeMap<String, ClipId>, parents: &BTreeMap<String, String>) -> Option<ClipId> {
    let mut cursor = c.identity.as_ref()?.parent.as_ref()?;
    let mut visited = BTreeSet::new();
    while visited.insert(cursor) {
        if let Some(id) = old.get(cursor) {
            return Some(*id);
        }
        cursor = parents.get(cursor)?;
    }
    None
}
impl Opening {
    pub(crate) fn finish(self, s: &Session, command: &str) -> Result<Option<Receipt>> {
        let before = self.before;
        let mut after = Frozen::capture(s);
        if self.kind == "publication" {
            return publication_receipt(s, command, before, after);
        }
        let Some(sequence) = before.state.active_sequence else { return Ok(None) };
        if let Some(scope) = self.intent.sequence {
            after.state.active_sequence = Some(ItemId(scope));
        }
        if after.state.active_sequence != Some(sequence) {
            return Ok(None);
        }
        let Some((project_id, sequence_id)) = address(&before.project, sequence) else { return Ok(None) };
        let old = before.project.sequence(sequence).ok_or_else(|| bad(CMD, "The gesture's opening sequence is unavailable."))?;
        let new = after.project.sequence(sequence).ok_or_else(|| bad(CMD, "The gesture's resulting sequence is unavailable."))?;
        let a: BTreeMap<_, _> = old.all_tracks().flat_map(|t| t.items.iter().map(move |c| (c.id, (t.id, c)))).collect();
        let b: BTreeMap<_, _> = new.all_tracks().flat_map(|t| t.items.iter().map(move |c| (c.id, (t.id, c)))).collect();
        let direct: BTreeSet<_> = self.intent.direct.iter().copied().map(ClipId).collect();
        let aliases: BTreeMap<_, _> = a.iter().filter_map(|(id, (_, c))| Some((c.identity.as_ref()?.id.clone(), *id))).collect();
        let parents: BTreeMap<_, _> = b.values().filter_map(|(_, c)| Some((c.identity.as_ref()?.id.clone(), c.identity.as_ref()?.parent.clone()?))).collect();
        let mut direct_before = BTreeSet::new();
        let mut direct_after = BTreeSet::new();
        for (id, (track, c)) in &a {
            match b.get(id) {
                None => {
                    direct_before.insert(*id);
                }
                Some((next_track, n)) => {
                    let source_changed =
                        (c.item, c.source_in, c.duration, c.source_end_offset, c.speed) != (n.item, n.source_in, n.duration, n.source_end_offset, n.speed);
                    let requested = direct.contains(id)
                        && ((*track, c.start) != (*next_track, n.start)
                            || (self.intent.verb != "insert" && crate::native_document::bounded_json(c)? != crate::native_document::bounded_json(n)?));
                    if source_changed || requested {
                        direct_before.insert(*id);
                        direct_after.insert(*id);
                    }
                }
            }
        }
        for (id, (_, c)) in &b {
            if !a.contains_key(id) {
                if let Some(parent) = ancestor(c, &aliases, &parents)
                    && direct_before.contains(&parent)
                {
                    direct_before.insert(parent);
                    direct_after.insert(*id);
                } else if self.intent.verb == "insert" {
                    direct_after.insert(*id);
                }
            }
        }
        if self.kind == "edit" && direct_before.is_empty() && direct_after.is_empty() {
            return Ok(None);
        }
        let before_hash = fingerprint(&before.project)?;
        let after_hash = fingerprint(&after.project)?;
        if before_hash == after_hash {
            return Ok(None);
        }
        Ok(Some(Receipt {
            ordinal: 0,
            id: s.agent_bridge.owner.clone(),
            command: command.into(),
            kind: self.kind.into(),
            verb: self.intent.verb,
            sequence,
            project_id,
            sequence_id,
            at_ms: SystemTime::now().duration_since(UNIX_EPOCH).ok().and_then(|d| u64::try_from(d.as_millis()).ok()).unwrap_or(0),
            before,
            after,
            direct_before: direct_before.into_iter().collect(),
            direct_after: direct_after.into_iter().collect(),
            before_hash,
            after_hash,
        }))
    }
}
fn publication_receipt(s: &Session, command: &str, before: Frozen, mut after: Frozen) -> Result<Option<Receipt>> {
    let selected = after
        .state
        .active_sequence
        .filter(|id| address(&after.project, *id).is_some())
        .or_else(|| after.project.sequences().find(|i| address(&after.project, i.id).is_some()).map(|i| i.id));
    let Some(sequence) = selected else { return Ok(None) };
    after.state.active_sequence = Some(sequence);
    let Some((project_id, sequence_id)) = address(&after.project, sequence) else { return Ok(None) };
    let before_hash = fingerprint(&before.project)?;
    let after_hash = fingerprint(&after.project)?;
    if before_hash == after_hash {
        return Ok(None);
    }
    Ok(Some(Receipt {
        ordinal: 0,
        id: s.agent_bridge.owner.clone(),
        command: command.into(),
        kind: "publication".into(),
        verb: "publication".into(),
        sequence,
        project_id,
        sequence_id,
        at_ms: SystemTime::now().duration_since(UNIX_EPOCH).ok().and_then(|d| u64::try_from(d.as_millis()).ok()).unwrap_or(0),
        before,
        after,
        direct_before: Vec::new(),
        direct_after: Vec::new(),
        before_hash,
        after_hash,
    }))
}
impl Receipt {
    pub(crate) fn descriptor(&self) -> Value {
        json!({"id":self.id,"ordinal":self.ordinal.to_string(),"command":self.command,"kind":self.kind,"verb":self.verb,"project":self.project_id,"sequenceId":self.sequence_id,"sequence":self.sequence.0.to_string(),"atMs":self.at_ms,"beforeHash":self.before_hash,"afterHash":self.after_hash,"beforeClips":self.direct_before.iter().map(|id|id.0.to_string()).collect::<Vec<_>>(),"afterClips":self.direct_after.iter().map(|id|id.0.to_string()).collect::<Vec<_>>()})
    }
}
pub(crate) fn list(s: &mut Session, p: &Value) -> Result<Value> {
    let after =
        p["after"].as_str().and_then(|n| n.parse().ok()).or_else(|| p["after"].as_u64()).ok_or_else(|| bad(CMD, "An exact journal cursor is required."))?;
    let project = s.state.active_sequence.and_then(|seq| address(&s.project, seq)).map(|v| v.0).ok_or_else(|| bad(CMD, "This film has no Poema identity."))?;
    s.command_journal.finish_list(after, &project)
}
pub(crate) fn document(s: &mut Session, p: &Value) -> Result<Value> {
    let ordinal =
        p["ordinal"].as_str().and_then(|n| n.parse().ok()).or_else(|| p["ordinal"].as_u64()).ok_or_else(|| bad(CMD, "An exact gesture cursor is required."))?;
    let r = s.command_journal.finish_receipt(ordinal)?;
    if s.state.active_sequence.and_then(|seq| address(&s.project, seq)).is_none_or(|v| v.0 != r.project_id) {
        return Err(bad(CMD, "The gesture belongs to another film."));
    }
    let doc = match p["side"].as_str() {
        Some("before") => r.before.document(s)?,
        Some("after") => r.after.document(s)?,
        Some("proposal") => proposal_for(s, &r.before, r.sequence)?,
        _ => return Err(bad(CMD, "Choose the before, after or proposal side.")),
    };
    Ok(json!({"protocol":1,"editable":false,"receipt":r.descriptor(),"document":doc}))
}
fn proposal_for(s: &Session, source: &Frozen, sequence: ItemId) -> Result<Value> {
    let Some((project, alias)) = address(&source.project, sequence) else { return Ok(Value::Null) };
    let value: Value = serde_json::from_str(
        source.project.item(sequence).and_then(|i| i.metadata.get(META)).ok_or_else(|| bad(CMD, "The sequence identity is unavailable."))?,
    )
    .map_err(|e| bad(CMD, e.to_string()))?;
    let Some(version) = value["root"]["version"].as_u64() else { return Ok(Value::Null) };
    let key = SequenceHistory::key(&project, &alias).map_err(|e| bad(CMD, e))?;
    let Some(row) = source.history.versions.get(&key).and_then(|v| v.get(&version)) else { return Ok(Value::Null) };
    Frozen { project: row.snapshot.clone(), history: source.history.clone(), state: source.state.clone(), revision: source.revision }.document(s)
}
pub(crate) fn proposal(s: &mut Session, p: &Value) -> Result<Value> {
    let sequence = p["sequence"]
        .as_str()
        .and_then(|n| n.parse::<u64>().ok())
        .map(ItemId)
        .or(s.state.active_sequence)
        .ok_or_else(|| bad(CMD, "Read an existing sequence first."))?;
    Ok(json!({"protocol":1,"editable":false,"document":proposal_for(s,&Frozen::capture(s),sequence)?}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_project::{ClipIdentity, TrackKind};
    use filmcraft_time::{FrameRate, Tick, TimeRange};
    fn fixture(rate: FrameRate) -> Option<(Session, tempfile::TempDir, ItemId, ClipId)> {
        let mut s = Session::default();
        s.prefs.media_analysis.auto_transcribe = false;
        let (mut p, _) = crate::demo::demo_project(&s.media);
        let source = p.items.values().find(|i| i.name == "Bars and Tone").unwrap().id;
        let seq = p.new_sequence("Own native finish fixture", filmcraft_project::SequenceSettings { frame_rate: rate, ..Default::default() }, 1, 1, None);
        p.sequence_mut(seq).unwrap().program_extent = Some(ProgramExtentPolicy::Poema);
        let nominal = rate.as_f64().round() as i64;
        let mut ids = vec![];
        for i in 0..4 {
            let mut c = p
                .make_track_item(
                    source,
                    TrackKind::Video,
                    rate.tick_of(i * 2 * nominal),
                    TimeRange::new(rate.tick_of(2 * nominal), rate.tick_of(2 * nominal)),
                    rate,
                )
                .unwrap();
            c.effects.clear();
            c.link = None;
            c.identity = Some(Box::new(ClipIdentity {
                id: format!("finish_{}", c.id.0),
                parent: None,
                protection: None,
                annotations: BTreeMap::new(),
                handoff_offset: Tick::ZERO,
                handoff_spans: Vec::new(),
            }));
            ids.push(c.id);
            p.sequence_mut(seq).unwrap().video_tracks[0].items.push(c);
        }
        p.item_mut(seq).unwrap().metadata.insert(META.into(),json!({"schema":1,"project_id":"p_finish","sequence_id":"q_finish","root":{"version":1},"settings":{"width":1920,"height":1080,"fps":rate.as_f64()},"fields":["version"],"tracks":{},"assets":{},"links":{}}).to_string());
        s.project = Arc::new(p);
        s.state.active_sequence = Some(seq);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("own-native-finish.fcproj");
        let result = s.execute("file.saveAs", json!({"path":file}));
        if !cfg!(unix) {
            assert!(result.unwrap_err().to_string().contains("managed file leases are not proved on this platform"));
            assert!(!file.exists());
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
            return None;
        }
        result.unwrap();
        Some((s, dir, seq, ids[1]))
    }
    #[test]
    fn exact_read_only_gesture_states_preserve_live_graph_history_owner_and_ticket() {
        for rate in [FrameRate::FPS_24, FrameRate::new(24000, 1001), FrameRate::new(60000, 1001)] {
            let Some((mut s, _dir, seq, clip)) = fixture(rate) else { continue };
            let before = s.project.clone();
            let depth = s.history.undo.len();
            let (cursor, events, _subscription) = s.command_journal.subscribe().unwrap();
            s.execute("timeline.trim", json!({"clip":clip.0,"edge":"out","deltaFrames":-1})).unwrap();
            let after = s.project.clone();
            let event = events.try_recv().unwrap();
            let descriptor = &event["finishGesture"];
            assert_eq!(descriptor["verb"], "trim_tail");
            assert_eq!(descriptor["beforeClips"], json!([clip.0.to_string()]));
            assert_eq!(descriptor["afterClips"], json!([clip.0.to_string()]));
            assert!(event["ordinal"].as_u64().unwrap() > cursor);
            let receipt = s.command_journal.finish_receipt(event["ordinal"].as_u64().unwrap()).unwrap();
            assert_eq!(receipt.before.project, before);
            assert_eq!(receipt.after.project, after);
            assert_eq!(receipt.before_hash, fingerprint(&before).unwrap());
            assert_eq!(receipt.after_hash, fingerprint(&after).unwrap());
            assert_eq!(s.history.undo.len(), depth + 1);
            let ticket = s.execute("agent.snapshot", json!({})).unwrap();
            let revision = s.revision;
            let owner = s.agent_bridge.owner.clone();
            for side in ["before", "after"] {
                let packet = s.execute("poema.finishGesture", json!({"ordinal":descriptor["ordinal"],"side":side})).unwrap();
                assert_eq!(packet["editable"], false);
                assert_eq!(packet["document"]["activeSequence"], seq.0.to_string());
                assert!(s.execute("agent.preview",json!({"token":packet["document"]["token"],"operations":[{"command":"timeline.trim","params":{"clip":clip.0,"edge":"out","deltaFrames":-1}}]})).is_err(),"A frozen read ticket grants no live edit authority.");
            }
            assert_eq!(s.project, after);
            assert_eq!(s.revision, revision);
            assert_eq!(s.history.undo.len(), depth + 1);
            assert_eq!(s.agent_bridge.owner, owner);
            assert!(events.try_recv().is_err());
            let preview = s
                .execute(
                    "agent.preview",
                    json!({"token":ticket["token"],"operations":[{"command":"timeline.trim","params":{"clip":clip.0,"edge":"out","deltaFrames":-1}}]}),
                )
                .unwrap();
            s.execute("agent.discardPreview", json!({"preview":preview["preview"]})).unwrap();
            assert_eq!(s.project, after);
            let list = s.execute("poema.finishJournal", json!({"after":cursor.to_string()})).unwrap();
            assert_eq!(list["receipts"].as_array().unwrap().len(), 1);
            s.execute("edit.undo", json!({})).unwrap();
            let undo = events.try_recv().unwrap();
            assert_eq!(undo["finishGesture"]["kind"], "undo");
            assert_eq!(undo["finishGesture"]["beforeHash"], descriptor["afterHash"]);
            assert_eq!(undo["finishGesture"]["afterHash"], descriptor["beforeHash"]);
            assert_eq!(s.project, before);
            s.execute("edit.redo", json!({})).unwrap();
            let redo = events.try_recv().unwrap();
            assert_eq!(redo["finishGesture"]["kind"], "redo");
            assert_eq!(redo["finishGesture"]["beforeHash"], descriptor["beforeHash"]);
            assert_eq!(redo["finishGesture"]["afterHash"], descriptor["afterHash"]);
            assert_eq!(s.project, after);
        }
    }
    #[test]
    fn guarded_agent_edits_never_publish_human_facts_and_failures_publish_nothing() {
        let Some((mut s, _dir, _seq, clip)) = fixture(FrameRate::FPS_24) else { return };
        let (_, events, _subscription) = s.command_journal.subscribe().unwrap();
        let before = s.project.clone();
        assert!(s.execute("timeline.trim", json!({"clip":u64::MAX,"edge":"out","deltaFrames":-1})).is_err());
        assert_eq!(s.project, before);
        assert!(events.try_recv().is_err());
        let ticket = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute(
            "agent.apply",
            json!({"token":ticket["token"],"operations":[{"command":"timeline.trim","params":{"clip":clip.0,"edge":"out","deltaFrames":-1}}]}),
        )
        .unwrap();
        let event = events.try_recv().unwrap();
        assert!(event.get("finishGesture").is_none());
        assert_eq!(event["finishPublication"]["kind"], "publication");
        assert!(event.get("finishCaptureError").is_none());
        let proof = s.execute("poema.finishGesture", json!({"ordinal":event["finishPublication"]["ordinal"],"side":"before"})).unwrap();
        assert_eq!(proof["editable"], false);
        assert_eq!(proof["receipt"]["kind"], "publication");
        assert!(events.try_recv().is_err());
        let facts = s.execute("poema.finishJournal", json!({"after":"0"})).unwrap();
        assert!(facts["receipts"].as_array().unwrap().is_empty());
        assert_eq!(facts["publications"].as_array().unwrap().len(), 1);
    }
    #[test]
    fn human_preview_intent_is_frozen_before_commit_and_unlabelled_previews_stay_agent_edits() {
        let Some((mut s, _dir, _seq, clip)) = fixture(FrameRate::FPS_24) else { return };
        let (_, events, _subscription) = s.command_journal.subscribe().unwrap();
        let ticket = s.execute("agent.snapshot", json!({})).unwrap();
        let p = s.execute("agent.preview",json!({"token":ticket["token"],"humanGesture":{"verb":"trim_tail","direct":[clip.0]},"operations":[{"command":"timeline.trim","params":{"clip":clip.0,"edge":"out","deltaFrames":-1}}]})).unwrap();
        assert!(events.try_recv().is_err());
        let before = s.project.clone();
        assert!(
            s.execute("agent.commitPreview", json!({"token":ticket["token"],"preview":p["preview"],"humanGesture":{"verb":"remove","direct":[]}})).is_err()
        );
        assert_eq!(s.project, before);
        assert!(events.try_recv().is_err());
        let committed = s.execute("agent.commitPreview", json!({"token":ticket["token"],"preview":p["preview"]})).unwrap();
        let row = events.try_recv().unwrap();
        assert_eq!(row["finishGesture"]["command"], "agent.commitPreview");
        assert_eq!(row["finishGesture"]["verb"], "trim_tail");
        assert_eq!(row["finishGesture"]["beforeClips"], json!([clip.0.to_string()]));
        let ticket = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.undo", json!({"token":ticket["token"],"commit":committed["commit"]})).unwrap();
        assert_eq!(events.try_recv().unwrap()["finishGesture"]["kind"], "undo");
        let ticket = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.redo", json!({"token":ticket["token"],"commit":committed["commit"]})).unwrap();
        assert_eq!(events.try_recv().unwrap()["finishGesture"]["kind"], "redo");
        let ticket = s.execute("agent.snapshot", json!({})).unwrap();
        let p = s
            .execute(
                "agent.preview",
                json!({"token":ticket["token"],"operations":[{"command":"timeline.trim","params":{"clip":clip.0,"edge":"out","deltaFrames":-1}}]}),
            )
            .unwrap();
        s.execute("agent.commitPreview", json!({"token":ticket["token"],"preview":p["preview"]})).unwrap();
        assert!(events.try_recv().unwrap().get("finishGesture").is_none());
    }
    #[test]
    fn a_copy_records_only_the_added_instance_and_an_ordinary_sequence_records_nothing() {
        let Some((mut s, _dir, seq, clip)) = fixture(FrameRate::FPS_24) else { return };
        let (_, events, _subscription) = s.command_journal.subscribe().unwrap();
        let old_ids: BTreeSet<_> = s.active_sequence().unwrap().all_tracks().flat_map(|t| t.items.iter().map(|c| c.id)).collect();
        s.execute("timeline.move", json!({"moves":[{"clip":clip.0,"track":"V1","time":FrameRate::FPS_24.tick_of(192).0}],"copy":true,"linked":false})).unwrap();
        let event = events.try_recv().unwrap();
        assert_eq!(event["finishGesture"]["verb"], "insert");
        assert_eq!(event["finishGesture"]["beforeClips"], json!([]));
        let new_ids: Vec<_> =
            s.active_sequence().unwrap().all_tracks().flat_map(|t| t.items.iter()).filter(|c| !old_ids.contains(&c.id)).map(|c| c.id.0.to_string()).collect();
        assert_eq!(new_ids.len(), 1);
        assert_eq!(event["finishGesture"]["afterClips"], json!(new_ids));
        Arc::make_mut(&mut s.project).sequence_mut(seq).unwrap().program_extent = None;
        s.execute("timeline.trim", json!({"clip":clip.0,"edge":"out","deltaFrames":-1})).unwrap();
        assert!(events.try_recv().unwrap().get("finishGesture").is_none());
    }
    #[test]
    fn an_insert_move_retains_every_source_fragment_in_its_exact_gesture_facts() {
        let Some((mut s, _dir, seq, _)) = fixture(FrameRate::FPS_24) else { return };
        let rate = FrameRate::FPS_24;
        let source = s.active_sequence().unwrap().video_tracks[0].items[0].item;
        let mut bed = Arc::make_mut(&mut s.project)
            .make_track_item(source, TrackKind::Audio, filmcraft_time::Tick::ZERO, TimeRange::new(filmcraft_time::Tick::ZERO, rate.tick_of(192)), rate)
            .unwrap();
        bed.effects.clear();
        bed.link = None;
        bed.identity = Some(Box::new(ClipIdentity {
            id: "finish_bed".into(),
            parent: None,
            protection: None,
            annotations: BTreeMap::new(),
            handoff_offset: filmcraft_time::Tick::ZERO,
            handoff_spans: Vec::new(),
        }));
        let bed_id = bed.id;
        Arc::make_mut(&mut s.project).sequence_mut(seq).unwrap().audio_tracks[0].items.push(bed);
        let clip = s.active_sequence().unwrap().video_tracks[0].items[3].id;
        let (_, events, _subscription) = s.command_journal.subscribe().unwrap();
        s.execute("timeline.move", json!({"moves":[{"clip":clip.0,"track":"V1","time":rate.tick_of(48).0}],"insert":true,"linked":false})).unwrap();
        let event = events.try_recv().unwrap();
        let descriptor = &event["finishGesture"];
        let mut expected_before = vec![clip.0.to_string(), bed_id.0.to_string()];
        expected_before.sort_by_key(|s| s.parse::<u64>().unwrap());
        assert_eq!(descriptor["beforeClips"], json!(expected_before));
        let mut expected_after: Vec<_> = s.active_sequence().unwrap().audio_tracks[0].items.iter().map(|c| c.id.0.to_string()).collect();
        assert!(expected_after.len() > 1);
        expected_after.push(clip.0.to_string());
        expected_after.sort_by_key(|s| s.parse::<u64>().unwrap());
        assert_eq!(descriptor["afterClips"], json!(expected_after));
    }
}
