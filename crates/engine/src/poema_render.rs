//! Read-only, ticket-guarded export of the live graph, never a legacy checkpoint.
use crate::commands::bad;
use crate::{Result, Session};
use filmcraft_project::ItemId;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

const CMD: &str = "agent.renderCurrent";
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    token: String,
    export: Value,
}

#[cfg(test)]
mod scoped_tests {
    use super::*;
    use std::sync::Arc;

    fn two_sequences() -> (Session, ItemId) {
        let mut s = Session::default();
        let (project, active) = crate::demo::demo_project(&s.media);
        s.project = Arc::new(project);
        s.state.active_sequence = Some(active);
        let copy = s.execute("poema.createSequence", json!({"from":active.0,"name":"Own inactive render fixture","activate":false})).unwrap();
        (s, ItemId(copy["sequence"].as_u64().unwrap()))
    }

    #[test]
    fn named_render_reader_isolates_scope_and_mutation_from_foreground_history_and_ticket() {
        let (mut s, target) = two_sequences();
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        let project = s.project.clone();
        let active = s.state.active_sequence;
        let tabs = s.state.open_sequences.clone();
        let revision = s.revision;
        let depth = s.history.undo.len();
        let (_, events, _subscription) = s.command_journal.subscribe().unwrap();
        let mut read = selected_reader(&s, target, SCOPED).unwrap();
        assert_ne!(Some(target), active);
        assert_eq!(read.state.active_sequence, Some(target));
        assert!(Arc::ptr_eq(&read.project, &s.project));
        let clip = read.active_sequence().unwrap().video_tracks[0].items[0].id.0;
        read.execute("poema.patchClip", json!({"clip":clip,"gainDb":-3})).unwrap();
        assert!(!Arc::ptr_eq(&read.project, &s.project));
        assert!(Arc::ptr_eq(&s.project, &project));
        assert_eq!(s.state.active_sequence, active);
        assert_eq!(s.state.open_sequences, tabs);
        assert_eq!(s.revision, revision);
        assert_eq!(s.history.undo.len(), depth);
        assert!(events.try_recv().is_err());
        assert_eq!(s.execute("agent.snapshot", json!({})).unwrap()["token"], basis["token"]);
    }

    #[test]
    fn named_render_rejects_missing_scope_and_output_replacement_before_any_disk_or_editor_change() {
        let (mut s, target) = two_sequences();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("own-existing-output.mp4");
        std::fs::write(&file, b"Own original output").unwrap();
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        let before = s.project.clone();
        let active = s.state.active_sequence;
        let revision = s.revision;
        let depth = s.history.undo.len();
        let (_, events, _subscription) = s.command_journal.subscribe().unwrap();
        for request in [
            json!({"sequence":u64::MAX,"export":{"path":dir.path().join("absent.mp4"),"wait":true}}),
            json!({"sequence":target.0,"export":{"path":file,"wait":true}}),
            json!({"sequence":target.0,"export":{"path":dir.path().join("async.mp4"),"wait":false}}),
            json!({"sequence":target.0,"export":{"path":"relative.mp4","wait":true}}),
            json!({"sequence":target.0,"export":{"path":dir.path().join("retarget.mp4"),"wait":true,"sequence":active.unwrap().0}}),
        ] {
            let mut request = request;
            request["token"] = basis["token"].clone();
            assert!(s.execute(SCOPED, request).is_err());
            assert!(Arc::ptr_eq(&s.project, &before));
            assert_eq!(s.state.active_sequence, active);
            assert_eq!(s.revision, revision);
            assert_eq!(s.history.undo.len(), depth);
            assert!(events.try_recv().is_err());
            assert_eq!(std::fs::read(&file).unwrap(), b"Own original output");
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        }
        assert_eq!(s.execute("agent.snapshot", json!({})).unwrap()["token"], basis["token"]);
    }

    #[test]
    fn named_render_refuses_stale_and_foreign_tickets_and_preserves_the_actual_editor_edit() {
        let (mut s, target) = two_sequences();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("own-not-created.mp4");
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        let clip = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
        s.execute("poema.patchClip", json!({"clip":clip,"gainDb":-6})).unwrap();
        let before = s.project.clone();
        let active = s.state.active_sequence;
        let revision = s.revision;
        let depth = s.history.undo.len();
        let (_, events, _subscription) = s.command_journal.subscribe().unwrap();
        for token in [basis["token"].clone(), json!("own-foreign-ticket")] {
            let error = s.execute(SCOPED, json!({"token":token,"sequence":target.0,"export":{"path":file,"wait":true}})).unwrap_err();
            assert!(error.to_string().contains("stale or foreign"));
            assert!(!file.exists());
            assert!(Arc::ptr_eq(&s.project, &before));
            assert_eq!(s.state.active_sequence, active);
            assert_eq!(s.revision, revision);
            assert_eq!(s.history.undo.len(), depth);
            assert!(events.try_recv().is_err());
        }
    }
}

