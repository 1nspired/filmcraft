//! Atomic sequence-wide lift/extract with canonical component relationships.
//! Geometry is cut by the native edit algebra; no replacement cut is accepted.
use crate::{
    EngineError, Result, Session,
    commands::bad,
    poema_components::{neutral, own_links, save_links},
};
use filmcraft_project::{AudioWindow, ClipId, ComponentLink, ComponentLinks, TrackItem, TrackKind, link_tick};
use filmcraft_time::{Tick, TimeRange};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
const CMD: &str = "poema.exciseRange";
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Intent {
    start: String,
    end: String,
    ripple: bool,
    #[serde(default)]
    source_precision: bool,
}
fn tick(raw: &str) -> Result<Tick> {
    let n = raw.parse::<i64>().map_err(|_| bad(CMD, "need canonical nonnegative ticks"))?;
    if raw.len() > 32 || n.to_string() != raw || !(0..=Tick::MAX.0).contains(&n) {
        return Err(bad(CMD, "range outside native clock"));
    }
    Ok(Tick(n))
}
fn six(n: f64) -> Result<f64> {
    format!("{n:.6}").parse().map_err(|_| bad(CMD, "invalid saved seconds"))
}
fn saved_offset(n: i128) -> Result<String> {
    const MICRO: i128 = 254016;
    let rounded = if n < 0 { -((-n + MICRO / 2) / MICRO) * MICRO } else { ((n + MICRO / 2) / MICRO) * MICRO };
    let value = i64::try_from(rounded).map_err(|_| bad(CMD, "link offset overflow"))?;
    if value.unsigned_abs() > Tick::MAX.0 as u64 {
        return Err(bad(CMD, "link offset outside native clock"));
    }
    Ok(value.to_string())
}
// The saved audio record clock is the existing settleRecord law: retain a
// nearby sequence edge, otherwise keep six decimal seconds. Camera records
// remain whole frames. Only the explicit speech precision profile uses it.
fn saved_record(raw: Tick, rate: filmcraft_time::FrameRate) -> Result<Tick> {
    let edge = rate.snap_nearest(raw);
    if (raw.0 - edge.0).abs() < 254016 {
        return Ok(edge);
    }
    Ok(Tick((six(raw.seconds())? * 254016000000.0).round() as i64))
}
#[derive(Clone)]
struct Fragment {
    original: u64,
    old_start: Tick,
    old_end: Tick,
    clip: ClipId,
}
fn fades(original: &TrackItem, piece: &mut TrackItem, old_start: Tick, old_end: Tick) -> Result<()> {
    let head = (old_start - original.start).seconds();
    let tail = (original.end() - old_end).seconds();
    if let Some(effect) = original.effect("clip_audio_window") {
        let mut w = AudioWindow::from_effect(effect).ok_or_else(|| bad(CMD, "invalid source fade window"))?;
        let annotation = original
            .identity
            .as_ref()
            .and_then(|i| i.annotations.get("poema.editorial.v1"))
            .map(|v| serde_json::from_str::<Value>(v).map_err(|e| bad(CMD, e.to_string())))
            .transpose()?;
        let fields = annotation.as_ref().and_then(|a| a["fields"].as_array());
        let has = |key: &str| fields.is_some_and(|f| f.iter().any(|v| v == key));
        let mut elapsed = original.source_in.seconds() - w.in_source;
        let mut remaining = w.out_source - original.source_in.seconds();
        if head > 1e-6 {
            if has("fade_in_elapsed") {
                elapsed = six(elapsed + head)?;
            } else {
                w.input = six((w.input - head).max(0.0))?;
            }
        }
        if tail > 1e-6 {
            if has("fade_out_remaining") {
                remaining = six(remaining - head)?;
            } else {
                w.output = six((w.output - tail).max(0.0))?;
            }
        }
        w.in_source = piece.source_in.seconds() - elapsed;
        w.out_source = piece.source_in.seconds() + remaining;
        if !has("fade_in_elapsed") {
            w.in_source = piece.source_in.seconds();
        }
        if !has("fade_out_remaining") {
            w.out_source = piece.source_out().seconds();
        }
        piece.effects.retain(|e| e.effect != "clip_audio_window");
        piece.effects.push(w.effect().ok_or_else(|| bad(CMD, "invalid continued fade"))?);
    } else if let Some(effect) = original.effect("clip_audio_fades") {
        if !crate::poema_audio_fades::valid(effect) {
            return Err(bad(CMD, "unsupported fade envelope"));
        }
        let mut effect = effect.clone();
        for (key, cut) in [("in_seconds", head), ("out_seconds", tail)] {
            if cut > 1e-6 {
                let v = six((effect.f64_at(key, Tick::ZERO) - cut).max(0.0))?;
                effect.param_mut(key).ok_or_else(|| bad(CMD, "fade parameter missing"))?.value = filmcraft_project::ParamValue::Float(v);
            }
        }
        piece.effects.retain(|e| e.effect != "clip_audio_fades");
        piece.effects.push(effect);
    }
    Ok(())
}
pub(crate) fn excise(s: &mut Session, params: &Value) -> Result<Value> {
    let intent: Intent = serde_json::from_value(params.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    let (a, b) = (tick(&intent.start)?, tick(&intent.end)?);
    let seq = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    s.edit("Excise programme range", move |p, _| {
        let mut q = p.sequence(seq).ok_or(EngineError::NoSequence)?.clone();
        neutral(&q)?;
        if q.program_extent != Some(filmcraft_project::ProgramExtentPolicy::Poema) || q.all_tracks().map(|t| t.items.len()).sum::<usize>() > 512 {
            return Err(bad(CMD, "need bounded Poema programme extent"));
        }
        let rate = q.settings.frame_rate;
        let frame = rate.frame_duration();
        if b <= a || a.0 % frame.0 != 0 || b.0 % frame.0 != 0 || b > q.duration() {
            return Err(bad(CMD, "need whole-frame range within programme"));
        }
        if !q.program_transitions.is_empty() || !q.audio_crossfades.is_empty() {
            return Err(bad(CMD, "Cutting out a range with picture or audio transitions isn't supported."));
        }
        let old_links = own_links(p, seq)?;
        let observed = crate::poema_component_links::observed_offsets(p, seq)?;
        let range = TimeRange { start: a, duration: b - a };
        let duration = |_: filmcraft_project::ItemId| None;
        let start = |_: filmcraft_project::ItemId| Tick::ZERO;
        let mut next = p.next_id;
        let mut fragments = vec![];
        let mut context = filmcraft_edit::EditCtx { next_id: &mut next, media_duration: &duration, media_start: &start, min_duration: frame };
        for track in q.all_tracks_mut() {
            let touched = track.items.iter().any(|c| if intent.ripple { c.end() > a } else { c.start < b && c.end() > a });
            if track.locked && touched {
                return Err(bad(CMD, "range track is locked"));
            }
            let originals = std::mem::take(&mut track.items);
            for mut original in originals {
                if ((original.start.0 % frame.0 != 0 || original.duration.0 % frame.0 != 0)
                    && (!intent.source_precision
                        || track.kind != TrackKind::Audio
                        || (original.start.0 % frame.0 != 0 && original.start.0 % 254016 != 0)
                        || (original.duration.0 % frame.0 != 0 && original.duration.0 % 254016 != 0)))
                    || original.speed != 1.0
                    || original.reverse
                    || original.frame_hold.is_some()
                    || (!intent.source_precision && original.source_end_offset != Tick::ZERO)
                    || original.source_end_offset.0.unsigned_abs() > 508032
                    || !original.source_channels.is_empty()
                    || original.audio_stream != 0
                    || original.effects.iter().any(|e| e.is_animated())
                {
                    return Err(bad(CMD, "range needs normal-speed unmapped components without clip automation"));
                }
                // Speech tightening evaluates the actual continuous fade law,
                // not the legacy ordinary fade's millisecond start rounding.
                // Reuse the existing typed source window without inventing
                // continuation fields on the editorial document.
                if intent.source_precision
                    && track.kind == TrackKind::Audio
                    && let Some(e) = original.effect("clip_audio_fades")
                {
                    if !crate::poema_audio_fades::valid(e) {
                        return Err(bad(CMD, "invalid speech fade"));
                    }
                    let w = AudioWindow {
                        input: e.f64_at("in_seconds", Tick::ZERO),
                        output: e.f64_at("out_seconds", Tick::ZERO),
                        in_source: original.source_in.seconds(),
                        out_source: original.source_out().seconds(),
                        in_linear: e.param("in_linear").and_then(|p| p.value.as_bool()).unwrap_or(false),
                        out_linear: e.param("out_linear").and_then(|p| p.value.as_bool()).unwrap_or(false),
                    };
                    original.effects.retain(|e| e.effect != "clip_audio_fades");
                    original.effects.push(w.effect().ok_or_else(|| bad(CMD, "invalid speech fade window"))?);
                }
                let mut temp = track.clone();
                temp.items = vec![original.clone()];
                temp.items[0].link = None;
                filmcraft_edit::clear_track_range(&mut temp, range, &mut context, &mut HashMap::new());
                for mut piece in temp.items {
                    let (old_start, old_end) = (piece.start, piece.end());
                    if track.kind == TrackKind::Audio {
                        fades(&original, &mut piece, old_start, old_end)?;
                    }
                    if intent.ripple && piece.start >= b {
                        piece.start -= range.duration;
                    }
                    if intent.source_precision && track.kind == TrackKind::Audio {
                        let source_out = piece.source_out();
                        piece.start = saved_record(piece.start, rate)?;
                        piece.duration = saved_record(piece.duration, rate)?;
                        piece.set_source_out(source_out);
                    }
                    fragments.push(Fragment { original: original.id.0, old_start, old_end, clip: piece.id });
                    track.items.push(piece);
                }
            }
            track.items.sort_by_key(|c| c.start);
        }
        if intent.ripple {
            crate::poema_captions::ripple_foreign(p, seq, &mut q, a, a - b, &mut context)?;
        }
        p.next_id = next;
        let mut links = ComponentLinks { schema: 1, groups: vec![] };
        let mut taken: BTreeSet<String> = old_links.groups.iter().map(|g| g.id.clone()).collect();
        let mut claimed = BTreeSet::new();
        let original = p.sequence(seq).ok_or(EngineError::NoSequence)?.clone();
        for old in old_links.groups {
            // An untouched pair is transported, never re-registered by an
            // earlier range. Preserve its saved fields, including uncertainty.
            let intact = old.members.iter().all(|key| {
                let Ok(id) = key.parse().map(ClipId) else { return false };
                match (original.find_item(id), q.find_item(id)) {
                    (Some((ot, o)), Some((nt, c))) => {
                        ot == nt
                            && (o.item, o.source_in, o.duration, o.source_end_offset, o.speed)
                                == (c.item, c.source_in, c.duration, c.source_end_offset, c.speed)
                    }
                    _ => false,
                }
            });
            if intact && old.members.iter().any(|id| id.parse::<u64>().ok().is_some_and(|v| observed.contains_key(&ClipId(v)))) {
                for member in &old.members {
                    if let Ok(id) = member.parse::<u64>() {
                        claimed.insert(id);
                        // clear_track_range strips physical links before
                        // rebuilding fragments. Restore this intact group's
                        // old physical membership, never a new registration.
                        let physical = original.find_item(ClipId(id)).ok_or_else(|| bad(CMD, "carried linked component is missing"))?.1.link;
                        q.find_item_mut(ClipId(id)).ok_or_else(|| bad(CMD, "carried linked component disappeared"))?.1.link = physical;
                    }
                }
                links.groups.push(old);
                continue;
            }
            let picture = old.members.iter().find(|key| {
                fragments.iter().any(|f| {
                    f.original.to_string() == **key && q.find_item(f.clip).is_some_and(|(t, _)| q.track(t).is_some_and(|t| t.kind == TrackKind::Video))
                })
            });
            let Some(picture) = picture else { continue };
            let mut index = 0;
            for host in fragments.iter().filter(|f| f.original.to_string() == *picture) {
                let audio = old
                    .members
                    .iter()
                    .filter(|key| *key != picture)
                    .flat_map(|key| fragments.iter().filter(move |f| f.original.to_string() == *key))
                    .filter(|f| f.old_start.seconds() < host.old_end.seconds() - 1e-6 && f.old_end.seconds() > host.old_start.seconds() + 1e-6)
                    .collect::<Vec<_>>();
                if audio.is_empty() {
                    continue;
                }
                // Ambiguous double membership is not silently reassigned.
                if audio.iter().any(|f| claimed.contains(&f.clip.0)) {
                    return Err(bad(CMD, "overlapping link fragments require separate proof"));
                }
                let alias = if index == 0 {
                    old.id.clone()
                } else {
                    let mut n = 2;
                    while taken.contains(&format!("{}_{}", old.id, n)) {
                        n += 1;
                    }
                    format!("{}_{}", old.id, n)
                };
                taken.insert(alias.clone());
                let native = if index == 0 { old.native.clone() } else { p.alloc_id().to_string() };
                index += 1;
                let host_start = q.find_item(host.clip).ok_or_else(|| bad(CMD, "picture fragment missing"))?.1.start;
                let mut members = vec![host.clip.0.to_string()];
                let mut offsets = BTreeMap::from([(members[0].clone(), "0".into())]);
                let mut sync = offsets.clone();
                for f in audio {
                    let key = f.clip.0.to_string();
                    let old_key = f.original.to_string();
                    let shift = link_tick(&old.sync_offsets[&old_key]).map_err(|e| bad(CMD, e))?;
                    let c = q.find_item(f.clip).ok_or_else(|| bad(CMD, "sound fragment missing"))?.1;
                    offsets.insert(key.clone(), saved_offset(i128::from(c.start.0) - i128::from(host_start.0) - i128::from(shift.0))?);
                    sync.insert(key.clone(), shift.0.to_string());
                    members.push(key);
                    claimed.insert(f.clip.0);
                }
                let physical = native.parse().map_err(|_| bad(CMD, "invalid canonical link"))?;
                for key in &members {
                    let id = key.parse().map_err(|_| bad(CMD, "invalid member"))?;
                    q.find_item_mut(ClipId(id)).ok_or_else(|| bad(CMD, "fragment missing"))?.1.link = Some(physical);
                }
                links.groups.push(ComponentLink { native, id: alias, members, offsets, sync_offsets: sync, provenance: old.provenance.clone() });
            }
        }
        q.check().map_err(EngineError::Other)?;
        *p.sequence_mut(seq).ok_or(EngineError::NoSequence)? = q;
        if p.item(seq).is_some_and(|i| i.metadata.contains_key(filmcraft_project::COMPONENT_LINKS_KEY)) || !links.groups.is_empty() {
            save_links(p, seq, &links)?;
        }
        Ok(json!({"fragments":fragments.iter().map(|f|json!({"original":f.original,"clip":f.clip.0})).collect::<Vec<_>>()}))
    })
}
