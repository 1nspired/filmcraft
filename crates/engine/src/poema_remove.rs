//! Poema's picture-only ripple keeps parked sound and follows foreign captions.
use crate::{EngineError, Result, Session, commands::bad};
use filmcraft_project::{ClipId, ItemId, ProgramExtentPolicy};
use filmcraft_time::Tick;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Remove {
    clip: u64,
}
pub(crate) fn remove(s: &mut Session, params: &Value) -> Result<Value> {
    const CMD: &str = "poema.removePicture";
    let request: Remove = serde_json::from_value(params.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    let sequence = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    s.edit("Remove picture", move |p, _| {
        let mut q = p.sequence(sequence).ok_or(EngineError::NoSequence)?.clone();
        if q.program_extent != Some(ProgramExtentPolicy::Poema) || !crate::poema_components::own_links(p, sequence)?.groups.is_empty() {
            return Err(bad(CMD, "picture-only removal needs an unlinked Poema cut"));
        }
        crate::poema_components::neutral(&q)?;
        let track = q.video_tracks.first_mut().ok_or(EngineError::NoSequence)?;
        if track.locked {
            return Err(bad(CMD, "picture track is locked"));
        }
        let index = track.items.iter().position(|c| c.id == ClipId(request.clip)).ok_or_else(|| bad(CMD, "clip is not on the picture spine"))?;
        let old = track.items.remove(index);
        for clip in track.items.iter_mut().skip(index) {
            clip.start -= old.duration;
        }
        let mut next = p.next_id;
        let no_duration = |_: ItemId| None;
        let zero_start = |_: ItemId| Tick::ZERO;
        let mut ctx = filmcraft_edit::EditCtx {
            next_id: &mut next,
            media_duration: &no_duration,
            media_start: &zero_start,
            min_duration: q.settings.frame_rate.frame_duration(),
        };
        crate::poema_captions::ripple_foreign(p, sequence, &mut q, old.start, -old.duration, &mut ctx)?;
        q.check().map_err(EngineError::Other)?;
        *p.sequence_mut(sequence).ok_or(EngineError::NoSequence)? = q;
        p.next_id = next;
        Ok(json!({"removed":request.clip}))
    })
}
