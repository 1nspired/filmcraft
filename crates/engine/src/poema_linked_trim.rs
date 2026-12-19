//! Original @1nspired implementation of Poema's explicit linked-trim contract.
//! Native intervals and canonical offsets own the edit; no replacement JSON.
use crate::{EngineError, Result, Session, commands::bad};
use filmcraft_project::{ClipId, ComponentLinks, ItemId, ItemKind, ProgramExtentPolicy, Sequence, TrackItem, TrackKind, link_address, link_tick};
use filmcraft_time::{TICKS_PER_SECOND, Tick};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
const CMD: &str = "poema.trimComponents";
const MICRO: i128 = 254016;
const EPS: i128 = TICKS_PER_SECOND as i128 / 1000;
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Intent {
    clip: u64,
    source_in: String,
    source_out: String,
    #[serde(default)]
    hold_positions: bool,
    #[serde(default)]
    consume_gap: bool,
    #[serde(default)]
    unlinked: bool,
    #[serde(default)]
    audio_only: bool,
    start: Option<String>,
}
fn read_tick(s: &str) -> Result<Tick> {
    if s.len() > 32 {
        return Err(bad(CMD, "source point exceeds its bound"));
    }
    let n = s.parse::<i64>().map_err(|_| bad(CMD, "need canonical nonnegative source ticks"))?;
    if !(0..=Tick::MAX.0).contains(&n) || n.to_string() != s {
        return Err(bad(CMD, "source point outside native range"));
    }
    Ok(Tick(n))
}
fn tick(n: i128) -> Result<Tick> {
    i64::try_from(n).ok().filter(|n| (Tick::MIN.0..=Tick::MAX.0).contains(n)).map(Tick).ok_or_else(|| bad(CMD, "trim interval exceeds native range"))
}
fn six(n: i128) -> i128 {
    if n < 0 { -((-n + MICRO / 2) / MICRO) * MICRO } else { ((n + MICRO / 2) / MICRO) * MICRO }
}
fn record(n: i128, unit: i128) -> Result<Tick> {
    let edge = (2 * n + unit).div_euclid(2 * unit) * unit;
    tick(if (n - edge).abs() < MICRO { edge } else { six(n) })
}
fn id(s: &str) -> Result<ClipId> {
    link_address(s).map(ClipId).map_err(|e| bad(CMD, e))
}
fn group_host(q: &Sequence, members: &[String]) -> Result<ClipId> {
    members
        .iter()
        .map(|m| id(m))
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .find(|id| q.find_item(*id).is_some_and(|(t, _)| q.track(t).is_some_and(|t| t.kind == TrackKind::Video)))
        .ok_or_else(|| bad(CMD, "canonical picture missing"))
}
fn plain(c: &TrackItem) -> Result<()> {
    if c.speed != 1.0
        || c.reverse
        || c.frame_hold.is_some()
        || c.audio_stream != 0
        || !c.source_channels.is_empty()
        || c.group.is_some()
        || !c.markers.is_empty()
        || c.multicam.is_some()
        || c.essential.is_some()
        || i128::from(c.source_end_offset.0).abs() > MICRO * 2
        || c.effects.iter().any(|e| e.effect == "clip_audio_window" || e.params.values().any(|p| !p.keyframes.is_empty()))
    {
        return Err(bad(CMD, "linked trim needs plain normal-speed components; rich windows, channels and automation remain planned"));
    }
    Ok(())
}
fn set_span(c: &mut TrackItem, source_in: Tick, source_out: Tick, duration: Tick) -> Result<()> {
    if source_in.0 < 0 || source_out <= source_in || duration.0 <= 0 {
        return Err(bad(CMD, "nonpositive trimmed source/record interval"));
    }
    c.source_in = source_in;
    c.duration = duration;
    c.source_end_offset = tick(i128::from(source_out.0) - i128::from(source_in.0) - i128::from(duration.0))?;
    Ok(())
}
struct LinkedTrim<'a> {
    request: &'a Intent,
    target: ClipId,
    old: &'a TrackItem,
    start: Tick,
    head: i128,
    sout: Tick,
    unit: i128,
    lengths: &'a BTreeMap<ItemId, Tick>,
    video_sources: &'a BTreeSet<ItemId>,
    anchors: &'a BTreeMap<ClipId, Tick>,
    unresolved: &'a BTreeMap<ClipId, Tick>,
}
fn trim_linked_audio(q: &mut Sequence, links: &mut ComponentLinks, ctx: &LinkedTrim<'_>) -> Result<BTreeSet<ClipId>> {
    let r = ctx.request;
    let target = ctx.target;
    let old = ctx.old;
    let (start, head, sout, unit) = (ctx.start, ctx.head, ctx.sout, ctx.unit);
    let (lengths, video_sources) = (ctx.lengths, ctx.video_sources);
    let associated = links.groups.iter().find(|g| g.members.contains(&target.0.to_string())).cloned();
    let mut removed = BTreeSet::new();
    if let Some(old_group) = associated.as_ref() {
        let group = links.groups.iter_mut().find(|g| g.native == old_group.native).ok_or_else(|| bad(CMD, "canonical group missing"))?;
        for member in &old_group.members {
            let audio = id(member)?;
            if audio == target {
                continue;
            }
            let (audio_track, bed) = q.find_item(audio).map(|(t, c)| (t, c.clone())).ok_or_else(|| bad(CMD, "linked sound missing"))?;
            if q.track(audio_track).is_none_or(|t| t.kind != TrackKind::Audio || t.locked) {
                return Err(bad(CMD, "linked sound requires an unlocked audio track"));
            }
            plain(&bed)?;
            let sync = link_tick(old_group.sync_offsets.get(member).ok_or_else(|| bad(CMD, "sync intent missing"))?).map_err(|e| bad(CMD, e))?;
            let offset = link_tick(old_group.offsets.get(member).ok_or_else(|| bad(CMD, "placement intent missing"))?).map_err(|e| bad(CMD, e))?;
            if !r.unlinked {
                let recorded = i128::from(offset.0) + i128::from(sync.0);
                let old_start = if recorded != 0 { recorded } else { i128::from(bed.start.0) - i128::from(old.start.0) };
                let old_end = old_start + i128::from(bed.source_out().0) - i128::from(bed.source_in.0);
                let window_start = head;
                let window_end = i128::from(sout.0) - i128::from(old.source_in.0);
                let available = lengths.get(&bed.item).ok_or_else(|| bad(CMD, "linked source duration unavailable"))?;
                let coverage_start =
                    if old_start.abs() <= EPS * 3 { (old_start - i128::from(bed.source_in.0)).max(old_start.min(window_start)) } else { old_start };
                let coverage_end = if (old_end - i128::from(old.duration.0)).abs() <= EPS * 3 {
                    (old_end + i128::from(available.0) - i128::from(bed.source_out().0)).min(old_end.max(window_end))
                } else {
                    old_end
                };
                let keep_start = coverage_start.max(window_start);
                let keep_end = coverage_end.min(window_end);
                if keep_end - keep_start < unit - MICRO {
                    removed.insert(audio);
                    continue;
                }
                let source = |n: i128| tick(if video_sources.contains(&bed.item) { n } else { six(n) });
                let a = source(i128::from(bed.source_in.0) + keep_start - old_start)?;
                let b = source(i128::from(a.0) + keep_end - keep_start)?;
                if b > *available {
                    return Err(bad(CMD, "linked trim exceeds its recording"));
                }
                let d = record(i128::from(b.0) - i128::from(a.0), unit)?;
                set_span(q.find_item_mut(audio).ok_or_else(|| bad(CMD, "linked sound missing"))?.1, a, b, d)?;
                group.offsets.insert(member.clone(), tick(six(keep_start - window_start - i128::from(sync.0)))?.0.to_string());
            } else if head.abs() > EPS && !ctx.unresolved.contains_key(&audio) {
                let next_sync = tick(six(i128::from(sync.0) - head))?;
                group.sync_offsets.insert(member.clone(), next_sync.0.to_string());
                group.offsets.insert(
                    member.clone(),
                    // Sync keeps Legacy's six decimals; the compensating native
                    // baseline keeps the exact parked address through carry.
                    tick(i128::from(ctx.anchors.get(&audio).copied().unwrap_or(bed.start).0) - i128::from(start.0) - i128::from(next_sync.0))?.0.to_string(),
                );
            }
        }
    }
    Ok(removed)
}
fn check_parked_overlap(q: &Sequence, links: &ComponentLinks, ctx: &LinkedTrim<'_>) -> Result<()> {
    if !ctx.request.unlinked || ctx.head.abs() <= EPS {
        return Ok(());
    }
    let Some(group) = links.groups.iter().find(|g| g.members.contains(&ctx.target.0.to_string())) else {
        return Ok(());
    };
    for member in &group.members {
        let parked = id(member)?;
        if parked == ctx.target {
            continue;
        }
        let (lane, bed) = q.find_item(parked).ok_or_else(|| bad(CMD, "parked sound missing"))?;
        let track = q.track(lane).ok_or_else(|| bad(CMD, "parked lane missing"))?;
        for other in &track.items {
            if other.id != parked
                && i128::from(other.end().0) > i128::from(bed.start.0) + EPS * 11 / 10
                && i128::from(other.start.0) < i128::from(bed.end().0) - EPS * 11 / 10
            {
                return Err(bad(
                    CMD,
                    format!(
                        "linked-selection-off overlap {}",
                        json!({"parked":parked.0,"other":other.id.0,"at":bed.start.0.max(other.start.0).to_string(),"parkedStart":ctx.anchors.get(&parked).copied().unwrap_or(bed.start).0.to_string()})
                    ),
                ));
            }
        }
    }
    Ok(())
}
pub(crate) fn apply(s: &mut Session, p: &Value) -> Result<Value> {
    apply_inner(s, p, true)
}
pub(crate) fn programme(s: &mut Session, p: &Value) -> Result<Value> {
    apply_inner(s, p, false)
}
fn apply_inner(s: &mut Session, p: &Value, require_links: bool) -> Result<Value> {
    let r: Intent = serde_json::from_value(p.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    let sin = read_tick(&r.source_in)?;
    let sout = read_tick(&r.source_out)?;
    let requested_start = r.start.as_deref().map(read_tick).transpose()?;
    let sequence = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let original = s.project.sequence(sequence).ok_or(EngineError::NoSequence)?;
    if original.program_extent != Some(ProgramExtentPolicy::Poema) || !original.audio_crossfades.is_empty() || !original.program_transitions.is_empty() {
        return Err(bad(CMD, "linked trim requires the plain explicit Poema programme"));
    }
    crate::poema_components::neutral(original)?;
    let mut q = original.clone();
    let mut links = crate::poema_components::own_links(&s.project, sequence)?;
    let observed = crate::poema_component_links::observed_offsets(&s.project, sequence)?;
    if require_links && links.groups.is_empty() {
        return Err(bad(CMD, "canonical linked context required"));
    }
    let target = ClipId(r.clip);
    let (track, old) = q.find_item(target).map(|(t, c)| (t, c.clone())).ok_or_else(|| bad(CMD, "trim component missing"))?;
    let kind = q.track(track).ok_or_else(|| bad(CMD, "trim track missing"))?.kind;
    if q.track(track).is_none_or(|t| t.locked) {
        return Err(bad(CMD, "trim track is locked"));
    }
    plain(&old)?;
    let spine = q.video_tracks.first().map(|t| t.id).ok_or_else(|| bad(CMD, "picture spine missing"))?;
    let is_spine = kind == TrackKind::Video && track == spine;
    if kind == TrackKind::Video && !is_spine || r.audio_only && kind != TrackKind::Audio {
        return Err(bad(CMD, "overlay or implicit audio-only trim remains planned"));
    }
    if requested_start.is_some() && kind != TrackKind::Audio {
        return Err(bad(CMD, "only explicit audio accepts a record head"));
    }
    let associated = links.groups.iter().find(|g| g.members.iter().any(|m| m == &target.0.to_string())).cloned();
    if requested_start.is_some() && associated.is_some() && !r.audio_only {
        return Err(bad(CMD, "a linked audio head needs explicit audio-only intent"));
    }
    let mut lengths = BTreeMap::new();
    let mut video_sources = BTreeSet::new();
    for item in s.project.items.values() {
        if let ItemKind::Media(media) = &item.kind {
            // Native stills and generated sources have no finite media edge.
            // A missing duration on any other source remains a refusal.
            let length = crate::media_duration(&s.project, &s.media, item.id)
                .or_else(|| matches!(media.info.kind, filmcraft_media::MediaKind::Still | filmcraft_media::MediaKind::Synthetic).then_some(Tick::MAX));
            if let Some(n) = length {
                lengths.insert(item.id, n);
            }
            if media.info.video.is_some() {
                video_sources.insert(item.id);
            }
        }
    }
    let maximum = lengths.get(&old.item).ok_or_else(|| bad(CMD, "trim source duration unavailable"))?;
    if sout > *maximum || sout <= sin {
        return Err(bad(CMD, "trim outside source bounds"));
    }
    let unit = i128::from(q.settings.frame_rate.tick_of(1).0);
    let duration = record(i128::from(sout.0) - i128::from(sin.0), unit)?;
    if duration.0 < i64::try_from(unit).map_err(|_| bad(CMD, "invalid sequence frame"))? {
        return Err(bad(CMD, "trim shorter than a sequence frame"));
    }
    let head = i128::from(sin.0) - i128::from(old.source_in.0);
    let tail = i128::from(old.source_out().0) - i128::from(sout.0);
    let mut start = old.start;
    let mut consumed = 0i128;
    let mut following = Vec::new();
    let mut ripple_shift = Tick::ZERO;
    if is_spine {
        let t = q.track(spine).ok_or_else(|| bad(CMD, "spine missing"))?;
        let index = t.items.iter().position(|c| c.id == target).ok_or_else(|| bad(CMD, "spine target missing"))?;
        let previous = if index > 0 {
            t.items.get(index - 1).map(|c| i128::from(c.start.0) + i128::from(c.duration.0)).ok_or_else(|| bad(CMD, "previous picture missing"))?
        } else {
            0
        };
        let gap = i128::from(old.start.0) - previous;
        let next_gap = t.items.get(index + 1).map(|c| i128::from(c.start.0) - i128::from(old.start.0) - i128::from(old.duration.0)).unwrap_or(0);
        let consumed_head = if r.consume_gap { gap.max(0).min((-head).max(0)) } else { 0 };
        let consumed_tail = if r.consume_gap { next_gap.max(0).min((-tail).max(0)) } else { 0 };
        consumed = consumed_head + consumed_tail;
        let held_head = if r.hold_positions && head > EPS { head } else { 0 };
        let held_tail = if r.hold_positions && tail > EPS && index + 1 < t.items.len() { tail } else { 0 };
        start = record(i128::from(old.start.0) - consumed_head + held_head, unit)?;
        let shift = i128::from(start.0) + i128::from(duration.0) - i128::from(old.start.0) - i128::from(old.duration.0) - consumed_tail + held_tail;
        ripple_shift = record(shift, unit)?;
        following = t.items.iter().skip(index + 1).map(|c| (c.id, c.start)).collect();
        for (clip, before) in &following {
            let t = q.find_item(*clip).map(|(t, _)| t).ok_or_else(|| bad(CMD, "following picture missing"))?;
            if q.track(t).is_none_or(|t| t.locked) {
                return Err(bad(CMD, "following picture locked"));
            }
            q.find_item_mut(*clip).ok_or_else(|| bad(CMD, "following picture missing"))?.1.start = record(i128::from(before.0) + shift, unit)?;
        }
    } else if let Some(value) = requested_start {
        start = value;
    }
    let context = LinkedTrim {
        request: &r,
        target,
        old: &old,
        start,
        head,
        sout,
        unit,
        lengths: &lengths,
        video_sources: &video_sources,
        anchors: &s.agent_bridge.component_audio_anchors,
        unresolved: &observed,
    };
    let removed = if is_spine { trim_linked_audio(&mut q, &mut links, &context)? } else { BTreeSet::new() };
    if !is_spine
        && r.audio_only
        && requested_start.is_some()
        && !observed.contains_key(&target)
        && let Some(group) = links.groups.iter_mut().find(|g| g.members.contains(&target.0.to_string()))
    {
        let host = group_host(&q, &group.members)?;
        let host_start = q.find_item(host).ok_or_else(|| bad(CMD, "linked picture missing"))?.1.start;
        let key = target.0.to_string();
        let sync = link_tick(group.sync_offsets.get(&key).ok_or_else(|| bad(CMD, "sync intent missing"))?).map_err(|e| bad(CMD, e))?;
        group.offsets.insert(key, tick(i128::from(start.0) - i128::from(host_start.0) - i128::from(sync.0))?.0.to_string());
    }
    set_span(q.find_item_mut(target).ok_or_else(|| bad(CMD, "trim component missing"))?.1, sin, sout, duration)?;
    q.find_item_mut(target).ok_or_else(|| bad(CMD, "trim component missing"))?.1.start = start;
    for track in q.all_tracks_mut() {
        track.items.retain(|c| !removed.contains(&c.id));
    }
    for group in &mut links.groups {
        group.members.retain(|m| id(m).is_ok_and(|id| !removed.contains(&id)));
        group.offsets.retain(|m, _| group.members.contains(m));
        group.sync_offsets.retain(|m, _| group.members.contains(m));
    }
    let abandoned: BTreeSet<_> = links.groups.iter().filter(|g| g.members.len() < 2).map(|g| g.native.clone()).collect();
    links.groups.retain(|g| g.members.len() >= 2);
    for track in q.all_tracks_mut() {
        for c in &mut track.items {
            if c.link.is_some_and(|n| abandoned.contains(&n.to_string())) {
                c.link = None;
            }
        }
    }
    // Every following host carries its sound from recorded intent, not from a
    // previously clamped position. Selected link-OFF sound has updated intent.
    let moved: BTreeSet<_> = following.iter().map(|(id, _)| *id).chain(std::iter::once(target)).collect();
    for group in &links.groups {
        let host = group_host(&q, &group.members)?;
        if !moved.contains(&host) {
            continue;
        }
        let host_start = q.find_item(host).ok_or_else(|| bad(CMD, "linked picture missing"))?.1.start;
        for member in &group.members {
            let audio = id(member)?;
            if audio == host || r.unlinked && host == target && observed.contains_key(&audio) {
                continue; // An explicit link-OFF choice parks this unresolved partner.
            }
            let track = q.find_item(audio).ok_or_else(|| bad(CMD, "linked sound missing"))?.0;
            if q.track(track).is_none_or(|t| t.locked) {
                return Err(bad(CMD, "following linked sound locked"));
            }
            let offset = link_tick(group.offsets.get(member).ok_or_else(|| bad(CMD, "placement missing"))?).map_err(|e| bad(CMD, e))?;
            let sync = link_tick(group.sync_offsets.get(member).ok_or_else(|| bad(CMD, "sync missing"))?).map_err(|e| bad(CMD, e))?;
            q.find_item_mut(audio).ok_or_else(|| bad(CMD, "linked sound missing"))?.1.start = if let Some(relative) = observed.get(&audio) {
                host_start + *relative
            } else {
                record(i128::from(host_start.0) + i128::from(offset.0) + i128::from(sync.0), unit)?
            };
        }
    }
    for track in q.all_tracks_mut() {
        track.items.sort_by_key(|c| c.start);
    }
    if !s.agent_bridge.staging
        && q.find_item(target).is_some_and(|(_, c)| c != &old)
        && let Some(identity) = q.find_item_mut(target).and_then(|(_, c)| c.identity.as_mut())
    {
        identity.protection = Some("human".into());
    }
    // An invalid clone never escapes; the refusal carries native addresses.
    if is_spine {
        check_parked_overlap(&q, &links, &context)?;
    }
    let mut next_id = s.project.next_id;
    if is_spine {
        let no_duration = |_: filmcraft_project::ItemId| None;
        let zero_start = |_: filmcraft_project::ItemId| Tick::ZERO;
        let rate = q.settings.frame_rate;
        let mut ctx =
            filmcraft_edit::EditCtx { next_id: &mut next_id, media_duration: &no_duration, media_start: &zero_start, min_duration: rate.frame_duration() };
        let head_shift = rate.snap_nearest(tick(i128::from(start.0) - i128::from(old.start.0) - head)?);
        crate::poema_captions::ripple_foreign(&s.project, sequence, &mut q, old.start, head_shift, &mut ctx)?;
        let tail_shift = ripple_shift - head_shift;
        let tail_at = old.end() + head_shift + tail_shift.min(Tick::ZERO);
        crate::poema_captions::ripple_foreign(&s.project, sequence, &mut q, tail_at, tail_shift, &mut ctx)?;
    }
    q.check().map_err(|e| bad(CMD, e))?;
    links.check(&q).map_err(|e| bad(CMD, e))?;
    let original_links = crate::poema_components::own_links(&s.project, sequence)?;
    let response = json!({"clip":r.clip,"removed":removed.iter().map(|id|id.0).collect::<Vec<_>>(),"gapConsumed":tick(consumed)?.0.to_string()});
    if &q == original && links == original_links {
        return Ok(response);
    }
    s.edit("Trim Edit", move |p, _| {
        *p.sequence_mut(sequence).ok_or(EngineError::NoSequence)? = q;
        p.next_id = next_id;
        if !links.groups.is_empty() || p.item(sequence).is_some_and(|i| i.metadata.contains_key(filmcraft_project::COMPONENT_LINKS_KEY)) {
            crate::poema_components::save_links(p, sequence, &links)?;
        }
        Ok(response)
    })
}
