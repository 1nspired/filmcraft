//! Optional source-anchored sound envelope. Ordinary source trims/splits keep
//! the window's anchors, so a physical cut cannot restart a logical fade.
use crate::{EffectInstance, ParamValue, find_effect};
use filmcraft_time::Tick;
#[derive(Clone, Copy, Debug)]
pub struct AudioWindow {
    pub input: f64,
    pub output: f64,
    pub in_source: f64,
    pub out_source: f64,
    pub in_linear: bool,
    pub out_linear: bool,
}
impl AudioWindow {
    pub fn validate_project(project: &crate::Project) -> Result<(), String> {
        for item in project.sequences() {
            let Some(q) = item.as_sequence() else { continue };
            for track in q.all_tracks() {
                for clip in &track.items {
                    let windows = clip.effects.iter().filter(|e| e.effect == "clip_audio_window").collect::<Vec<_>>();
                    if windows.len() > 1
                        || !windows.is_empty() && (track.kind != crate::TrackKind::Audio || clip.effects.iter().any(|e| e.effect == "clip_audio_fades"))
                        || windows.iter().any(|e| Self::from_effect(e).is_none())
                    {
                        return Err("invalid or ambiguous native source audio window".into());
                    }
                }
            }
        }
        Ok(())
    }
    pub fn from_effect(effect: &EffectInstance) -> Option<Self> {
        if effect.effect != "clip_audio_window" {
            return None;
        }
        let value = Self {
            input: effect.f64_at("in_seconds", Tick::ZERO),
            output: effect.f64_at("out_seconds", Tick::ZERO),
            in_source: effect.f64_at("in_source", Tick::ZERO),
            out_source: effect.f64_at("out_source", Tick::ZERO),
            in_linear: effect.param("in_linear")?.value.as_bool()?,
            out_linear: effect.param("out_linear")?.value.as_bool()?,
        };
        {
            let mut expected = value.effect()?;
            expected.enabled = effect.enabled;
            (expected == *effect).then_some(value)
        }
    }
    pub fn effect(self) -> Option<EffectInstance> {
        if [self.input, self.output].into_iter().any(|v| !v.is_finite() || !(0.0..=5.0).contains(&v) || format!("{v:.6}").parse::<f64>().ok() != Some(v))
            || [self.in_source, self.out_source].into_iter().any(|v| !v.is_finite() || v.abs() > 1e9)
        {
            return None;
        }
        let mut effect = find_effect("clip_audio_window")?.instance();
        for (key, value) in [("in_seconds", self.input), ("out_seconds", self.output), ("in_source", self.in_source), ("out_source", self.out_source)] {
            effect.param_mut(key)?.value = ParamValue::Float(value);
        }
        for (key, value) in [("in_linear", self.in_linear), ("out_linear", self.out_linear)] {
            effect.param_mut(key)?.value = ParamValue::Bool(value);
        }
        Some(effect)
    }
}
