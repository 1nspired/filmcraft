//! Atomic picture/audio materialization using the ordinary native project,
//! source constructors, clone/check, journal and Undo. No JSON cut executor.
use crate::{EngineError, Result, Session, commands::bad};
use filmcraft_project::{
    ClipId, ComponentLink, ComponentLinks, ItemId, ItemKind, Sequence, TrackId, TrackItem, TrackKind, link_address, link_tick, resolve_auto_points,
};
use filmcraft_time::{Tick, TimeRange};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
const CMD: &str = "poema.insertComponents";
const EPS: i64 = 279417600; // TRACK_GEOMETRY_EPS = 0.0011 seconds, exact ticks.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Intent {
    item: u64,
    video: bool,
    audio: bool,
    video_track: Option<u64>,
    audio_track: Option<u64>,
    position: Option<usize>,
    source_in: String,
    source_out: String,
    duration_frames: Option<u64>,
    /// Saved-audio record clock, independent of its exact source edges.
    record_end: Option<String>,
    #[serde(default = "normal_speed")]
    speed_milli: u16,
    start: Option<String>,
    clock: Option<String>,
    link_id: Option<String>,
    #[serde(default)]
    channels: Vec<u16>,
}
fn normal_speed() -> u16 {
    1000
}
fn tick(text: &str) -> Result<Tick> {
    if text.len() > 32 {
        return Err(bad(CMD, "tick string exceeds its bound"));
    }
    let n = text.parse::<i64>().map_err(|_| bad(CMD, "need canonical nonnegative decimal ticks"))?;
    if !(0..=Tick::MAX.0).contains(&n) || n.to_string() != text {
        return Err(bad(CMD, "tick outside native range"));
    }
    Ok(Tick(n))
}
fn plus(a: Tick, b: Tick) -> Result<Tick> {
    a.0.checked_add(b.0).filter(|n| (0..=Tick::MAX.0).contains(n)).map(Tick).ok_or_else(|| bad(CMD, "record interval outside native range"))
}
pub(super) fn own_links(p: &filmcraft_project::Project, id: ItemId) -> Result<ComponentLinks> {
    let state = ComponentLinks::read(p, id).map_err(|e| bad(CMD, e))?.unwrap_or(ComponentLinks { schema: 1, groups: vec![] });
    state.check(p.sequence(id).ok_or(EngineError::NoSequence)?).map_err(|e| bad(CMD, e))?;
    Ok(state)
}
pub(super) fn save_links(p: &mut filmcraft_project::Project, id: ItemId, links: &ComponentLinks) -> Result<()> {
    let raw = serde_json::to_string(links).map_err(|e| bad(CMD, e.to_string()))?;
    if raw.len() > 65536 {
        return Err(bad(CMD, "canonical links exceed 64 KiB"));
    }
    links.check(p.sequence(id).ok_or(EngineError::NoSequence)?).map_err(|e| bad(CMD, e))?;
    p.item_mut(id).ok_or(EngineError::NoSequence)?.metadata.insert(filmcraft_project::COMPONENT_LINKS_KEY.into(), raw);
    Ok(())
}
pub(super) fn neutral(q: &Sequence) -> Result<()> {
    if q.all_tracks().any(|t| {
        !t.transitions.is_empty() || t.items.iter().any(|c| c.group.is_some() || !c.markers.is_empty() || c.multicam.is_some() || c.essential.is_some())
    }) {
        return Err(bad(CMD, "component materialization needs the proved source/layout profile"));
    }
    Ok(())
}
/// Keep recorded link offsets as intent; a moved picture carries its partners
/// from the native baseline (not a delta from an already clamped audio start).
fn carry(q: &mut Sequence, links: &ComponentLinks, observed: &BTreeMap<ClipId, Tick>) -> Result<()> {
    for group in &links.groups {
        let host = group
            .members
            .iter()
            .filter_map(|id| link_address(id).ok())
            .filter_map(|id| q.find_item(ClipId(id)))
            .find(|(t, _)| q.track(*t).is_some_and(|t| t.kind == TrackKind::Video))
            .map(|(_, c)| c.start)
            .ok_or_else(|| bad(CMD, "linked picture missing"))?;
        for id in &group.members {
            let key = ClipId(link_address(id).map_err(|e| bad(CMD, e))?);
            let audio = q.find_item(key).is_some_and(|(t, _)| q.track(t).is_some_and(|t| t.kind == TrackKind::Audio));
            if audio {
                let offset = link_tick(&group.offsets[id]).map_err(|e| bad(CMD, e))?;
                let sync = link_tick(&group.sync_offsets[id]).map_err(|e| bad(CMD, e))?;
                let relative = observed.get(&key).map_or(i128::from(offset.0) + i128::from(sync.0), |v| i128::from(v.0));
                let start = i128::from(host.0) + relative;
                let start = i64::try_from(start.max(0)).ok().filter(|n| *n <= Tick::MAX.0).ok_or_else(|| bad(CMD, "linked start outside native range"))?;
                q.find_item_mut(key).ok_or_else(|| bad(CMD, "linked sound missing"))?.1.start = Tick(start);
            }
        }
    }
    for t in &mut q.audio_tracks {
        t.items.sort_by_key(|c| c.start);
    }
    Ok(())
}
fn saved_offset(value: i128) -> Result<String> {
    const MICRO: i128 = 254016;
    let n = if value < 0 { -((-value + MICRO / 2) / MICRO) * MICRO } else { ((value + MICRO / 2) / MICRO) * MICRO };
    let n = i64::try_from(n).ok().filter(|n| n.unsigned_abs() <= Tick::MAX.0 as u64).ok_or_else(|| bad(CMD, "link offset overflow"))?;
    Ok(n.to_string())
}
fn rewrite_link(q: &mut Sequence, links: &mut ComponentLinks, original: &TrackItem, pieces: &[TrackItem]) -> Result<()> {
    let Some(native) = original.link else { return Ok(()) };
    let Some(index) = links.groups.iter().position(|g| g.native == native.to_string()) else { return Err(bad(CMD, "overwrite has no canonical link intent")) };
    let group = &mut links.groups[index];
    let old = original.id.0.to_string();
    let sync = link_tick(group.sync_offsets.get(&old).ok_or_else(|| bad(CMD, "missing sync intent"))?).map_err(|e| bad(CMD, e))?;
    let host = group
        .members
        .iter()
        .filter(|id| **id != old)
        .filter_map(|id| link_address(id).ok())
        .filter_map(|id| q.find_item(ClipId(id)))
        .find(|(t, _)| q.track(*t).is_some_and(|t| t.kind == TrackKind::Video))
        .map(|(_, c)| c.start)
        .ok_or_else(|| bad(CMD, "overwrite link has no picture"))?;
    group.members =
        group.members.iter().flat_map(|id| if *id == old { pieces.iter().map(|c| c.id.0.to_string()).collect() } else { vec![id.clone()] }).collect();
    group.offsets.remove(&old);
    group.sync_offsets.remove(&old);
    for piece in pieces {
        let id = piece.id.0.to_string();
        group.sync_offsets.insert(id.clone(), sync.0.to_string());
        group.offsets.insert(id, saved_offset(i128::from(piece.start.0) - i128::from(host.0) - i128::from(sync.0))?);
    }
    if group.members.len() < 2 {
        for track in q.all_tracks_mut() {
            for clip in &mut track.items {
                if clip.link == Some(native) {
                    clip.link = None;
                }
            }
        }
        links.groups.remove(index);
    }
    Ok(())
}
/// Geometry-only native overwrite. Editorial pin/rationale/instance aliases are
/// finished through the existing carrier command on the same private batch.
fn overwrite(q: &mut Sequence, links: &mut ComponentLinks, track: TrackId, start: Tick, end: Tick, next: &mut u64) -> Result<Vec<Value>> {
    overwrite_ranges(q, links, track, &[(start, end)], next)
}
pub(super) fn overwrite_ranges(q: &mut Sequence, links: &mut ComponentLinks, track: TrackId, ranges: &[(Tick, Tick)], next: &mut u64) -> Result<Vec<Value>> {
    let old = q.track(track).ok_or_else(|| bad(CMD, "audio destination missing"))?.items.clone();
    let mut result = vec![];
    for original in old {
        if !ranges.iter().any(|(start, end)| start.0 < original.end().0 - EPS && end.0 > original.start.0 + EPS) {
            continue;
        }
        if original.speed != 1.0
            || original.reverse
            || original.frame_hold.is_some()
            || original.source_end_offset != Tick::ZERO
            || original.effects.iter().any(|e| e.effect == "clip_audio_fades" || e.params.values().any(|p| !p.keyframes.is_empty()))
        {
            return Err(bad(CMD, "overwriting this source/curve/fade profile needs its preservation proof"));
        }
        let mut spans = vec![(original.start, original.end())];
        for &(start, end) in ranges {
            spans = spans
                .into_iter()
                .flat_map(|(a, b)| {
                    if start >= b || end <= a {
                        return vec![(a, b)];
                    }
                    let mut kept = vec![];
                    if start.0 > a.0 + 1 {
                        kept.push((a, start.min(b)));
                    }
                    if end.0 < b.0 - 1 {
                        kept.push((end.max(a), b));
                    }
                    kept
                })
                .collect();
        }
        let mut pieces = vec![];
        for (index, (a, b)) in spans.into_iter().enumerate() {
            if b <= a {
                continue;
            }
            let mut c = original.clone();
            if index > 0 {
                c.id = ClipId(*next);
                *next = next.checked_add(1).ok_or_else(|| bad(CMD, "native clip id exhausted"))?;
                if let Some(identity) = &mut c.identity {
                    identity.parent = Some(identity.id.clone());
                    identity.id = format!("clip-{}", c.id.0);
                }
            }
            c.source_in = plus(original.source_in, a - original.start)?;
            c.start = a;
            c.duration = b - a;
            c.source_end_offset = Tick::ZERO;
            pieces.push(c);
        }
        rewrite_link(q, links, &original, &pieces)?;
        let t = q.track_mut(track).ok_or_else(|| bad(CMD, "audio destination missing"))?;
        let at = t.items.iter().position(|c| c.id == original.id).ok_or_else(|| bad(CMD, "overwrite target disappeared"))?;
        t.items.splice(at..at + 1, pieces.iter().cloned());
        result.push(json!({"original":original.id.0,"pieces":pieces.iter().map(|c|c.id.0).collect::<Vec<_>>(),"start":original.start.0.to_string(),"end":original.end().0.to_string()}));
    }
    Ok(result)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SyncOffset {
    clip: u64,
    offset: String,
}
/// Change relationship intent, then address the sound from its picture and
/// baseline, never by adding a delta to its previous audio position.
pub(crate) fn sync_offset(s: &mut Session, params: &Value) -> Result<Value> {
    const SYNC: &str = "poema.setSyncOffset";
    const MICRO: i64 = 254016;
    let request: SyncOffset = serde_json::from_value(params.clone()).map_err(|e| bad(SYNC, e.to_string()))?;
    if request.offset.len() > 32 {
        return Err(bad(SYNC, "sync offset exceeds its bound"));
    }
    let offset = link_tick(&request.offset).map_err(|e| bad(SYNC, e))?;
    if offset.0 % MICRO != 0 {
        return Err(bad(SYNC, "sync intent needs exact saved-precision seconds"));
    }
    let sequence = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let clip = ClipId(request.clip);
    s.edit_snapshot("Set linked sound sync offset", move |p, _| {
        let before_project = p.clone();
        let mut q = p.sequence(sequence).ok_or(EngineError::NoSequence)?.clone();
        neutral(&q)?;
        if !q.audio_crossfades.is_empty() || !q.program_transitions.is_empty() || i128::from(offset.0).abs() > i128::from(q.settings.frame_rate.tick_of(240).0) + i128::from(MICRO / 2) {
            return Err(bad(SYNC, "need a plain canonical offset within 240 sequence frames"));
        }
        let (track, _) = q.find_item(clip).ok_or_else(|| bad(SYNC, "audio component missing"))?;
        if q.track(track).is_none_or(|t| t.kind != TrackKind::Audio || t.locked) {
            return Err(bad(SYNC, "sync offset needs an unlocked audio component"));
        }
        let mut links = own_links(p, sequence)?;
        let key = clip.0.to_string();
        let group = links.groups.iter_mut().find(|g| g.members.contains(&key)).ok_or_else(|| bad(SYNC, "audio component has no canonical picture relationship"))?;
        let host = group
            .members
            .iter()
            .filter_map(|member| link_address(member).ok())
            .filter_map(|id| q.find_item(ClipId(id)))
            .find(|(track, _)| q.track(*track).is_some_and(|t| t.kind == TrackKind::Video))
            .map(|(_, c)| c.start)
            .ok_or_else(|| bad(SYNC, "linked picture missing"))?;
        let baseline = link_tick(group.offsets.get(&key).ok_or_else(|| bad(SYNC, "canonical baseline missing"))?).map_err(|e| bad(SYNC, e))?;
        group.sync_offsets.insert(key, offset.0.to_string());
        let resolved = group.native.clone();
        let value = i128::from(host.0) + i128::from(baseline.0) + i128::from(offset.0);
        // Poema settleSeconds: within one microsecond use the exact record
        // frame, otherwise retain saved six-decimal sound timing. Intent stays
        // the requested microsecond value, independently of physical placement.
        let unit = i128::from(q.settings.frame_rate.tick_of(1).0);
        let edge = (2 * value + unit).div_euclid(2 * unit) * unit;
        let settled = if (value - edge).abs() < i128::from(MICRO) { edge.to_string() } else { saved_offset(value)? };
        let start = Tick(settled.parse::<i64>().ok().filter(|n| (Tick::MIN.0..=Tick::MAX.0).contains(n)).ok_or_else(|| bad(SYNC, "linked start outside native range"))?);
        let target = q.track_mut(track).ok_or_else(|| bad(SYNC, "audio track missing"))?;
        let index = target.items.iter().position(|c| c.id == clip).ok_or_else(|| bad(SYNC, "audio component missing"))?;
        let mut moving = target.items.remove(index);
        let before = moving.start;
        let end = Tick(start.0.checked_add(moving.duration.0).filter(|n| (Tick::MIN.0..=Tick::MAX.0).contains(n)).ok_or_else(|| bad(SYNC, "linked end outside native range"))?);
        let mut next = p.next_id;
        let overwritten = overwrite(&mut q, &mut links, track, start, end, &mut next)?;
        moving.start = start;
        let target = q.track_mut(track).ok_or_else(|| bad(SYNC, "audio track missing"))?;
        target.items.push(moving);
        target.items.sort_by_key(|c| c.start);
        q.check().map_err(|e| bad(SYNC, e))?;
        p.next_id = next;
        *p.sequence_mut(sequence).ok_or(EngineError::NoSequence)? = q;
        save_links(p, sequence, &links)?;
        // Registering this pair must not incidentally rebuild a different
        // unresolved pair whose sound the new placement would overwrite.
        crate::poema_component_links::guard_unresolved(p, &before_project, sequence, &std::collections::BTreeSet::from([resolved.clone()]), Default::default())?;
        let mut marks = filmcraft_project::link_timing_marks(p, sequence).map_err(EngineError::Other)?;
        marks.remove(&resolved);
        crate::poema_component_links::store_marks(p, sequence, &marks)?;
        Ok(json!({"clip":clip.0,"offset":offset.0.to_string(),"before":before.0.to_string(),"audioStart":start.0.to_string(),"audioEnd":end.0.to_string(),"overwrites":overwritten}))
    })
}
pub(crate) fn insert(s: &mut Session, params: &Value) -> Result<Value> {
    let i: Intent = serde_json::from_value(params.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    if !i.video && !i.audio || !(100..=4000).contains(&i.speed_milli) || i.audio && i.speed_milli != 1000 || i.channels.len() > 2 {
        return Err(bad(CMD, "need a proved picture/audio component mode and normal-speed sound"));
    }
    if i.record_end.is_some() && (i.video || !i.audio || i.duration_frames.is_some() || i.clock.is_some()) {
        return Err(bad(CMD, "recordEnd requires the explicit normal-speed audio-only saved-clock profile"));
    }
    let source_in = tick(&i.source_in)?;
    let source_out = tick(&i.source_out)?;
    if source_out <= source_in {
        return Err(bad(CMD, "need a positive source interval"));
    }
    let seq = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let item = ItemId(i.item);
    let media_item = s.project.item(item).ok_or_else(|| bad(CMD, "source missing"))?;
    let media = media_item.as_media().ok_or_else(|| bad(CMD, "need native media source"))?;
    if media.interpret.frame_rate.is_some() || media.interpret.audio_channels.is_some() || media.offline {
        return Err(bad(CMD, "need available uninterpreted media"));
    }
    let (has_video, has_audio) = s.project.source_streams(item);
    if i.video && !has_video || i.audio && !has_audio {
        return Err(bad(CMD, "requested source stream is unavailable"));
    }
    let still = media.info.kind == filmcraft_media::MediaKind::Still;
    // The ordinary engine uses None for unlimited still/generator handles.
    let available = crate::media_duration(&s.project, &s.media, item);
    if available.is_none() && !matches!(media.info.kind, filmcraft_media::MediaKind::Still | filmcraft_media::MediaKind::Synthetic) {
        return Err(bad(CMD, "source duration unavailable"));
    }
    if source_in < crate::media_start(&s.project, item) || !still && available.is_some_and(|end| source_out > end) {
        return Err(bad(CMD, "source interval exceeds available media"));
    }
    let src_size = media.info.video.as_ref().map(|v| (v.width, v.height)).unwrap_or((1920, 1080));
    let source_rate = media_item.frame_rate();
    let scaling = s.prefs.media.default_media_scaling.clone();
    let par = s.project.source_par(item);
    let channels = media.info.audio_streams.first().map_or(0, |a| a.channels);
    if i.channels.iter().any(|c| u32::from(*c) >= channels) {
        return Err(bad(CMD, "source channel outside first stream"));
    }
    s.edit("Insert picture/audio components", move |p, _| {
        let mut q = p.sequence(seq).ok_or(EngineError::NoSequence)?.clone();
        neutral(&q)?;
        let mut links = own_links(p, seq)?;
        let observed = crate::poema_component_links::observed_offsets(p, seq)?;
        let rate = q.settings.frame_rate;
        let duration = if i.video {
            let frames = i.duration_frames.filter(|n| *n > 0 && *n <= i64::MAX as u64).ok_or_else(|| bad(CMD, "need positive picture frame duration"))?;
            let d = rate.tick_of(frames as i64);
            if d <= Tick::ZERO || d > Tick::MAX || rate.frame_at(d) != frames as i64 {
                return Err(bad(CMD, "picture duration outside native clock"));
            }
            let nominal = (i128::from(d.0) * i128::from(i.speed_milli) + 500) / 1000;
            if (i128::from(source_out.0) - i128::from(source_in.0) - nominal).abs() > i128::from(source_rate.frame_duration().0) {
                return Err(bad(CMD, "picture source residual exceeds one source frame"));
            }
            d
        } else {
            source_out - source_in
        };
        let vtrack = i.video_track.map(TrackId);
        let atrack = i.audio_track.map(TrackId);
        let at = if i.video {
            let tid = vtrack.ok_or_else(|| bad(CMD, "picture destination missing"))?;
            if q.video_tracks.first().is_none_or(|t| t.id != tid) {
                return Err(bad(CMD, "picture insertion needs the first native video track"));
            }
            if q.track(tid).is_none_or(|t| t.locked) {
                return Err(bad(CMD, "picture track is locked"));
            }
            i.position.unwrap_or(q.video_tracks[0].items.len()).min(q.video_tracks[0].items.len())
        } else {
            0
        };
        if i.audio && atrack.is_none_or(|t| q.track(t).is_none_or(|t| t.kind != TrackKind::Audio || t.locked)) {
            return Err(bad(CMD, "audio destination missing or locked"));
        }
        let start = if i.video {
            if at > 0 { q.video_tracks[0].items[at - 1].end() } else { Tick::ZERO }
        } else {
            tick(i.start.as_deref().ok_or_else(|| bad(CMD, "audio start missing"))?)?
        };
        if i.video && rate.snap_nearest(start) != start {
            return Err(bad(CMD, "picture start must be on the sequence frame grid"));
        }
        if i.record_end.is_some() && start.0 % rate.frame_duration().0 != 0 && start.0 % 254016 != 0 {
            return Err(bad(CMD, "saved-audio start needs frame-or-six-decimal ticks"));
        }
        let duration = if let Some(text) = &i.record_end {
            let end=tick(text)?;
            let d=end-start;
            if end<=start || (end.0 % rate.frame_duration().0 != 0 && end.0 % 254016 != 0)
                || source_in.0 % 254016 != 0 || source_out.0 % 254016 != 0
                || (i128::from((source_out-source_in).0)-i128::from(d.0)).abs() > 508032 {
                return Err(bad(CMD,"saved-audio recordEnd needs frame-or-six-decimal edges and source discrepancy within two microseconds"));
            }
            d
        } else { duration };
        plus(start, duration)?;
        if i.video {
            for c in q.video_tracks[0].items.iter_mut().skip(at) {
                c.start = plus(c.start, duration)?;
            }
            carry(&mut q, &links, &observed)?;
        }
        let mut made = vec![];
        let mut video_id = None;
        let mut audio_id = None;
        if i.video {
            let mut c = p
                .make_track_item(item, TrackKind::Video, start, TimeRange::new(source_in, source_out - source_in), rate)
                .ok_or_else(|| bad(CMD, "source picture cannot be materialized"))?;
            c.duration = duration;
            c.speed = f64::from(i.speed_milli) / 1000.0;
            c.set_source_out(source_out);
            let frame = (q.settings.width, q.settings.height);
            for effect in &mut c.effects {
                resolve_auto_points(effect, frame, src_size);
            }
            let shown = filmcraft_project::conformed_size(src_size, par.unwrap_or(q.settings.par), q.settings.par);
            if shown != (f64::from(frame.0), f64::from(frame.1)) {
                crate::settings::apply_media_scaling(&mut c, &scaling, frame, shown);
            }
            video_id = Some(c.id);
            q.video_tracks[0].items.insert(at, c);
            made.extend(video_id.map(|c| c.0));
        }
        let mut overwritten = vec![];
        if i.audio {
            let tid = atrack.ok_or_else(|| bad(CMD, "audio destination missing"))?;
            let mut c = p
                .make_track_item(item, TrackKind::Audio, start, TimeRange::new(source_in, source_out - source_in), rate)
                .ok_or_else(|| bad(CMD, "source sound cannot be materialized"))?;
            c.duration = duration;
            c.set_source_out(source_out);
            c.source_channels = i.channels.clone();
            let mut next = p.next_id;
            overwritten = overwrite(&mut q, &mut links, tid, start, plus(start, duration)?, &mut next)?;
            p.next_id = next;
            audio_id = Some(c.id);
            made.extend(audio_id.map(|c| c.0));
            q.track_mut(tid).ok_or_else(|| bad(CMD, "audio track disappeared"))?.items.push(c);
        }
        if let (Some(video), Some(audio)) = (video_id, audio_id) {
            let native = p.alloc_id();
            let native_id = native.to_string();
            let id = i.link_id.clone().ok_or_else(|| bad(CMD, "linked camera sound requires its editorial group id"))?;
            for clip in [video, audio] {
                q.find_item_mut(clip).ok_or_else(|| bad(CMD, "new component disappeared"))?.1.link = Some(native);
            }
            let members = vec![video.0.to_string(), audio.0.to_string()];
            let zero = members.iter().map(|id| (id.clone(), "0".into())).collect::<BTreeMap<_, _>>();
            links.groups.push(ComponentLink {
                native: native_id,
                id,
                members,
                offsets: zero.clone(),
                sync_offsets: zero,
                provenance: json!({"source":"add_clip","relationship":"linked_av"}),
            });
        }
        if i.video {
            let mut next = p.next_id;
            let no_duration = |_: ItemId| None;
            let zero_start = |_: ItemId| Tick::ZERO;
            let mut ctx = filmcraft_edit::EditCtx {
                next_id: &mut next, media_duration: &no_duration, media_start: &zero_start, min_duration: rate.frame_duration(),
            };
            crate::poema_captions::ripple_foreign(p, seq, &mut q, start, duration, &mut ctx)?;
            p.next_id = next;
        }
        // Legacy's named-clock splice follows AV overwrite, not before it. Keep the
        // exact order; a resulting overlap refuses the whole checked transaction.
        if i.video
            && let Some(clock) = i.clock.as_deref()
        {
            let wanted = tick(clock)?;
            if rate.snap_nearest(wanted) != wanted { return Err(bad(CMD, "picture clock must be on the sequence frame grid")); }
            let prev = if at > 0 { q.video_tracks[0].items[at - 1].end() } else { Tick::ZERO };
            if at + 1 < q.video_tracks[0].items.len() {
                let end = q.video_tracks[0].items[at].end();
                let room = (q.video_tracks[0].items[at + 1].start - end).max(Tick::ZERO);
                let take = (wanted - prev).max(Tick::ZERO).min(room);
                q.video_tracks[0].items[at].start = plus(q.video_tracks[0].items[at].start, take)?;
            }
            carry(&mut q, &links, &observed)?;
        }
        for t in &mut q.audio_tracks {
            t.items.sort_by_key(|c| c.start);
        }
        q.check().map_err(EngineError::Other)?;
        p.item_mut(seq).ok_or(EngineError::NoSequence)?.kind = ItemKind::Sequence(std::sync::Arc::new(q));
        if !links.groups.is_empty() || p.item(seq).is_some_and(|i| i.metadata.contains_key(filmcraft_project::COMPONENT_LINKS_KEY)) {
            save_links(p, seq, &links)?;
        }
        Ok(json!({"video":video_id.map(|c|c.0),"audio":audio_id.map(|c|c.0),"at":at,"created":made,"audioStart":audio_id.map(|_|start.0.to_string()),"audioEnd":audio_id.map(|_|(start+duration).0.to_string()),"overwrites":overwritten}))
    })
}
