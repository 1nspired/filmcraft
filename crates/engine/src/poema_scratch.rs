//! Original @1nspired scratch mask. Classification stays in Poema. This
//! ordinary engine command owns splitting, source clocks, envelopes and links.
use crate::{
    EngineError, Result, Session,
    commands::bad,
    poema_components::{neutral, own_links, save_links},
};
use filmcraft_project::{AudioWindow, ClipId, TrackKind, link_address, link_tick};
use filmcraft_time::{TICKS_PER_SECOND, Tick};
use serde::Deserialize;
use serde_json::{Value, json};
const CMD: &str = "poema.isolateScratch";
pub(crate) const KEY: &str = "poema.scratchIsolation.v1";
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Span {
    start: String,
    end: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Intent {
    clips: Vec<u64>,
    keep: Vec<Span>,
    scope_in: Option<String>,
    scope_out: Option<String>,
    fade: f64,
    event: String,
}
fn tick(s: &str) -> Result<Tick> {
    let n = s.parse::<i64>().map_err(|_| bad(CMD, "need canonical tick strings"))?;
    if s.len() > 32 || n.to_string() != s || !(Tick::MIN.0..=Tick::MAX.0).contains(&n) {
        return Err(bad(CMD, "point outside native clock"));
    }
    Ok(Tick(n))
}
fn six(value: f64) -> Result<f64> {
    format!("{value:.6}").parse().map_err(|_| bad(CMD, "invalid saved seconds"))
}
fn settled(value: f64, rate: filmcraft_time::FrameRate, source: bool) -> Result<Tick> {
    if !value.is_finite() || value.abs() > Tick::MAX.seconds() {
        return Err(bad(CMD, "point outside native clock"));
    }
    let raw = Tick((value * TICKS_PER_SECOND as f64).round() as i64);
    let edge = rate.snap_nearest(raw);
    if (value - edge.seconds()).abs() < 1e-6 {
        return Ok(edge);
    }
    Ok(if source { raw } else { Tick((six(value)? * TICKS_PER_SECOND as f64).round() as i64) })
}
fn window(c: &filmcraft_project::TrackItem) -> Result<AudioWindow> {
    if let Some(effect) = c.effect("clip_audio_window") {
        return AudioWindow::from_effect(effect).ok_or_else(|| bad(CMD, "unsupported source fade window"));
    }
    let old = c.effect("clip_audio_fades");
    if old.is_some_and(|e| !crate::poema_audio_fades::valid(e)) {
        return Err(bad(CMD, "unsupported fade envelope"));
    }
    Ok(AudioWindow {
        input: old.map_or(0.0, |e| e.f64_at("in_seconds", Tick::ZERO)),
        output: old.map_or(0.0, |e| e.f64_at("out_seconds", Tick::ZERO)),
        in_source: c.source_in.seconds(),
        out_source: c.source_out().seconds(),
        in_linear: old.and_then(|e| e.param("in_linear")).and_then(|p| p.value.as_bool()).unwrap_or(false),
        out_linear: old.and_then(|e| e.param("out_linear")).and_then(|p| p.value.as_bool()).unwrap_or(false),
    })
}
pub(crate) fn isolate(s: &mut Session, params: &Value) -> Result<Value> {
    let i: Intent = serde_json::from_value(params.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    if i.clips.is_empty()
        || i.clips.len() > 32
        || i.keep.is_empty()
        || i.keep.len() > 64
        || !i.fade.is_finite()
        || !(0.0..=5.0).contains(&i.fade)
        || six(i.fade)? != i.fade
        || i.event.is_empty()
        || i.event.len() > 128
    {
        return Err(bad(CMD, "need bounded clip/range/fade/event intent"));
    }
    let scope_in = i.scope_in.as_deref().map(tick).transpose()?;
    let scope_out = i.scope_out.as_deref().map(tick).transpose()?;
    let mut keep = vec![];
    for r in &i.keep {
        let a = tick(&r.start)?.max(scope_in.unwrap_or(Tick::MIN));
        let b = tick(&r.end)?.min(scope_out.unwrap_or(Tick::MAX));
        if b.seconds() > a.seconds() + 0.001 {
            keep.push((a, b));
        }
    }
    keep.sort_by_key(|r| r.0);
    if keep.is_empty() || keep.windows(2).any(|r| r[1].0 <= r[0].1) {
        return Err(bad(CMD, "need nonempty disjoint merged ranges"));
    }
    let seq = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    s.edit("Isolate camera scratch", move |p, _| {
        let mut q = p.sequence(seq).ok_or(EngineError::NoSequence)?.clone();
        neutral(&q)?;
        if !q.audio_crossfades.is_empty() || !q.program_transitions.is_empty() {
            return Err(bad(CMD, "scratch transitions need their combined proof"));
        }
        let mut links = own_links(p, seq)?;
        let mut records = vec![];
        let mut count = 0;
        let mut kept = 0;
        let mut muted = 0;
        let mut seen = std::collections::BTreeSet::new();
        for address in &i.clips {
            if !seen.insert(*address) {
                return Err(bad(CMD, "duplicate scratch address"));
            }
            let id = ClipId(*address);
            let (track, original) = q.find_item(id).map(|(t, c)| (t, c.clone())).ok_or_else(|| bad(CMD, "scratch source missing"))?;
            if q.track(track).is_none_or(|t| t.kind != TrackKind::Audio || t.locked)
                || original.speed != 1.0
                || original.reverse
                || original.frame_hold.is_some()
                || original.source_end_offset != Tick::ZERO
                || !original.source_channels.is_empty()
                || original.audio_stream != 0
                || original.effects.iter().any(|e| e.is_animated())
            {
                return Err(bad(CMD, "need an unlocked normal-speed default scratch component"));
            }
            let identity = original.identity.as_ref().ok_or_else(|| bad(CMD, "scratch component has no editorial identity"))?;
            let opaque = identity
                .annotations
                .get("poema.editorial.v1")
                .map(|raw| serde_json::from_str::<Value>(raw).map_err(|e| bad(CMD, e.to_string())))
                .transpose()?;
            let old_intent = opaque.as_ref().and_then(|a| a.get("props")).and_then(|p| p.get("scratch_isolation"));
            let was_isolated =
                identity.annotations.contains_key(KEY) || old_intent.is_some_and(|v| !v.is_null() && v != &json!(false) && v != &json!(0) && v != &json!(""));
            let original_window = window(&original)?;
            let start = original.start;
            let end = original.end();
            let mut boundaries = keep
                .iter()
                .flat_map(|(a, b)| [*a, *b])
                .chain(scope_in)
                .chain(scope_out)
                .filter(|at| at.seconds() > start.seconds() + 0.2 && at.seconds() < end.seconds() - 0.2)
                .collect::<Vec<_>>();
            boundaries.sort();
            let mut selected: Vec<Tick> = vec![];
            for at in boundaries {
                if selected.last().is_none_or(|prior| at.seconds() - prior.seconds() >= 0.2) {
                    selected.push(at);
                }
            }
            if selected.last().is_some_and(|last| end.seconds() - last.seconds() < 0.2) {
                selected.pop();
            }
            let points = std::iter::once(start).chain(selected).chain(std::iter::once(end)).collect::<Vec<_>>();
            let source_rate = p.item(original.item).ok_or_else(|| bad(CMD, "scratch media missing"))?.frame_rate();
            let mut fragments = vec![];
            let mut piece_records = vec![];
            for pair in points.windows(2) {
                count += 1;
                if count > 128 {
                    return Err(bad(CMD, "scratch mask exceeds 128 fragments"));
                }
                let (a, b) = (pair[0], pair[1]);
                let mid = (a.seconds() + b.seconds()) / 2.0;
                let in_scope = scope_in.is_none_or(|v| mid >= v.seconds() - 0.001) && scope_out.is_none_or(|v| mid < v.seconds() + 0.001);
                let hit = in_scope.then(|| keep.iter().find(|(a, b)| mid >= a.seconds() - 0.001 && mid < b.seconds() + 0.001)).flatten();
                let mut c = original.clone();
                if !fragments.is_empty() {
                    c.id = ClipId(p.alloc_id());
                    if let Some(identity) = &mut c.identity {
                        identity.parent = Some(identity.id.clone());
                        identity.id = format!("clip-{}", c.id.0);
                    }
                }
                c.source_in = settled(original.source_in.seconds() + (a.seconds() - start.seconds()), source_rate, true)?;
                let source_out = settled(original.source_in.seconds() + (b.seconds() - start.seconds()), source_rate, true)?;
                c.start = settled(a.seconds(), q.settings.frame_rate, false)?;
                let duration = settled((source_out - c.source_in).seconds(), q.settings.frame_rate, false)?;
                let final_end = settled((c.start + duration).seconds(), q.settings.frame_rate, false)?;
                c.duration = final_end - c.start;
                c.set_source_out(source_out);
                let mut w = original_window;
                let mut input_phase = w.input > 0.0;
                let mut output_phase = w.output > 0.0;
                if input_phase {
                    let phase = six((original.source_in.seconds() - w.in_source) + (a.seconds() - start.seconds()))?;
                    w.in_source = c.source_in.seconds() - phase;
                }
                if output_phase {
                    let phase = six((w.out_source - original.source_in.seconds()) - (a.seconds() - start.seconds()))?;
                    w.out_source = c.source_in.seconds() + phase;
                }
                if in_scope {
                    c.enabled = hit.is_some() && (original.enabled || was_isolated);
                    if hit.is_some() && i.fade > 0.0 {
                        let (left, right) = hit.ok_or_else(|| bad(CMD, "scratch range disappeared"))?;
                        w.input = i.fade;
                        w.output = i.fade;
                        w.in_source = c.source_in.seconds() - six((a.seconds() - left.seconds()).max(0.0))?;
                        w.out_source = c.source_in.seconds() + six((right.seconds() - a.seconds()).max(0.0))?;
                        input_phase = true;
                        output_phase = true;
                    } else {
                        w.input = 0.0;
                        w.output = 0.0;
                        input_phase = false;
                        output_phase = false;
                    }
                    c.identity
                        .as_mut()
                        .ok_or_else(|| bad(CMD, "scratch identity disappeared"))?
                        .annotations
                        .insert(KEY.into(), json!({"schema":1,"event":i.event,"kept":hit.is_some()}).to_string());
                    if c.enabled {
                        kept += 1;
                    } else {
                        muted += 1;
                    }
                }
                c.effects.retain(|e| !matches!(e.effect.as_str(), "clip_audio_fades" | "clip_audio_window"));
                if input_phase || output_phase || w.in_linear || w.out_linear {
                    c.effects.push(w.effect().ok_or_else(|| bad(CMD, "invalid source fade window"))?);
                }
                piece_records.push(json!({"clip":c.id.0,"inScope":in_scope,"kept":hit.is_some(),"inputPhase":input_phase,"outputPhase":output_phase}));
                fragments.push(c);
            }
            if let Some(native) = original.link {
                let group =
                    links.groups.iter_mut().find(|g| g.native == native.to_string()).ok_or_else(|| bad(CMD, "scratch canonical relationship missing"))?;
                let key = original.id.0.to_string();
                let sync = link_tick(group.sync_offsets.get(&key).ok_or_else(|| bad(CMD, "scratch sync intent missing"))?).map_err(|e| bad(CMD, e))?;
                let host = group
                    .members
                    .iter()
                    .filter_map(|id| link_address(id).ok())
                    .filter_map(|id| q.find_item(ClipId(id)))
                    .find(|(t, _)| q.track(*t).is_some_and(|t| t.kind == TrackKind::Video))
                    .map(|(_, c)| c.start)
                    .ok_or_else(|| bad(CMD, "scratch picture missing"))?;
                for c in &fragments {
                    let key = c.id.0.to_string();
                    if !group.members.contains(&key) {
                        group.members.push(key.clone());
                    }
                    group.sync_offsets.insert(key.clone(), sync.0.to_string());
                    let offset = six((c.start - host - sync).seconds())?;
                    group.offsets.insert(key, ((offset * TICKS_PER_SECOND as f64).round() as i64).to_string());
                }
            }
            let target = q.track_mut(track).ok_or_else(|| bad(CMD, "scratch track missing"))?;
            let at = target.items.iter().position(|c| c.id == id).ok_or_else(|| bad(CMD, "scratch component disappeared"))?;
            target.items.splice(at..at + 1, fragments);
            records.push(json!({"original":address,"pieces":piece_records}));
        }
        q.check().map_err(|e| bad(CMD, e))?;
        *p.sequence_mut(seq).ok_or(EngineError::NoSequence)? = q;
        if !links.groups.is_empty() || p.item(seq).is_some_and(|v| v.metadata.contains_key(filmcraft_project::COMPONENT_LINKS_KEY)) {
            save_links(p, seq, &links)?;
        }
        Ok(json!({"records":records,"pieces":count,"kept":kept,"muted":muted}))
    })
}
