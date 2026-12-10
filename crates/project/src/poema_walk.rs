//! Bounded operational trip state. Editorial policy remains in Poema; this
//! module validates storage/identity, never picks shots or advances a trip.
use crate::Project;
use serde::Deserialize;
use serde_json::Value;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    schema: u32,
    project_id: String,
    sequence_id: String,
    walk: Value,
}
pub fn validate_walk_text(raw: &str) -> Result<(), String> {
    if raw.len() > 65536 {
        return Err("native trip exceeds 64 KiB".into());
    }
    let e: Envelope = serde_json::from_str(raw).map_err(|v| format!("invalid native trip: {v}"))?;
    crate::SequenceHistory::key(&e.project_id, &e.sequence_id)?;
    let w = &e.walk;
    let Some(stops) = w["stops"].as_array() else { return Err("native trip needs its ordered stops".into()) };
    let cursor = w["cursor"].as_u64().ok_or("native trip cursor is missing")?;
    if e.schema != 1
        || stops.is_empty()
        || stops.len() > 256
        || cursor > stops.len() as u64
        || !w["done"].is_boolean()
        || !w["tally"].is_object()
        || !w["flagged"].is_u64()
    {
        return Err("native trip needs bounded stops, cursor, completion and tally".into());
    }
    for stop in stops {
        if !stop.is_object() || !matches!(stop["status"].as_str(), Some("pending" | "passed" | "flagged")) {
            return Err("native trip has an invalid stop".into());
        }
    }
    let mut stack = vec![(w, 0usize)];
    let mut count = 0;
    while let Some((v, depth)) = stack.pop() {
        count += 1;
        if depth > 48 || count > 8192 {
            return Err("native trip exceeds structural bounds".into());
        }
        match v {
            Value::Array(a) => stack.extend(a.iter().map(|x| (x, depth + 1))),
            Value::Object(a) => stack.extend(a.values().map(|x| (x, depth + 1))),
            _ => {}
        }
    }
    Ok(())
}
pub fn validate_walk_state(project: &Project) -> Result<(), String> {
    for item in project.items.values() {
        if let Some(raw) = item.metadata.get("poema.walk.v1") {
            validate_walk_text(raw)?;
            if let Some(record) = item.metadata.get("poema.sequenceRecord.v1") {
                let record: Value = serde_json::from_str(record).map_err(|v| v.to_string())?;
                if record["props"]["style"].get("walk").is_some() {
                    return Err("native trip cannot also live in the immutable sequence catalog".into());
                }
            }

            let e: Envelope = serde_json::from_str(raw).map_err(|v| v.to_string())?;
            let meta: Value =
                serde_json::from_str(item.metadata.get("poema.editorial.v1").ok_or("native trip has no editorial identity")?).map_err(|v| v.to_string())?;
            if item.as_sequence().is_none() || meta["project_id"] != e.project_id || meta["sequence_id"] != e.sequence_id {
                return Err("native trip has a foreign sequence identity".into());
            }
        }
    }
    Ok(())
}
