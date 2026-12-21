//! Four-door subset of native v185's guarded read/stage/check/commit boundary.
//! Bounded in-memory lifecycle; no file recovery, UI or provider code. All writes use native undo.
use crate::commands::{CommandSpec, always, bad};
use crate::{Result, Session};
use filmcraft_project::{ClipId, ClipIdentity, ItemKind};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque, hash_map::RandomState};
use std::hash::BuildHasher;
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicU64, Ordering},
    mpsc::{Receiver, SyncSender, sync_channel},
};

static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);
/// Session counters restart in a new process. Two independently seeded standard
/// hashers namespace them across restarts, including otherwise identical projects.
/// These tickets are optimistic concurrency identities, never authentication.
fn session_namespace(serial: u64) -> String {
    let a = RandomState::new().hash_one(("filmcraft-session-a", serial));
    let b = RandomState::new().hash_one(("filmcraft-session-b", serial));
    format!("{a:016x}{b:016x}")
}
pub(crate) fn fresh_owner() -> String {
    session_namespace(NEXT_SESSION.fetch_add(1, Ordering::Relaxed))
}
const MAX_READ_TICKETS: usize = 128;
#[derive(Default)]
struct JournalState {
    ordinal: u64,
    next_subscriber: u64,
    subscribers: Vec<(u64, SyncSender<Value>)>,
    finish: VecDeque<crate::poema_finish_records::Receipt>,
    finish_floor: u64,
}
/// Bounded push fanout, fed only after a successful outer command commits.
#[derive(Clone, Default)]
pub struct CommandJournal(Arc<Mutex<JournalState>>);
/// Either the socket reader or writer ending cancels the subscription.
#[derive(Clone)]
pub struct JournalCancellation {
    state: Weak<Mutex<JournalState>>,
    id: u64,
}
impl Drop for JournalCancellation {
    fn drop(&mut self) {
        if let Some(state) = self.state.upgrade() {
            let mut state = state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            state.subscribers.retain(|(id, _)| *id != self.id);
        }
    }
}
impl CommandJournal {
    pub fn subscribe(&self) -> Result<(u64, Receiver<Value>, JournalCancellation)> {
        let (tx, rx) = sync_channel(256);
        let mut state = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        state.next_subscriber = state.next_subscriber.checked_add(1).ok_or_else(|| bad("engine.journal.subscribe", "subscription counter exhausted"))?;
        let id = state.next_subscriber;
        state.subscribers.push((id, tx));
        Ok((state.ordinal, rx, JournalCancellation { state: Arc::downgrade(&self.0), id }))
    }

    pub(crate) fn cursor(&self) -> u64 {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).ordinal
    }
    pub(crate) fn finish_list(&self, after: u64, project: &str) -> Result<Value> {
        let state = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if after < state.finish_floor {
            return Err(bad("poema.finishJournal", "Earlier native gesture facts expired. Capture cannot reconstruct them exactly."));
        }
        Ok(
            json!({"protocol":1,"cursor":state.ordinal.to_string(),"floor":state.finish_floor.to_string(),"receipts":state.finish.iter().filter(|r|r.ordinal>after&&r.project_id==project&&r.kind!="publication").map(|r|r.descriptor()).collect::<Vec<_>>(),"publications":state.finish.iter().filter(|r|r.ordinal>after&&r.project_id==project&&r.kind=="publication").map(|r|r.descriptor()).collect::<Vec<_>>()}),
        )
    }
    pub(crate) fn finish_receipt(&self, ordinal: u64) -> Result<crate::poema_finish_records::Receipt> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .finish
            .iter()
            .find(|r| r.ordinal == ordinal)
            .cloned()
            .ok_or_else(|| bad("poema.finishGesture", "That native gesture is no longer retained."))
    }
    pub(crate) fn publish(
        &self,
        command: &str,
        revision: u64,
        sequence: Option<u64>,
        receipt: Option<crate::poema_finish_records::Receipt>,
        capture_error: Option<String>,
    ) {
        let mut state = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(next) = state.ordinal.checked_add(1) else {
            state.subscribers.clear();
            return;
        };
        state.ordinal = next;
        let mut event = json!({"event":"command","ordinal":next,"command":command,"revision":revision,"sequence":sequence});
        if let Some(mut receipt) = receipt {
            receipt.ordinal = next;
            receipt.id = format!("{}:{next}", receipt.id);
            let field = if receipt.kind == "publication" { "finishPublication" } else { "finishGesture" };
            event[field] = receipt.descriptor();
            state.finish.push_back(receipt);
            if state.finish.len() > 256
                && let Some(dropped) = state.finish.pop_front()
            {
                state.finish_floor = dropped.ordinal;
            }
        }
        if let Some(error) = capture_error {
            event["finishCaptureError"] = json!(error);
        }
        // A slow subscriber loses the connection, never silently loses individual events.
        state.subscribers.retain(|(_, tx)| tx.try_send(event.clone()).is_ok());
    }
}

