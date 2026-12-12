//! Poema canonical link intent. Physical membership remains TrackItem::link;
//! this checked native metadata retains editorial order and synchronization intent.
use crate::{ClipId, ItemId, Project, Sequence, TrackKind};
use filmcraft_time::Tick;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
pub const LINK_TIMING_AMBIGUITY_KEY: &str = "poema.linkTimingAmbiguous.v1";
pub const COMPONENT_LINKS_KEY: &str = "poema.componentLinks.v1";
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentLinks {
    pub schema: u32,
    pub groups: Vec<ComponentLink>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentLink {
    pub native: String,
    pub id: String,
    pub members: Vec<String>,
    pub offsets: BTreeMap<String, String>,
    pub sync_offsets: BTreeMap<String, String>,
    pub provenance: Value,
}
pub fn link_address(text: &str) -> Result<u64, String> {
    let value = text.parse::<u64>().map_err(|_| "invalid native link address")?;
    if value.to_string() != text {
        return Err("noncanonical native link address".into());
    }
    Ok(value)
}
pub fn link_tick(text: &str) -> Result<Tick, String> {
    let value = text.parse::<i64>().map_err(|_| "invalid native link offset")?;
    if value.to_string() != text || value.unsigned_abs() > Tick::MAX.0 as u64 {
        return Err("invalid native link offset".into());
    }
    Ok(Tick(value))
}
impl ComponentLinks {
    pub fn read(project: &Project, sequence: ItemId) -> Result<Option<Self>, String> {
        let Some(raw) = project.item(sequence).and_then(|i| i.metadata.get(COMPONENT_LINKS_KEY)) else { return Ok(None) };
        if raw.len() > 65536 {
            return Err("canonical link state exceeds 64 KiB".into());
        }
        let state: Self = serde_json::from_str(raw).map_err(|e| format!("invalid canonical links: {e}"))?;
        state.check(project.sequence(sequence).ok_or("canonical links require a sequence")?)?;
        Ok(Some(state))
    }
    pub fn check(&self, q: &Sequence) -> Result<(), String> {
        if self.schema != 1 || self.groups.len() > 256 {
            return Err("unknown or excessive canonical link state".into());
        }
        let mut groups = BTreeSet::new();
        let mut aliases = BTreeSet::new();
        let mut all = BTreeSet::new();
        for group in &self.groups {
            let native = link_address(&group.native)?;
            if !groups.insert(native)
                || group.id.is_empty()
                || group.id.len() > 160
                || !aliases.insert(&group.id)
                || group.members.len() < 2
                || group.members.len() > 256
                || !group.provenance.is_object()
                || serde_json::to_string(&group.provenance).map_err(|e| e.to_string())?.len() > 4096
            {
                return Err("invalid or duplicate canonical link group".into());
            }
            let members: BTreeSet<_> = group.members.iter().cloned().collect();
            if members.len() != group.members.len()
                || members != group.offsets.keys().cloned().collect()
                || members != group.sync_offsets.keys().cloned().collect()
            {
                return Err("canonical link members/offsets disagree".into());
            }
            let mut video = 0;
            for member in &group.members {
                let id = ClipId(link_address(member)?);
                if !all.insert(id) || all.len() > 4096 {
                    return Err("duplicate or excessive canonical link members".into());
                }
                let (track, clip) = q.find_item(id).ok_or("canonical link has missing member; this native edit needs link preservation proof")?;
                if clip.link != Some(native) {
                    return Err("native edit would discard canonical link intent; use the proved component link command".into());
                }
                match q.track(track).ok_or("missing component track")?.kind {
                    TrackKind::Video => video += 1,
                    TrackKind::Audio => {}
                }
                link_tick(&group.offsets[member])?;
                link_tick(&group.sync_offsets[member])?;
            }
            if video != 1 {
                return Err("canonical links require exactly one video and audio partners".into());
            }
            let physical: BTreeSet<_> = q.all_tracks().flat_map(|t| &t.items).filter(|c| c.link == Some(native)).map(|c| c.id.0.to_string()).collect();
            if physical != members {
                return Err("native split/copy membership needs canonical link preservation proof".into());
            }
        }
        if q.all_tracks().flat_map(|t| &t.items).any(|c| c.link.is_some_and(|id| !groups.contains(&id))) {
            return Err("native link has no canonical intent; use the proved component link command".into());
        }
        Ok(())
    }
    pub fn validate_project(project: &Project) -> Result<(), String> {
        for item in project.items.values() {
            if item.metadata.contains_key(LINK_TIMING_AMBIGUITY_KEY) {
                if project.sequence(item.id).is_none() {
                    return Err("unresolved linked timing requires a sequence".into());
                }
                link_timing_marks(project, item.id)?;
            }
            if item.metadata.contains_key(COMPONENT_LINKS_KEY) {
                Self::read(project, item.id)?;
            }
        }
        Ok(())
    }
}

/// Explicitly unresolved native groups; geometry alone may cease to show a
/// mismatch at a zero clamp. Only registration removes a surviving mark.
pub fn link_timing_marks(project: &Project, sequence: ItemId) -> Result<BTreeSet<String>, String> {
    let Some(raw) = project.item(sequence).and_then(|i| i.metadata.get(LINK_TIMING_AMBIGUITY_KEY)) else { return Ok(BTreeSet::new()) };
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Marks {
        schema: u32,
        groups: Vec<String>,
    }
    if raw.len() > 8192 {
        return Err("unresolved link timing exceeds its bound".into());
    }
    let marks: Marks = serde_json::from_str(raw).map_err(|e| format!("invalid unresolved link timing: {e}"))?;
    let groups: BTreeSet<_> = marks.groups.iter().cloned().collect();
    if marks.schema != 1 || groups.len() != marks.groups.len() || groups.len() > 256 || groups.iter().any(|g| link_address(g).is_err()) {
        return Err("invalid unresolved link groups".into());
    }
    Ok(groups)
}