pub(crate) fn render(s: &mut Session, params: &Value) -> Result<Value> {
    crate::agent_bridge::guard(s, params, CMD)?;
    let request: Request = serde_json::from_value(params.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    let sequence = s.state.active_sequence.ok_or_else(|| bad(CMD, "no active sequence"))?;
    render_selected(s, &request.token, sequence, &request.export, CMD)
}

const SCOPED: &str = "agent.renderSequence";
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScopedRequest {
    token: String,
    sequence: u64,
    export: Value,
}

pub(crate) fn render_sequence(s: &mut Session, params: &Value) -> Result<Value> {
    crate::agent_bridge::guard(s, params, SCOPED)?;
    let request: ScopedRequest = serde_json::from_value(params.clone()).map_err(|e| bad(SCOPED, e.to_string()))?;
    render_selected(s, &request.token, ItemId(request.sequence), &request.export, SCOPED)
}

fn selected_reader(s: &Session, sequence: ItemId, command: &str) -> Result<Session> {
    if s.project.sequence(sequence).is_none() {
        return Err(bad(command, "need an existing sequence in the captured native project"));
    }
    let mut read = Session::new(s.services.clone());
    read.project = s.project.clone();
    read.state.active_sequence = Some(sequence);
    read.media = s.media.clone();
    read.prefs = s.prefs.clone();
    Ok(read)
}

fn render_selected(s: &Session, token: &str, sequence: ItemId, export: &Value, command: &str) -> Result<Value> {
    if !export.is_object() || export["wait"].as_bool() != Some(true) || export.get("sequence").is_some() {
        return Err(bad(command, "current render requires wait:true and its own ticketed sequence"));
    }
    let mut read = selected_reader(s, sequence, command)?;
    let path = Path::new(export["path"].as_str().ok_or_else(|| bad(command, "need explicit new output path"))?);
    let parent = path.parent().ok_or_else(|| bad(command, "need canonical output directory"))?;
    if !path.is_absolute()
        || parent.canonicalize().ok().as_deref() != Some(parent)
        || path.file_name().is_none()
        || path.try_exists().map_err(|e| bad(command, e.to_string()))?
        || path.symlink_metadata().is_ok()
    {
        return Err(bad(command, "need a new output file in a canonical existing directory; never replace an output"));
    }
    let revision = s.revision.to_string();
    let result = crate::export_tools::export_media(&mut read, export)?;
    Ok(json!({"protocol":1,"token":token,"revision":revision,"sequence":sequence.0.to_string(),"export":result}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    fn demo() -> Session {
        let mut s = Session::default();
        let (project, sequence) = crate::demo::demo_project(&s.media);
        s.project = Arc::new(project);
        s.state.active_sequence = Some(sequence);
        s
    }
    #[test]
    fn current_render_refuses_stale_and_foreign_tickets_before_creating_files() {
        let mut s = demo();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("not-written.mp4");
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        let clip = s.active_sequence().unwrap().video_tracks[0].items[0].id.0;
        s.execute("poema.patchClip", json!({"clip":clip,"gainDb":-3})).unwrap();
        let before = s.project.clone();
        let revision = s.revision;
        let depth = s.history.undo.len();
        let (_, events, _subscription) = s.command_journal.subscribe().unwrap();
        for token in [basis["token"].clone(), json!("foreign")] {
            let error = s.execute(CMD, json!({"token":token,"export":{"path":path,"wait":true}})).unwrap_err();
            assert!(error.to_string().contains("stale or foreign"));
            assert!(!path.exists());
            assert!(Arc::ptr_eq(&before, &s.project));
            assert_eq!(s.revision, revision);
            assert_eq!(s.history.undo.len(), depth);
            assert!(events.try_recv().is_err());
        }
    }
    #[test]
    fn current_render_rejects_replacement_async_or_retarget_without_mutation() {
        let mut s = demo();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("existing.mp4");
        std::fs::write(&path, b"original output").unwrap();
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        let before = s.project.clone();
        let revision = s.revision;
        let depth = s.history.undo.len();
        let (_, events, _subscription) = s.command_journal.subscribe().unwrap();
        for export in [
            json!({"path":path,"wait":true}),
            json!({"path":path,"wait":false}),
            json!({"path":path,"wait":true,"sequence":s.state.active_sequence.unwrap().0}),
            json!({"path":"relative.mp4","wait":true}),
        ] {
            assert!(s.execute(CMD, json!({"token":basis["token"],"export":export})).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), b"original output");
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
            assert!(Arc::ptr_eq(&before, &s.project));
            assert_eq!(s.revision, revision);
            assert_eq!(s.history.undo.len(), depth);
            assert!(events.try_recv().is_err());
        }
        // A refusal does not invalidate the reader or a pending agent plan.
        assert_eq!(s.execute("agent.snapshot", json!({})).unwrap()["token"], basis["token"]);
    }
}
