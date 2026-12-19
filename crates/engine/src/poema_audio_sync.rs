//! Audio-sync auditions use ordinary undoable native Project state. This is
//! deliberately separate from held agent proposals and essential audit tables.
use crate::{Result, Session, commands::bad};
use filmcraft_project::{AudioSyncState, ItemId};
use serde::Deserialize;
use serde_json::{Value, json};

const CMD: &str = "poema.setAudioSyncState";
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    sequence: u64,
    project_id: String,
    state: Value,
}
pub(crate) fn set(s: &mut Session, params: &Value) -> Result<Value> {
    let request: Request = serde_json::from_value(params.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    let address =
        crate::poema_versions::address(&s.project, ItemId(request.sequence))?.ok_or_else(|| bad(CMD, "audio audition needs native editorial ownership"))?;
    if address.project != request.project_id {
        return Err(bad(CMD, "audio audition belongs to another host film"));
    }
    let value = serde_json::to_string(&request.state).map_err(|e| bad(CMD, e.to_string()))?;
    AudioSyncState::parse(&request.project_id, &value).map_err(|e| bad(CMD, e))?;
    if s.project.poema_audio_sync.get(&request.project_id) == Some(&value) {
        return Ok(json!({"changed":false}));
    }
    if !s.project.poema_audio_sync.contains_key(&request.project_id) && s.project.poema_audio_sync.len() >= 64 {
        return Err(bad(CMD, "native audio-audition film capacity exhausted"));
    }
    s.edit("Poema audio audition", |project, _| {
        project.poema_audio_sync.insert(request.project_id.clone(), value);
        filmcraft_project::validate_audio_sync_state(project).map_err(|e| bad(CMD, e))
    })?;
    Ok(json!({"changed":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    // Original synthetic command fixtures, @1nspired; no external media.
    fn fixture() -> (Session, u64, u64) {
        let mut s = Session::default();
        s.execute("file.openDemoProject", json!({})).unwrap();
        let q = s.state.active_sequence.unwrap();
        let c = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
        let settings = s.active_sequence().unwrap().settings.clone();
        s.execute(
            "poema.setSequenceMetadata",
            json!({"sequence":q.0,"metadata":{"schema":1,"project_id":"p_audio","sequence_id":"q_audio","root":{"version":1},"settings":{"width":settings.width,"height":settings.height,"fps":settings.frame_rate.as_f64()},"fields":["version"],"tracks":{},"assets":{},"links":{}}}),
        )
        .unwrap();
        (s, q.0, c)
    }
    fn state() -> Value {
        json!({"state":"proposed","timeline":"q_audio","rank":1,"reference":"camera","candidate":"recorder","peak":0.75,"confidence_10":7.5,"delta_s":0.25,"rejected":[],"candidates":[{"key":"recorder","asset_ids":["sound"],"delta_s":0.25,"peak":0.75,"rank":1,"reference":"camera","reference_name":"Own camera scratch"}]})
    }
    fn params(q: u64) -> Value {
        json!({"sequence":q,"projectId":"p_audio","state":state()})
    }
    fn preview(s: &mut Session, q: u64, c: u64, audio: Value) -> Result<(Value, Value)> {
        let read = s.execute("agent.document", json!({}))?;
        let p = s.execute("agent.previewProject", json!({"token":read["token"],"scopes":[{"sequence":q,"operations":[{"command":"timeline.trim","params":{"clip":c,"edge":"out","deltaFrames":-1}}]}],"audioSync":audio}))?;
        Ok((read, p))
    }
    #[test]
    fn audio_audition_project_publication_and_one_owned_undo_restore_cut_and_global_state() {
        let (mut s, q, c) = fixture();
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let (_, events, _lease) = s.command_journal.subscribe().unwrap();
        let (read, prepared) = preview(&mut s, q, c, params(q)).unwrap();
        assert!(Arc::ptr_eq(&before, &s.project));
        assert!(events.try_recv().is_err());
        let result = s.execute("agent.commitPreview", json!({"token":read["token"],"preview":prepared["preview"]})).unwrap();
        let after = s.project.clone();
        assert_ne!(before.sequence(ItemId(q)), after.sequence(ItemId(q)));
        assert_eq!(serde_json::from_str::<Value>(&after.poema_audio_sync["p_audio"]).unwrap(), state());
        assert_eq!(s.history.undo.len(), depth + 1);
        assert_eq!(events.try_recv().unwrap()["command"], "agent.commitPreview");
        let read = s.execute("agent.document", json!({})).unwrap();
        s.execute("agent.undo", json!({"token":read["token"],"commit":result["commit"]})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.project));
        assert_eq!(events.try_recv().unwrap()["command"], "agent.undo");
        let read = s.execute("agent.document", json!({})).unwrap();
        s.execute("agent.redo", json!({"token":read["token"],"commit":result["commit"]})).unwrap();
        assert!(Arc::ptr_eq(&after, &s.project));
        let bytes = filmcraft_format::try_encode_with_history(&s.project, None, Some(&s.sequence_history), false).unwrap();
        assert_eq!(filmcraft_format::decode(&bytes).unwrap().project, *after);
        assert_eq!(events.try_recv().unwrap()["command"], "agent.redo");
        assert!(events.try_recv().is_err());
    }
    #[test]
    fn audio_audition_cannot_escape_sequence_scope_or_publish_invalid_or_foreign_state() {
        let (mut s, q, c) = fixture();
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let read = s.execute("agent.document", json!({})).unwrap();
        let scoped =
            s.execute("agent.previewSequence", json!({"token":read["token"],"sequence":q,"operations":[{"command":CMD,"params":params(q)}]})).unwrap_err();
        assert!(scoped.to_string().contains("outside"), "{scoped}");
        let mut foreign = params(q);
        foreign["projectId"] = json!("foreign");
        assert!(preview(&mut s, q, c, foreign).is_err());
        let mut malformed = params(q);
        malformed["state"]["rank"] = json!(2);
        assert!(preview(&mut s, q, c, malformed).is_err());
        let mut unscoped = params(q);
        unscoped["sequence"] = json!(q + 10000);
        assert!(preview(&mut s, q, c, unscoped).is_err());
        assert!(Arc::ptr_eq(&before, &s.project));
        assert_eq!(s.history.undo.len(), depth);
    }
    #[test]
    fn audio_audition_new_recorder_import_keeps_the_exact_pre_import_archive_and_undo() {
        let (mut s, q, c) = fixture();
        s.services = Arc::new(crate::FsServices);
        let publish = |s: &mut Session, version: u64, imports: Value| {
            let read = s.execute("agent.document", json!({})).unwrap();
            let mut meta: Value = serde_json::from_str(&s.project.item(ItemId(q)).unwrap().metadata[crate::poema_metadata::KEY]).unwrap();
            meta["root"]["version"] = json!(version);
            let preview=s.execute("agent.previewProject",json!({"token":read["token"],"mediaImports":imports,"scopes":[{"sequence":q,"operations":[{"command":"timeline.trim","params":{"clip":c,"edge":"out","deltaFrames":-1}},{"command":"poema.setSequenceMetadata","params":{"sequence":q,"metadata":meta}}]}],"archiveScopes":[q],"audioSync":params(q)})).unwrap();
            s.execute("agent.commitPreview", json!({"token":read["token"],"preview":preview["preview"]})).unwrap()
        };
        publish(&mut s, 2, json!([]));
        let before = s.project.clone();
        let path = std::env::temp_dir().join(format!("fc-audition-recorder-{}.wav", crate::agent_bridge::fresh_owner()));
        let mut bytes = crate::previews::wav_header_f32(48, 48000).unwrap().to_vec();
        bytes.resize(bytes.len() + 48 * 2 * 4, 0);
        std::fs::write(&path, &bytes).unwrap();
        let result = publish(&mut s, 3, json!([path]));
        let key = "p_audio|q_audio";
        assert_eq!(*s.sequence_history.versions[key][&2].snapshot, *before);
        assert_eq!(s.project.items.len(), before.items.len() + 1);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let read = s.execute("agent.document", json!({})).unwrap();
        s.execute("agent.undo", json!({"token":read["token"],"commit":result["commit"]})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.project));
        assert_eq!(*s.sequence_history.versions[key][&2].snapshot, *before);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn audio_audition_stale_and_consumed_preview_cannot_change_current_sound_state() {
        let (mut s, q, c) = fixture();
        let (read, prepared) = preview(&mut s, q, c, params(q)).unwrap();
        s.execute("timeline.trim", json!({"clip":c,"edge":"out","deltaFrames":-1})).unwrap();
        let human = s.project.clone();
        assert!(s.execute("agent.commitPreview", json!({"token":read["token"],"preview":prepared["preview"]})).is_err());
        assert!(Arc::ptr_eq(&human, &s.project));
        let (read, prepared) = preview(&mut s, q, c, params(q)).unwrap();
        let commit = json!({"token":read["token"],"preview":prepared["preview"]});
        s.execute("agent.commitPreview", commit.clone()).unwrap();
        let current = s.project.clone();
        assert!(s.execute("agent.commitPreview", commit).is_err());
        assert!(Arc::ptr_eq(&current, &s.project));
    }
}
