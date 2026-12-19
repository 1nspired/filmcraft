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
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CalibrationPart {
    clip: u64,
    source_in: String,
    source_out: String,
    start: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Calibration {
    parts: Vec<CalibrationPart>,
    drift_ten_millionths: i32,
}
/// Apply accepted acoustic measurements in place. The source-clock planner
/// supplies source addresses; native owns effective speed, duration, overlap
/// checking and the single undo record. Ids, carriers and other clips survive.
pub(crate) fn calibrate(s: &mut Session, params: &Value) -> Result<Value> {
    const COMMAND: &str = "poema.calibrateAudioTake";
    let request: Calibration = serde_json::from_value(params.clone()).map_err(|e| bad(COMMAND, e.to_string()))?;
    if request.parts.is_empty() || request.parts.len() > 128 || request.drift_ten_millionths.unsigned_abs() > 10000 {
        return Err(bad(COMMAND, "need 1..128 recorder clips and at most 1000 ppm drift"));
    }
    let sequence = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let mut seen = BTreeSet::new();
    let mut parts = Vec::new();
    for part in request.parts {
        if !seen.insert(part.clip) {
            return Err(bad(COMMAND, "duplicate recorder clip"));
        }
        let input = tick(&part.source_in)?;
        let output = tick(&part.source_out)?;
        let start = tick(&part.start)?;
        if input >= output {
            return Err(bad(COMMAND, "nonpositive recorder source interval"));
        }
        let id = filmcraft_project::ClipId(part.clip);
        let (_, clip) = s.active_sequence().ok_or(EngineError::NoSequence)?.find_item(id).ok_or_else(|| bad(COMMAND, "recorder clip missing"))?;
        let media = s.project.item(clip.item).and_then(|i| i.as_media()).ok_or_else(|| bad(COMMAND, "recorder source missing"))?;
        if media.offline
            || media.interpret.frame_rate.is_some()
            || media.interpret.audio_channels.is_some()
            || input < crate::media_start(&s.project, clip.item)
            || (crate::media_duration(&s.project, &s.media, clip.item).is_some_and(|d| output > d)
                || crate::media_duration(&s.project, &s.media, clip.item).is_none() && media.info.kind != filmcraft_media::MediaKind::Synthetic)
        {
            return Err(bad(COMMAND, "recorder source interval outside online handles"));
        }
        parts.push((id, input, output, start));
    }
    s.edit("Calibrate recorder take", move |p, _| {
        let mut q = p.sequence(sequence).ok_or(EngineError::NoSequence)?.clone();
        neutral(&q)?;
        if !q.audio_crossfades.is_empty() || !q.program_transitions.is_empty() {
            return Err(bad(COMMAND, "calibration transitions need their preservation proof"));
        }
        let speed = 1.0 + f64::from(request.drift_ten_millionths) / 1e7;
        for (id, input, output, start) in &parts {
            let (track_id, clip) = q.find_item(*id).ok_or_else(|| bad(COMMAND, "recorder clip missing"))?;
            let track = q.track(track_id).ok_or_else(|| bad(COMMAND, "recorder track missing"))?;
            if track.kind != TrackKind::Audio
                || track.locked
                || clip.link.is_some()
                || clip.group.is_some()
                || !clip.markers.is_empty()
                || clip.reverse
                || clip.frame_hold.is_some()
                || clip.multicam.is_some()
                || clip.essential.is_some()
                || clip.audio_stream != 0
                || !clip.source_channels.is_empty()
            {
                return Err(bad(COMMAND, "need unlinked ordinary recorder sound on an unlocked track"));
            }
            let duration = settle((output.0 - input.0) as f64 / TICKS_PER_SECOND as f64 / speed, q.settings.frame_rate)?;
            let end = settle((start.0 + duration.0) as f64 / TICKS_PER_SECOND as f64, q.settings.frame_rate)?;
            if duration <= Tick::ZERO || end <= *start || end > Tick::MAX {
                return Err(bad(COMMAND, "nonpositive recorder placement"));
            }
            let (_, clip) = q.find_item_mut(*id).ok_or_else(|| bad(COMMAND, "recorder clip disappeared"))?;
            clip.start = *start;
            clip.source_in = *input;
            clip.duration = end - *start;
            clip.speed = speed;
            clip.set_source_out(*output);
        }
        q.check().map_err(EngineError::Other)?;
        *p.sequence_mut(sequence).ok_or(EngineError::NoSequence)? = q;
        Ok(json!({"clips":parts.iter().map(|(id,_,_,_)|id.0).collect::<Vec<_>>(), "driftTenMillionths":request.drift_ten_millionths}))
    })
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

#[cfg(test)]
mod calibration_tests {
    use super::*;
    use filmcraft_project::{ClipId, ClipIdentity, HandoffSpan, ItemId, SequenceSettings};
    use filmcraft_time::FrameRate;
    use std::sync::Arc;
    fn fixture() -> (Session, ItemId, u64) {
        let mut s = Session::default();
        let (mut p, _) = crate::demo::demo_project(&s.media);
        let source = p.items.values().find(|i| i.name == "Bars and Tone").unwrap().id;
        let sequence = p.new_sequence("Own calibration fixture", SequenceSettings { frame_rate: FrameRate::FPS_24, ..Default::default() }, 1, 1, None);
        s.project = Arc::new(p);
        s.state.active_sequence = Some(sequence);
        s.state.open_sequences = vec![sequence];
        let track = s.active_sequence().unwrap().audio_tracks[0].id.0;
        let reply = s.execute("poema.insertComponents", json!({"item":source.0,"video":false,"audio":true,"audioTrack":track,"sourceIn":TICKS_PER_SECOND.to_string(),"sourceOut":(4*TICKS_PER_SECOND).to_string(),"start":TICKS_PER_SECOND.to_string()})).unwrap();
        let id = reply["audio"].as_u64().unwrap();
        let c = Arc::make_mut(&mut s.project).sequence_mut(sequence).unwrap().find_item_mut(ClipId(id)).unwrap().1;
        c.identity = Some(Box::new(ClipIdentity {
            id: "own-calibration-bite".into(),
            parent: None,
            annotations: Default::default(),
            protection: Some("human".into()),
            handoff_spans: vec![HandoffSpan {
                carrier: "poema:sel:own-calibration".into(),
                source_in: Tick(TICKS_PER_SECOND),
                source_out: Tick(4 * TICKS_PER_SECOND),
            }],
            handoff_offset: Tick::ZERO,
        }));
        (s, sequence, id)
    }
    fn request(id: u64, drift: i32) -> Value {
        json!({"parts":[{"clip":id,"sourceIn":(TICKS_PER_SECOND+TICKS_PER_SECOND/4).to_string(),"sourceOut":(4*TICKS_PER_SECOND).to_string(),"start":TICKS_PER_SECOND.to_string()}],"driftTenMillionths":drift})
    }
    #[test]
    fn calibration_keeps_identity_and_other_items_with_one_undo_and_ordered_journal() {
        for drift in [-1200, 0, 1700] {
            let (mut s, sequence, id) = fixture();
            let before = s.project.clone();
            let depth = s.history.undo.len();
            let (_, events, _lease) = s.command_journal.subscribe().unwrap();
            let reply = s.execute("poema.calibrateAudioTake", request(id, drift)).unwrap();
            assert_eq!(reply["clips"], json!([id]));
            let c = s.project.sequence(sequence).unwrap().find_item(ClipId(id)).unwrap().1;
            let old = before.sequence(sequence).unwrap().find_item(ClipId(id)).unwrap().1;
            assert_eq!(c.identity, old.identity);
            assert_eq!(c.source_in, Tick(TICKS_PER_SECOND + TICKS_PER_SECOND / 4));
            assert_eq!(c.source_out(), Tick(4 * TICKS_PER_SECOND));
            assert_eq!(c.speed, 1.0 + f64::from(drift) / 1e7);
            let expected_micros = match drift {
                -1200 => 2_750_330,
                0 => 2_750_000,
                1700 => 2_749_533,
                _ => unreachable!(),
            };
            assert_eq!(c.duration, Tick(expected_micros * 254016));
            let mut expected = old.clone();
            expected.source_in = c.source_in;
            expected.speed = c.speed;
            expected.duration = c.duration;
            expected.set_source_out(c.source_out());
            assert_eq!(*c, expected);
            for (key, item) in &before.items {
                if *key != sequence {
                    assert_eq!(s.project.items[key], *item);
                }
            }
            assert_eq!(s.history.undo.len(), depth + 1);
            assert_eq!(events.try_recv().unwrap()["command"], "poema.calibrateAudioTake");
            let after = s.project.clone();
            s.execute("edit.undo", json!({})).unwrap();
            assert_eq!(s.project, before);
            s.execute("edit.redo", json!({})).unwrap();
            assert_eq!(s.project, after);
            let bytes = filmcraft_format::try_encode_with_history(&s.project, None, None, false).unwrap();
            assert_eq!(filmcraft_format::decode(&bytes).unwrap().project, *s.project);
        }
    }
    #[test]
    fn calibration_refuses_a_bad_suffix_lock_or_duplicate_without_any_successful_prefix() {
        for fault in ["duplicate", "missing", "locked", "range", "wide-drift", "foreign-field", "overlap", "picture-suffix"] {
            let (mut s, sequence, id) = fixture();
            let mut params = request(id, 100);
            match fault {
                "duplicate" => {
                    let part = params["parts"][0].clone();
                    params["parts"].as_array_mut().unwrap().push(part);
                }
                "missing" => {
                    let mut part = params["parts"][0].clone();
                    part["clip"] = json!(999999);
                    params["parts"].as_array_mut().unwrap().push(part);
                }
                "locked" => Arc::make_mut(&mut s.project).sequence_mut(sequence).unwrap().audio_tracks[0].locked = true,
                "range" => params["parts"][0]["sourceOut"] = json!("0"),
                "wide-drift" => params["driftTenMillionths"] = json!(10001),
                "foreign-field" => params["replacementTimeline"] = json!({}),
                "overlap" | "picture-suffix" => {
                    let item = s.project.sequence(sequence).unwrap().find_item(ClipId(id)).unwrap().1.item;
                    let q = s.active_sequence().unwrap();
                    let lane = if fault == "overlap" { q.audio_tracks[0].id } else { q.video_tracks[0].id };
                    let other=s.execute("poema.insertComponents",json!({"item":item.0,"video":fault=="picture-suffix","audio":fault=="overlap","videoTrack":lane.0,"audioTrack":lane.0,"position":0,"sourceIn":"0","sourceOut":TICKS_PER_SECOND.to_string(),"start":(8*TICKS_PER_SECOND).to_string(),"durationFrames":24})).unwrap();
                    if fault == "overlap" {
                        params["parts"][0]["start"] = json!((8 * TICKS_PER_SECOND + TICKS_PER_SECOND / 2).to_string());
                    } else {
                        let mut part = params["parts"][0].clone();
                        part["clip"] = other["video"].clone();
                        params["parts"].as_array_mut().unwrap().push(part);
                    }
                }
                _ => unreachable!(),
            }
            let before = s.project.clone();
            let depth = s.history.undo.len();
            let (_, events, _lease) = s.command_journal.subscribe().unwrap();
            assert!(s.execute("poema.calibrateAudioTake", params).is_err(), "{fault}");
            assert_eq!(s.project, before, "{fault}");
            assert_eq!(s.history.undo.len(), depth, "{fault}");
            assert!(events.try_recv().is_err(), "{fault}");
        }
    }
}
