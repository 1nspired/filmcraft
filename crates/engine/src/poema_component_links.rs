//! Explicit, idempotent canonical link commands. The engine owns membership and
//! its synchronization intent in one clone-and-check / Undo transaction.
use crate::{Result, Session, commands::bad};
use filmcraft_project::{COMPONENT_LINKS_KEY, ClipId, ComponentLink, ComponentLinks, ItemId, TrackKind, link_address, link_tick};
use filmcraft_time::Tick;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
const CMD: &str = "poema.linkComponents";
#[derive(Clone, Copy, Default)]
pub(crate) struct TimingIntent {
    pub unlinked: bool,
    pub whole_delete: bool,
    pub overwrite: bool,
}
pub(crate) fn command_timing(id: &str, p: &Value, linked: bool) -> TimingIntent {
    let unlinked = match id {
        "timeline.move" | "timeline.trim" | "edit.clear" | "timeline.delete" => !p.get("linked").and_then(Value::as_bool).unwrap_or(linked),
        "timeline.roll" => !linked || p.get("followLinks").and_then(Value::as_bool) == Some(false),
        "poema.trimComponents" => p.get("unlinked").and_then(Value::as_bool) == Some(true),
        _ if id.starts_with("poema.") || id.starts_with("agent.") => false,
        _ => !linked,
    };
    TimingIntent {
        unlinked,
        overwrite: matches!(id, "timeline.move" | "timeline.place" | "source.overwrite") && p["insert"] != true,
        whole_delete: matches!(id, "edit.clear" | "edit.rippleDelete" | "timeline.delete" | "poema.exciseRange"),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LinkIntent {
    clips: Vec<u64>,
    id: Option<String>,
    provenance: Value,
    sync_offsets: BTreeMap<String, String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UnlinkIntent {
    clips: Vec<u64>,
}
fn unique(values: Vec<u64>) -> Result<Vec<u64>> {
    if values.len() > 256 {
        return Err(bad(CMD, "component list exceeds 256"));
    }
    let mut seen = BTreeSet::new();
    Ok(values.into_iter().filter(|v| seen.insert(*v)).collect())
}
fn state(p: &filmcraft_project::Project, seq: ItemId) -> Result<ComponentLinks> {
    let state = ComponentLinks::read(p, seq).map_err(|e| bad(CMD, e))?.unwrap_or(ComponentLinks { schema: 1, groups: vec![] });
    // Do not silently adopt existing unproved physical links.
    state.check(p.sequence(seq).ok_or(crate::EngineError::NoSequence)?).map_err(|e| bad(CMD, e))?;
    Ok(state)
}
fn store(p: &mut filmcraft_project::Project, seq: ItemId, state: &ComponentLinks) -> Result<()> {
    let raw = serde_json::to_string(state).map_err(|e| bad(CMD, e.to_string()))?;
    if raw.len() > 65536 {
        return Err(bad(CMD, "canonical link state exceeds 64 KiB"));
    }
    state.check(p.sequence(seq).ok_or(crate::EngineError::NoSequence)?).map_err(|e| bad(CMD, e))?;
    p.item_mut(seq).ok_or(crate::EngineError::NoSequence)?.metadata.insert(COMPONENT_LINKS_KEY.into(), raw);
    Ok(())
}

/// The ordinary deletion algebra owns geometry and linked selection. Keep its
/// surviving canonical groups, or dissolve a group that no longer has picture
/// and sound. Unmanaged projects and every other command retain their old law.
pub(crate) fn reconcile_deletion(p: &mut filmcraft_project::Project, before: &filmcraft_project::Project, seq: ItemId) -> Result<()> {
    if before.item(seq).is_none_or(|i| !i.metadata.contains_key(COMPONENT_LINKS_KEY)) {
        return Ok(());
    }
    let prior = state(before, seq)?;
    let mut next = prior.clone();
    let q = p.sequence_mut(seq).ok_or(crate::EngineError::NoSequence)?;
    let mut groups = Vec::new();
    for mut group in std::mem::take(&mut next.groups) {
        let mut survivors = Vec::new();
        for member in &group.members {
            let id = ClipId(link_address(member).map_err(|e| bad(CMD, e))?);
            if let Some((track, _)) = q.find_item(id) {
                let kind = q.track(track).ok_or(crate::EngineError::NoSequence)?.kind;
                survivors.push((member.clone(), id, kind));
            }
        }
        group.members = survivors.iter().map(|(member, _, _)| member.clone()).collect();
        group.offsets.retain(|member, _| group.members.contains(member));
        group.sync_offsets.retain(|member, _| group.members.contains(member));
        let videos = survivors.iter().filter(|(_, _, kind)| *kind == TrackKind::Video).count();
        if videos == 1 && group.members.len() >= 2 {
            groups.push(group);
        } else {
            for (_, id, _) in survivors {
                let (track, _) = q.find_item(id).ok_or_else(|| bad(CMD, "linked component disappeared"))?;
                if let Some(track) = q.track(track).filter(|track| track.locked) {
                    return Err(crate::EngineError::Other(format!("{} is locked. Unlock it before deleting its linked clips.", track.name)));
                }
                q.find_item_mut(id).ok_or_else(|| bad(CMD, "linked component disappeared"))?.1.link = None;
            }
        }
    }
    next.groups = groups;
    if next == prior { next.check(q).map_err(|e| bad(CMD, e)) } else { store(p, seq, &next) }
}
fn saved_precision(tick: i128) -> Result<String> {
    // One microsecond is exact in FilmCraft's clock. Round each signed sync field,
    // never record or source geometry. Saved-precision host parity is checked
    // independently before publication.
    const MICRO: i128 = 254016;
    let rounded = if tick < 0 { -((-tick + MICRO / 2) / MICRO) * MICRO } else { ((tick + MICRO / 2) / MICRO) * MICRO };
    let value = i64::try_from(rounded).map_err(|_| bad(CMD, "link offset overflow"))?;
    if value.unsigned_abs() > Tick::MAX.0 as u64 {
        return Err(bad(CMD, "link offset exceeds native range"));
    }
    Ok(value.to_string())
}
/// Reconcile every changed sequence before any ordinary project edit commits.
/// Snapshot publication/restore uses its already checked intent, not a second
/// interpretation of the difference from the currently live version.
pub(crate) fn reconcile_project(p: &mut filmcraft_project::Project, before: &filmcraft_project::Project, intent: TimingIntent) -> Result<()> {
    let ids: Vec<_> = before.sequences().filter(|item| item.metadata.contains_key(COMPONENT_LINKS_KEY)).map(|item| item.id).collect();
    for seq in ids {
        let (Some(filmcraft_project::ItemKind::Sequence(old)), Some(filmcraft_project::ItemKind::Sequence(new))) =
            (before.item(seq).map(|i| &i.kind), p.item(seq).map(|i| &i.kind))
        else {
            continue;
        };
        if std::sync::Arc::ptr_eq(old, new)
            && before.item(seq).map(|i| i.metadata.get(COMPONENT_LINKS_KEY)) == p.item(seq).map(|i| i.metadata.get(COMPONENT_LINKS_KEY))
            && before.item(seq).map(|i| i.metadata.get(filmcraft_project::LINK_TIMING_AMBIGUITY_KEY))
                == p.item(seq).map(|i| i.metadata.get(filmcraft_project::LINK_TIMING_AMBIGUITY_KEY))
        {
            continue;
        }
        reconcile_positions(p, before, seq, intent)?;
    }
    Ok(())
}

pub(crate) fn unresolved_edit() -> crate::EngineError {
    bad(CMD, "Register this linked pair's sync or unlink it before changing its relationship or rebuilding its group.")
}

/// Check the OLD unresolved groups before validating the new canonical graph.
/// A rebuilt group may have a different native id or member list, so iterating
/// only the new graph can silently lose its unresolved registration.
pub(crate) fn guard_unresolved(
    p: &filmcraft_project::Project,
    before: &filmcraft_project::Project,
    seq: ItemId,
    registered: &BTreeSet<String>,
    intent: TimingIntent,
) -> Result<()> {
    let unresolved: BTreeSet<String> = saved_sequence_conflicts(before, seq)?.into_iter().filter_map(|c| c["group"].as_str().map(str::to_owned)).collect();
    if unresolved.is_empty() {
        return Ok(());
    }
    let old = state(before, seq)?;
    let raw = p.item(seq).and_then(|i| i.metadata.get(COMPONENT_LINKS_KEY)).ok_or_else(unresolved_edit)?;
    if raw.len() > 65536 {
        return Err(unresolved_edit());
    }
    let next: ComponentLinks = serde_json::from_str(raw).map_err(|_| unresolved_edit())?;
    let old_q = before.sequence(seq).ok_or(crate::EngineError::NoSequence)?;
    let q = p.sequence(seq).ok_or(crate::EngineError::NoSequence)?;
    let old_ids: BTreeSet<_> = old_q.all_tracks().flat_map(|t| &t.items).map(|c| c.id).collect();
    let minted: Vec<_> = q.all_tracks().flat_map(|t| &t.items).filter(|c| !old_ids.contains(&c.id)).collect();
    for group in old.groups.iter().filter(|g| unresolved.contains(&g.id) && !registered.contains(&g.native)) {
        // Whole-member deletion is not a new registration. Linked selection
        // removes the pair; link OFF may remove a complete member and use the
        // existing deletion algebra to narrow or dissolve its group. Source
        // fragments/replacements remain a refused rebuild, even with links OFF.
        let whole_removed = group.members.iter().all(|m| link_address(m).is_ok_and(|id| q.find_item(ClipId(id)).is_none()));
        let any_removed = group.members.iter().any(|m| link_address(m).is_ok_and(|id| q.find_item(ClipId(id)).is_none()));
        if intent.whole_delete && (whole_removed || intent.unlinked && any_removed) {
            let descendant = minted.iter().any(|c| {
                c.identity.as_ref().and_then(|i| i.parent.as_deref()).is_some_and(|parent| {
                    group
                        .members
                        .iter()
                        .filter_map(|m| link_address(m).ok())
                        .filter_map(|id| old_q.find_item(ClipId(id)))
                        .any(|(_, old)| old.identity.as_ref().is_some_and(|i| i.id == parent))
                })
            });
            let mut remaining = group.clone();
            remaining.members.retain(|m| link_address(m).is_ok_and(|id| q.find_item(ClipId(id)).is_some()));
            remaining.offsets.retain(|m, _| remaining.members.contains(m));
            remaining.sync_offsets.retain(|m, _| remaining.members.contains(m));
            let has_picture = remaining
                .members
                .iter()
                .filter_map(|m| link_address(m).ok())
                .filter_map(|id| q.find_item(ClipId(id)))
                .any(|(t, _)| q.track(t).is_some_and(|t| t.kind == TrackKind::Video));
            let narrowed = if has_picture && remaining.members.len() >= 2 { Some(&remaining) } else { None };
            let stored = next.groups.iter().find(|g| g.native == group.native);
            // The first call precedes deletion cleanup, the second follows it.
            // Neither side may invent an offset, id or provenance.
            if descendant || stored != Some(group) && stored != narrowed {
                return Err(unresolved_edit());
            }
            for member in &remaining.members {
                let id = ClipId(link_address(member).map_err(|_| unresolved_edit())?);
                let (_, old) = old_q.find_item(id).ok_or_else(unresolved_edit)?;
                let (_, new) = q.find_item(id).ok_or_else(unresolved_edit)?;
                if (old.item, old.source_in, old.source_out(), old.speed, old.reverse, old.frame_hold)
                    != (new.item, new.source_in, new.source_out(), new.speed, new.reverse, new.frame_hold)
                {
                    return Err(unresolved_edit());
                }
            }
            continue;
        }
        if next.groups.iter().find(|g| g.native == group.native) != Some(group) {
            return Err(unresolved_edit());
        }
        let physical: BTreeSet<_> = q
            .all_tracks()
            .flat_map(|t| &t.items)
            .filter(|c| c.link.map(|id| id.to_string()).as_ref() == Some(&group.native))
            .map(|c| c.id.0.to_string())
            .collect();
        if physical != group.members.iter().cloned().collect() {
            return Err(unresolved_edit());
        }
        let mut deltas = Vec::new();
        for member in &group.members {
            let id = ClipId(link_address(member).map_err(|_| unresolved_edit())?);
            let (_, old) = old_q.find_item(id).ok_or_else(unresolved_edit)?;
            let (_, new) = q.find_item(id).ok_or_else(unresolved_edit)?;
            if (old.item, old.speed, old.reverse, old.frame_hold) != (new.item, new.speed, new.reverse, new.frame_hold) {
                return Err(unresolved_edit());
            }
            // Razor gives the right halves a NEW physical link. The old
            // group can therefore look unchanged while its descendants escape.
            // Identity ancestry is authoritative; the removed-tail geometry
            // also covers clips without editorial identities.
            if minted.iter().any(|c| {
                c.identity.as_ref().and_then(|i| i.parent.as_deref()).is_some_and(|parent| old.identity.as_ref().is_some_and(|i| i.id == parent))
                    || new.duration < old.duration
                        && c.item == old.item
                        && c.speed == old.speed
                        && c.start >= new.end()
                        && c.start < new.start + old.duration
                        && c.source_in >= new.source_out()
                        && c.source_in < old.source_out()
            }) {
                return Err(unresolved_edit());
            }
            deltas.push((new.source_in - old.source_in, new.start - old.start, old.speed));
        }
        // Link OFF is an explicit independent choice; keep registration and
        // ambiguity, but allow the selected member's source/record relationship.
        // Link ON must still carry every affected member together.
        let source_shift = deltas.iter().any(|(source, _, _)| *source != Tick::ZERO) && deltas.iter().any(|d| d != &deltas[0]);
        let record_shift = deltas.iter().any(|(_, start, _)| *start != deltas[0].1);
        if !intent.unlinked && (source_shift || record_shift) {
            return Err(unresolved_edit());
        }
    }
    Ok(())
}

/// Keep Legacy's stored sync sign and the actual native placement together.
/// Picture-only source/head changes subtract their programme delta from sync;
/// sound-only source changes keep sync. The baseline compensates without moving
/// either clip. Record-only moves retain the relative-position law. Both authors
/// use this inside the gesture's existing clone-and-check and Undo transaction.
pub(crate) fn reconcile_positions(p: &mut filmcraft_project::Project, before: &filmcraft_project::Project, seq: ItemId, intent: TimingIntent) -> Result<()> {
    let Some(old) = ComponentLinks::read(before, seq).map_err(crate::EngineError::Other)? else { return Ok(()) };
    guard_unresolved(p, before, seq, &BTreeSet::new(), intent)?;
    let Some(mut links) = ComponentLinks::read(p, seq).map_err(crate::EngineError::Other)? else { return Ok(()) };
    let old_q = before.sequence(seq).ok_or(crate::EngineError::NoSequence)?;
    let q = p.sequence(seq).ok_or(crate::EngineError::NoSequence)?;
    let picture = |q: &filmcraft_project::Sequence, group: &ComponentLink| {
        group
            .members
            .iter()
            .filter_map(|id| link_address(id).ok())
            .filter_map(|id| q.find_item(ClipId(id)))
            .find(|(track, _)| q.track(*track).is_some_and(|t| t.kind == TrackKind::Video))
            .map(|(_, c)| (c.start, c.source_in, c.speed, c.item))
    };
    let old_groups: BTreeMap<_, _> = old.groups.iter().map(|g| (g.native.clone(), g)).collect();
    let unresolved: BTreeSet<String> = saved_sequence_conflicts(before, seq)?.into_iter().filter_map(|c| c["group"].as_str().map(str::to_owned)).collect();
    let mut marks = filmcraft_project::link_timing_marks(p, seq).map_err(crate::EngineError::Other)?;
    let mut changed = false;
    for group in &mut links.groups {
        let Some(prior) = old_groups.get(&group.native).copied().filter(|g| group.members.iter().all(|id| g.offsets.contains_key(id))) else { continue };
        if unresolved.contains(&prior.id) {
            marks.insert(group.native.clone());
            continue; // Actual record geometry carries; neither saved reading is chosen.
        }
        // Explicit registered commands bypass inference; other proved commands
        // retain their existing registration when it was already updated.
        if group.offsets != prior.offsets || group.sync_offsets != prior.sync_offsets {
            continue;
        }
        let (Some(old_picture), Some(new_picture)) = (picture(old_q, prior), picture(q, group)) else { continue };
        let (old_start, old_source, old_speed, old_item) = old_picture;
        let (new_start, new_source, new_speed, new_item) = new_picture;
        // Replacements and retimes have their own source registration. Do not
        // interpret a different media item/rate as a slip of this source.
        let picture_head = old_item == new_item
            && before.item(old_item).map(|i| &i.kind) == p.item(new_item).map(|i| &i.kind)
            && old_speed == new_speed
            && old_source != new_source;
        // A linked roll can trim the edge sound while interior sound pieces
        // stay put. They keep their sync too; their baseline follows the head.
        let coupled_head = picture_head
            && group.members.iter().any(|member| {
                let Ok(id) = link_address(member) else { return false };
                let (Some((track, after)), Some((_, earlier))) = (q.find_item(ClipId(id)), old_q.find_item(ClipId(id))) else { return false };
                q.track(track).is_some_and(|t| t.kind == TrackKind::Audio)
                    && earlier.item == after.item
                    && earlier.speed == after.speed
                    && earlier.source_in != after.source_in
            });
        for member in &group.members {
            let id = ClipId(link_address(member).map_err(crate::EngineError::Other)?);
            let (track, after) = q.find_item(id).ok_or_else(|| bad(CMD, "linked clip missing"))?;
            if q.track(track).is_none_or(|t| t.kind != TrackKind::Audio) {
                continue;
            }
            let (_, earlier) = old_q.find_item(id).ok_or_else(|| bad(CMD, "linked clip missing before edit"))?;
            let sound_head = earlier.item == after.item
                && before.item(earlier.item).map(|i| &i.kind) == p.item(after.item).map(|i| &i.kind)
                && earlier.speed == after.speed
                && earlier.source_in != after.source_in;
            let delta = (i128::from(after.start.0) - i128::from(new_start.0)) - (i128::from(earlier.start.0) - i128::from(old_start.0));
            if delta == 0 && !picture_head && !sound_head {
                continue;
            }
            let sync = link_tick(&prior.sync_offsets[member]).map_err(crate::EngineError::Other)?;
            let next = if picture_head && !coupled_head && !intent.overwrite {
                let source_delta = i128::from(new_source.0) - i128::from(old_source.0);
                let programme_delta = source_delta as f64 / old_speed;
                if !programme_delta.is_finite() || programme_delta.abs() > Tick::MAX.0 as f64 {
                    return Err(bad(CMD, "Linked clip timing exceeds the supported range."));
                }
                // Match the existing six-decimal Legacy sync field, including
                // its negative picture-slip sign. This never snaps source or
                // record clocks; the exact baseline below holds their sum.
                saved_precision(i128::from(sync.0) - programme_delta.round() as i128)?
            } else if picture_head || sound_head {
                sync.0.to_string()
            } else {
                let next = i64::try_from(i128::from(sync.0) + delta)
                    .ok()
                    .filter(|v| v.unsigned_abs() <= Tick::MAX.0 as u64)
                    .ok_or_else(|| bad(CMD, "Linked clip timing exceeds the supported range."))?;
                next.to_string()
            };
            if (picture_head || sound_head) && (delta != 0 || next != prior.sync_offsets[member]) {
                let next_sync = link_tick(&next).map_err(crate::EngineError::Other)?;
                let offset = i128::from(after.start.0) - i128::from(new_start.0) - i128::from(next_sync.0);
                let offset = i64::try_from(offset)
                    .ok()
                    .filter(|v| v.unsigned_abs() <= Tick::MAX.0 as u64)
                    .ok_or_else(|| bad(CMD, "Linked clip timing exceeds the supported range."))?;
                let offset = offset.to_string();
                if group.offsets[member] != offset {
                    group.offsets.insert(member.clone(), offset);
                    changed = true;
                }
            }
            if group.sync_offsets[member] != next {
                group.sync_offsets.insert(member.clone(), next);
                changed = true;
            }
        }
    }
    if changed {
        store(p, seq, &links)?;
    }
    marks.retain(|id| links.groups.iter().any(|g| &g.native == id));
    store_marks(p, seq, &marks)?;
    Ok(())
}

/// Older readers can write identical files for a sound-head trim and a
/// source slip/tail trim followed by a record move. The intended baseline/sync
/// split differs, so geometry alone cannot repair either one. Report the facts
/// without changing the project, dirty state, source file or immutable archive.
pub(crate) fn saved_position_conflicts(p: &filmcraft_project::Project) -> Result<Vec<Value>> {
    let sequences: Vec<_> = p.sequences().filter(|i| i.metadata.contains_key(COMPONENT_LINKS_KEY)).map(|i| i.id).collect();
    saved_sequence_conflicts_in(p, sequences)
}

pub(crate) fn saved_sequence_conflicts(p: &filmcraft_project::Project, sequence: ItemId) -> Result<Vec<Value>> {
    if !p.item(sequence).ok_or(crate::EngineError::NoSequence)?.metadata.contains_key(COMPONENT_LINKS_KEY) {
        return Ok(Vec::new());
    }
    saved_sequence_conflicts_in(p, vec![sequence])
}

fn saved_sequence_conflicts_in(p: &filmcraft_project::Project, sequences: Vec<ItemId>) -> Result<Vec<Value>> {
    let mut conflicts = Vec::new();
    for seq in sequences {
        let links = state(p, seq)?;
        let q = p.sequence(seq).ok_or(crate::EngineError::NoSequence)?;
        let marks = filmcraft_project::link_timing_marks(p, seq).map_err(crate::EngineError::Other)?;
        for group in &links.groups {
            let picture = group
                .members
                .iter()
                .filter_map(|id| link_address(id).ok())
                .filter_map(|id| q.find_item(ClipId(id)))
                .find(|(track, _)| q.track(*track).is_some_and(|t| t.kind == TrackKind::Video))
                .map(|(_, c)| c.start)
                .ok_or_else(|| bad(CMD, "linked picture missing"))?;
            for member in &group.members {
                let (track, clip) = q.find_item(ClipId(link_address(member).map_err(|e| bad(CMD, e))?)).ok_or_else(|| bad(CMD, "linked clip missing"))?;
                if q.track(track).is_none_or(|t| t.kind != TrackKind::Audio) {
                    continue;
                }
                let baseline = link_tick(&group.offsets[member]).map_err(|e| bad(CMD, e))?;
                let sync = link_tick(&group.sync_offsets[member]).map_err(|e| bad(CMD, e))?;
                let expected = (i128::from(picture.0) + i128::from(baseline.0) + i128::from(sync.0)).max(0);
                if !marks.contains(&group.native) && (i128::from(clip.start.0) - expected).abs() <= 254016 {
                    continue;
                }
                conflicts.push(json!({"sequence":seq.0,"clip":clip.id.0,"group":group.id,"status":"unresolved","code":"LINK_TIMING_AMBIGUOUS",
                    "recordStartTicks":clip.start.0.to_string(),"expectedStartTicks":expected.to_string(),"baselineTicks":baseline.0.to_string(),"syncTicks":sync.0.to_string(),
                    "message":"This linked pair has unresolved saved timing. Its positions are retained until sync is explicitly registered."}));
            }
        }
    }
    Ok(conflicts)
}

/// Poema links bind the matching cut even when it is a J/L split at another
/// record time. Ordinary projects keep FilmCraft's existing through-edit rule.
pub(crate) fn roll_pairs(
    project: &filmcraft_project::Project,
    sequence: ItemId,
    left: ClipId,
    right: ClipId,
    follow: bool,
) -> Result<Option<Vec<(ClipId, ClipId)>>> {
    if !follow {
        return Ok(None);
    }
    let Some(links) = ComponentLinks::read(project, sequence).map_err(crate::EngineError::Other)? else { return Ok(None) };
    let q = project.sequence(sequence).ok_or(crate::EngineError::NoSequence)?;
    let (Some((_, l)), Some((_, r))) = (q.find_item(left), q.find_item(right)) else {
        return Err(bad("timeline.roll", "The rolling cut is missing."));
    };
    let (Some(lg), Some(rg)) = (l.link, r.link) else {
        return Ok(None);
    };
    let mut tracks = BTreeSet::new();
    for group in links.groups.iter().filter(|g| g.native == lg.to_string() || g.native == rg.to_string()) {
        for member in &group.members {
            if let Some((track, _)) = q.find_item(ClipId(link_address(member).map_err(crate::EngineError::Other)?)) {
                tracks.insert(track);
            }
        }
    }
    let mut pairs = vec![(left, right)];
    for id in tracks {
        let track = q.track(id).ok_or(crate::EngineError::NoSequence)?;
        let cuts: Vec<_> = track.items.windows(2).filter(|w| w[0].link == Some(lg) && w[1].link == Some(rg) && w[0].end() == w[1].start).collect();
        if cuts.is_empty() {
            return Err(bad(
                "timeline.roll",
                format!("{} has no matching linked cut. Close its gap or turn linked selection off to roll only the chosen cut.", track.name),
            ));
        }
        if cuts.len() != 1 {
            return Err(bad(
                "timeline.roll",
                format!("{} has more than one matching linked cut on the same track. Choose the cut with linked selection off.", track.name),
            ));
        }
        let pair = (cuts[0][0].id, cuts[0][1].id);
        if !track.locked && !pairs.contains(&pair) {
            pairs.push(pair);
        }
    }
    Ok(Some(pairs))
}

pub(crate) fn link(s: &mut Session, p: &Value) -> Result<Value> {
    let intent: LinkIntent = serde_json::from_value(p.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    let clips = unique(intent.clips)?;
    if clips.len() < 2 {
        return Err(bad(CMD, "need at least two components"));
    }
    let seq = s.state.active_sequence.ok_or(crate::EngineError::NoSequence)?;
    s.edit_snapshot("Link components", move |p, _| {
        let mut state = state(p, seq)?;
        let q = p.sequence(seq).ok_or(crate::EngineError::NoSequence)?;
        let mut groups = vec![];
        for id in &clips {
            let (tid, c) = q.find_item(ClipId(*id)).ok_or_else(|| bad(CMD, "unknown component"))?;
            if q.track(tid).is_none_or(|t| t.locked) {
                return Err(bad(CMD, "component track is locked"));
            }
            if let Some(link) = c.link {
                let index = state.groups.iter().position(|g| g.native == link.to_string()).ok_or_else(|| bad(CMD, "missing canonical link intent"))?;
                if !groups.contains(&index) {
                    groups.push(index);
                }
            }
        }
        let mut members = vec![];
        for index in &groups {
            for id in &state.groups[*index].members {
                let id = link_address(id).map_err(|e| bad(CMD, e))?;
                if !members.contains(&id) {
                    members.push(id);
                }
            }
        }
        for id in &clips {
            if !members.contains(id) {
                members.push(*id);
            }
        }
        let mut video = None;
        for id in &members {
            let (tid, c) = q.find_item(ClipId(*id)).ok_or_else(|| bad(CMD, "missing linked component"))?;
            let track = q.track(tid).ok_or_else(|| bad(CMD, "missing track"))?;
            if track.kind == TrackKind::Video && video.replace(c.start).is_some() {
                return Err(bad(CMD, "canonical link requires one picture"));
            }
        }
        let start = video.ok_or_else(|| bad(CMD, "canonical link requires one picture"))?;
        let mut offsets = BTreeMap::new();
        let mut sync = BTreeMap::new();
        for id in &members {
            let key = id.to_string();
            let (tid, c) = q.find_item(ClipId(*id)).ok_or_else(|| bad(CMD, "missing component"))?;
            let audio = q.track(tid).is_some_and(|t| t.kind == TrackKind::Audio);
            let shift = if audio {
                link_tick(intent.sync_offsets.get(&key).ok_or_else(|| bad(CMD, "audio sync intent missing"))?).map_err(|e| bad(CMD, e))?
            } else {
                Tick::ZERO
            };
            offsets.insert(key.clone(), if audio { saved_precision(i128::from(c.start.0) - i128::from(start.0) - i128::from(shift.0))? } else { "0".into() });
            sync.insert(key, shift.0.to_string());
        }
        let alias = intent.id.or_else(|| groups.first().map(|i| state.groups[*i].id.clone()));
        let native = if let Some(index) = groups.first() { link_address(&state.groups[*index].native).map_err(|e| bad(CMD, e))? } else { p.alloc_id() };
        let group = ComponentLink {
            native: native.to_string(),
            id: alias.unwrap_or_else(|| format!("native-link-{native}")),
            members: members.iter().map(u64::to_string).collect(),
            offsets,
            sync_offsets: sync,
            provenance: intent.provenance,
        };
        let old: BTreeSet<_> = groups.iter().map(|i| state.groups[*i].native.clone()).collect();
        state.groups.retain(|g| !old.contains(&g.native));
        state.groups.push(group.clone());
        let q = p.sequence_mut(seq).ok_or(crate::EngineError::NoSequence)?;
        for id in &members {
            q.find_item_mut(ClipId(*id)).ok_or_else(|| bad(CMD, "component disappeared"))?.1.link = Some(native);
        }
        store(p, seq, &state)?;
        let mut marks = filmcraft_project::link_timing_marks(p, seq).map_err(crate::EngineError::Other)?;
        marks.retain(|id| id != &native.to_string() && !old.contains(id));
        store_marks(p, seq, &marks)?;
        Ok(json!({"link":native,"id":group.id,"members":members}))
    })
}
pub(crate) fn unlink(s: &mut Session, p: &Value) -> Result<Value> {
    let intent: UnlinkIntent = serde_json::from_value(p.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    let clips = unique(intent.clips)?;
    let seq = s.state.active_sequence.ok_or(crate::EngineError::NoSequence)?;
    let prior = state(&s.project, seq)?;
    if !clips.iter().any(|id| prior.groups.iter().any(|g| g.members.contains(&id.to_string()))) {
        return Ok(json!({"changed":[]}));
    }
    s.edit_snapshot("Unlink components", move |p, _| {
        let unresolved: BTreeSet<_> = saved_sequence_conflicts(p, seq)?.into_iter().filter_map(|c| c["group"].as_str().map(str::to_owned)).collect();
        let mut state = state(p, seq)?;
        let mut changed = vec![];
        for id in clips {
            let key = id.to_string();
            let Some(index) = state.groups.iter().position(|g| g.members.contains(&key)) else { continue };
            let group = &mut state.groups[index];
            let q = p.sequence_mut(seq).ok_or(crate::EngineError::NoSequence)?;
            let (track, _) = q.find_item(ClipId(id)).ok_or_else(|| bad(CMD, "missing component"))?;
            if q.track(track).is_none_or(|t| t.locked) {
                return Err(bad(CMD, "component track is locked"));
            }
            q.find_item_mut(ClipId(id)).ok_or_else(|| bad(CMD, "missing component"))?.1.link = None;
            changed.push(id);
            group.members.retain(|m| m != &key);
            group.offsets.remove(&key);
            group.sync_offsets.remove(&key);
            if group.members.len() < 2 {
                for member in &group.members {
                    q.find_item_mut(ClipId(link_address(member).map_err(|e| bad(CMD, e))?)).ok_or_else(|| bad(CMD, "missing component"))?.1.link = None;
                }
                state.groups.remove(index);
            }
        }
        store(p, seq, &state)?;
        let mut marks = filmcraft_project::link_timing_marks(p, seq).map_err(crate::EngineError::Other)?;
        marks.extend(state.groups.iter().filter(|g| unresolved.contains(&g.id)).map(|g| g.native.clone()));
        marks.retain(|id| state.groups.iter().any(|g| &g.native == id));
        store_marks(p, seq, &marks)?;
        Ok(json!({"changed":changed}))
    })
}

pub(crate) fn store_marks(p: &mut filmcraft_project::Project, seq: ItemId, marks: &BTreeSet<String>) -> Result<()> {
    let item = p.item_mut(seq).ok_or(crate::EngineError::NoSequence)?;
    if marks.is_empty() {
        item.metadata.remove(filmcraft_project::LINK_TIMING_AMBIGUITY_KEY);
    } else {
        item.metadata.insert(filmcraft_project::LINK_TIMING_AMBIGUITY_KEY.into(), json!({"schema":1,"groups":marks}).to_string());
    }
    Ok(())
}
/// A temporary transport vector, not a reconstructed baseline or sync intent.
pub(crate) fn observed_offsets(p: &filmcraft_project::Project, seq: ItemId) -> Result<BTreeMap<ClipId, Tick>> {
    let conflicts = saved_sequence_conflicts(p, seq)?;
    let ids: BTreeSet<_> = conflicts.iter().filter_map(|v| v["group"].as_str()).collect();
    let Some(links) = ComponentLinks::read(p, seq).map_err(crate::EngineError::Other)? else { return Ok(BTreeMap::new()) };
    let q = p.sequence(seq).ok_or(crate::EngineError::NoSequence)?;
    let mut out = BTreeMap::new();
    for g in links.groups.iter().filter(|g| ids.contains(g.id.as_str())) {
        let picture = g
            .members
            .iter()
            .filter_map(|v| link_address(v).ok())
            .filter_map(|v| q.find_item(ClipId(v)))
            .find(|(t, _)| q.track(*t).is_some_and(|t| t.kind == TrackKind::Video))
            .ok_or_else(|| bad(CMD, "linked picture missing"))?
            .1
            .start;
        for member in &g.members {
            let id = ClipId(link_address(member).map_err(crate::EngineError::Other)?);
            let (track, c) = q.find_item(id).ok_or_else(|| bad(CMD, "linked clip missing"))?;
            if q.track(track).is_some_and(|t| t.kind == TrackKind::Audio) {
                out.insert(id, c.start - picture);
            }
        }
    }
    Ok(out)
}
