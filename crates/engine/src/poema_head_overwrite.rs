//! Cut the destination before overwrite can allocate a fresh tail id.
//! Every surviving member keeps its own clock, link and editorial identity.
use crate::{EngineError, Result, Session, commands::bad};
use filmcraft_edit::{self as edit, Edge, TrimMode};
use filmcraft_project::{ClipId, ComponentLinks, Sequence, TrackId, TrackKind, link_address};
use filmcraft_time::Tick;

pub(super) struct Heads {
    links: ComponentLinks,
    ambiguous: Vec<serde_json::Value>,
    human: bool,
    follow: bool,
}
impl Heads {
    pub(super) fn plan(s: &Session, follow: bool) -> Result<Option<Self>> {
        let seq = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
        let Some(links) = ComponentLinks::read(&s.project, seq).map_err(EngineError::Other)? else { return Ok(None) };
        let ambiguous = crate::poema_component_links::saved_sequence_conflicts(&s.project, seq)?;
        Ok(Some(Self { links, ambiguous, human: !s.agent_bridge.staging, follow }))
    }
    pub(super) fn apply(
        mut self,
        q: &mut Sequence,
        ctx: &mut edit::EditCtx<'_>,
        ranges: &[(TrackId, Tick, Tick)],
        moving: &[ClipId],
    ) -> Result<Option<ComponentLinks>> {
        const CMD: &str = "timeline.move";
        let mut changed = false;
        for mut g in std::mem::take(&mut self.links.groups) {
            let ids = g.members.iter().map(|k| link_address(k).map(ClipId).map_err(EngineError::Other)).collect::<Result<Vec<_>>>()?;
            let (track, v) = ids
                .iter()
                .filter_map(|id| q.find_item(*id))
                .find(|(t, _)| q.track(*t).is_some_and(|t| t.kind == TrackKind::Video))
                .ok_or_else(|| bad(CMD, "Missing linked picture."))?;
            let cover = ranges.iter().find(|(t, a, b)| *t == track && *a < v.end() && *b > v.start);
            let Some(&(_, start, end)) = cover.filter(|_| !moving.contains(&v.id)) else {
                self.links.groups.push(g);
                continue;
            };
            if self.ambiguous.iter().any(|c| c["group"] == g.id) {
                return Err(crate::poema_component_links::unresolved_edit());
            }

            let left = start.max(v.start) - v.start;
            let right = end.min(v.end()) - v.start;
            let duration = v.duration;
            let picture = v.id;
            // Linked selection expands the incoming drag before planning. It
            // still observes partner locks, but cannot add destination tracks.
            let mut targets = Vec::new();
            for id in ids {
                let (lane, _) = q.find_item(id).ok_or(edit::EditError::NoItem(id))?;
                if (id == picture || self.follow) && q.track(lane).is_some_and(|t| t.locked) {
                    return Err(edit::EditError::Locked.into());
                }
                if ranges.iter().any(|(dst, _, _)| *dst == lane) {
                    targets.push(id);
                }
            }
            let protection = crate::poema_human_trim::capture_gesture(q, &targets, self.human);
            let mut split = std::collections::HashMap::new();
            let mut tail = g.clone();
            tail.members.clear();
            tail.offsets.clear();
            tail.sync_offsets.clear();
            for id in targets {
                let (track, c) = q.find_item(id).ok_or(edit::EditError::NoItem(id))?;
                if q.track(track).is_some_and(|t| t.locked) {
                    return Err(edit::EditError::Locked.into());
                }
                if !self.human && c.identity.as_ref().is_some_and(|i| i.human_protected()) {
                    return Err(bad(CMD, "A clip in this overwrite is pinned by a person."));
                }
                let key = id.0.to_string();
                let len = c.duration;
                let at = c.start;
                if left == Tick::ZERO && (right >= duration || right >= len) {
                    let t = q.track_mut(track).ok_or(edit::EditError::NoTrack(track))?;
                    t.items.retain(|c| c.id != id);
                    edit::remove_orphan_transitions(t);
                    g.members.retain(|m| *m != key);
                    g.offsets.remove(&key);
                    g.sync_offsets.remove(&key);
                    changed = true;
                    continue;
                }
                if len <= left {
                    continue;
                }
                // Sound follows the surviving picture span measured from its
                // own head, preserving separate-recorder timing.
                if len > duration && edit::trim(q, id, Edge::Out, TrimMode::Regular, duration - len, ctx)? != duration - len {
                    return Err(bad(CMD, "The sound cannot end at the picture cut."));
                }
                if left == Tick::ZERO {
                    if edit::trim(q, id, Edge::In, TrimMode::Regular, right, ctx)? != right {
                        return Err(bad(CMD, "The overwrite would leave no playable linked fragment."));
                    }
                    continue;
                }
                if right < len.min(duration) {
                    let child = edit::split_track_at(q.track_mut(track).ok_or(edit::EditError::NoTrack(track))?, at + right, ctx, &mut split)
                        .ok_or_else(|| bad(CMD, "Cannot split this linked clip."))?;
                    let new = child.0.to_string();
                    tail.members.push(new.clone());
                    tail.offsets.insert(new.clone(), g.offsets[&key].clone());
                    tail.sync_offsets.insert(new, g.sync_offsets[&key].clone());
                }
                let delta = left - q.find_item(id).ok_or(edit::EditError::NoItem(id))?.1.duration;
                if edit::trim(q, id, Edge::Out, TrimMode::Regular, delta, ctx)? != delta {
                    return Err(bad(CMD, "The overwrite would leave no playable linked fragment."));
                }
            }
            crate::poema_human_trim::protect_gesture(q, protection);
            if !tail.members.is_empty() {
                changed = true;
                tail.native = split.get(&link_address(&g.native).map_err(EngineError::Other)?).ok_or_else(|| bad(CMD, "Missing split link."))?.to_string();
                tail.id = format!("link_{}", tail.native);
            }
            for part in [g, tail] {
                if part.members.len() > 1
                    && part.members.iter().any(|k| link_address(k).ok().and_then(|id| q.find_item(ClipId(id))).is_some_and(|(t, _)| t == track))
                {
                    self.links.groups.push(part);
                } else {
                    for key in part.members {
                        q.find_item_mut(ClipId(link_address(&key).map_err(EngineError::Other)?))
                            .ok_or_else(|| bad(CMD, "Missing surviving component."))?
                            .1
                            .link = None;
                    }
                }
            }
        }
        Ok(changed.then_some(self.links))
    }
}
