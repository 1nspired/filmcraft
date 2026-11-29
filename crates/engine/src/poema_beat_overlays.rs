//! Apply Poema's existing beat-policy requests in one native clone/check edit.
//! Overlay requests can temporarily intersect while moving together; only the
//! completed native track is checked/published. No replacement project input.
use crate::{EngineError, Result, Session, commands::bad};
use filmcraft_project::{ClipId, TrackKind};
use filmcraft_time::Tick;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;
const CMD: &str = "poema.beatOverlays";
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Goal {
    clip: u64,
    start: String,
    source_out: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    goals: Vec<Goal>,
}
fn tick(value: &str) -> Result<Tick> {
    let n = value.parse::<i64>().map_err(|_| bad(CMD, "need exact native tick strings"))?;
    if value != n.to_string() {
        return Err(bad(CMD, "need canonical native tick strings"));
    }
    Ok(Tick(n))
}
pub(crate) fn apply(s: &mut Session, params: &Value) -> Result<Value> {
    let request: Request = serde_json::from_value(params.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    if request.goals.is_empty() || request.goals.len() > 256 {
        return Err(bad(CMD, "need 1..256 explicit overlay goals"));
    }
    let q = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let frame = q.settings.frame_rate.frame_duration();
    let spine = q.video_tracks.first().map(|t| t.id);
    let mut ids = BTreeSet::new();
    let mut goals = Vec::new();
    for goal in request.goals {
        let id = ClipId(goal.clip);
        if !ids.insert(id) {
            return Err(bad(CMD, "duplicate overlay goal"));
        }
        let (track, c) = q.find_item(id).ok_or_else(|| bad(CMD, "overlay clip missing"))?;
        let t = q.track(track).ok_or_else(|| bad(CMD, "overlay track missing"))?;
        if Some(track) == spine
            || t.kind != TrackKind::Video
            || t.locked
            || !t.transitions.is_empty()
            || c.identity.as_ref().is_none_or(|i| i.protection.is_some())
            || c.link.is_some()
            || c.group.is_some()
            || c.speed != 1.0
            || c.reverse
            || c.frame_hold.is_some()
            || c.multicam.is_some()
            || c.source_end_offset != Tick::ZERO
        {
            return Err(bad(CMD, "beat overlay requires an unlocked plain identified unprotected overlay"));
        }
        let start = tick(&goal.start)?;
        let out = tick(&goal.source_out)?;
        let duration = Tick(out.0.checked_sub(c.source_in.0).ok_or_else(|| bad(CMD, "beat source span overflow"))?);
        start.0.checked_add(duration.0).ok_or_else(|| bad(CMD, "beat record span overflow"))?;
        if start < Tick::ZERO
            || duration < frame
            || start.0 % frame.0 != 0
            || duration.0 % frame.0 != 0
            || c.source_in < Tick::ZERO
            || crate::media_duration(&s.project, &s.media, c.item).is_some_and(|end| out > end)
        {
            return Err(bad(CMD, "beat goal needs exact record frames and available source handles"));
        }
        goals.push((track, id, start, duration));
    }
    if goals.iter().all(|(_, id, start, duration)| q.find_item(*id).is_some_and(|(_, c)| c.start == *start && c.duration == *duration)) {
        return Ok(json!({"changed":false}));
    }
    s.edit_sequence("Conform beat overlay edges", move |q, _, _| {
        for (_, id, start, duration) in &goals {
            let c = q.find_item_mut(*id).ok_or_else(|| bad(CMD, "overlay clip disappeared"))?.1;
            c.start = *start;
            c.duration = *duration;
        }
        for track in goals.iter().map(|g| g.0).collect::<BTreeSet<_>>() {
            q.track_mut(track).ok_or_else(|| bad(CMD, "overlay track disappeared"))?.sort();
        }
        q.check().map_err(EngineError::Other)?;
        Ok(())
    })?;
    Ok(json!({"changed":true}))
}