pub(crate) struct BridgeState {
    pub(crate) staging: bool,
    pub(crate) component_audio_anchors: BTreeMap<ClipId, filmcraft_time::Tick>,
    pub(crate) owner: String,
    pub(crate) previews: crate::agent_preview::PreviewState,
    serial: u64,
    tickets: BTreeMap<Option<filmcraft_project::ItemId>, String>,
    read_revision: u64,
    read_project: Weak<filmcraft_project::Project>,
    owned: Option<(String, u64, usize, bool, Weak<filmcraft_project::Project>)>,
}
impl Default for BridgeState {
    fn default() -> Self {
        Self {
            staging: false,
            component_audio_anchors: BTreeMap::new(),
            owner: fresh_owner(),
            previews: Default::default(),
            serial: 0,
            tickets: BTreeMap::new(),
            read_revision: 0,
            read_project: Weak::new(),
            owned: None,
        }
    }
}
pub(crate) fn invalidate_plans(s: &mut Session) {
    s.agent_bridge.tickets.clear();
    s.agent_bridge.previews.discard_pending();
    s.agent_bridge.owned = None;
}
pub(crate) fn read_token(s: &mut Session, sequence: Option<filmcraft_project::ItemId>) -> Result<String> {
    let b = &mut s.agent_bridge;
    let same_project = b.read_project.upgrade().is_some_and(|p| Arc::ptr_eq(&p, &s.project));
    if b.read_revision != s.revision || !same_project {
        b.tickets.clear();
        b.read_revision = s.revision;
        b.read_project = Arc::downgrade(&s.project);
    }
    // A read of an unchanged basis must not invalidate another reader's plan.
    if let Some(token) = b.tickets.get(&sequence) {
        return Ok(token.clone());
    }
    // Refuse excess readers, rather than silently evicting a pending ticket.
    if b.tickets.len() >= MAX_READ_TICKETS {
        return Err(bad("agent.snapshot", "too many sequence read tickets for this revision"));
    }
    b.serial = b.serial.checked_add(1).ok_or_else(|| bad("agent.snapshot", "read counter exhausted"))?;
    // An optimistic concurrency ticket, not an authentication credential.
    let token = format!("{}-{:016x}-{:016x}", b.owner, s.revision, b.serial);
    b.tickets.insert(sequence, token.clone());
    Ok(token)
}
pub(crate) fn guard(s: &Session, p: &Value, command: &str) -> Result<()> {
    if p["token"].as_str().is_none()
        || p["token"].as_str() != s.agent_bridge.tickets.get(&s.state.active_sequence).map(String::as_str)
        || s.revision != s.agent_bridge.read_revision
        || !s.agent_bridge.read_project.upgrade().is_some_and(|p| Arc::ptr_eq(&p, &s.project))
    {
        return Err(bad(command, "stale or foreign native read ticket; read again, do not replay the edit"));
    }
    Ok(())
}
fn snapshot(s: &mut Session, params: &Value) -> Result<Value> {
    let sequence_id = params["sequence"].as_u64().map(filmcraft_project::ItemId).or(s.state.active_sequence);
    let token = read_token(s, sequence_id)?;
    let sequence = sequence_id.and_then(|id| s.project.sequence(id)).map(|q| {
        let track = |t: &filmcraft_project::Track| {
            let items: Vec<_> = t.items.iter().map(|c| {
                let path = s.project.resolve_media(c.item).and_then(|(_,m,_)| match &m.media { filmcraft_project::MediaRef::File { path, .. } => Some(path.clone()), _ => None });
                let mut identity = serde_json::to_value(&c.identity).unwrap_or(Value::Null);
                if let Some(spans) = identity.get_mut("handoffSpans").and_then(Value::as_array_mut) {
                    for span in spans {
                        for k in ["sourceIn", "sourceOut"] { if let Some(v) = span[k].as_i64() { span[k] = json!(v.to_string()); } }
                    }
                }
                json!({"clip":c.id.0,"item":c.item.0,"name":c.name,"start":c.start.0.to_string(),"duration":c.duration.0.to_string(),"sourceIn":c.source_in.0.to_string(),"sourceOut":c.source_out().0.to_string(),"speed":c.speed,"reverse":c.reverse,"enabled":c.enabled,"path":path,"identity":identity,"link":c.link,"gainDb":c.gain_db})
            }).collect();
            json!({"id":t.id.0,"name":t.name,"enabled":!t.muted,"items":items})
        };
        json!({"id":sequence_id.map(|id|id.0),"name":sequence_id.and_then(|id|s.project.item(id)).map(|i|i.name.as_str()),"frameRate":{"num":q.settings.frame_rate.num,"den":q.settings.frame_rate.den},"width":q.settings.width,"height":q.settings.height,"video":q.video_tracks.iter().map(track).collect::<Vec<_>>(),"audio":q.audio_tracks.iter().map(track).collect::<Vec<_>>(),"markers":q.markers})
    });
    Ok(
        json!({"protocol":1,"token":token,"revision":s.revision,"project":s.project.name,"sequence":sequence,"undoDepth":s.history.undo.len(),"bins":s.project.root,"catalog":s.project.items.iter().map(|(id,item)|json!({"id":id.0,"name":item.name,"kind":if matches!(item.kind,ItemKind::Sequence(_)){"sequence"}else{"media"}})).collect::<Vec<_>>()}),
    )
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Operation {
    command: String,
    #[serde(default)]
    params: Value,
}
fn allowed(id: &str) -> bool {
    matches!(
        id,
        "timeline.trim"
            | "timeline.move"
            | "timeline.razor"
            | "timeline.place"
            | "sequence.addTracks"
            | "sequence.deleteTrack"
            | "edit.clear"
            | "poema.setCarrier"
            | "poema.setSequenceMetadata"
            | "poema.createSequence"
            | "poema.setSequenceRecord"
            | "poema.fileSequence"
            | "poema.setWalkState"
            | "poema.clearHeld"
            | "poema.recordInterchangeImport"
            | "poema.setAudioSyncState"
            | "poema.deleteSequence"
            | "poema.setImportedSourceRange"
            | "poema.configureClip"
            | "poema.retimePicture"
            | "poema.replacePicture"
            | "poema.linkComponents"
            | "poema.isolateScratch"
            | "poema.exciseRange"
            | "poema.importChapterMarkers"
            | "poema.publishChapterMarkers"
            | "poema.importCaptions"
            | "poema.replaceCaptions"
            | "poema.editChapterMarker"
            | "poema.insertAudioTake"
            | "poema.calibrateAudioTake"
            | "poema.insertComponents"
            | "poema.trimComponents"
            | "poema.trimProgramme"
            | "poema.removePicture"
            | "poema.moveProgramme"
            | "poema.setSyncOffset"
            | "poema.bindCameraProgram"
            | "poema.materializeCameraProgram"
            | "poema.offsetCameraProgram"
            | "poema.reframePicture"
            | "poema.initializePictureLayout"
            | "poema.setPictureFrame"
            | "poema.setFilmFormat"
            | "poema.beatOverlays"
            | "poema.audioCrossfade"
            | "poema.programDip"
            | "poema.programFade"
            | "poema.unlinkComponents"
            | "poema.patchClip"
            | "poema.setChannelSum"
            | "poema.setAudioFades"
            | "poema.setAudioLaw"
            | "poema.setExtentPolicy"
            | "poema.setScalarCurve"
            | "poema.setTrackCurve"
            | "timeline.setTrack"
            | "clip.link"
            | "clip.fitToFrame"
            | "clip.fillFrame"
            | "clip.audioChannels"
            | "markers.add"
    )
}
// The first guarded move profile is an explicit bounded overwrite move on
// existing tracks. Copy/new-track/insert and implicit link expansion retain
// their ordinary human command but need a separate batch audit/proof.
fn audited_move(p: &Value) -> bool {
    let Some(fields) = p.as_object() else { return false };
    if fields.keys().any(|k| !matches!(k.as_str(), "moves" | "linked" | "insert" | "copy"))
        || ["linked", "insert", "copy"].iter().any(|k| p.get(k).and_then(Value::as_bool) != Some(false))
    {
        return false;
    }
    let Some(moves) = p.get("moves").and_then(Value::as_array) else { return false };
    if moves.is_empty() || moves.len() > 4096 {
        return false;
    }
    let mut seen = BTreeSet::new();
    moves.iter().all(|m| {
        let Some(fields) = m.as_object() else { return false };
        let Some(clip) = m.get("clip").and_then(Value::as_u64) else { return false };
        fields.len() == 3
            && m.get("track").and_then(Value::as_u64).is_some()
            && m.get("time").and_then(Value::as_i64).is_some_and(|t| (0..=filmcraft_time::Tick::MAX.0).contains(&t))
            && seen.insert(clip)
    })
}
fn audited_audio_track(p: &Value) -> bool {
    let Some(fields) = p.as_object() else { return false };
    fields.len() == 5
        && p.get("video").and_then(Value::as_u64) == Some(0)
        && p.get("audio").and_then(Value::as_u64) == Some(1)
        && p.get("submix").and_then(Value::as_u64) == Some(0)
        && p.get("audioAfter").and_then(Value::as_str) == Some("last")
        && p.get("audioType").and_then(Value::as_str) == Some("stereo")
}
fn audited_video_track(p: &Value) -> bool {
    let Some(fields) = p.as_object() else { return false };
    fields.len() == 4
        && p.get("video").and_then(Value::as_u64) == Some(1)
        && p.get("audio").and_then(Value::as_u64) == Some(0)
        && p.get("submix").and_then(Value::as_u64) == Some(0)
        && p.get("videoAfter").and_then(Value::as_str) == Some("last")
}
fn apply(s: &mut Session, p: &Value) -> Result<Value> {
    guard(s, p, "agent.apply")?;
    let (staged, results, label) = stage(s, p)?;
    commit_prepared(s, p, &label, staged.project, staged.state, results)
}
pub(crate) fn stage(s: &Session, p: &Value) -> Result<(Session, Vec<Value>, String)> {
    stage_inner(s, p, None, 256)
}
pub(crate) fn stage_sequence(s: &Session, p: &Value, sequence: filmcraft_project::ItemId) -> Result<(Session, Vec<Value>, String)> {
    if s.project.sequence(sequence).is_none() {
        return Err(bad("agent.previewSequence", "scope must be an existing sequence in this project"));
    }
    stage_inner(s, p, Some(sequence), 256)
}
/// One scope of a prepared publication (`agent.previewProject`): the same audited
/// operations as `agent.apply`, bounded by the publication's own operation bound
/// instead of the 256 of a single batch.
pub(crate) fn stage_publication_scope(s: &Session, p: &Value, sequence: filmcraft_project::ItemId, max: usize) -> Result<(Session, Vec<Value>, String)> {
    if s.project.sequence(sequence).is_none() {
        return Err(bad("agent.previewProject", "scope must be an existing sequence in this project"));
    }
    stage_inner(s, p, Some(sequence), max)
}
fn stage_inner(s: &Session, p: &Value, scope: Option<filmcraft_project::ItemId>, max: usize) -> Result<(Session, Vec<Value>, String)> {
    let ops: Vec<Operation> = serde_json::from_value(p["operations"].clone()).map_err(|e| bad("agent.apply", e.to_string()))?;
    if ops.is_empty() || ops.len() > max || ops.iter().any(|o| !allowed(&o.command)) {
        return Err(bad("agent.apply", format!("batch needs 1..{max} audited, in-memory edit operations")));
    }
    if ops.iter().any(|o| o.command == "timeline.move" && !audited_move(&o.params)) {
        return Err(bad("agent.apply", "guarded timeline.move needs 1..4096 unique explicit clip/track/time moves, linked:false, insert:false, copy:false"));
    }
    if ops.iter().any(|o| o.command == "sequence.addTracks" && !audited_audio_track(&o.params) && !audited_video_track(&o.params)) {
        return Err(bad("agent.apply", "guarded sequence.addTracks needs the exact appended stereo-audio or video-lane profile"));
    }
    let label = p["label"].as_str().unwrap_or("Poema edit");
    if label.is_empty() || label.len() > 256 {
        return Err(bad("agent.apply", "invalid label"));
    }
    // Stage in a separate Session. Neither preview publication nor persistence in the
    // live Session can observe intermediate states. This is the v185 batch pattern.
    let mut staged = Session::new(s.services.clone());
    staged.agent_bridge.staging = true;
    staged.project = s.project.clone();
    staged.sequence_history = s.sequence_history.clone();
    staged.state = s.state.clone();
    staged.media = s.media.clone();
    staged.prefs = s.prefs.clone();
    if let Some(sequence) = scope {
        // Only the private clone changes scope. No implicit selection may
        // borrow the live editor's targets in a different sequence.
        staged.state.active_sequence = Some(sequence);
        staged.state.selection.clear();
    }
    // One editor gesture parks sound at the address at which the gesture
    // began, including a roll whose first trim has already rippled a host.
    if let Some(q) = staged.state.active_sequence.and_then(|id| staged.project.sequence(id)) {
        staged.agent_bridge.component_audio_anchors = q.audio_tracks.iter().flat_map(|t| t.items.iter().map(|c| (c.id, c.start))).collect();
    }
    let mut results = Vec::new();
    for op in ops {
        if op.command == "clip.fillFrame" {
            // Cover an explicit new drop only. Never inherit the editor's selection
            // or recenter an existing picture (including a hand-adjusted one).
            let target = op.params["clips"].as_array().filter(|ids| ids.len() == 1).and_then(|ids| ids[0].as_u64());
            let eligible = target.is_some_and(|id| {
                id >= s.project.next_id && staged.active_sequence().is_some_and(|q| q.video_tracks.iter().any(|t| !t.locked && t.item(ClipId(id)).is_some()))
            });
            if !eligible || op.params.as_object().is_none_or(|fields| fields.len() != 1) {
                return Err(bad("agent.apply", "guarded clip.fillFrame needs one explicitly addressed picture added on an unlocked track in this batch"));
            }
        }
        results.push(staged.execute(&op.command, op.params)?);
    }
    for item in staged.project.items.values() {
        if let ItemKind::Sequence(q) = &item.kind {
            q.check().map_err(crate::EngineError::Other)?;
        }
    }
    if let Some(sequence) = scope {
        // Some ordinary commands can also modify shared media/catalog state.
        // A scoped preview may only change its sequence item and allocate ids;
        // compare the rest of the entire project before retaining a preview.
        if staged.project.sequence(sequence).is_none() || staged.project.next_id < s.project.next_id {
            return Err(bad("agent.previewSequence", "scope or native id allocator changed unexpectedly"));
        }
        let mut outside = (*staged.project).clone();
        let original = s.project.items.get(&sequence).cloned().ok_or_else(|| bad("agent.previewSequence", "original sequence is unavailable"))?;
        outside.items.insert(sequence, original);
        outside.next_id = s.project.next_id;
        if crate::native_document::bounded_json(&outside)? != crate::native_document::bounded_json(&s.project)? {
            return Err(bad(
                "agent.previewSequence",
                "scoped commands changed project state outside the requested sequence; prepare a separately proved project transaction",
            ));
        }
        // A scoped workflow never changes the live editor's active tab,
        // playheads, selections, clipboard or other interactive state.
        staged.state = s.state.clone();
    }
    Ok((staged, results, label.to_owned()))
}
pub(crate) fn commit_prepared(
    s: &mut Session,
    p: &Value,
    label: &str,
    project: Arc<filmcraft_project::Project>,
    state: crate::EditorState,
    results: Vec<Value>,
) -> Result<Value> {
    let history = crate::poema_versions::captured(s, &project)?;
    let result = commit_archived(s, p, label, project, state, results)?;
    s.sequence_history = history;
    Ok(result)
}
pub(crate) fn commit_archived(
    s: &mut Session,
    p: &Value,
    label: &str,
    project: Arc<filmcraft_project::Project>,
    state: crate::EditorState,
    results: Vec<Value>,
) -> Result<Value> {
    s.edit_snapshot(label, |p, st| {
        *p = (*project).clone();
        *st = state;
        Ok(())
    })?;
    let commit = format!("{}-{}", p["token"].as_str().unwrap_or_default(), s.revision);
    s.agent_bridge.owned = Some((commit.clone(), s.revision, s.history.undo.len(), false, Arc::downgrade(&s.project)));
    Ok(json!({"commit":commit,"revision":s.revision,"results":results}))
}
fn history(s: &mut Session, p: &Value, redo: bool) -> Result<Value> {
    let command = if redo { "agent.redo" } else { "agent.undo" };
    guard(s, p, command)?;
    let Some((commit, rev, depth, undone, project)) = s.agent_bridge.owned.clone() else { return Err(bad(command, "no agent-owned history")) };
    if p["commit"].as_str() != Some(&commit)
        || rev != s.revision
        || undone != redo
        || s.history.undo.len() != depth
        || !project.upgrade().is_some_and(|p| Arc::ptr_eq(&p, &s.project))
    {
        return Err(bad(command, "human edit/undo or another document change intervened; refusing another owner's history"));
    }
    let label = if redo { s.redo() } else { s.undo() }.ok_or_else(|| bad(command, "owned history is unavailable"))?;
    s.agent_bridge.owned = Some((commit.clone(), s.revision, s.history.undo.len(), !redo, Arc::downgrade(&s.project)));
    Ok(json!({"commit":commit,"revision":s.revision,"label":label}))
}
/// Audition changes invalidate read tickets but keep ownership of an unchanged
/// edit-history entry. Never resurrect a claim already invalidated by a human edit.
pub(crate) fn retain_owned_after_monitor(s: &mut Session, before: &Arc<filmcraft_project::Project>, revision: u64) {
    if let Some((commit, rev, depth, undone, project)) = s.agent_bridge.owned.clone()
        && rev == revision
        && depth == s.history.undo.len()
        && project.upgrade().is_some_and(|p| Arc::ptr_eq(&p, before))
    {
        s.agent_bridge.owned = Some((commit, s.revision, depth, undone, Arc::downgrade(&s.project)));
    }
}
fn monitor(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "agent.monitor";
    guard(s, p, CMD)?;
    if !p.as_object().is_some_and(|m| m.keys().all(|k| matches!(k.as_str(), "token" | "updates"))) {
        return Err(bad(CMD, "need only token and explicit updates"));
    }
    crate::poema_monitor::set(s, &json!({"updates":p.get("updates")}))
}
fn configure(s: &mut Session, p: &Value) -> Result<Value> {
    let clip = p["clip"].as_u64().map(ClipId).ok_or_else(|| bad("poema.configureClip", "need clip"))?;
    let speed = p["speed"].as_f64().unwrap_or(1.0);
    if !speed.is_finite() || speed <= 0.0 || speed > 100.0 {
        return Err(bad("poema.configureClip", "speed must be finite and in(0,100]"));
    }
    let enabled = p["enabled"].as_bool().unwrap_or(true);
    let name = p["name"].as_str().map(str::to_owned);
    if name.as_ref().is_some_and(|s| s.len() > 1024) {
        return Err(bad("poema.configureClip", "clip name too long"));
    }
    let track_enabled = p["trackEnabled"].as_bool().unwrap_or(true);
    s.edit_sequence("Configure delivered clip", |q, _, _| {
        let track_id = q.find_item(clip).map(|(t, _)| t).ok_or_else(|| bad("poema.configureClip", "unknown clip"))?;
        let track = q.track_mut(track_id).ok_or_else(|| bad("poema.configureClip", "unknown track"))?;
        track.muted = !track_enabled;
        let c = track.items.iter_mut().find(|c| c.id == clip).ok_or_else(|| bad("poema.configureClip", "unknown clip"))?;
        c.speed = speed;
        c.enabled = enabled;
        if let Some(name) = name {
            c.name = name;
        }
        Ok(())
    })?;
    Ok(Value::Null)
}
fn carrier(s: &mut Session, p: &Value) -> Result<Value> {
    let clip = p["clip"].as_u64().map(ClipId).ok_or_else(|| bad("poema.setCarrier", "need clip"))?;
    let mut value = p["identity"].clone();
    if let Some(spans) = value.get_mut("handoffSpans").and_then(Value::as_array_mut) {
        for span in spans {
            for key in ["sourceIn", "sourceOut"] {
                if let Some(text) = span[key].as_str() {
                    let tick = text.parse::<i64>().map_err(|_| bad("poema.setCarrier", "invalid source tick"))?;
                    span[key] = json!(tick);
                }
            }
        }
    }
    let mut identity: ClipIdentity = serde_json::from_value(value).map_err(|e| bad("poema.setCarrier", e.to_string()))?;
    identity.validate().map_err(|e| bad("poema.setCarrier", e))?;
    s.edit_sequence("Stamp Poema provenance", |q, _, _| {
        let managed = q.program_extent == Some(filmcraft_project::ProgramExtentPolicy::Poema);
        let track = q.find_item(clip).map(|(track, _)| track).ok_or_else(|| bad("poema.setCarrier", "unknown clip"))?;
        let item = q.track_mut(track).and_then(|t| t.items.iter_mut().find(|c| c.id == clip)).ok_or_else(|| bad("poema.setCarrier", "unknown clip"))?;
        // Human Poema gestures also stamp carriers through the guarded batch.
        // Treat that human pin exactly like a desktop gesture, preserving the
        // existing role rather than accidentally shortening the programme.
        if managed
            && identity.protection.as_deref() == Some("human")
            && let Some(previous) = item.identity.as_ref().and_then(|id| id.protection.as_ref()).filter(|value| value.as_str() != "human")
        {
            identity.protection = Some(previous.clone());
            identity.protect_human();
        }
        item.identity = Some(Box::new(identity));
        Ok(())
    })?;
    Ok(Value::Null)
}

// Property edits must not use the delivery configurator: its defaults also
// reset speed, enablement and track mute. This typed patch changes only the
// explicitly addressed native fields and retains normal native Undo.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClipPatch {
    clip: u64,
    #[serde(rename = "gainDb")]
    gain_db: Option<f64>,
    enabled: Option<bool>,
}
fn patch_clip(s: &mut Session, params: &Value) -> Result<Value> {
    const CMD: &str = "poema.patchClip";
    let patch: ClipPatch = serde_json::from_value(params.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    if patch.gain_db.is_none() && patch.enabled.is_none() {
        return Err(bad(CMD, "need an explicit gainDb or enabled property"));
    }
    if patch.gain_db.is_some_and(|v| !v.is_finite() || !(-60.0..=12.0).contains(&v)) {
        return Err(bad(CMD, "gainDb must be finite and in [-60,12]"));
    }
    let id = ClipId(patch.clip);
    s.edit_sequence("Clip playback properties", |q, _, _| {
        let (track_id, _) = q.find_item(id).ok_or_else(|| bad(CMD, "unknown clip"))?;
        let track = q.track_mut(track_id).ok_or_else(|| bad(CMD, "unknown track"))?;
        if track.locked {
            return Err(bad(CMD, "track is locked"));
        }
        let clip = track.items.iter_mut().find(|c| c.id == id).ok_or_else(|| bad(CMD, "unknown clip"))?;
        if let Some(gain) = patch.gain_db {
            clip.gain_db = gain;
        }
        if let Some(enabled) = patch.enabled {
            clip.enabled = enabled;
        }
        Ok(())
    })?;
    Ok(Value::Null)
}
fn spec(id: &'static str, label: &'static str, run: fn(&mut Session, &Value) -> Result<Value>, journal: bool) -> CommandSpec {
    CommandSpec { id, label, menu: &[], shortcut: None, params: "{…}", enabled: always, run, journal, named: crate::commands::NamedKeys::NONE }
}
pub(crate) fn commands() -> Vec<CommandSpec> {
    vec![
        spec("poema.configureClip", "Configure delivered clip", configure, true),
        spec("poema.setSyncOffset", "Set linked sound sync offset", crate::poema_components::sync_offset, true),
        spec("poema.bindCameraProgram", "Bind camera-program components", crate::poema_camera_program::bind, true),
        spec("poema.materializeCameraProgram", "Materialize camera-program sound", crate::poema_camera_program::materialize, true),
        spec("poema.offsetCameraProgram", "Set camera scratch offset", crate::poema_camera_program::offset, true),
        spec("poema.exciseRange", "Excise programme range", crate::poema_ranges::excise, true),
        spec("poema.isolateScratch", "Isolate camera scratch", crate::poema_scratch::isolate, true),
        spec("poema.importChapterMarkers", "Import chapter markers", crate::poema_chapters::import, true),
        spec("poema.publishChapterMarkers", "Publish chapter markers", crate::poema_chapters::publish, true),
        spec("poema.editChapterMarker", "Edit chapter marker", crate::poema_chapters::edit, true),
        spec("poema.insertAudioTake", "Restore recorder take", crate::poema_audio_take::insert, true),
        spec("poema.calibrateAudioTake", "Calibrate recorder take", crate::poema_audio_take::calibrate, true),
        spec("poema.insertComponents", "Insert picture/audio components", crate::poema_components::insert, true),
        spec("poema.trimComponents", "Trim Edit", crate::poema_linked_trim::apply, true),
        spec("poema.trimProgramme", "Trim picture", crate::poema_linked_trim::programme, true),
        spec("poema.removePicture", "Remove picture", crate::poema_remove::remove, true),
        spec("poema.moveProgramme", "Move picture with derived captions", crate::commands::move_programme, true),
        spec("poema.reframePicture", "Reframe picture", crate::poema_framing::reframe, true),
        spec("poema.initializePictureLayout", "Initialize picture layout", crate::poema_framing::initialize, true),
        spec("poema.setPictureFrame", "Set sequence picture frame", crate::poema_framing::frame, true),
        spec("poema.setFilmFormat", "Set film format", crate::poema_film_format::set, true),
        spec("poema.beatOverlays", "Conform beat overlay edges", crate::poema_beat_overlays::apply, true),
        spec("poema.audioCrossfade", "Set audio crossfade", crate::poema_audio_crossfades::set, true),
        spec("poema.programDip", "Set programme dip", crate::poema_program_transitions::dip, true),
        spec("poema.programFade", "Set programme terminal fade", crate::poema_program_transitions::fade, true),
        spec("poema.linkComponents", "Link components", crate::poema_component_links::link, true),
        spec("poema.unlinkComponents", "Unlink components", crate::poema_component_links::unlink, true),
        spec("poema.replacePicture", "Replace picture source", crate::poema_replace::set, true),
        spec("poema.retimePicture", "Retime picture to exact frames", crate::poema_retime::set, true),
        spec("poema.setMonitor", "Set native Poema audition", crate::poema_monitor::set, true),
        spec("agent.previewMonitor", "Preview guarded native audition", crate::poema_monitor::preview, false),
        spec("agent.monitor", "Set guarded native Poema audition", monitor, true),
        spec("poema.setScalarCurve", "Set native scalar keyframes and tangents", crate::poema_scalar_curve::set, true),
        spec("poema.setTrackCurve", "Set additive track gain or pan curve", crate::poema_track_curve::set, true),
        spec("poema.setAudioLaw", "Set explicit stereo and mono-source mixer laws", crate::poema_audio_law::set, true),
        CommandSpec {
            params: r#"{"policy":"poema"|"native"}"#,
            ..spec("poema.setExtentPolicy", "Set native program extent policy", crate::poema_extent::set, true)
        },
        spec("poema.setAudioFades", "Set exact clip audio fades", crate::poema_audio_fades::set, true),
        spec("poema.setChannelSum", "Set exact stereo-centre Channel Mixer", crate::poema_channel_sum::set, true),
        spec("poema.patchClip", "Set explicit clip playback properties", patch_clip, true),
        spec("poema.owner", "Read managed native project owner", crate::project_owner::status, false),
        spec("poema.checkpoint", "Checkpoint the guarded native owner", crate::project_owner::checkpoint, false),
        spec("poema.freezeCheckpoint", "Freeze a guarded checkpoint for ownership publication", crate::project_owner::freeze_checkpoint, false),
        spec("poema.releaseCheckpoint", "Release the original checkpoint freeze", crate::project_owner::release_checkpoint, false),
        spec("agent.snapshot", "Read guarded native sequence", snapshot, false),
        spec("agent.document", "Read lossless native project", crate::native_document::read, false),
        spec("poema.finishJournal", "Read retained native gesture facts", crate::poema_finish_records::list, false),
        spec("poema.finishGesture", "Read frozen native gesture state", crate::poema_finish_records::document, false),
        spec("poema.finishProposal", "Read native proposal basis", crate::poema_finish_records::proposal, false),
        spec("agent.apply", "Apply guarded Poema batch", apply, true),
        spec("agent.preview", "Preview isolated Poema batch", crate::agent_preview::preview, false),
        spec("agent.previewDraft", "Extend private Poema sequence draft", crate::agent_preview::preview_draft, false),
        spec("agent.previewVersionDraft", "Prepare private Poema history restore", crate::agent_preview::preview_version_draft, false),
        CommandSpec {
            params: r#"{"token":str,"sequence":id,"operations":[{"command":str,"params":object}],"label":str?}"#,
            ..spec("agent.previewSequence", "Preview scoped Poema sequence batch", crate::agent_preview::preview_sequence, false)
        },
        CommandSpec {
            params: r#"{"token":str,"scopes":[{"sequence":id,"operations":[{"command":str,"params":object}]}],"followAppends":[{"sequence":id,"entries":[boundedFollowRecord]}]?,"archiveScopes":[id]?,"creations":[{"name":str,"frame":object,"activate":bool?,"metadata":object?,"record":object?}]?,"assemblyAudits":[{"sequence":id,"version":uint}]?,"fitPickAppends":[{"sequence":id,"entries":[boundedCandidatePickRecord]}]?,"label":str?}"#,
            ..spec("agent.previewProject", "Preview atomic scoped ruling follow", crate::agent_preview::preview_project, false)
        },
        spec("agent.holdPreview", "Hold checked native proposal", crate::agent_preview::hold, true),
        spec("agent.holdCurrent", "Hold published native finish", crate::poema_versions::hold_current, true),
        spec("agent.previewImportedVersion", "Prepare imported historical version selection", crate::agent_preview::preview_imported_version, false),
        spec("agent.previewImportedVersionDraft", "Prepare private imported historical draft", crate::agent_preview::preview_imported_version_draft, false),
        spec("agent.checkoutVersion", "Checkout immutable native version", crate::poema_versions::checkout, true),
        spec("agent.restoreVersion", "Restore immutable native version", crate::poema_versions::restore, true),
        spec("agent.versionDocument", "Read immutable native version", crate::poema_versions::document, false),
        spec("poema.checkVersionIdentity", "Check archived native identity namespace", crate::poema_versions::check_identity, false),
        spec("agent.renderVersion", "Render immutable native version", crate::poema_versions::render, false),
        spec("agent.renderCurrent", "Render guarded current native cut", crate::poema_render::render, false),
        CommandSpec {
            params: r#"{"token":str,"sequence":id,"export":{"path":str,"wait":true,...}}"#,
            ..spec("agent.renderSequence", "Render guarded named current native cut", crate::poema_render::render_sequence, false)
        },
        spec("poema.importCaptions", "Import exact native caption items", crate::poema_captions::import, true),
        spec("poema.replaceCaptions", "Replace derived native caption items", crate::poema_captions::replace, true),
        spec("poema.versionInfo", "Read native editorial versions", crate::poema_versions::info, false),
        spec("poema.declareVersionFloor", "Reserve imported native version ids", crate::poema_versions::floor, true),
        spec("agent.approveHeld", "Approve native held proposal", crate::poema_versions::approve, true),
        spec("agent.discardHeld", "Discard native held proposal", crate::poema_versions::discard, true),
        spec("poema.clearHeld", "Clear superseded Poema finish", crate::poema_versions::clear_held, true),
        spec("agent.commitPreview", "Commit checked Poema preview", crate::agent_preview::commit, true),
        spec("agent.discardPreview", "Discard Poema preview", crate::agent_preview::discard, false),
        spec("agent.undo", "Undo owned Poema batch", |s, p| history(s, p, false), true),
        spec("agent.redo", "Redo owned Poema batch", |s, p| history(s, p, true), true),
        spec("poema.setImportedSourceRange", "Preserve imported source interval", crate::import_source::set, true),
        spec("poema.setCarrier", "Stamp timed Poema ids", carrier, true),
        CommandSpec {
            params: r#"{"metadata":boundedEditorialAliases,"sequence":id?}; omitted sequence targets the current native scope"#,
            ..spec("poema.setSequenceMetadata", "Preserve Poema editorial metadata", crate::poema_metadata::set, true)
        },
        CommandSpec {
            params: r#"{"sequence":id,"fallback":otherSequenceId?}"#,
            ..spec("poema.deleteSequence", "Delete Poema sequence", crate::poema_sequences::delete, true)
        },
        CommandSpec {
            params: r#"{"sequence":id,"projectId":str,"sequenceId":str,"props":boundedEditorialObject,"name":str?,"documentTitle":str?}; documentTitle is required exactly when the saved document declares a name"#,
            ..spec("poema.setSequenceRecord", "Set Poema sequence catalog metadata", crate::poema_sequences::record, true)
        },
        spec("poema.setWalkState", "Set current Poema trip state", crate::poema_sequences::walk, true),
        CommandSpec {
            params: r#"{"sequence":id,"projectId":str,"sequenceId":str,"toBin":str}"#,
            ..spec("poema.fileSequence", "File Poema sequence in a bin", crate::poema_versions::file_sequence, true)
        },
        spec("poema.recordInterchangeImport", "Record native interchange provenance", crate::poema_interchange::record, true),
        spec("poema.setAudioSyncState", "Set current native audio audition state", crate::poema_audio_sync::set, true),
        CommandSpec {
            params: r#"{"name":str,"frame":{"width":u32,"height":u32,"rate":{"num":i64,"den":i64}}?,"from":sequenceId?,"activate":bool?}; exactly one of frame/from; current snapshot only"#,
            ..spec("poema.createSequence", "Create or copy Poema sequence", crate::poema_sequences::create, true)
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_time::Tick;
    fn demo() -> Session {
        let mut s = Session::default();
        let (project, sequence) = crate::demo::demo_project(&s.media);
        s.project = Arc::new(project);
        s.state.active_sequence = Some(sequence);
        s
    }
    fn clip(s: &Session) -> u64 {
        s.active_sequence().unwrap().video_tracks[0].items[0].id.0
    }
    fn trim(id: u64) -> Value {
        json!({"command":"timeline.trim","params":{"clip":id,"edge":"out","deltaFrames":-1}})
    }
    #[test]
    fn guarded_explicit_move_previews_once_commits_once_and_undo_restores_carriers_and_parked_tracks() {
        use filmcraft_time::Tick;
        let mut s = demo();
        let q = s.active_sequence().unwrap();
        let target = q.video_tracks[0].items.last().unwrap().clone();
        let track = q.video_tracks[0].id.0;
        let destination = target.end() + Tick::from_seconds_f64(1.0);
        s.execute("poema.setCarrier", json!({"clip":target.id.0,"identity":{"id":"move-original","handoffSpans":[{"carrier":"poema:sel_move","sourceIn":target.source_in.0.to_string(),"sourceOut":target.source_out().0.to_string()}]}})).unwrap();
        let before = s.project.clone();
        let state = serde_json::to_value(&s.state).unwrap();
        let depth = s.history.undo.len();
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        let (_, events, _subscription) = s.command_journal.subscribe().unwrap();
        let params = json!({"moves":[{"clip":target.id.0,"track":track,"time":destination.0}],"linked":false,"insert":false,"copy":false});
        let staged = s.execute("agent.preview", json!({"token":basis["token"],"operations":[{"command":"timeline.move","params":params}]})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.project));
        assert_eq!(serde_json::to_value(&s.state).unwrap(), state);
        assert_eq!(s.history.undo.len(), depth);
        assert!(events.try_recv().is_err());
        let mut expected = before.as_ref().clone();
        let ItemKind::Sequence(q) = &mut expected.items.get_mut(&s.state.active_sequence.unwrap()).unwrap().kind else { panic!("fixture sequence") };
        let track = &mut Arc::make_mut(q).video_tracks[0];
        track.items.last_mut().unwrap().start = destination;
        // The existing move command drops a transition to an unmoved partner.
        // Poema's current projection refuses transitions, but this demo has one.
        track.transitions.retain(|t| t.from != Some(target.id) && t.to != Some(target.id));
        let applied = s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":staged["preview"]})).unwrap();
        assert_eq!(serde_json::to_value(&s.project).unwrap(), serde_json::to_value(expected).unwrap());
        assert_eq!(s.history.undo.len(), depth + 1);
        assert_eq!(events.try_recv().unwrap()["command"], "agent.commitPreview");
        assert!(events.try_recv().is_err());
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.undo", json!({"token":basis["token"],"commit":applied["commit"]})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.project));
        assert_eq!(events.try_recv().unwrap()["command"], "agent.undo");
        assert!(events.try_recv().is_err());
    }
    #[test]
    fn guarded_move_hostile_profiles_and_missing_targets_leave_prior_prefix_unpublished() {
        let mut s = demo();
        let id = clip(&s);
        let track = s.active_sequence().unwrap().video_tracks[0].id.0;
        let base = json!({"moves":[{"clip":id,"track":track,"time":0}],"linked":false,"insert":false,"copy":false});
        let mut bad = vec![
            Value::Null,
            json!({}),
            json!({"moves":[]}),
            json!({"moves":vec![json!({"clip":id,"track":track,"time":0});4097],"linked":false,"insert":false,"copy":false}),
        ];
        for key in ["linked", "insert", "copy"] {
            let mut p = base.clone();
            p[key] = json!(true);
            bad.push(p);
        }
        for time in [json!(-1), json!(i64::MAX), json!("0"), json!(0.5), Value::Null] {
            let mut p = base.clone();
            p["moves"][0]["time"] = time;
            bad.push(p);
        }
        let mut duplicate = base.clone();
        duplicate["moves"] = json!([base["moves"][0], base["moves"][0]]);
        bad.push(duplicate);
        let mut new_track = base.clone();
        new_track["moves"][0]["track"] = json!("new");
        bad.push(new_track);
        let mut unknown = base.clone();
        unknown["extra"] = json!(false);
        bad.push(unknown);
        let mut missing = base;
        missing["moves"][0]["clip"] = json!(u64::MAX);
        bad.push(missing);
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        let (_, events, _subscription) = s.command_journal.subscribe().unwrap();
        for params in bad {
            let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                s.execute("agent.apply", json!({"token":basis["token"],"operations":[trim(id),{"command":"timeline.move","params":params}]}))
            }));
            assert!(out.is_ok());
            assert!(out.unwrap().is_err());
            assert!(Arc::ptr_eq(&before, &s.project));
            assert_eq!(s.history.undo.len(), depth);
            assert!(events.try_recv().is_err());
        }
    }
    #[test]
    fn explicit_playback_patch_and_track_settings_share_one_checked_undo() {
        let mut s = demo();
        let id = clip(&s);
        let track = s.active_sequence().unwrap().video_tracks[0].id.0;
        s.execute("poema.configureClip", json!({"clip":id,"speed":0.5,"enabled":false,"trackEnabled":false})).unwrap();
        let before = serde_json::to_value(&s.project).unwrap();
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        let (_, events, _subscription) = s.command_journal.subscribe().unwrap();
        let applied = s
            .execute(
                "agent.apply",
                json!({"token":basis["token"],"operations":[
                    {"command":"poema.patchClip","params":{"clip":id,"gainDb":-6.25}},
                    {"command":"timeline.setTrack","params":{"track":track,"volumeDb":-3.5,"pan":25.0}}
                ]}),
            )
            .unwrap();
        let q = s.active_sequence().unwrap();
        let c = q.find_item(ClipId(id)).unwrap().1;
        assert_eq!(c.gain_db, -6.25);
        assert_eq!(c.speed, 0.5);
        assert!(!c.enabled);
        assert!(q.video_tracks[0].muted);
        assert_eq!(q.video_tracks[0].volume_db, -3.5);
        assert_eq!(q.video_tracks[0].pan, 25.0);
        assert_eq!(events.try_recv().unwrap()["command"], "agent.apply");
        assert!(events.try_recv().is_err());
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.undo", json!({"token":basis["token"],"commit":applied["commit"]})).unwrap();
        assert_eq!(serde_json::to_value(&s.project).unwrap(), before);
        assert_eq!(events.try_recv().unwrap()["command"], "agent.undo");
        assert!(events.try_recv().is_err());
    }
    #[test]
    fn playback_patch_rejects_hostile_properties_atomically_and_preserves_other_fields() {
        let mut s = demo();
        let id = clip(&s);
        for p in [
            json!({"clip":id}),
            json!({"clip":id,"gainDb":13}),
            json!({"clip":id,"gainDb":-61}),
            json!({"clip":id,"gainDb":"-3"}),
            json!({"clip":id,"enabled":"false"}),
            json!({"clip":id,"gainDb":-3,"speed":2}),
            json!({"clip":u64::MAX,"enabled":true}),
        ] {
            let before = s.project.clone();
            let revision = s.revision;
            assert!(s.execute("poema.patchClip", p).is_err());
            assert!(Arc::ptr_eq(&before, &s.project));
            assert_eq!(s.revision, revision);
        }
        let track = s.active_sequence().unwrap().video_tracks[0].id.0;
        let before = s.project.clone();
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        assert!(
            s.execute(
                "agent.apply",
                json!({"token":basis["token"],"operations":[
                    {"command":"timeline.setTrack","params":{"track":track,"locked":true}},
                    {"command":"poema.patchClip","params":{"clip":id,"enabled":false}}
                ]})
            )
            .is_err()
        );
        assert!(Arc::ptr_eq(&before, &s.project));
        s.execute("poema.patchClip", json!({"clip":id,"enabled":false})).unwrap();
        assert!(!s.active_sequence().unwrap().find_item(ClipId(id)).unwrap().1.enabled);
    }
    #[test]
    fn watcher_reads_share_a_basis_without_cancelling_an_agent_plan() {
        let mut s = demo();
        let id = clip(&s);
        let agent = s.execute("agent.snapshot", json!({})).unwrap();
        for _ in 0..256 {
            let watcher = s.execute("agent.snapshot", json!({})).unwrap();
            assert_eq!(agent["token"], watcher["token"]);
        }
        let foreign = s.execute("agent.snapshot", json!({"sequence":u64::MAX})).unwrap();
        assert_ne!(foreign["token"], agent["token"]);
        assert!(s.execute("agent.apply", json!({"token":foreign["token"],"operations":[trim(id)]})).is_err());
        let (_, events, _subscription) = s.command_journal.subscribe().unwrap();
        let applied = s.execute("agent.apply", json!({"token":agent["token"],"operations":[trim(id)]})).unwrap();
        assert_eq!(events.try_recv().unwrap()["command"], "agent.apply");
        assert!(events.try_recv().is_err());
        assert!(s.execute("agent.apply", json!({"token":agent["token"],"operations":[trim(id)]})).is_err());
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.undo", json!({"token":read["token"],"commit":applied["commit"]})).unwrap();
    }
    #[test]
    fn ticket_limit_refuses_new_readers_without_evicting_an_existing_basis() {
        let mut s = demo();
        let id = clip(&s);
        let agent = s.execute("agent.snapshot", json!({})).unwrap();
        for sequence in 0..(MAX_READ_TICKETS - 1) {
            read_token(&mut s, Some(filmcraft_project::ItemId(u64::MAX - sequence as u64))).unwrap();
        }
        assert!(read_token(&mut s, None).is_err());
        s.execute("agent.apply", json!({"token":agent["token"],"operations":[trim(id)]})).unwrap();
        s.execute("agent.snapshot", json!({})).unwrap();
        assert_eq!(s.agent_bridge.tickets.len(), 1);
    }
    #[test]
    fn namespace_does_not_repeat_when_a_process_counter_restarts() {
        let names: std::collections::BTreeSet<_> = (0..128).map(|_| session_namespace(1)).collect();
        assert_eq!(names.len(), 128);
        assert!(names.iter().all(|name| name.len() == 32 && name.bytes().all(|b| b.is_ascii_hexdigit())));
    }
    #[test]
    fn tickets_cannot_cross_sessions_or_the_active_sequence() {
        let mut s = demo();
        let id = clip(&s);
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        let mut other = demo();
        let other_id = clip(&other);
        other.execute("agent.snapshot", json!({})).unwrap();
        assert!(other.execute("agent.apply", json!({"token":read["token"],"operations":[trim(other_id)]})).is_err());
        s.state.active_sequence = None;
        assert!(s.execute("agent.apply", json!({"token":read["token"],"operations":[trim(id)]})).is_err());
    }
    #[test]
    fn a_read_ticket_cannot_cross_a_document_replacement_with_the_same_revision() {
        let mut s = demo();
        let id = clip(&s);
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        s.project = Arc::new((*s.project).clone());
        assert!(s.execute("agent.apply", json!({"token":read["token"],"operations":[trim(id)]})).is_err());
    }
    #[test]
    fn disconnected_subscriber_releases_its_slot_without_an_edit() {
        let journal = CommandJournal::default();
        let (_, rx, cancel) = journal.subscribe().unwrap();
        assert_eq!(journal.0.lock().unwrap().subscribers.len(), 1);
        drop(cancel);
        assert_eq!(journal.0.lock().unwrap().subscribers.len(), 0);
        assert!(matches!(rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected)));
    }
    #[test]
    fn failed_batch_never_publishes_or_changes_native_history() {
        let mut s = demo();
        let id = clip(&s);
        let doc = s.execute("agent.snapshot", json!({})).unwrap();
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let (_, rx, _subscription) = s.command_journal.subscribe().unwrap();
        assert!(s.execute("agent.apply", json!({"token":doc["token"],"operations":[trim(id),trim(u64::MAX)]})).is_err());
        assert!(Arc::ptr_eq(&before, &s.project));
        assert_eq!(s.history.undo.len(), depth);
        assert!(rx.try_recv().is_err());
    }
    #[test]
    fn guarded_batch_is_one_native_undo_and_rejects_stale_reads() {
        let mut s = demo();
        let id = clip(&s);
        let doc = s.execute("agent.snapshot", json!({})).unwrap();
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let applied = s.execute("agent.apply", json!({"token":doc["token"],"operations":[trim(id),trim(id)]})).unwrap();
        assert_eq!(s.history.undo.len(), depth + 1);
        assert!(s.execute("agent.apply", json!({"token":doc["token"],"operations":[trim(id)]})).is_err());
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.undo", json!({"token":read["token"],"commit":applied["commit"]})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.project));
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.redo", json!({"token":read["token"],"commit":applied["commit"]})).unwrap();
        assert_eq!(s.history.undo.len(), depth + 1);
    }
    #[test]
    fn agent_undo_cannot_take_a_humans_history() {
        let mut s = demo();
        let id = clip(&s);
        let doc = s.execute("agent.snapshot", json!({})).unwrap();
        let batch = s.execute("agent.apply", json!({"token":doc["token"],"operations":[trim(id)]})).unwrap();
        s.execute("timeline.trim", trim(id)["params"].clone()).unwrap();
        let before = s.project.clone();
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        assert!(s.execute("agent.undo", json!({"token":read["token"],"commit":batch["commit"]})).is_err());
        assert!(Arc::ptr_eq(&before, &s.project));
    }
    #[test]
    fn journal_pushes_once_per_outer_edit_and_undo_never_for_reads_or_refusals() {
        let mut s = demo();
        let id = clip(&s);
        let (cursor, rx, _subscription) = s.command_journal.subscribe().unwrap();
        let doc = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.apply", json!({"token":doc["token"],"operations":[trim(id),trim(id)]})).unwrap();
        s.execute("edit.undo", json!({})).unwrap();
        s.execute("agent.snapshot", json!({})).unwrap();
        let a = rx.try_recv().unwrap();
        let b = rx.try_recv().unwrap();
        assert_eq!(a["ordinal"], cursor + 1);
        assert_eq!(a["command"], "agent.apply");
        assert_eq!(b["ordinal"], cursor + 2);
        assert_eq!(b["command"], "edit.undo");
        assert!(rx.try_recv().is_err());
    }
    #[test]
    fn timed_handoff_survives_native_split_both_halves_and_undo() {
        let mut s = demo();
        let id = clip(&s);
        let q = s.active_sequence().unwrap();
        let c = q.find_item(ClipId(id)).unwrap().1;
        let original_start = c.source_in;
        let original_out = c.source_out();
        let cut = q.settings.frame_rate.snap(c.start + Tick(c.duration.0 / 2));
        s.execute("poema.setCarrier",json!({"clip":id,"identity":{"id":"clip-original","handoffSpans":[{"carrier":"poema:sel_real poema:bite_real_1","sourceIn":original_start.0.to_string(),"sourceOut":original_out.0.to_string()}]}})).unwrap();
        let before = s.project.clone();
        s.execute("timeline.razor", json!({"clip":id,"time":cut.0})).unwrap();
        let q = s.active_sequence().unwrap();
        let tracked: Vec<_> = q.video_tracks.iter().flat_map(|t| t.items.iter()).filter(|c| c.identity.is_some()).collect();
        assert_eq!(tracked.len(), 2);
        assert_ne!(tracked[0].identity.as_ref().unwrap().id, tracked[1].identity.as_ref().unwrap().id);
        assert_eq!(tracked[0].identity.as_ref().unwrap().handoff_spans, tracked[1].identity.as_ref().unwrap().handoff_spans);
        s.execute("edit.undo", json!({})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.project));
        let encoded = serde_json::to_value(&s.project).unwrap();
        let decoded: filmcraft_project::Project = serde_json::from_value(encoded).unwrap();
        assert_eq!(
            decoded.sequence(s.state.active_sequence.unwrap()).unwrap().find_item(ClipId(id)).unwrap().1.identity.as_ref().unwrap().handoff_spans[0].source_in,
            original_start
        );
    }
    #[test]
    fn legacy_constructor_is_untracked_and_invalid_carrier_is_atomic() {
        let mut s = demo();
        let id = clip(&s);
        assert!(s.active_sequence().unwrap().find_item(ClipId(id)).unwrap().1.identity.is_none());
        let before = s.project.clone();
        assert!(
            s.execute(
                "poema.setCarrier",
                json!({"clip":id,"identity":{"id":"clip","handoffSpans":[{"carrier":"invented","sourceIn":0,"sourceOut":filmcraft_time::TICKS_PER_SECOND}]}})
            )
            .is_err()
        );
        assert!(Arc::ptr_eq(&before, &s.project));
    }
}

