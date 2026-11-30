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
pub struct AssemblyAudit {
    pub version: u64,
    pub file: String,
}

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
    /// Ruling audit survives cut Undo, like legacy project-level follows. The
    /// native engine appends records; no client may replace the current cut.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub follow_records: BTreeMap<String, Vec<serde_json::Value>>,
    /// Project-level assembly receipt, deliberately outside cut Undo. The
    /// immutable version graph remains the authority for its proposed picture.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub assembly_audits: BTreeMap<String, AssemblyAudit>,
    /// A committed choice is durable even if its host-side finish-record mirror
    /// fails, or the editor undoes the cut. Never dropped as optional view data.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fit_pick_records: BTreeMap<String, Vec<serde_json::Value>>,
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
        self.floors
            .keys()
            .chain(self.versions.keys())
            .chain(self.follow_records.keys())
            .chain(self.assembly_audits.keys())
            .chain(self.fit_pick_records.keys())
            .collect::<std::collections::BTreeSet<_>>()
            .len()
    }
    pub fn is_empty(&self) -> bool {
        self.floors.is_empty()
            && self.versions.is_empty()
            && self.follow_records.is_empty()
            && self.assembly_audits.is_empty()
            && self.fit_pick_records.is_empty()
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
        if floor > MAX_EDITORIAL_VERSION
            || (!self.floors.contains_key(&key)
                && !self.versions.contains_key(&key)
                && !self.follow_records.contains_key(&key)
                && !self.assembly_audits.contains_key(&key)
                && !self.fit_pick_records.contains_key(&key)
                && self.namespaces() >= MAX_HISTORY_KEYS)
        {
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
        if !self.versions.contains_key(&key)
            && !self.floors.contains_key(&key)
            && !self.follow_records.contains_key(&key)
            && !self.assembly_audits.contains_key(&key)
            && !self.fit_pick_records.contains_key(&key)
            && self.namespaces() >= MAX_HISTORY_KEYS
        {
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
    /// Bound opaque legacy ruling fields without interpreting or rewriting
    /// perception's words. Keys/actions/versions are the audit's native index.
    pub fn validate_follow_entries(entries: &[serde_json::Value]) -> Result<(), String> {
        if entries.len() > 300 || serde_json::to_vec(entries).map_err(|e| e.to_string())?.len() > 32768 {
            return Err("native follow record exceeds its bounded capacity".into());
        }
        for entry in entries {
            if entry.as_object().is_none_or(|o| o.len() > 24)
                || entry.get("key").and_then(serde_json::Value::as_str).is_none_or(|k| k.is_empty() || k.len() > 2048)
                || !matches!(entry.get("action").and_then(serde_json::Value::as_str), Some("flagged" | "removed"))
                || entry.get("version").and_then(serde_json::Value::as_u64).is_none_or(|v| v > MAX_EDITORIAL_VERSION)
            {
                return Err("invalid native follow record identity/action/version".into());
            }
        }
        Ok(())
    }
    /// Rows retain Poema's schema-2 choice semantics; native history owns the
    /// durable publication, not the ranking or the proposed source windows.
    pub fn validate_fit_pick_entries(key: &str, entries: &[serde_json::Value]) -> Result<(), String> {
        let (project, sequence) = key.split_once('|').ok_or("invalid fit-pick namespace")?;
        if Self::key(project, sequence)? != key || entries.len() > 256 || serde_json::to_vec(entries).map_err(|e| e.to_string())?.len() > 1048576 {
            return Err("native fit-pick receipt capacity exceeded".into());
        }
        let mut ids = std::collections::BTreeSet::new();
        for row in entries {
            let id = row["id"].as_str().ok_or("fit-pick receipt needs an id")?;
            if !identifier(id)
                || !id.starts_with("fr_")
                || !ids.insert(id)
                || row["schema"].as_u64() != Some(2)
                || row["via"].as_str() != Some("candidate-pick")
                || row["kind"].as_str() != Some("pick")
                || row["op"].as_str() != Some("fit_window")
                || row["class"].as_str() != Some("taste")
                || row["train"].as_bool() != Some(true)
                || row["source"]["timeline_id"].as_str() != Some(sequence)
                || row["proposal"]["sequence"].as_str() != Some(sequence)
                || row["result"]["version"].as_u64().is_none_or(|v| v > MAX_EDITORIAL_VERSION)
                || !matches!(row["provenance"]["by"].as_str(), Some("human" | "agent"))
                || row["proposal"]["candidates"].as_array().is_none_or(|c| c.is_empty() || c.len() > 3)
                || row["result"]["chosen"].as_u64().is_none_or(|v| v >= row["proposal"]["candidates"].as_array().map_or(0, Vec::len) as u64)
                || row["before"].as_array().is_none_or(|v| v.len() != 1)
                || row["after"].as_array().is_none_or(|v| v.len() != 1)
                || row.as_object().is_none_or(|o| o.len() > 32)
            {
                return Err("invalid native fit-pick receipt identity or policy".into());
            }
        }
        Ok(())
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.namespaces() > MAX_HISTORY_KEYS
            || self.floors.len() > MAX_HISTORY_KEYS
            || self.versions.len() > MAX_HISTORY_KEYS
            || self.follow_records.len() > MAX_HISTORY_KEYS
            || self.assembly_audits.len() > MAX_HISTORY_KEYS
            || self.fit_pick_records.len() > MAX_HISTORY_KEYS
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
        for (key, entries) in &self.follow_records {
            let (project, sequence) = key.split_once('|').ok_or("invalid native follow namespace")?;
            if Self::key(project, sequence)? != *key {
                return Err("invalid native follow namespace".into());
            }
            Self::validate_follow_entries(entries)?;
        }
        let mut fit_ids = std::collections::BTreeSet::new();
        for (key, entries) in &self.fit_pick_records {
            Self::validate_fit_pick_entries(key, entries)?;
            for row in entries {
                if !fit_ids.insert(row["id"].as_str().ok_or("missing fit-pick id")?) {
                    return Err("duplicate native fit-pick id across sequences".into());
                }
            }
        }
        for (key, audit) in &self.assembly_audits {
            let (project, sequence) = key.split_once('|').ok_or("invalid native assembly namespace")?;
            if Self::key(project, sequence)? != *key
                || audit.version > MAX_EDITORIAL_VERSION
                || audit.file != format!("assembly_{sequence}_v{}.json", audit.version)
                || self.versions.get(key).is_none_or(|versions| !versions.contains_key(&audit.version))
            {
                return Err("invalid or unarchived native assembly audit".into());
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
                crate::ComponentLinks::validate_project(&version.snapshot)?;
                crate::FrameLayout::validate_project(&version.snapshot)?;
                crate::ProgramTransition::validate_project(&version.snapshot)?;
                crate::AudioCrossfade::validate_project(&version.snapshot)?;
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
        crate::ComponentLinks::validate_project(project)?;
        crate::FrameLayout::validate_project(project)?;
        crate::ProgramTransition::validate_project(project)?;
        crate::AudioCrossfade::validate_project(project)?;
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

#[cfg(test)]
mod follow_tests {
    use super::*;
    fn entry() -> serde_json::Value {
        serde_json::json!({"key":"c_own|sort:moved:ceremony","clip_id":"c_own","asset":"a_own","kind":"sort","what":"moved","from":"prep","to":"ceremony","action":"removed","version":2,"ts":"synthetic timestamp"})
    }
    #[test]
    fn follow_records_are_essential_and_keep_exact_ruling_fields() {
        let mut history = SequenceHistory::default();
        let original = serde_json::to_value(&history).unwrap();
        assert!(!original.as_object().unwrap().contains_key("follow_records"));
        let loaded: SequenceHistory = serde_json::from_value(original).unwrap();
        assert_eq!(loaded, history);
        let row = entry();
        history.follow_records.insert(SequenceHistory::key("p_own", "q_own").unwrap(), vec![row.clone()]);
        assert!(!history.is_empty());
        history.validate().unwrap();
        let restored: SequenceHistory = serde_json::from_slice(&serde_json::to_vec(&history).unwrap()).unwrap();
        assert_eq!(restored, history);
        assert_eq!(restored.follow_records["p_own|q_own"][0], row);
    }
    #[test]
    fn follow_records_share_namespace_capacity_and_reject_invalid_or_excessive_entries() {
        let mut history = SequenceHistory::default();
        for n in 0..MAX_HISTORY_KEYS - 1 {
            history.declare_floor(SequenceHistory::key("p_own", &format!("q_{n}")).unwrap(), 1).unwrap();
        }
        history.follow_records.insert(SequenceHistory::key("p_own", "q_audit").unwrap(), vec![entry()]);
        history.validate().unwrap();
        assert!(history.declare_floor(SequenceHistory::key("p_own", "q_overflow").unwrap(), 1).is_err());
        for (key, value) in [("key", serde_json::json!("")), ("action", serde_json::json!("replace")), ("version", serde_json::json!(-1))] {
            let mut bad = entry();
            bad[key] = value;
            assert!(SequenceHistory::validate_follow_entries(&[bad]).is_err());
        }
        assert!(SequenceHistory::validate_follow_entries(&vec![entry(); 301]).is_err());
        let mut huge = entry();
        huge["change"] = serde_json::json!("x".repeat(32768));
        assert!(SequenceHistory::validate_follow_entries(&[huge]).is_err());
    }
}
