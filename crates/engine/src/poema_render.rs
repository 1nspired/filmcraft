//! Read-only, ticket-guarded export of the live graph, never a legacy checkpoint.
use crate::commands::bad;
use crate::{Result, Session};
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

pub(crate) fn render(s: &mut Session, params: &Value) -> Result<Value> {
    crate::agent_bridge::guard(s, params, CMD)?;
    let request: Request = serde_json::from_value(params.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    let export = &request.export;
    if !export.is_object() || export["wait"].as_bool() != Some(true) || export.get("sequence").is_some() {
        return Err(bad(CMD, "current render requires wait:true and its own ticketed sequence"));
    }
    let sequence = s.state.active_sequence.ok_or_else(|| bad(CMD, "no active sequence"))?;
    let path = Path::new(export["path"].as_str().ok_or_else(|| bad(CMD, "need explicit new output path"))?);
    let parent = path.parent().ok_or_else(|| bad(CMD, "need canonical output directory"))?;
    if !path.is_absolute()
        || parent.canonicalize().ok().as_deref() != Some(parent)
        || path.file_name().is_none()
        || path.try_exists().map_err(|e| bad(CMD, e.to_string()))?
        || path.symlink_metadata().is_ok()
    {
        return Err(bad(CMD, "need a new output file in a canonical existing directory; never replace an output"));
    }
    let revision = s.revision.to_string();
    let mut read = Session::new(s.services.clone());
    read.project = s.project.clone();
    read.state.active_sequence = Some(sequence);
    read.media = s.media.clone();
    read.prefs = s.prefs.clone();
    let result = crate::export_tools::export_media(&mut read, export)?;
    Ok(json!({"protocol":1,"token":request.token,"revision":revision,"sequence":sequence.0.to_string(),"export":result}))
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
