//! Editor audio auditions are current cuts, not held agent proposals. This
//! bounded native project field participates in Project's ordinary snapshot
//! Undo; no host file or essential-outside-Undo table owns its current value.
use crate::{Project, SequenceHistory};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioSyncCandidate {
    pub key: String,
    pub asset_ids: Vec<String>,
    pub delta_s: f64,
    pub peak: f64,
    pub rank: u64,
    pub reference: String,
    pub reference_name: String,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioSyncState {
    pub state: String,
    pub timeline: String,
    pub rank: u64,
    pub reference: String,
    pub candidate: String,
    pub peak: f64,
    pub confidence_10: f64,
    pub delta_s: f64,
    pub rejected: Vec<String>,
    pub candidates: Vec<AudioSyncCandidate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nudge_frames: Option<i64>,
}
fn text(value: &str, bytes: usize) -> bool {
    !value.is_empty() && value.len() <= bytes && !value.contains('\0')
}
impl AudioSyncState {
    pub fn parse(project: &str, raw: &str) -> Result<Self, String> {
        if raw.len() > 192 * 1024 {
            return Err("native audio audition exceeds its state budget".into());
        }
        let state: Self = serde_json::from_str(raw).map_err(|e| format!("invalid native audio audition: {e}"))?;
        SequenceHistory::key(project, &state.timeline)?;
        if state.state != "proposed"
            || state.candidates.is_empty()
            || state.candidates.len() > 128
            || state.rejected.len() > state.candidates.len()
            || !state.confidence_10.is_finite()
            || !(0.0..=10.0).contains(&state.confidence_10)
            || (state.confidence_10 * 2.0).fract() != 0.0
            || state.nudge_frames.is_some_and(|n| n.unsigned_abs() > ((1u64 << 53) - 1))
        {
            return Err("native audio audition needs its complete bounded proposed state".into());
        }
        let mut keys = BTreeSet::new();
        for (i, candidate) in state.candidates.iter().enumerate() {
            if !text(&candidate.key, 2048)
                || !keys.insert(candidate.key.as_str())
                || candidate.rank != i as u64 + 1
                || candidate.asset_ids.is_empty()
                || candidate.asset_ids.len() > 128
                || candidate.asset_ids.iter().any(|id| !text(id, 160))
                || candidate.asset_ids.iter().collect::<BTreeSet<_>>().len() != candidate.asset_ids.len()
                || !text(&candidate.reference, 160)
                || !text(&candidate.reference_name, 4096)
                || !candidate.delta_s.is_finite()
                || candidate.delta_s.abs() > 43_200.0
                || !candidate.peak.is_finite()
                || !(0.0..=1.01).contains(&candidate.peak)
            {
                return Err("native audio audition has invalid candidate identity, order or measurements".into());
            }
        }
        let current = state.candidates.iter().find(|c| c.key == state.candidate).ok_or("native audio audition candidate is missing")?;
        if state.rank != current.rank
            || state.reference != current.reference
            || state.peak != current.peak
            || state.delta_s != current.delta_s
            || state.rejected.iter().collect::<BTreeSet<_>>().len() != state.rejected.len()
            || state.rejected.iter().any(|key| !keys.contains(key.as_str()))
            || state.rejected.contains(&state.candidate)
        {
            return Err("native audio audition does not match its ranked current candidate".into());
        }
        Ok(state)
    }
}
pub fn validate_audio_sync_state(project: &Project) -> Result<(), String> {
    if project.poema_audio_sync.len() > 64 {
        return Err("too many native audio-audition film namespaces".into());
    }
    for (film, raw) in &project.poema_audio_sync {
        AudioSyncState::parse(film, raw)?;
    }
    Ok(())
}