#[cfg(test)]
mod appended_audio_track_tests {
    use super::*;
    use filmcraft_project::{AudioChannels, ItemId, Track, TrackId, TrackKind};

    fn demo() -> Session {
        let mut s = Session::default();
        let (project, sequence) = crate::demo::demo_project(&s.media);
        s.project = Arc::new(project);
        s.state.active_sequence = Some(sequence);
        s
    }
    fn operation() -> Value {
        json!({"command":"sequence.addTracks","params":{"video":0,"audio":1,"submix":0,"audioAfter":"last","audioType":"stereo"}})
    }
    fn expected(before: &filmcraft_project::Project, sequence: ItemId) -> filmcraft_project::Project {
        // Independent model reference; the host discovers numeric ids from
        // the actual raw preview and never assumes the allocator's next id.
        let mut result = before.clone();
        let identity = TrackId(result.next_id);
        result.next_id += 1;
        let q = result.sequence_mut(sequence).unwrap();
        let mut track = Track::new(identity, TrackKind::Audio, format!("Audio {}", q.audio_tracks.len() + 1));
        track.channels = AudioChannels::Stereo;
        q.audio_tracks.push(track);
        result
    }
    fn state(s: &Session) -> Value {
        serde_json::to_value((&s.state, &s.state.clipboard, &s.prefs)).unwrap()
    }
    #[test]
    fn appended_stereo_track_preview_is_private_and_one_owned_undo_redo_matches_independent_project() {
        let mut s = demo();
        let before = s.project.clone();
        let editor = state(&s);
        let depth = s.history.undo.len();
        let sequence = s.state.active_sequence.unwrap();
        let expected = expected(&before, sequence);
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        let (_, events, _subscription) = s.command_journal.subscribe().unwrap();
        let preview = s.execute("agent.preview", json!({"token":basis["token"],"operations":[operation()]})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.project));
        assert_eq!(state(&s), editor);
        assert_eq!(s.history.undo.len(), depth);
        assert!(events.try_recv().is_err());
        // A watcher reads the unchanged document while this plan is pending.
        s.execute("agent.document", json!({})).unwrap();
        let applied = s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":preview["preview"]})).unwrap();
        assert_eq!(serde_json::to_value(&s.project).unwrap(), serde_json::to_value(&expected).unwrap());
        assert_eq!(state(&s), editor);
        assert_eq!(s.history.undo.len(), depth + 1);
        assert_eq!(applied["results"][0]["audio"][0], before.next_id);
        assert_eq!(events.try_recv().unwrap()["command"], "agent.commitPreview");
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.undo", json!({"token":read["token"],"commit":applied["commit"]})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.project));
        assert_eq!(events.try_recv().unwrap()["command"], "agent.undo");
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.redo", json!({"token":read["token"],"commit":applied["commit"]})).unwrap();
        assert_eq!(serde_json::to_value(&s.project).unwrap(), serde_json::to_value(&expected).unwrap());
        assert_eq!(events.try_recv().unwrap()["command"], "agent.redo");
        assert!(events.try_recv().is_err());
    }
    #[test]
    fn appended_audio_track_hostile_profiles_refuse_before_a_valid_prefix_and_human_command_is_unchanged() {
        let mut s = demo();
        let before = s.project.clone();
        let editor = state(&s);
        let revision = s.revision;
        let depth = s.history.undo.len();
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        let clip = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
        let (_, events, _subscription) = s.command_journal.subscribe().unwrap();
        let good = operation()["params"].clone();
        let mut bad = vec![Value::Null, json!([]), json!("track"), json!({})];
        for (key, values) in [
            ("audio", vec![json!(-1), json!(0), json!(2), json!(u64::MAX), json!(1.0), json!("1"), json!(true)]),
            ("video", vec![json!(1), json!(null), json!(-1)]),
            ("submix", vec![json!(1), json!(false)]),
            ("audioAfter", vec![json!("first"), json!(0), json!(null)]),
            ("audioType", vec![json!("mono"), json!("adaptive"), json!(null)]),
            ("unproved", vec![json!(false)]),
        ] {
            for value in values {
                let mut p = good.clone();
                p[key] = value;
                bad.push(p);
            }
        }
        for key in ["video", "audio", "submix", "audioAfter", "audioType"] {
            let mut p = good.clone();
            p.as_object_mut().unwrap().remove(key);
            bad.push(p);
        }
        for params in bad {
            let result = s.execute("agent.preview", json!({"token":basis["token"],"operations":[{"command":"timeline.trim","params":{"clip":clip,"edge":"out","deltaFrames":-1}},{"command":"sequence.addTracks","params":params}]}));
            assert!(result.is_err(), "{params}");
            assert!(Arc::ptr_eq(&before, &s.project));
            assert_eq!(state(&s), editor);
            assert_eq!(s.revision, revision);
            assert_eq!(s.history.undo.len(), depth);
            assert!(events.try_recv().is_err());
        }
        let old = s.active_sequence().unwrap().audio_tracks.len();
        s.execute("sequence.addTracks", json!({"video":0,"audio":2})).unwrap();
        assert_eq!(s.active_sequence().unwrap().audio_tracks.len(), old + 2);
    }
    #[test]
    fn inactive_appended_track_changes_only_its_sequence_and_retains_foreground_editor_state() {
        let mut s = demo();
        let active = s.state.active_sequence.unwrap();
        let settings = s.active_sequence().unwrap().settings.clone();
        let other = Arc::make_mut(&mut s.project).new_sequence("Inactive track fixture", settings, 1, 1, None);
        let before = s.project.clone();
        let editor = state(&s);
        let expected = expected(&before, other);
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        let preview = s.execute("agent.previewSequence", json!({"token":read["token"],"sequence":other.0,"operations":[operation()]})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.project));
        assert_eq!(state(&s), editor);
        let applied = s.execute("agent.commitPreview", json!({"token":read["token"],"preview":preview["preview"]})).unwrap();
        assert_eq!(serde_json::to_value(&s.project).unwrap(), serde_json::to_value(&expected).unwrap());
        assert_eq!(s.state.active_sequence, Some(active));
        assert_eq!(state(&s), editor);
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.undo", json!({"token":read["token"],"commit":applied["commit"]})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.project));
    }
    #[test]
    fn discarded_or_editor_stale_appended_track_preview_cannot_allocate_a_live_track() {
        let mut s = demo();
        let before = s.project.clone();
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        let preview = s.execute("agent.preview", json!({"token":read["token"],"operations":[operation()]})).unwrap();
        s.execute("agent.discardPreview", json!({"preview":preview["preview"]})).unwrap();
        assert!(s.execute("agent.commitPreview", json!({"token":read["token"],"preview":preview["preview"]})).is_err());
        let preview = s.execute("agent.preview", json!({"token":read["token"],"operations":[operation()]})).unwrap();
        s.state.linked_selection = !s.state.linked_selection;
        let editor = state(&s);
        assert!(s.execute("agent.commitPreview", json!({"token":read["token"],"preview":preview["preview"]})).is_err());
        assert!(Arc::ptr_eq(&before, &s.project));
        assert_eq!(state(&s), editor);
    }
}

