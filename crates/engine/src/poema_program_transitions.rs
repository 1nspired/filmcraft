//! Checked programme-wide transitions. Source/record geometry is untouched;
//! native clip references supply the envelope endpoints in every render path.
use crate::{EngineError, Result, Session, commands::bad};
use filmcraft_project::{ClipId, ProgramTransition};
use serde::Deserialize;
use serde_json::{Value, json};
const DIP: &str = "poema.programDip";
const FADE: &str = "poema.programFade";
/// A private add/remove can consume ids while leaving the ENTIRE project
/// unchanged. Only this programme gesture grammar admits allocator-only noise;
/// real graph, metadata, source and history differences still publish normally.
pub(crate) fn cancelled_allocator_only(before: &filmcraft_project::Project, after: &filmcraft_project::Project, params: &Value) -> Result<bool> {
    let Some(ops) = params["operations"].as_array() else { return Ok(false) };
    if after.next_id < before.next_id
        || !ops.iter().any(|op| matches!(op["command"].as_str(), Some(DIP | FADE | "poema.audioCrossfade")))
        || ops.iter().any(|op| !matches!(op["command"].as_str(), Some(DIP | FADE | "poema.audioCrossfade" | "poema.setCarrier" | "poema.setSequenceMetadata")))
    {
        return Ok(false);
    }
    let mut normalized = after.clone();
    normalized.next_id = before.next_id;
    Ok(crate::native_document::bounded_json(before)? == crate::native_document::bounded_json(&normalized)?)
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DipIntent {
    outgoing: u64,
    incoming: u64,
    duration_ms: Option<u32>,
    #[serde(default)]
    remove: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FadeIntent {
    clip: u64,
    duration_ms: Option<u32>,
    #[serde(default)]
    remove: bool,
}
fn identified_spine(q: &filmcraft_project::Sequence, clips: &[ClipId], cmd: &str) -> Result<()> {
    let t = q.video_tracks.first().ok_or_else(|| bad(cmd, "programme picture track missing"))?;
    if t.locked || clips.iter().any(|id| t.item(*id).is_none_or(|c| c.identity.is_none())) {
        return Err(bad(cmd, "programme transition needs unlocked identified spine pictures"));
    }
    Ok(())
}
pub(crate) fn dip(s: &mut Session, params: &Value) -> Result<Value> {
    let i: DipIntent = serde_json::from_value(params.clone()).map_err(|e| bad(DIP, e.to_string()))?;
    let qid = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    s.edit("Set programme dip", move |p, _| {
        let q = p.sequence(qid).ok_or(EngineError::NoSequence)?;
        let (a, b) = (ClipId(i.outgoing), ClipId(i.incoming));
        identified_spine(q, &[a, b], DIP)?;
        let existing = q
            .program_transitions
            .iter()
            .find(|f| matches!(f, ProgramTransition::Dip { outgoing, .. } if *outgoing == a))
            .or_else(|| q.program_transitions.iter().find(|f| matches!(f, ProgramTransition::Dip { incoming, .. } if *incoming == b)))
            .map(|f| f.id().to_string());
        if i.remove {
            let existing = existing.ok_or_else(|| bad(DIP, "programme dip not found"))?;
            let q = p.sequence_mut(qid).ok_or(EngineError::NoSequence)?;
            q.program_transitions.retain(|f| f.id() != existing);
            return Ok(json!({"removed":true}));
        }
        let duration_ms = i.duration_ms.filter(|ms| *ms > 0 && *ms <= 10_000).ok_or_else(|| bad(DIP, "programme dip duration missing or outside its bound"))?;
        let id = format!("dip_{}", p.alloc_id());
        let q = p.sequence_mut(qid).ok_or(EngineError::NoSequence)?;
        q.program_transitions.retain(|f| !matches!(f, ProgramTransition::Dip { .. }) || (!f.touches(a) && !f.touches(b)));
        q.program_transitions.push(ProgramTransition::Dip { id: id.clone(), outgoing: a, incoming: b, duration_ms });
        ProgramTransition::check_sequence(q).map_err(|e| bad(DIP, e))?;
        Ok(json!({"transitionId":id}))
    })
}
pub(crate) fn fade(s: &mut Session, params: &Value) -> Result<Value> {
    let i: FadeIntent = serde_json::from_value(params.clone()).map_err(|e| bad(FADE, e.to_string()))?;
    let qid = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    s.edit("Set programme terminal fade", move |p, _| {
        let q = p.sequence(qid).ok_or(EngineError::NoSequence)?;
        let clip = ClipId(i.clip);
        identified_spine(q, &[clip], FADE)?;
        let exists = q.program_transitions.iter().any(|f| matches!(f, ProgramTransition::Fade { clip:c, .. } if *c == clip));
        if i.remove {
            if !exists {
                return Err(bad(FADE, "programme terminal fade not found"));
            }
            p.sequence_mut(qid)
                .ok_or(EngineError::NoSequence)?
                .program_transitions
                .retain(|f| !matches!(f, ProgramTransition::Fade { clip:c, .. } if *c == clip));
            return Ok(json!({"removed":true}));
        }
        let duration_ms =
            i.duration_ms.filter(|ms| *ms > 0 && *ms <= 10_000).ok_or_else(|| bad(FADE, "programme fade duration missing or outside its bound"))?;
        let id = format!("fade_{}", p.alloc_id());
        let q = p.sequence_mut(qid).ok_or(EngineError::NoSequence)?;
        q.program_transitions.retain(|f| !matches!(f, ProgramTransition::Fade { clip:c, .. } if *c == clip));
        q.program_transitions.push(ProgramTransition::Fade { id: id.clone(), clip, duration_ms });
        ProgramTransition::check_sequence(q).map_err(|e| bad(FADE, e))?;
        Ok(json!({"transitionId":id}))
    })
}
