//! Immutable native sequence versions, separate from Project's snapshot Undo.
//! Project files carry this as essential engine state, never optional UI view data.
use crate::{ItemId, Project};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};

pub const MAX_SEQUENCE_VERSIONS: usize = 256;
pub const MAX_HISTORY_KEYS: usize = 64;
pub const MAX_EDITORIAL_VERSION: u64 = (1u64 << 53) - 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SequenceVersion {
    pub project_id: String,
    pub sequence_id: String,
    pub native_sequence: ItemId,
    pub version: u64,
    /// Native model snapshot, not a Poema timeline document or replacement JSON.
    pub snapshot: Arc<Project>,
    pub signature: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SequenceHistory {
    /// Imported historical ids are reserved even before their graphs are transferred.
    pub floors: BTreeMap<String, u64>,
    pub versions: BTreeMap<String, BTreeMap<u64, Arc<SequenceVersion>>>,
}

fn identifier(value: &str) -> bool {
    !value.is_empty() && value.len() <= 160 && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
}
impl SequenceHistory {
    pub fn key(project_id: &str, sequence_id: &str) -> Result<String, String> {
        if !identifier(project_id) || !identifier(sequence_id) {
            return Err("invalid native history identity".into());
        }
        // '|' cannot occur in either validated component.
        Ok(format!("{project_id}|{sequence_id}"))
    }
    fn namespaces(&self) -> usize {
        self.floors.keys().chain(self.versions.keys()).collect::<std::collections::BTreeSet<_>>().len()
    }
    pub fn is_empty(&self) -> bool {
        self.floors.is_empty() && self.versions.is_empty()
    }
    pub fn high_water(&self, key: &str, current: u64) -> u64 {
        current.max(self.floors.get(key).copied().unwrap_or(0)).max(self.versions.get(key).and_then(|v| v.last_key_value()).map(|(v, _)| *v).unwrap_or(0))
    }
    pub fn next_version(&self, key: &str, current: u64) -> Result<u64, String> {
        self.high_water(key, current).checked_add(1).filter(|v| *v <= MAX_EDITORIAL_VERSION).ok_or_else(|| "native editorial version counter exhausted".into())
    }
    pub fn declare_floor(&mut self, key: String, floor: u64) -> Result<(), String> {
        let (project, sequence) = key.split_once('|').ok_or("invalid native history key")?;
        Self::key(project, sequence)?;
        if floor > MAX_EDITORIAL_VERSION || (!self.floors.contains_key(&key) && !self.versions.contains_key(&key) && self.namespaces() >= MAX_HISTORY_KEYS) {
            return Err("native version floor capacity exceeded".into());
        }
        let before = self.floors.get(&key).copied().unwrap_or(0);
        self.floors.insert(key, before.max(floor));
        Ok(())
    }
    pub fn insert(&mut self, version: SequenceVersion) -> Result<(), String> {
        let key = Self::key(&version.project_id, &version.sequence_id)?;
        if version.version > MAX_EDITORIAL_VERSION || version.snapshot.sequence(version.native_sequence).is_none() {
            return Err("invalid native version snapshot".into());
        }
        if !self.versions.contains_key(&key) && !self.floors.contains_key(&key) && self.namespaces() >= MAX_HISTORY_KEYS {
            return Err("native version namespace capacity exceeded".into());
        }
        if self.versions.values().map(|v| v.len()).sum::<usize>() >= MAX_SEQUENCE_VERSIONS {
            return Err("native history total version bound exceeded".into());
        }
        let versions = self.versions.entry(key).or_default();
        if versions.contains_key(&version.version) {
            return Err("native versions are immutable; overwriting is forbidden".into());
        }
        if versions.len() >= MAX_SEQUENCE_VERSIONS {
            return Err("native version snapshot capacity exceeded".into());
        }
        versions.insert(version.version, Arc::new(version));
        Ok(())
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.namespaces() > MAX_HISTORY_KEYS
            || self.floors.len() > MAX_HISTORY_KEYS
            || self.versions.len() > MAX_HISTORY_KEYS
            || self.versions.values().map(|v| v.len()).sum::<usize>() > MAX_SEQUENCE_VERSIONS
        {
            return Err("native history namespace bound exceeded".into());
        }
        for (key, floor) in &self.floors {
            let (project, sequence) = key.split_once('|').ok_or("invalid native history key")?;
            if Self::key(project, sequence)? != *key || *floor > MAX_EDITORIAL_VERSION {
                return Err("invalid native history floor".into());
            }
        }
        for (key, versions) in &self.versions {
            if versions.len() > MAX_SEQUENCE_VERSIONS {
                return Err("native version snapshot bound exceeded".into());
            }
            for (id, version) in versions {
                if Self::key(&version.project_id, &version.sequence_id)? != *key
                    || *id != version.version
                    || *id > MAX_EDITORIAL_VERSION
                    || version.signature.len() != 64
                    || !version.signature.bytes().all(|b| b.is_ascii_hexdigit())
                    || version.snapshot.items.len() > 16384
                    || version.snapshot.sequence(version.native_sequence).is_none()
                {
                    return Err("invalid native version identity/snapshot".into());
                }
                for item in version.snapshot.sequences() {
                    if let Some(sequence) = item.as_sequence() {
                        sequence.check_bounds()?;
                    }
                }
            }
        }
        Ok(())
    }
    pub fn validate_project(&self, project: &Project) -> Result<(), String> {
        self.validate()?;
        for item in project.sequences() {
            let Some(text) = item.metadata.get("poema.held.v1") else { continue };
            if text.len() > 32768 {
                return Err("native held pointer bound".into());
            }
            let pending: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
            if pending.is_null() {
                continue;
            }
            let editorial: serde_json::Value =
                serde_json::from_str(item.metadata.get("poema.editorial.v1").ok_or("held pointer has no alias")?).map_err(|e| e.to_string())?;
            let key = Self::key(
                editorial["project_id"].as_str().ok_or("held project identity")?,
                editorial["sequence_id"].as_str().ok_or("held sequence identity")?,
            )?;
            let version = pending["version"].as_u64().ok_or("held version identity")?;
            if pending.as_object().is_none_or(|v| v.len() != 3 || v.keys().any(|k| !matches!(k.as_str(), "version" | "base" | "props")))
                || !pending["props"].is_object()
                || pending["base"].as_str().is_none_or(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
                || self.versions.get(&key).and_then(|v| v.get(&version)).is_none_or(|v| v.native_sequence != item.id)
            {
                return Err("invalid or dangling native held pointer".into());
            }
        }
        Ok(())
    }
}