#[cfg(test)]
mod appended_video_track_tests {
    use super::*;
    use filmcraft_project::{Track, TrackId, TrackKind};
    fn demo() -> Session {
        let mut s = Session::default();
        let (p, q) = crate::demo::demo_project(&s.media);
        s.project = Arc::new(p);
        s.state.active_sequence = Some(q);
        s
    }
    fn operation() -> Value {
        json!({"command":"sequence.addTracks","params":{"video":1,"audio":0,"submix":0,"videoAfter":"last"}})
    }
    #[test]
    fn private_video_append_matches_independent_track_model_and_one_owned_undo() {
        let mut s = demo();
        let before = s.project.clone();
        let active = s.state.active_sequence.unwrap();
        let editor = serde_json::to_value((&s.state, &s.state.clipboard, &s.prefs)).unwrap();
        let depth = s.history.undo.len();
        let mut expected = (*before).clone();
        let track_id = TrackId(expected.next_id);
        expected.next_id += 1;
        let q = expected.sequence_mut(active).unwrap();
        q.video_tracks.push(Track::new(track_id, TrackKind::Video, format!("Video {}", q.video_tracks.len() + 1)));
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        let (_, events, _subscription) = s.command_journal.subscribe().unwrap();
        let preview = s.execute("agent.preview", json!({"token":read["token"],"operations":[operation()]})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.project));
        assert!(events.try_recv().is_err());
        s.execute("agent.document", json!({})).unwrap();
        let committed = s.execute("agent.commitPreview", json!({"token":read["token"],"preview":preview["preview"]})).unwrap();
        assert_eq!(serde_json::to_value(&s.project).unwrap(), serde_json::to_value(&expected).unwrap());
        assert_eq!(serde_json::to_value((&s.state, &s.state.clipboard, &s.prefs)).unwrap(), editor);
        assert_eq!(s.history.undo.len(), depth + 1);
        assert_eq!(events.try_recv().unwrap()["command"], "agent.commitPreview");
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.undo", json!({"token":read["token"],"commit":committed["commit"]})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.project));
        assert_eq!(events.try_recv().unwrap()["command"], "agent.undo");
        assert!(events.try_recv().is_err());
    }
    #[test]
    fn hostile_video_append_and_stale_preview_leave_no_prefix_or_allocated_lane() {
        let mut s = demo();
        let before = s.project.clone();
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        let clip = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
        let mut bad = vec![Value::Null, json!([]), json!({})];
        let good = operation()["params"].clone();
        for (key, values) in [
            ("video", vec![json!(0), json!(2), json!(-1), json!(1.0)]),
            ("audio", vec![json!(1), json!(null)]),
            ("submix", vec![json!(1), json!(false)]),
            ("videoAfter", vec![json!("first"), json!(0), json!(null)]),
            ("extra", vec![json!(true)]),
        ] {
            for value in values {
                let mut p = good.clone();
                p[key] = value;
                bad.push(p);
            }
        }
        for key in ["video", "audio", "submix", "videoAfter"] {
            let mut p = good.clone();
            p.as_object_mut().unwrap().remove(key);
            bad.push(p);
        }
        for params in bad {
            assert!(s.execute("agent.preview", json!({"token":basis["token"],"operations":[{"command":"timeline.trim","params":{"clip":clip,"edge":"out","deltaFrames":-1}},{"command":"sequence.addTracks","params":params}]})).is_err());
            assert!(Arc::ptr_eq(&before, &s.project));
        }
        let preview = s.execute("agent.preview", json!({"token":basis["token"],"operations":[operation()]})).unwrap();
        s.state.linked_selection = !s.state.linked_selection;
        assert!(s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":preview["preview"]})).is_err());
        assert!(Arc::ptr_eq(&before, &s.project));
    }
}
