//! Import provenance belongs to its native sequence, never a second host catalog.
use crate::{Result, Session, commands::bad};
use filmcraft_project::ItemId;
use serde::Deserialize;
use serde_json::{Value, json};

pub(crate) const KEY: &str = "poema.interchangeImport.v1";
const CMD: &str = "poema.recordInterchangeImport";
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    sequence: u64,
    project_id: String,
    sequence_id: String,
    receipt: Value,
    conform_receipt: Value,
}
fn conform_receipt(value: &Value, project: &str, alias: &str) -> bool {
    let Some(root) = value.as_object() else { return false };
    if root.keys().any(|k| !matches!(k.as_str(), "schema" | "film" | "summary" | "shifts" | "dropped" | "extent_policy" | "program_extents"))
        || value["schema"] != 1
        || value["film"] != project
    {
        return false;
    }
    let (Some(summary), Some(shifts), Some(dropped)) = (value["summary"].as_object(), value["shifts"].as_array(), value["dropped"].as_array()) else {
        return false;
    };
    if summary.len() != 4
        || shifts.len() > 4096
        || dropped.len() > 2048
        || value["summary"]["edges_moved"].as_u64() != Some(shifts.len() as u64)
        || value["summary"]["sub_frame_clips_dropped"].as_u64() != Some(dropped.len() as u64)
    {
        return false;
    }
    let mut max_seconds = 0.0f64;
    let mut max_frames = 0.0f64;
    for row in shifts {
        let Some(fields) = row.as_object() else { return false };
        if fields.len() != 9
            || row["sequence"] != alias
            || ["track", "clip_id"].iter().any(|k| row[*k].as_str().is_none_or(|v| v.is_empty() || v.len() > 160))
            || !matches!(row["edge"].as_str(), Some("start" | "end"))
            || row["conformed_frame"].as_u64().is_none()
            || ["saved_seconds", "preprocessed_seconds", "shift", "shift_frames"].iter().any(|k| row[*k].as_f64().is_none_or(|v| !v.is_finite()))
        {
            return false;
        }
        let shift = row["shift"].as_f64().unwrap_or(f64::INFINITY).abs();
        let frames = row["shift_frames"].as_f64().unwrap_or(f64::INFINITY).abs();
        if frames > 0.5 {
            return false;
        }
        max_seconds = max_seconds.max(shift);
        max_frames = max_frames.max(frames);
    }
    for row in dropped {
        let Some(fields) = row.as_object() else { return false };
        if fields.len() != 7
            || row["sequence"] != alias
            || row["reason"] != "shorter than one frame"
            || ["track", "clip_id"].iter().any(|k| row[*k].as_str().is_none_or(|v| v.is_empty() || v.len() > 160))
            || ["saved_start", "saved_end"].iter().any(|k| row[*k].as_f64().is_none_or(|v| !v.is_finite()))
            || row["conformed_frame"].as_u64().is_none()
        {
            return false;
        }
    }
    let extents_ok = match (value.get("extent_policy"), value.get("program_extents")) {
        (None, None) => true,
        (Some(policy), Some(extents)) => {
            policy == "poema"
                && extents.as_array().is_some_and(|rows| {
                    rows.len() == 1
                        && rows[0].as_object().is_some_and(|r| r.len() == 3)
                        && rows[0]["sequence"] == alias
                        && rows[0]["frames"].as_u64().is_some()
                        && rows[0]["seconds"].as_f64().is_some_and(|v| v.is_finite() && v >= 0.0)
                })
        }
        _ => false,
    };
    extents_ok
        && value["summary"]["maximum_shift_seconds"].as_f64() == Some(max_seconds)
        && value["summary"]["maximum_shift_frames"].as_f64() == Some(max_frames)
}
pub(crate) fn record(s: &mut Session, p: &Value) -> Result<Value> {
    crate::project_owner::writable(s)?;
    if crate::native_document::bounded_json(p)?.len() > 16384 {
        return Err(bad(CMD, "import receipt exceeds its bounded size"));
    }
    let r: Request = serde_json::from_value(p.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    let id = ItemId(r.sequence);
    let address = crate::poema_versions::address(&s.project, id)?.ok_or_else(|| bad(CMD, "import needs native editorial identity"))?;
    if address.project != r.project_id || address.alias != r.sequence_id || address.version != 0 {
        return Err(bad(CMD, "import receipt must name this seeded version-zero sequence"));
    }
    if !conform_receipt(&r.conform_receipt, &r.project_id, &r.sequence_id) {
        return Err(bad(CMD, "import needs its complete bounded record-edge conform receipt"));
    }
    let row = r.receipt.as_object().ok_or_else(|| bad(CMD, "import receipt must be an object"))?;
    for (key, value) in row {
        let valid = match key.as_str() {
            "path" | "audio_path" | "fallback_path" => {
                value.as_str().is_some_and(|v| !v.contains('\0') && v.len() <= 4096 && std::path::Path::new(v).is_absolute())
            }
            "sequence" => value.as_str() == Some(r.sequence_id.as_str()),
            "imported" => value.as_str().is_some_and(|v| v.len() <= 64 && chrono::DateTime::parse_from_rfc3339(v).is_ok()),
            "format" => matches!(value.as_str(), Some("FCPXML" | "ATEM DRP")),
            "audio_format" => value.as_str() == Some("FCPXML"),
            "picture_parity" => value.as_str() == Some("frame_exact"),
            "video_clips" | "audio_clips" | "linked_audio_clips" | "recordings" => value.as_u64().is_some_and(|v| v <= 4096),
            "fps" => value.as_f64().is_some_and(|v| v > 0.0 && v <= 240.0),
            "duration" | "shortest_cut_s" | "preserved_wall_gap_s" => value.as_f64().is_some_and(|v| v.is_finite() && v >= 0.0),
            _ => false,
        };
        if !valid {
            return Err(bad(CMD, "import receipt has an unproved field/value"));
        }
    }
    if ["path", "sequence", "imported", "format", "video_clips", "audio_clips", "linked_audio_clips", "fps", "duration"]
        .iter()
        .any(|key| !row.contains_key(*key))
    {
        return Err(bad(CMD, "import receipt is incomplete"));
    }
    let value = json!({"schema":1,"project_id":r.project_id,"sequence_id":r.sequence_id,"receipt":r.receipt,"conform":r.conform_receipt});
    let text = serde_json::to_string(&value).map_err(|e| bad(CMD, e.to_string()))?;
    let item = s.project.item(id).ok_or_else(|| bad(CMD, "import sequence missing"))?;
    if let Some(old) = item.metadata.get(KEY) {
        if serde_json::from_str::<Value>(old).ok().as_ref() == Some(&value) {
            return Ok(json!({"changed":false}));
        }
        return Err(bad(CMD, "published import provenance cannot be replaced"));
    }
    s.edit("Record imported cut", move |project, _| {
        project.item_mut(id).ok_or_else(|| bad(CMD, "import sequence missing"))?.metadata.insert(KEY.into(), text);
        Ok(())
    })?;
    Ok(json!({"changed":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn metadata(alias: &str) -> Value {
        json!({"schema":1,"project_id":"p_import","sequence_id":alias,"root":{"version":0},"settings":{"width":96,"height":64,"fps":24},"fields":["version"],"tracks":{},"assets":{},"links":{}})
    }
    fn receipt(alias: &str) -> Value {
        json!({"path":std::env::temp_dir().join("own-import.fcpxml"),"sequence":alias,"imported":"2026-12-01T00:00:00Z","format":"FCPXML","video_clips":1,"audio_clips":1,"linked_audio_clips":1,"fps":24,"duration":1})
    }
    fn conform() -> Value {
        json!({"schema":1,"film":"p_import","summary":{"edges_moved":0,"maximum_shift_seconds":0,"maximum_shift_frames":0,"sub_frame_clips_dropped":0},"shifts":[],"dropped":[]})
    }
    fn creation(alias: &str) -> Value {
        json!({"name":"Own parsed cut","frame":{"width":96,"height":64,"rate":{"num":24,"den":1}},"activate":false,"metadata":metadata(alias),"record":{"projectId":"p_import","sequenceId":alias,"props":{"bin":"b_reels"}}})
    }
    fn seed(s: &mut Session, alias: &str) -> Value {
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        let probe = s.execute("agent.previewProject", json!({"token":read["token"],"creations":[creation(alias)],"scopes":[]})).unwrap();
        let id = probe["document"]["project"]["items"]
            .as_object()
            .unwrap()
            .iter()
            .find_map(|(key, item)| {
                let id = key.parse::<u64>().unwrap();
                (item["kind"].get("Sequence").is_some() && s.project.item(ItemId(id)).is_none()).then_some(id)
            })
            .unwrap();
        s.execute("agent.discardPreview", json!({"preview":probe["preview"]})).unwrap();
        json!({"token":read["token"],"creations":[creation(alias)],"scopes":[{"sequence":id,"operations":[{"command":"sequence.addTracks","params":{"video":0,"audio":1,"submix":0,"audioAfter":"last","audioType":"stereo"}},{"command":CMD,"params":{"sequence":id,"projectId":"p_import","sequenceId":alias,"receipt":receipt(alias),"conformReceipt":conform()}}]}],"importSeeds":[id]})
    }
    #[test]
    fn parsed_import_seeds_the_populated_zero_once_with_one_owned_undo_and_journal_event() {
        let mut s = Session::default();
        let before = s.project.clone();
        let history = s.sequence_history.clone();
        let depth = s.history.undo.len();
        let (_, events, _lease) = s.command_journal.subscribe().unwrap();
        let args = seed(&mut s, "q_import");
        let id = ItemId(args["importSeeds"][0].as_u64().unwrap());
        let preview = s.execute("agent.previewProject", args.clone()).unwrap();
        assert_eq!(s.project, before);
        assert_eq!(s.sequence_history, history);
        assert_eq!(s.history.undo.len(), depth);
        assert!(events.try_recv().is_err());
        let committed = s.execute("agent.commitPreview", json!({"token":args["token"],"preview":preview["preview"]})).unwrap();
        let after = s.project.clone();
        let archived = s.sequence_history.versions["p_import|q_import"][&0].clone();
        assert_eq!(archived.snapshot.sequence(id).unwrap().audio_tracks.len(), 2, "retain the populated graph, never the unobserved one-lane constructor");
        assert_eq!(archived.snapshot.item(id), after.item(id));
        assert_eq!(s.history.undo.len(), depth + 1);
        assert_eq!(events.try_recv().unwrap()["command"], "agent.commitPreview");
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.undo", json!({"token":read["token"],"commit":committed["commit"]})).unwrap();
        assert_eq!(s.project, before);
        assert_eq!(s.sequence_history.versions["p_import|q_import"][&0], archived);
        assert_eq!(events.try_recv().unwrap()["command"], "agent.undo");
        let reused = seed(&mut s, "q_import");
        assert!(s.execute("agent.previewProject", reused).is_err());
        assert_eq!(s.project, before);
        assert!(events.try_recv().is_err());
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.redo", json!({"token":read["token"],"commit":committed["commit"]})).unwrap();
        assert_eq!(s.project, after);
        assert_eq!(events.try_recv().unwrap()["command"], "agent.redo");
        assert!(events.try_recv().is_err());
    }
    #[test]
    fn seeded_import_refuses_bad_receipt_or_scope_without_a_live_or_archive_prefix() {
        let mut s = Session::default();
        let before = s.project.clone();
        let history = s.sequence_history.clone();
        let depth = s.history.undo.len();
        let base = seed(&mut s, "q_import");
        for change in 0..6 {
            let mut p = base.clone();
            match change {
                0 => p["importSeeds"] = json!([999999]),
                1 => p["importSeeds"] = json!([s.project.next_id, s.project.next_id]),
                2 => p["scopes"][0]["operations"][1]["params"]["receipt"]["path"] = json!("relative.fcpxml"),
                3 => p["scopes"][0]["operations"][1]["params"]["receipt"]["timeline"] = json!({"clips":[]}),
                4 => p["scopes"][0]["operations"][1]["params"]["receipt"]["sequence"] = json!("q_foreign"),
                _ => p["creations"][0]["metadata"]["root"]["version"] = json!(1),
            }
            assert!(s.execute("agent.previewProject", p).is_err());
            assert_eq!(s.project, before);
            assert_eq!(s.sequence_history, history);
            assert_eq!(s.history.undo.len(), depth);
        }
    }
    #[test]
    fn imported_provenance_is_immutable_and_a_current_copy_does_not_import_it_again() {
        let mut s = Session::default();
        let args = seed(&mut s, "q_import");
        let id = ItemId(args["importSeeds"][0].as_u64().unwrap());
        let preview = s.execute("agent.previewProject", args.clone()).unwrap();
        s.execute("agent.commitPreview", json!({"token":args["token"],"preview":preview["preview"]})).unwrap();
        let same = json!({"sequence":id.0,"projectId":"p_import","sequenceId":"q_import","receipt":receipt("q_import"),"conformReceipt":conform()});
        let depth = s.history.undo.len();
        assert_eq!(s.execute(CMD, same.clone()).unwrap()["changed"], false);
        assert_eq!(s.history.undo.len(), depth);
        let mut bad = same;
        bad["receipt"]["duration"] = json!(2);
        let before = s.project.clone();
        assert!(s.execute(CMD, bad).is_err());
        assert_eq!(s.project, before);
        let made = s.execute("poema.createSequence", json!({"name":"Own current copy","from":id.0,"activate":false})).unwrap();
        let copied = ItemId(made["sequence"].as_u64().unwrap());
        assert!(!s.project.item(copied).unwrap().metadata.contains_key(KEY));
        assert_eq!(s.project.sequence(copied), s.project.sequence(id));
        assert!(s.project.item(id).unwrap().metadata.contains_key(KEY));
    }
}
