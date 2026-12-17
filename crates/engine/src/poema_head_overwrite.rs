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
    pub(super) fn apply(&self, q: &mut Sequence, ctx: &mut edit::EditCtx<'_>, ranges: &[(TrackId, Tick, Tick)], moving: &[ClipId]) -> Result<()> {
        const CMD: &str = "timeline.move";
        for g in &self.links.groups {
            let ids = g.members.iter().map(|k| link_address(k).map(ClipId).map_err(EngineError::Other)).collect::<Result<Vec<_>>>()?;
            let Some((track, v)) = ids.iter().filter_map(|id| q.find_item(*id)).find(|(t, _)| q.track(*t).is_some_and(|t| t.kind == TrackKind::Video)) else {
                continue;
            };
            if moving.contains(&v.id) {
                continue;
            }
            let Some(end) = ranges.iter().filter(|(t, a, b)| *t == track && *a <= v.start && *b > v.start).map(|(_, _, b)| *b).max() else { continue };
            if end >= v.end() {
                continue;
            }
            if self.ambiguous.iter().any(|c| c["group"] == g.id) {
                return Err(crate::poema_component_links::unresolved_edit());
            }
            let delta = end - v.start;
            let duration = v.duration;
            let picture = v.id;
            let targets: Vec<_> = ids.into_iter().filter(|id| *id == picture || self.follow).collect();
            let protection = crate::poema_human_trim::capture(q, &targets, self.human);
            for id in targets {
                let (track, c) = q.find_item(id).ok_or(edit::EditError::NoItem(id))?;
                if q.track(track).is_some_and(|t| t.locked) {
                    return Err(edit::EditError::Locked.into());
                }
                if !self.human && c.identity.as_ref().is_some_and(|i| i.human_protected()) {
                    return Err(bad(CMD, "A clip in this overwrite is pinned by a person."));
                }
                let excess = c.duration - duration;
                if excess > Tick::ZERO && edit::trim(q, id, Edge::Out, TrimMode::Regular, -excess, ctx)? != -excess {
                    return Err(bad(CMD, "The linked sound cannot end at the picture cut."));
                }
                if edit::trim(q, id, Edge::In, TrimMode::Regular, delta, ctx)? != delta {
                    return Err(bad(CMD, "The overwrite would leave no playable linked fragment."));
                }
            }
            crate::poema_human_trim::protect(q, protection);
        }
        Ok(())
    }
}
