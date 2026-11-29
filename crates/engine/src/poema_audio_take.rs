//! Original @1nspired recorder-take command. The host's unchanged BWF planner
//! supplies source addresses, not a replacement cut. Native owns removal,
//! interval union, overwrite, source clock, clone/check, journal and Undo.
use crate::{
    EngineError, Result, Session,
    commands::bad,
    poema_components::{neutral, overwrite_ranges, own_links, save_links},
};
use filmcraft_project::{ItemId, TrackId, TrackKind};
use filmcraft_time::{TICKS_PER_SECOND, Tick, TimeRange};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;
const CMD: &str = "poema.insertAudioTake";
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Part {
    item: u64,
    source_in: String,
    source_out: String,
    start: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Intent {
    track: u64,
    parts: Vec<Part>,
    drift_ten_millionths: i32,
}
fn tick(text: &str) -> Result<Tick> {
    let value = text.parse::<i64>().map_err(|_| bad(CMD, "need canonical nonnegative ticks"))?;
    if text.len() > 32 || value.to_string() != text || !(0..=Tick::MAX.0).contains(&value) {
        return Err(bad(CMD, "point outside native clock"));
    }
    Ok(Tick(value))
}
fn settle(value: f64, rate: filmcraft_time::FrameRate) -> Result<Tick> {
    if !value.is_finite() || value < 0.0 || value * TICKS_PER_SECOND as f64 > Tick::MAX.0 as f64 {
        return Err(bad(CMD, "duration outside native clock"));
    }
    let raw = Tick((value * TICKS_PER_SECOND as f64).round() as i64);
    let edge = rate.snap_nearest(raw);
    if (raw.0 - edge.0).abs() < 254016 {
        return Ok(edge);
    }
    Ok(Tick((value * 1e6).round() as i64 * 254016))
}
pub(crate) fn insert(s: &mut Session, params: &Value) -> Result<Value> {
    let request: Intent = serde_json::from_value(params.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    if request.parts.is_empty() || request.parts.len() > 128 || request.drift_ten_millionths.unsigned_abs() > 10000 {
        return Err(bad(CMD, "need 1..128 recorder parts and at most 1000 ppm drift"));
    }
    let sequence = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let mut ids = BTreeSet::new();
    let mut parts = vec![];
    for part in &request.parts {
        let item = ItemId(part.item);
        if !ids.insert(item) {
            return Err(bad(CMD, "duplicate recorder part"));
        }
        let media = s.project.item(item).and_then(|i| i.as_media()).ok_or_else(|| bad(CMD, "recorder source missing"))?;
        if media.offline || media.interpret.frame_rate.is_some() || media.interpret.audio_channels.is_some() || !s.project.source_streams(item).1 {
            return Err(bad(CMD, "need available uninterpreted sound"));
        }
        let input = tick(&part.source_in)?;
        let output = tick(&part.source_out)?;
        let start = tick(&part.start)?;
        if output <= input
            || input < crate::media_start(&s.project, item)
            || (crate::media_duration(&s.project, &s.media, item).is_some_and(|d| output > d)
                || crate::media_duration(&s.project, &s.media, item).is_none() && media.info.kind != filmcraft_media::MediaKind::Synthetic)
        {
            return Err(bad(CMD, "recorder source interval outside handles"));
        }
        parts.push((item, input, output, start));
    }
    s.edit("Restore recorder take", move |p, _| {
        let mut q = p.sequence(sequence).ok_or(EngineError::NoSequence)?.clone(); neutral(&q)?;
        if !q.audio_crossfades.is_empty() || !q.program_transitions.is_empty() { return Err(bad(CMD, "take transitions need their preservation proof")); }
        let track = TrackId(request.track);
        if q.track(track).is_none_or(|t| t.kind != TrackKind::Audio || t.locked) { return Err(bad(CMD, "audio destination missing or locked")); }
        let mut links = own_links(p, sequence)?;
        let mut removed = vec![];
        for t in &mut q.audio_tracks {
            if t.items.iter().any(|c| ids.contains(&c.item)) && (t.locked || t.items.iter().any(|c| ids.contains(&c.item) && c.link.is_some())) { return Err(bad(CMD, "locked or linked old take needs its preservation proof")); }
            t.items.retain(|c| { if ids.contains(&c.item) { removed.push(c.id.0); false } else { true } });
        }
        let speed = 1.0 + f64::from(request.drift_ten_millionths) / 1e7;
        let mut created = vec![]; let mut ranges: Vec<(Tick, Tick)> = vec![];
        for (item, input, output, start) in parts {
            let duration = settle((output - input).0 as f64 / TICKS_PER_SECOND as f64 / speed, q.settings.frame_rate)?;
            let start = settle(start.0 as f64 / TICKS_PER_SECOND as f64, q.settings.frame_rate)?;
            let end = settle((start + duration).0 as f64 / TICKS_PER_SECOND as f64, q.settings.frame_rate)?;
            if duration <= Tick::ZERO || end <= start || end > Tick::MAX { return Err(bad(CMD, "nonpositive recorder placement")); }
            if ranges.last().is_some_and(|(_, old_end)| start < *old_end) { return Err(bad(CMD, "recorder parts overlap after source-clock settlement")); }
            let mut c = p.make_track_item(item, TrackKind::Audio, start, TimeRange::new(input, output-input), q.settings.frame_rate).ok_or_else(|| bad(CMD, "cannot construct recorder sound"))?;
            c.duration = end-start; c.speed = speed; c.set_source_out(output);
            ranges.push((start, end)); created.push(c);
        }
        // The legacy overwrite joins ranges within 1.1 ms, once, before any
        // neighbour is carved. Do the same in ticks and keep one receipt per
        // original neighbour (even when a take has several separated parts).
        let mut union: Vec<(Tick, Tick)> = vec![];
        for (start, end) in &ranges {
            if let Some(last) = union.last_mut() && start.0 <= last.1.0 + 279417600 { last.1 = last.1.max(*end); continue; }
            union.push((*start, *end));
        }
        let mut next = p.next_id;
        let overwritten = overwrite_ranges(&mut q, &mut links, track, &union, &mut next)?; p.next_id = next;
        let made = created.iter().map(|c| json!({"clip":c.id.0,"item":c.item.0})).collect::<Vec<_>>();
        let target = q.track_mut(track).ok_or_else(|| bad(CMD, "audio destination missing"))?;
        target.items.extend(created); target.items.sort_by_key(|c| c.start);
        q.check().map_err(|e| bad(CMD, e))?;
        *p.sequence_mut(sequence).ok_or(EngineError::NoSequence)? = q;
        if !links.groups.is_empty() || p.item(sequence).is_some_and(|i| i.metadata.contains_key(filmcraft_project::COMPONENT_LINKS_KEY)) { save_links(p, sequence, &links)?; }
        Ok(json!({"created":made,"removed":removed,"overwrites":overwritten,"audioStart":union[0].0.0.to_string(),"audioEnd":union[union.len()-1].1.0.to_string()}))
    })
}
