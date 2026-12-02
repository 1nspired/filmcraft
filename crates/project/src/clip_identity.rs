//! Poema clip provenance. ClipIdentity's instance fields are lifted from native v185;
//! timed handoff spans extend that carrier for the four-door slice.
use filmcraft_time::Tick;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClipIdentity {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub annotations: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protection: Option<String>,
    /// Stable handoffids.js tokens with their original media-time interval.
    /// Copy on split; intersect at readback, never mint a new editorial id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub handoff_spans: Vec<HandoffSpan>,
    /// Current source time minus the original carrier's source time. Source
    /// replacement moves this native mapping, never the original evidence.
    /// Decimal strings keep control-channel identity copies exact in JavaScript.
    #[serde(default, skip_serializing_if = "zero_offset", with = "decimal_tick")]
    pub handoff_offset: Tick,
}

fn zero_offset(value: &Tick) -> bool {
    *value == Tick::ZERO
}
mod decimal_tick {
    use filmcraft_time::Tick;
    use serde::{Deserialize, Deserializer, Serializer, de::Error};
    pub fn serialize<S: Serializer>(value: &Tick, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&value.0.to_string())
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Tick, D::Error> {
        let text = String::deserialize(deserializer)?;
        if text.len() > 32 {
            return Err(D::Error::custom("handoff offset exceeds its bound"));
        }
        let value = text.parse::<i64>().map_err(D::Error::custom)?;
        if value.to_string() != text {
            return Err(D::Error::custom("handoff offset must be canonical decimal ticks"));
        }
        if value.unsigned_abs() > Tick::MAX.0 as u64 {
            return Err(D::Error::custom("handoff offset outside native range"));
        }
        Ok(Tick(value))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HandoffSpan {
    pub carrier: String,
    pub source_in: Tick,
    pub source_out: Tick,
}

impl ClipIdentity {
    pub fn offset_carrier(&mut self, delta: Tick) -> Result<(), String> {
        self.validate()?;
        if self.handoff_spans.is_empty() {
            return Ok(());
        }
        let next = self
            .handoff_offset
            .0
            .checked_add(delta.0)
            .filter(|v| v.unsigned_abs() <= Tick::MAX.0 as u64)
            .ok_or("handoff source mapping exceeds native range")?;
        self.handoff_offset = Tick(next);
        Ok(())
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.id.is_empty()
            || self.id.len() > 160
            || self.handoff_spans.len() > 64
            || self.handoff_offset.0.unsigned_abs() > Tick::MAX.0 as u64
            || self.handoff_spans.is_empty() && self.handoff_offset != Tick::ZERO
        {
            return Err("invalid or excessive clip provenance".into());
        }
        for span in &self.handoff_spans {
            if span.source_in < Tick::ZERO || span.source_out <= span.source_in || span.carrier.len() > 4096 {
                return Err("invalid handoff source interval".into());
            }
            let tokens: Vec<_> = span.carrier.split_whitespace().collect();
            if tokens.is_empty()
                || tokens.len() > 2
                || tokens.iter().any(|s| !s.starts_with("poema:") || s.len() <= 6 || !s[6..].bytes().all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b)))
            {
                return Err("invalid Poema handoff token".into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_time::TICKS_PER_SECOND;
    fn identity() -> ClipIdentity {
        ClipIdentity {
            id: "c_original".into(),
            parent: Some("keep-parent".into()),
            annotations: BTreeMap::from([("fixture".into(), "unchanged".into())]),
            protection: Some("human".into()),
            handoff_spans: vec![HandoffSpan {
                carrier: "poema:sel_original poema:bite_original".into(),
                source_in: Tick(TICKS_PER_SECOND),
                source_out: Tick(3 * TICKS_PER_SECOND),
            }],
            handoff_offset: Tick::ZERO,
        }
    }
    #[test]
    fn source_mapping_preserves_original_evidence_and_roundtrips_exact_signed_ticks() {
        let original = identity();
        let mut changed = original.clone();
        changed.offset_carrier(Tick(-TICKS_PER_SECOND)).unwrap();
        let mut expected = original.clone();
        expected.handoff_offset = Tick(-TICKS_PER_SECOND);
        assert_eq!(changed, expected);
        let wire = serde_json::to_value(&changed).unwrap();
        assert_eq!(wire["handoffOffset"], (-TICKS_PER_SECOND).to_string());
        assert_eq!(serde_json::from_value::<ClipIdentity>(wire).unwrap(), changed);
        changed.offset_carrier(Tick(4 * TICKS_PER_SECOND)).unwrap();
        assert_eq!(changed.handoff_offset, Tick(3 * TICKS_PER_SECOND));
        assert_eq!(changed.handoff_spans, original.handoff_spans);
    }
    #[test]
    fn old_identity_defaults_to_zero_and_hostile_offsets_refuse_without_mutation() {
        let original = identity();
        let wire = serde_json::to_value(&original).unwrap();
        assert!(wire.get("handoffOffset").is_none());
        assert_eq!(serde_json::from_value::<ClipIdentity>(wire.clone()).unwrap(), original);
        for value in [
            serde_json::json!(1),
            serde_json::json!("9223372036854775807"),
            serde_json::json!("no"),
            serde_json::json!("+1"),
            serde_json::json!("01"),
            serde_json::json!("-0"),
            serde_json::json!("9".repeat(100)),
        ] {
            let mut bad = wire.clone();
            bad["handoffOffset"] = value;
            assert!(serde_json::from_value::<ClipIdentity>(bad).is_err());
        }
        let mut changed = original.clone();
        changed.offset_carrier(Tick::MAX).unwrap();
        let before = changed.clone();
        assert!(changed.offset_carrier(Tick(1)).is_err());
        assert_eq!(changed, before);
    }
}
