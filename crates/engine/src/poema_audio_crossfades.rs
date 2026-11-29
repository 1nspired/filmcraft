//! Poema crossfade gestures use native transition handles, not overlapping clips
//! or a second Node geometry executor. Original side fades survive replacement.
use crate::{EngineError, Result, Session, commands::bad};
use filmcraft_project::{AudioCrossfade, ClipId, CrossfadeSide, ParamValue, Sequence, TrackItem, Transition, TransitionAlign, TransitionId, find_effect};
use filmcraft_time::Tick;
use serde::Deserialize;
use serde_json::{Value, json};
const CMD: &str = "poema.audioCrossfade";
const FADE: &str = "clip_audio_fades";
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Intent {
    outgoing: u64,
    incoming: u64,
    duration_ms: Option<u32>,
    curve: Option<String>,
    #[serde(default)]
    remove: bool,
}
fn original(c: &TrackItem, input: bool) -> Result<CrossfadeSide> {
    let e = c.effect(FADE);
    if c.effects.iter().filter(|e| e.effect == FADE).count() > 1 || e.is_some_and(|e| !crate::poema_audio_fades::valid(e)) {
        return Err(bad(CMD, "unsupported existing clip envelope"));
    }
    let meta: Value = c
        .identity
        .as_ref()
        .and_then(|i| i.annotations.get("poema.editorial.v1"))
        .and_then(|s| serde_json::from_str(s).ok())
        .ok_or_else(|| bad(CMD, "crossfade requires identified editorial clips"))?;
    let fields =
        meta["fields"].as_array().ok_or_else(|| bad(CMD, "editorial field presence missing"))?.iter().filter_map(Value::as_str).map(str::to_string).collect();
    let prefix = if input { "in" } else { "out" };
    Ok(CrossfadeSide {
        seconds: e.map_or(0.0, |e| e.f64_at(&format!("{prefix}_seconds"), Tick::ZERO)),
        linear: e.is_some_and(|e| e.param(&format!("{prefix}_linear")).and_then(|p| p.value.as_bool()) == Some(true)),
        effect_present: e.is_some(),
        effect_index: c.effects.iter().position(|e| e.effect == FADE),
        fields,
        null_link_offset: meta["props"].as_object().is_some_and(|o| o.get("link_offset") == Some(&Value::Null)),
    })
}
fn side(c: &mut TrackItem, input: bool, seconds: f64, linear: bool, preserve: bool) -> Result<()> {
    let index = c.effects.iter().position(|e| e.effect == FADE);
    let mut e = index.map(|i| c.effects[i].clone()).or_else(|| find_effect(FADE).map(|d| d.instance())).ok_or_else(|| bad(CMD, "fade definition missing"))?;
    let prefix = if input { "in" } else { "out" };
    e.param_mut(&format!("{prefix}_seconds")).ok_or_else(|| bad(CMD, "fade parameter missing"))?.value = ParamValue::Float(seconds);
    e.param_mut(&format!("{prefix}_linear")).ok_or_else(|| bad(CMD, "fade parameter missing"))?.value = ParamValue::Bool(linear);
    let neutral = ["in_seconds", "out_seconds"].iter().all(|k| e.f64_at(k, Tick::ZERO) == 0.0)
        && ["in_linear", "out_linear"].iter().all(|k| e.param(k).and_then(|p| p.value.as_bool()) == Some(false));
    if neutral && !preserve {
        if let Some(i) = index {
            c.effects.remove(i);
        }
    } else if let Some(i) = index {
        c.effects[i] = e;
    } else {
        c.effects.push(e);
    }
    Ok(())
}
fn restore_presence(c: &mut TrackItem, input: bool, original: &CrossfadeSide) -> Result<()> {
    let identity = c.identity.as_mut().ok_or_else(|| bad(CMD, "clip identity missing"))?;
    let text = identity.annotations.get_mut("poema.editorial.v1").ok_or_else(|| bad(CMD, "editorial presence missing"))?;
    let mut meta: Value = serde_json::from_str(text).map_err(|e| bad(CMD, e.to_string()))?;
    let names: &[&str] = if input {
        &["fade_in", "fade_in_curve", "fade_in_elapsed", "audio_crossfade_in"]
    } else {
        &["fade_out", "fade_out_curve", "fade_out_remaining", "audio_crossfade_out"]
    };
    let fields = meta["fields"].as_array_mut().ok_or_else(|| bad(CMD, "editorial presence missing"))?;
    fields.retain(|v| v.as_str().is_none_or(|key| !names.contains(&key)));
    for key in &original.fields {
        if names.contains(&key.as_str()) {
            fields.push(Value::String(key.clone()));
        }
    }
    fields.sort_by_key(|v| original.fields.iter().position(|key| v.as_str() == Some(key.as_str())).unwrap_or(usize::MAX));
    *text = serde_json::to_string(&meta).map_err(|e| bad(CMD, e.to_string()))?;
    Ok(())
}
fn remove(q: &mut Sequence, id: TransitionId) -> Result<()> {
    let index = q.audio_crossfades.iter().position(|r| r.transition == id).ok_or_else(|| bad(CMD, "crossfade not found"))?;
    let row = q.audio_crossfades.remove(index);
    let track = q.audio_tracks.iter_mut().find(|t| t.transitions.iter().any(|r| r.id == id)).ok_or_else(|| bad(CMD, "transition missing"))?;
    let index = track.transitions.iter().position(|r| r.id == id).ok_or_else(|| bad(CMD, "transition missing"))?;
    let tr = track.transitions.remove(index);
    let a = tr.from.ok_or_else(|| bad(CMD, "outgoing missing"))?;
    let b = tr.to.ok_or_else(|| bad(CMD, "incoming missing"))?;
    side(track.item_mut(a).ok_or_else(|| bad(CMD, "outgoing missing"))?, false, row.outgoing.seconds, row.outgoing.linear, row.outgoing.effect_present)?;
    side(track.item_mut(b).ok_or_else(|| bad(CMD, "incoming missing"))?, true, row.incoming.seconds, row.incoming.linear, row.incoming.effect_present)?;
    for (id, saved) in [(a, &row.outgoing), (b, &row.incoming)] {
        let c = track.item_mut(id).ok_or_else(|| bad(CMD, "clip missing"))?;
        if let Some(target) = saved.effect_index
            && let Some(index) = c.effects.iter().position(|e| e.effect == FADE)
        {
            let effect = c.effects.remove(index);
            c.effects.insert(target.min(c.effects.len()), effect);
        }
    }
    restore_presence(track.item_mut(a).ok_or_else(|| bad(CMD, "outgoing missing"))?, false, &row.outgoing)?;
    restore_presence(track.item_mut(b).ok_or_else(|| bad(CMD, "incoming missing"))?, true, &row.incoming)?;
    Ok(())
}
pub(crate) fn set(s: &mut Session, params: &Value) -> Result<Value> {
    let i: Intent = serde_json::from_value(params.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    let qid = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let q = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let a = ClipId(i.outgoing);
    let b = ClipId(i.incoming);
    let (ta, ca) = q.find_item(a).ok_or_else(|| bad(CMD, "outgoing missing"))?;
    let (tb, cb) = q.find_item(b).ok_or_else(|| bad(CMD, "incoming missing"))?;
    if ta != tb || !q.audio_tracks.iter().any(|t| t.id == ta && !t.locked) {
        return Err(bad(CMD, "need two audio clips on the same unlocked track"));
    }
    let source_end = crate::media_duration(&s.project, &s.media, ca.item).ok_or_else(|| bad(CMD, "outgoing source duration unavailable"))?;
    let source_start = crate::media_start(&s.project, cb.item);
    s.edit("Set audio crossfade", move |p, _| {
        let existing: Vec<_> = {
            let q = p.sequence(qid).ok_or(EngineError::NoSequence)?;
            q.audio_tracks
                .iter()
                .flat_map(|t| &t.transitions)
                .filter(|tr| tr.from == Some(a) || tr.to == Some(b))
                .filter(|tr| q.audio_crossfades.iter().any(|row| row.transition == tr.id))
                .map(|tr| tr.id)
                .collect()
        };
        if i.remove {
            let id = *existing.first().ok_or_else(|| bad(CMD, "crossfade not found"))?;
            remove(p.sequence_mut(qid).ok_or(EngineError::NoSequence)?, id)?;
            return Ok(json!({"removed":true}));
        }
        let ms = i.duration_ms.filter(|n| (50..=5000).contains(n)).ok_or_else(|| bad(CMD, "duration must be 50..5000 milliseconds"))?;
        let curve = match i.curve.as_deref().unwrap_or("equal_power") {
            "linear" => "constant_gain",
            "equal_power" => "constant_power",
            _ => return Err(bad(CMD, "unknown crossfade curve")),
        };
        let id = TransitionId(p.alloc_id());
        let q = p.sequence_mut(qid).ok_or(EngineError::NoSequence)?;
        for old in existing {
            remove(q, old)?;
        }
        let track = q.audio_tracks.iter_mut().find(|t| t.id == ta).ok_or_else(|| bad(CMD, "audio track missing"))?;
        let index = track.items.iter().position(|c| c.id == a).ok_or_else(|| bad(CMD, "outgoing missing"))?;
        let ca = track.item(a).ok_or_else(|| bad(CMD, "outgoing missing"))?;
        let cb = track.item(b).ok_or_else(|| bad(CMD, "incoming missing"))?;
        let half = Tick::from_units(i64::from(ms), 2000);
        if track.items.get(index + 1).is_none_or(|c| c.id != b)
            || ca.end() != cb.start
            || half >= ca.duration
            || half >= cb.duration
            || ca.source_out() + half > source_end
            || cb.source_in - half < source_start
            || cb.start < half
        {
            return Err(bad(CMD, "crossfade needs neighboring clean-join clips and available handles"));
        }
        for c in [ca, cb] {
            if c.speed != 1.0 || c.reverse || c.source_end_offset.0 != 0 || c.link.is_some() || c.audio_stream != 0 || !c.source_channels.is_empty() {
                return Err(bad(CMD, "unproved crossfade source/layout/link profile"));
            }
        }
        let row = AudioCrossfade { transition: id, outgoing: original(ca, false)?, incoming: original(cb, true)? };
        let start = ca.end() - half;
        side(track.item_mut(a).ok_or_else(|| bad(CMD, "outgoing missing"))?, false, 0.0, false, false)?;
        side(track.item_mut(b).ok_or_else(|| bad(CMD, "incoming missing"))?, true, 0.0, false, false)?;
        track.transitions.push(Transition {
            id,
            effect: find_effect(curve).ok_or_else(|| bad(CMD, "transition definition missing"))?.instance(),
            start,
            duration: half + half,
            from: Some(a),
            to: Some(b),
            align: TransitionAlign::CenterAtCut,
            reverse: false,
        });
        track.transitions.sort_by_key(|tr| tr.start);
        q.audio_crossfades.push(row);
        AudioCrossfade::check_sequence(q).map_err(|e| bad(CMD, e))?;
        Ok(json!({"transitionId":format!("xf_{}", id.0)}))
    })
}
