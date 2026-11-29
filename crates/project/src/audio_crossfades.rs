//! Poema's clean-join provenance accompanies ordinary native audio transitions.
//! Actual handles and gains remain owned by Transition and the native renderer.
use crate::{Project, Sequence, TransitionId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrossfadeSide {
    pub seconds: f64,
    pub linear: bool,
    pub effect_present: bool,
    pub effect_index: Option<usize>,
    /// Original editorial property presence, not playback coordinates.
    pub fields: Vec<String>,
    pub null_link_offset: bool,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioCrossfade {
    pub transition: TransitionId,
    pub outgoing: CrossfadeSide,
    pub incoming: CrossfadeSide,
}
impl AudioCrossfade {
    pub fn check_sequence(q: &Sequence) -> Result<(), String> {
        if q.audio_crossfades.len() > 128 {
            return Err("native audio crossfade limit exceeded".into());
        }
        let mut ids = BTreeSet::new();
        let mut outgoing = BTreeSet::new();
        let mut incoming = BTreeSet::new();
        for row in &q.audio_crossfades {
            if !ids.insert(row.transition) {
                return Err("duplicate native audio crossfade".into());
            }
            for side in [&row.outgoing, &row.incoming] {
                if side.effect_present != side.effect_index.is_some()
                    || side.effect_index.is_some_and(|i| i >= 128)
                    || !side.seconds.is_finite()
                    || !(0.0..=5.0).contains(&side.seconds)
                    || side.fields.len() > 128
                    || side.fields.iter().any(|f| f.len() > 64)
                {
                    return Err("invalid native original fade".into());
                }
            }
            if q.audio_tracks.iter().flat_map(|t| &t.transitions).filter(|tr| tr.id == row.transition).count() != 1 {
                return Err("native audio transition address is ambiguous".into());
            }
            let (track, tr) = q
                .audio_tracks
                .iter()
                .find_map(|t| t.transitions.iter().find(|tr| tr.id == row.transition).map(|tr| (t, tr)))
                .ok_or("native crossfade lost its audio transition")?;
            let (a, b) = tr.from.zip(tr.to).and_then(|(a, b)| track.item(a).zip(track.item(b))).ok_or("native crossfade lost its clips")?;
            if !outgoing.insert(a.id)
                || !incoming.insert(b.id)
                || a.id == b.id
                || a.end() != b.start
                || !matches!(tr.effect.effect.as_str(), "constant_gain" | "constant_power")
                || tr.effect != crate::find_effect(&tr.effect.effect).ok_or("native transition definition missing")?.instance()
                || !tr.effect.enabled
                || tr.reverse
                || tr.align != crate::TransitionAlign::CenterAtCut
                || tr.duration.0 <= 0
                || tr.duration.0 % (filmcraft_time::TICKS_PER_SECOND / 1000) != 0
                || tr.start + filmcraft_time::Tick(tr.duration.0 / 2) != b.start
                || tr.duration > filmcraft_time::Tick::from_units(5, 1)
                || tr.duration < filmcraft_time::Tick::from_units(50, 1000)
                || track.transitions.iter().any(|other| other.id != tr.id && other.range().overlaps(&tr.range()))
            {
                return Err("native audio crossfade no longer has its proved clean seam/window".into());
            }
            for (c, side) in [(a, "out_seconds"), (b, "in_seconds")] {
                if c.speed != 1.0
                    || c.reverse
                    || c.source_end_offset.0 != 0
                    || c.link.is_some()
                    || c.identity.is_none()
                    || c.effect("clip_audio_fades").is_some_and(|e| e.f64_at(side, filmcraft_time::Tick::ZERO) != 0.0)
                {
                    return Err("native audio crossfade requires its unchanged source and owned fade side".into());
                }
            }
        }
        Ok(())
    }
    pub fn validate_project(p: &Project) -> Result<(), String> {
        for item in p.sequences() {
            if let Some(q) = item.as_sequence() {
                Self::check_sequence(q)?;
                for row in &q.audio_crossfades {
                    let (track, tr) = q
                        .audio_tracks
                        .iter()
                        .find_map(|t| t.transitions.iter().find(|tr| tr.id == row.transition).map(|tr| (t, tr)))
                        .ok_or("native crossfade missing")?;
                    let half = filmcraft_time::Tick(tr.duration.0 / 2);
                    for (id, input) in [(tr.from, true), (tr.to, false)] {
                        let c = id.and_then(|id| track.item(id)).ok_or("native crossfade clip missing")?;
                        if input
                            && p.item(c.item).and_then(|i| i.as_media()).is_some_and(|media| {
                                !matches!(media.info.kind, filmcraft_media::MediaKind::Synthetic | filmcraft_media::MediaKind::Still)
                                    && c.source_out() + half > media.info.duration
                            })
                        {
                            return Err("native audio crossfade exceeds source handle".into());
                        }
                        if !input && c.source_in < half {
                            return Err("native audio crossfade precedes source handle".into());
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
