//! Original @1nspired chapter/evidence import and editor changes. Native markers
//! own time, label and notes; this bounded table retains only editorial identity,
//! field presence and evidence. A basis is a refusal receipt, never a read clock.
use crate::{EngineError, Result, Session, commands::bad};
use filmcraft_project::{ItemId, Label, Marker, MarkerId, MarkerKind, Project};
use filmcraft_time::{TICKS_PER_SECOND, Tick};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const KEY: &str = "poema.chapterMarkers.v1";
const CMD: &str = "poema.importChapterMarkers";
const NATIVE: [&str; 11] = ["id", "at", "name", "note", "color", "start", "end", "duration", "duration_s", "url", "author"];
pub(crate) fn timestamp() -> Result<String> {
    let now = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map_err(|e| bad(CMD, e.to_string()))?;
    let seconds = i64::try_from(now.as_secs()).map_err(|_| bad(CMD, "clock exceeds UTC range"))?;
    let date = chrono::DateTime::<chrono::Utc>::from_timestamp(seconds, now.subsec_nanos()).ok_or_else(|| bad(CMD, "clock exceeds UTC range"))?;
    Ok(date.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

#[cfg(test)]
mod authoring_tests {
    use super::*;
    use std::sync::Arc;
    const PUBLISH: &str = "poema.publishChapterMarkers";
    // Original @1nspired synthetic policy receipts; no client media or evidence.
    fn fixture() -> (Session, ItemId) {
        let mut s = Session::default();
        let (mut p, q) = crate::demo::demo_project(&s.media);
        p.sequence_mut(q).unwrap().markers.clear();
        s.project = Arc::new(p);
        s.state.active_sequence = Some(q);
        (s, q)
    }
    fn row(id: &str, seconds: i64) -> Value {
        json!({"id":id,"time":(seconds*TICKS_PER_SECOND).to_string(),"name":format!("Own {id}"),"note":"Original synthetic policy receipt","color":"Blue","fields":["id","at","name","note","color","confidence","verification"],"props":{"confidence":8.5,"verification":{"status":"verified","evidence_id":"own-cue"}}})
    }
    #[test]
    fn chapter_authoring_replaces_upserts_and_clears_with_stable_survivors_and_complete_undo() {
        let (mut s, q) = fixture();
        s.execute(PUBLISH, json!({"markers":[row("cm_a",1),row("cm_b",2)]})).unwrap();
        let before = s.project.clone();
        let a = s.project.sequence(q).unwrap().markers[0].id;
        let depth = s.history.undo.len();
        let mut moved = row("cm_a", 3);
        moved["props"]["verification"] = json!({"status":"human_placed_unverified","by":"human"});
        s.execute(PUBLISH, json!({"markers":[row("cm_c",0),moved]})).unwrap();
        let actual = s.project.sequence(q).unwrap();
        assert_eq!(actual.markers[1].id, a);
        assert_eq!(actual.markers[1].start, Tick(3 * TICKS_PER_SECOND));
        assert!(!read(&s.project, q).unwrap().unwrap().markers.values().any(|v| v.id == "cm_b"));
        assert_eq!(read(&s.project, q).unwrap().unwrap().markers[&a.0.to_string()].props["verification"]["by"], "human");
        let mut intended = before.sequence(q).unwrap().clone();
        intended.markers = actual.markers.clone();
        assert_eq!(*actual, intended, "only native chapter state changes");
        assert_eq!(s.history.undo.len(), depth + 1);
        let bytes = filmcraft_format::try_encode_with_history(&s.project, None, None, false).unwrap();
        assert_eq!(filmcraft_format::decode(&bytes).unwrap().project, *s.project);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, before);
        s.execute(PUBLISH, json!({"markers":[]})).unwrap();
        assert!(s.project.sequence(q).unwrap().markers.is_empty());
        assert!(read(&s.project, q).unwrap().unwrap().markers.is_empty());
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, before);
    }
    #[test]
    fn chapter_authoring_refuses_invalid_suffix_order_aliases_and_foreign_evidence_atomically() {
        let (mut s, q) = fixture();
        s.execute(PUBLISH, json!({"markers":[row("cm_a",1)]})).unwrap();
        let mut bad_field = row("cm_b", 2);
        bad_field["fields"].as_array_mut().unwrap().push(json!("missing"));
        let mut bad_color = row("cm_b", 2);
        bad_color["color"] = json!("unknown-color");
        for rows in
            [vec![row("cm_a", 1), bad_field], vec![row("cm_a", 1), bad_color], vec![row("cm_b", 2), row("cm_c", 1)], vec![row("cm_a", 1), row("cm_a", 2)]]
        {
            let before = s.project.clone();
            let depth = s.history.undo.len();
            let revision = s.revision;
            assert!(s.execute(PUBLISH, json!({"markers":rows})).is_err());
            assert_eq!(s.project, before);
            assert_eq!(s.history.undo.len(), depth);
            assert_eq!(s.revision, revision);
        }
        s.edit("Own stale evidence fixture", |p, _| {
            p.sequence_mut(q).unwrap().markers[0].start = Tick::ZERO;
            Ok(())
        })
        .unwrap();
        let before = s.project.clone();
        let depth = s.history.undo.len();
        assert!(s.execute(PUBLISH, json!({"markers":[row("cm_a",1)]})).is_err());
        assert_eq!(s.project, before);
        assert_eq!(s.history.undo.len(), depth);
        Arc::make_mut(&mut s.project).item_mut(q).unwrap().metadata.remove(KEY);
        let before = s.project.clone();
        assert!(s.execute(PUBLISH, json!({"markers":[]})).is_err());
        assert_eq!(s.project, before);
    }
    #[test]
    fn chapter_authoring_checked_preview_has_no_prefix_and_one_owned_undo_and_push() {
        let (mut s, q) = fixture();
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let (_, events, _lease) = s.command_journal.subscribe().unwrap();
        let basis = s.execute("agent.document", json!({})).unwrap();
        let preview=s.execute("agent.preview",json!({"token":basis["token"],"label":"Own complete chapter schedule","operations":[{"command":PUBLISH,"params":{"markers":[row("cm_a",1),row("cm_b",2)]}}]})).unwrap();
        assert_eq!(s.project, before);
        assert_eq!(s.history.undo.len(), depth);
        assert!(events.try_recv().is_err());
        let committed = s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":preview["preview"]})).unwrap();
        assert_eq!(s.project.sequence(q).unwrap().markers.len(), 2);
        assert_eq!(s.history.undo.len(), depth + 1);
        assert_eq!(events.try_recv().unwrap()["command"], "agent.commitPreview");
        assert!(events.try_recv().is_err());
        let after = s.project.clone();
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        s.execute("agent.undo", json!({"token":read["token"],"commit":committed["commit"]})).unwrap();
        assert_eq!(s.project, before);
        assert_eq!(events.try_recv().unwrap()["command"], "agent.undo");
        s.execute("edit.redo", json!({})).unwrap();
        assert_eq!(s.project, after);
    }
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Alias {
    id: String,
    fields: Vec<String>,
    props: BTreeMap<String, Value>,
    basis: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    color: Option<String>,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct State {
    schema: u32,
    markers: BTreeMap<String, Alias>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    id: String,
    time: String,
    name: Option<String>,
    note: Option<String>,
    color: Option<String>,
    fields: Vec<String>,
    props: BTreeMap<String, Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Import {
    markers: Vec<Input>,
}
fn identifier(v: &str) -> bool {
    !v.is_empty() && v.len() <= 160 && v.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
}
fn tick(v: &str) -> Result<Tick> {
    let n = v.parse::<i64>().map_err(|_| bad(CMD, "need canonical marker tick strings"))?;
    if n.to_string() != v || !(0..=Tick::MAX.0).contains(&n) {
        return Err(bad(CMD, "marker is outside the supported clock"));
    }
    Ok(Tick(n))
}
fn check_alias(a: &Alias) -> Result<()> {
    if !identifier(&a.id)
        || a.fields.len() > 128
        || a.fields.iter().collect::<BTreeSet<_>>().len() != a.fields.len()
        || !["id", "at"].iter().all(|k| a.fields.iter().any(|f| f == k))
        || a.props.keys().any(|k| NATIVE.contains(&k.as_str()))
        || a.fields.iter().any(|k| NATIVE[5..].contains(&k.as_str()))
        || a.props.get("audit_history").is_some_and(|v| !v.is_array())
    {
        return Err(bad(CMD, "invalid chapter identity, field presence or evidence"));
    }
    tick(&a.basis)?;
    Ok(())
}
fn read(p: &Project, seq: ItemId) -> Result<Option<State>> {
    let Some(raw) = p.item(seq).and_then(|i| i.metadata.get(KEY)) else { return Ok(None) };
    if raw.len() > 65536 {
        return Err(bad(CMD, "chapter evidence exceeds 64 KiB"));
    }
    let state: State = serde_json::from_str(raw).map_err(|e| bad(CMD, e.to_string()))?;
    if state.schema != 1 || state.markers.len() > 128 {
        return Err(bad(CMD, "unsupported chapter evidence schema or capacity"));
    }
    let mut aliases = BTreeSet::new();
    for (id, alias) in &state.markers {
        let n = id.parse::<u64>().map_err(|_| bad(CMD, "invalid native marker address"))?;
        if n.to_string() != *id || !aliases.insert(&alias.id) {
            return Err(bad(CMD, "duplicate chapter identity"));
        }
        check_alias(alias)?;
    }
    Ok(Some(state))
}
fn write(p: &mut Project, seq: ItemId, state: &State) -> Result<()> {
    let raw = serde_json::to_string(state).map_err(|e| bad(CMD, e.to_string()))?;
    if raw.len() > 65536 {
        return Err(bad(CMD, "chapter evidence exceeds 64 KiB"));
    }
    p.item_mut(seq).ok_or(EngineError::NoSequence)?.metadata.insert(KEY.into(), raw);
    read(p, seq)?;
    Ok(())
}
pub(crate) fn import(s: &mut Session, params: &Value) -> Result<Value> {
    let r: Import = serde_json::from_value(params.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    if r.markers.is_empty() || r.markers.len() > 128 {
        return Err(bad(CMD, "need 1..128 chapter markers"));
    }
    let seq = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    s.edit("Import chapter markers", move |p, _| {
        let q = p.sequence(seq).ok_or(EngineError::NoSequence)?;
        if !q.markers.is_empty() || p.item(seq).is_some_and(|i| i.metadata.contains_key(KEY)) {
            return Err(bad(CMD, "chapter import needs an empty native marker namespace"));
        }
        let mut state = State { schema: 1, markers: BTreeMap::new() };
        let mut markers = vec![];
        for row in r.markers {
            let start = tick(&row.time)?;
            if row.name.as_ref().is_some_and(|v| v.len() > 8192) || row.note.as_ref().is_some_and(|v| v.len() > 8192) {
                return Err(bad(CMD, "chapter marker exceeds the text bound"));
            }
            let colors = crate::commands::marker_color_p(&json!({"color":row.color}), CMD)?;
            let id = MarkerId(p.alloc_id());
            let (color, custom_color) = colors.unwrap_or((Label::Green, None));
            markers.push(Marker {
                id,
                start,
                duration: Tick::ZERO,
                name: row.name.unwrap_or_default(),
                comment: row.note.unwrap_or_default(),
                color,
                custom_color,
                kind: MarkerKind::Chapter,
                url: String::new(),
                author: String::new(),
            });
            state.markers.insert(id.0.to_string(), Alias { id: row.id, fields: row.fields, props: row.props, basis: start.0.to_string(), color: row.color });
        }
        markers.sort_by_key(|m| m.start);
        p.sequence_mut(seq).ok_or(EngineError::NoSequence)?.markers = markers;
        write(p, seq, &state)?;
        Ok(json!({"markers":state.markers}))
    })
}

/// Publish the complete result of Poema's unchanged chapter/evidence policy.
/// Geometry remains ordinary native markers. Surviving editorial identities
/// retain their native ids; the caller cannot address or bless foreign markers.
pub(crate) fn publish(s: &mut Session, params: &Value) -> Result<Value> {
    const PUBLISH: &str = "poema.publishChapterMarkers";
    let r: Import = serde_json::from_value(params.clone()).map_err(|e| bad(PUBLISH, e.to_string()))?;
    if r.markers.len() > 128 || serde_json::to_vec(params).map_err(|e| bad(PUBLISH, e.to_string()))?.len() > 48 * 1024 {
        return Err(bad(PUBLISH, "chapter publication exceeds the bounded marker/evidence profile"));
    }
    let seq = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    s.edit("Publish chapter markers", move |p, _| {
        let old = read(p, seq)?;
        let q = p.sequence(seq).ok_or(EngineError::NoSequence)?;
        let mut retained = BTreeMap::new();
        if old.as_ref().map_or(0, |v| v.markers.len()) != q.markers.iter().filter(|m| m.kind != MarkerKind::Comment).count() {
            return Err(bad(PUBLISH, "foreign or missing chapter evidence needs its own proof"));
        }
        for marker in q.markers.iter().filter(|m| m.kind != MarkerKind::Comment) {
            let a = old.as_ref().and_then(|v| v.markers.get(&marker.id.0.to_string())).ok_or_else(|| bad(PUBLISH, "missing chapter evidence"))?;
            if a.basis != marker.start.0.to_string()
                || marker.kind != MarkerKind::Chapter
                || marker.duration != Tick::ZERO
                || !marker.url.is_empty()
                || !marker.author.is_empty()
            {
                return Err(bad(PUBLISH, "chapter evidence is stale or outside the proved point profile"));
            }
            retained.insert(a.id.clone(), marker.id);
        }
        let mut state = State { schema: 1, markers: BTreeMap::new() };
        let mut markers: Vec<_> = q.markers.iter().filter(|m| m.kind == MarkerKind::Comment).cloned().collect();
        let mut identities = BTreeSet::new();
        let mut previous = None;
        for row in r.markers {
            let start = tick(&row.time)?;
            if previous.is_some_and(|prior| start <= prior) || !identities.insert(row.id.clone()) {
                return Err(bad(PUBLISH, "chapter points need unique identities and strictly increasing addresses"));
            }
            previous = Some(start);
            if row.name.as_ref().is_some_and(|v| v.len() > 8192) || row.note.as_ref().is_some_and(|v| v.len() > 8192) {
                return Err(bad(PUBLISH, "chapter marker exceeds the text bound"));
            }
            let a = Alias { id: row.id.clone(), fields: row.fields, props: row.props, basis: start.0.to_string(), color: row.color.clone() };
            check_alias(&a)?;
            if a.fields.iter().any(|k| !NATIVE.contains(&k.as_str()) && !a.props.contains_key(k))
                || a.props.keys().any(|k| !a.fields.contains(k))
                || [("name", row.name.is_some()), ("note", row.note.is_some()), ("color", row.color.is_some())]
                    .iter()
                    .any(|(key, present)| a.fields.iter().any(|k| k == key) != *present)
            {
                return Err(bad(PUBLISH, "chapter field presence differs from its policy result"));
            }
            let (color, custom_color) = crate::commands::marker_color_p(&json!({"color":row.color}), PUBLISH)?.unwrap_or((Label::Green, None));
            let id = retained.get(&row.id).copied().unwrap_or_else(|| MarkerId(p.alloc_id()));
            markers.push(Marker {
                id,
                start,
                duration: Tick::ZERO,
                name: row.name.unwrap_or_default(),
                comment: row.note.unwrap_or_default(),
                color,
                custom_color,
                kind: MarkerKind::Chapter,
                url: String::new(),
                author: String::new(),
            });
            state.markers.insert(id.0.to_string(), a);
        }
        markers.sort_by_key(|m| m.start);
        p.sequence_mut(seq).ok_or(EngineError::NoSequence)?.markers = markers;
        write(p, seq, &state)?;
        Ok(json!({"markers":state.markers}))
    })
}

fn field(a: &mut Alias, key: &str) {
    if !a.fields.iter().any(|k| k == key) {
        a.fields.push(key.into());
    }
}
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(v) => v.as_f64().is_some_and(|v| v != 0.0),
        Value::String(v) => !v.is_empty(),
        _ => true,
    }
}
/// Called inside the same clone/check as native marker edits. Source markers
/// and ordinary FilmCraft projects have no table and keep existing behavior.
pub(crate) struct HumanEdit<'a> {
    pub ids: &'a BTreeSet<MarkerId>,
    pub delete: bool,
    pub keep_note: bool,
    pub moved_intent: Option<bool>,
    pub stamp: &'a str,
}
pub(crate) fn human_edit(p: &mut Project, owner: ItemId, prior: &[Marker], edit: HumanEdit<'_>) -> Result<()> {
    let HumanEdit { ids, delete, keep_note, moved_intent, stamp } = edit;
    let Some(mut state) = read(p, owner)? else { return Ok(()) };
    if delete {
        state.markers.retain(|id, _| id.parse::<u64>().ok().is_none_or(|id| !ids.contains(&MarkerId(id))));
    } else {
        for old in prior.iter().filter(|m| ids.contains(&m.id)) {
            let Some(a) = state.markers.get_mut(&old.id.0.to_string()) else { continue };
            let m = p
                .sequence_mut(owner)
                .ok_or(EngineError::NoSequence)?
                .markers
                .iter_mut()
                .find(|m| m.id == old.id)
                .ok_or_else(|| bad(CMD, "marker disappeared"))?;
            if m.kind != MarkerKind::Chapter || m.duration != Tick::ZERO || !m.url.is_empty() || !m.author.is_empty() {
                return Err(bad(CMD, "managed chapter kind, range, URL and author changes need their own proof"));
            }
            let moved = moved_intent.unwrap_or((m.start.seconds() - tick(&a.basis)?.seconds()).abs() > 0.0005);
            if moved {
                let mut history = a.props.get("audit_history").and_then(Value::as_array).cloned().unwrap_or_default();
                let prior = |key: &str| a.props.get(key).filter(|v| truthy(v)).cloned().unwrap_or(Value::Null);
                let mut audit = json!({"at":tick(&a.basis)?.seconds(),"note":old.comment,"cue_evidence":prior("cue_evidence"),"verification":prior("verification"),"invalidated_by":"human_move","invalidated_at":stamp});
                if let Some(confidence) = a.props.get("confidence") {
                    audit["confidence"] = confidence.clone();
                }
                history.push(audit);
                if history.len() > 10 {
                    history.drain(..history.len() - 10);
                }
                a.props.insert("audit_history".into(), json!(history));
                field(a, "audit_history");
                a.props.remove("cue_evidence");
                a.fields.retain(|k| k != "cue_evidence");
                a.props.insert("verification".into(), json!({"status":"human_placed_unverified","by":"human","at":m.start.seconds(),"updated":stamp}));
                field(a, "verification");
                if !keep_note {
                    m.comment = "Placed by editor. Automated cue verification has not yet been run at this address.".into();
                }
                field(a, "note");
            }
            if m.name != old.name {
                field(a, "name");
            }
            if m.comment != old.comment {
                field(a, "note");
            }
            if m.color != old.color || m.custom_color != old.custom_color {
                field(a, "color");
            }
            a.basis = m.start.0.to_string();
            a.props.insert("confidence".into(), json!(10));
            field(a, "confidence");
        }
    }
    write(p, owner, &state)
}

// ECMAScript toFixed(3) rounds the exact positive binary64 rational, with ties
// away from zero. Multiplying f64 by1000 first loses the half-way distinction.
fn milliseconds(value: f64) -> Result<Tick> {
    if !value.is_finite() || value < 0.0 || value > Tick::MAX.seconds() {
        return Err(bad(CMD, "invalid marker time"));
    }
    let bits = value.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    let mantissa = (bits & ((1u64 << 52) - 1)) | if exponent == 0 { 0 } else { 1u64 << 52 };
    let shift = if exponent == 0 { -1074 } else { exponent - 1023 - 52 };
    let numerator = u128::from(mantissa) * 1000;
    let rounded = if shift >= 0 {
        numerator.checked_shl(shift as u32).ok_or_else(|| bad(CMD, "marker time overflows"))?
    } else {
        let shift = (-shift) as u32;
        if shift >= 128 {
            0
        } else {
            let quotient = numerator >> shift;
            let remainder = numerator & ((1u128 << shift) - 1);
            quotient + u128::from(remainder >= (1u128 << (shift - 1)))
        }
    };
    let ticks = rounded
        .checked_mul((TICKS_PER_SECOND / 1000) as u128)
        .and_then(|v| i64::try_from(v).ok())
        .filter(|v| *v <= Tick::MAX.0)
        .ok_or_else(|| bad(CMD, "marker time overflows"))?;
    Ok(Tick(ticks))
}
pub(crate) fn edit(s: &mut Session, params: &Value) -> Result<Value> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Edit {
        marker: u64,
        at: Option<f64>,
        name: Option<String>,
        updated: String,
    }
    let r: Edit = serde_json::from_value(params.clone()).map_err(|e| bad("poema.editChapterMarker", e.to_string()))?;
    if r.updated.len() > 64
        || chrono::DateTime::parse_from_rfc3339(&r.updated).is_err()
        || r.name.as_ref().is_some_and(|v| v.trim().is_empty() || v.len() > 8192)
    {
        return Err(bad("poema.editChapterMarker", "invalid marker name or timestamp"));
    }
    let seq = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let time = r.at.map(milliseconds).transpose()?;
    s.edit("Edit chapter marker", move |p, _| {
        let state = read(p, seq)?.ok_or_else(|| bad(CMD, "no managed chapter evidence"))?;
        if !state.markers.contains_key(&r.marker.to_string()) {
            return Err(bad(CMD, "no managed chapter marker"));
        }
        let q = p.sequence_mut(seq).ok_or(EngineError::NoSequence)?;
        if r.at.is_some_and(|v| v > q.duration().seconds()) {
            return Err(bad(CMD, "marker time is outside the timeline"));
        }
        let prior = q.markers.clone();
        let m = q.markers.iter_mut().find(|m| m.id.0 == r.marker).ok_or_else(|| bad(CMD, "no such chapter marker"))?;
        if state.markers[&r.marker.to_string()].basis != m.start.0.to_string() {
            return Err(bad(CMD, "chapter evidence basis moved outside its proved command; inspect the owning Session"));
        }
        let moved = r.at.is_some_and(|v| (v - m.start.seconds()).abs() > 0.0005);
        if let Some(time) = time {
            m.start = time;
        }
        if let Some(name) = r.name {
            m.name = name;
        }
        q.markers.sort_by_key(|m| m.start);
        human_edit(
            p,
            seq,
            &prior,
            HumanEdit { ids: &BTreeSet::from([MarkerId(r.marker)]), delete: false, keep_note: false, moved_intent: Some(moved), stamp: &r.updated },
        )?;
        Ok(json!({"marker":r.marker}))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    fn fixture() -> (Session, ItemId) {
        let mut s = Session::default();
        let (mut p, q) = crate::demo::demo_project(&s.media);
        p.sequence_mut(q).unwrap().markers.clear();
        s.project = Arc::new(p);
        s.state.active_sequence = Some(q);
        (s, q)
    }
    fn input() -> Value {
        json!({"markers":[{"id":"cm_original","time":"101606400","name":"A verified cue","note":"Original evidence","color":"Cyan","fields":["id","at","name","note","color","confidence","cue_evidence","verification","customData"],"props":{"confidence":8,"cue_evidence":{"source_t":1.25,"asset":"own_media"},"verification":{"status":"verified","at":0.0004},"customData":"Original independent source evidence"}}]})
    }
    fn imported(s: &mut Session, q: ItemId) -> u64 {
        s.execute(CMD, input()).unwrap();
        s.project.sequence(q).unwrap().markers[0].id.0
    }
    fn alias(s: &Session, q: ItemId) -> Alias {
        read(&s.project, q).unwrap().unwrap().markers.values().next().unwrap().clone()
    }
    #[test]
    fn chapter_import_keeps_exact_off_grid_time_and_evidence_in_format_and_undo() {
        let (mut s, q) = fixture();
        let before = s.project.clone();
        let undo = s.history.undo.len();
        let id = imported(&mut s, q);
        let m = &s.project.sequence(q).unwrap().markers[0];
        assert_eq!(m.start, Tick(101606400));
        assert_eq!(m.id, MarkerId(id));
        assert_eq!(m.color, Label::Teal);
        assert_eq!(m.comment, "Original evidence");
        let a = alias(&s, q);
        assert_eq!(a.id, "cm_original");
        assert_eq!(a.props["cue_evidence"]["source_t"], 1.25);
        assert_eq!(a.color.as_deref(), Some("Cyan"));
        assert_eq!(s.history.undo.len(), undo + 1);
        let bytes = filmcraft_format::try_encode_with_history(&s.project, None, None, false).unwrap();
        let loaded = filmcraft_format::decode(&bytes).unwrap();
        assert_eq!(loaded.project, *s.project);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, before);
    }
    #[test]
    fn chapter_public_move_uses_raw_threshold_before_millisecond_rounding() {
        let (mut s, q) = fixture();
        let id = imported(&mut s, q);
        s.execute("poema.editChapterMarker", json!({"marker":id,"at":0.0006,"updated":"2026-11-29T20:00:00.000Z"})).unwrap();
        let a = alias(&s, q);
        assert!(a.props.contains_key("cue_evidence"));
        assert!(!a.props.contains_key("audit_history"));
        assert_eq!(a.props["confidence"], 10);
        assert_eq!(s.project.sequence(q).unwrap().markers[0].start, Tick(254016000));
        s.execute("poema.editChapterMarker", json!({"marker":id,"at":0.125,"name":"The editor's cue","updated":"2026-11-29T20:00:01.000Z"})).unwrap();
        let a = alias(&s, q);
        assert!(!a.props.contains_key("cue_evidence"));
        assert_eq!(a.props["audit_history"][0]["at"], 0.001);
        assert_eq!(a.props["audit_history"][0]["confidence"], 10);
        assert_eq!(a.props["audit_history"][0]["note"], "Original evidence");
        assert_eq!(a.props["verification"]["at"], 0.125);
        assert_eq!(a.props["verification"]["status"], "human_placed_unverified");
        assert_eq!(s.project.sequence(q).unwrap().markers[0].name, "The editor's cue");
    }
    #[test]
    fn chapter_ordinary_native_edit_and_delete_keep_one_undo_with_evidence() {
        let (mut s, q) = fixture();
        let id = imported(&mut s, q);
        let before = s.project.clone();
        let undo = s.history.undo.len();
        s.execute("markers.edit", json!({"marker":id,"frame":24,"name":"Native editor","comment":"His own note"})).unwrap();
        let a = alias(&s, q);
        assert!(!a.props.contains_key("cue_evidence"));
        assert_eq!(a.props["confidence"], 10);
        assert_eq!(s.project.sequence(q).unwrap().markers[0].comment, "His own note");
        assert_eq!(s.history.undo.len(), undo + 1);
        assert!(chrono::DateTime::parse_from_rfc3339(a.props["verification"]["updated"].as_str().unwrap()).is_ok());
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, before);
        s.execute("markers.delete", json!({"marker":id})).unwrap();
        assert!(read(&s.project, q).unwrap().unwrap().markers.is_empty());
        assert!(s.project.sequence(q).unwrap().markers.is_empty());
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, before);
    }
    #[test]
    fn chapter_bad_suffix_and_unsupported_kind_leave_no_prefix() {
        let (mut s, q) = fixture();
        let before = s.project.clone();
        let mut invalid = input();
        let mut late = invalid["markers"][0].clone();
        late["id"] = json!("cm_second");
        late["color"] = json!("unknown-color");
        invalid["markers"].as_array_mut().unwrap().push(late);
        assert!(s.execute(CMD, invalid).is_err());
        assert_eq!(s.project, before);
        let id = imported(&mut s, q);
        let before = s.project.clone();
        let undo = s.history.undo.len();
        for p in [
            json!({"marker":id,"kind":"comment"}),
            json!({"marker":id,"durationFrames":2}),
            json!({"marker":id,"url":"https://example.com"}),
            json!({"marker":id,"author":"A synthetic editor"}),
        ] {
            assert!(s.execute("markers.edit", p).is_err());
            assert_eq!(s.project, before);
            assert_eq!(s.history.undo.len(), undo);
        }
    }
    #[test]
    fn chapter_milliseconds_match_ecmascript_ties_and_a_rounded_endpoint_is_kept() {
        for (raw, ms) in [(0.0625, 63), (1.0005, 1000), (0.0005, 1), (0.020833, 21), (0.020834, 21), (0.0, 0)] {
            assert_eq!(milliseconds(raw).unwrap(), Tick(ms * (TICKS_PER_SECOND / 1000)));
        }
        assert!(milliseconds(f64::NAN).is_err());
        assert!(milliseconds(f64::MAX).is_err());
        assert!(milliseconds(-1.0).is_err());
        let (mut s, q) = fixture();
        {
            let p = Arc::make_mut(&mut s.project);
            let q = p.sequence_mut(q).unwrap();
            q.program_extent = None;
            q.video_tracks.truncate(1);
            q.video_tracks[0].items.truncate(1);
            q.video_tracks[0].items[0].start = Tick::ZERO;
            q.video_tracks[0].items[0].duration = q.settings.frame_rate.frame_duration();
            for t in &mut q.audio_tracks {
                t.items.clear();
            }
            q.caption_tracks.clear();
        }
        let id = imported(&mut s, q);
        let end = s.project.sequence(q).unwrap().duration();
        s.execute("poema.editChapterMarker", json!({"marker":id,"at":end.seconds(),"updated":"2026-11-29T20:00:01.000Z"})).unwrap();
        let actual = s.project.sequence(q).unwrap().markers[0].start;
        assert_eq!(actual, milliseconds(end.seconds()).unwrap());
        assert!(actual > end);
    }
    #[test]
    fn chapter_missing_confidence_is_not_invented_in_audit_and_history_is_bounded() {
        let (mut s, q) = fixture();
        let mut r = input();
        r["markers"][0]["props"].as_object_mut().unwrap().remove("confidence");
        r["markers"][0]["fields"].as_array_mut().unwrap().retain(|v| v != "confidence");
        s.execute(CMD, r).unwrap();
        let id = s.project.sequence(q).unwrap().markers[0].id.0;
        for n in 0..12 {
            s.execute("poema.editChapterMarker", json!({"marker":id,"at":0.125+f64::from(n)*0.01,"updated":"2026-11-29T20:00:01.000Z"})).unwrap();
            if n == 0 {
                assert!(!alias(&s, q).props["audit_history"][0].as_object().unwrap().contains_key("confidence"));
            }
        }
        assert_eq!(alias(&s, q).props["audit_history"].as_array().unwrap().len(), 10);
    }
    #[test]
    fn chapter_stale_basis_cannot_be_blessed_by_a_public_rename() {
        let (mut s, q) = fixture();
        let id = imported(&mut s, q);
        // A foreign/older native writer can retain the generic evidence table
        // while moving its ordinary marker. It must not become verified again.
        s.edit("Fixture foreign marker move", |p, _| {
            p.sequence_mut(q).unwrap().markers[0].start = Tick(TICKS_PER_SECOND / 2);
            Ok(())
        })
        .unwrap();
        let before = s.project.clone();
        let undo = s.history.undo.len();
        assert!(s.execute("poema.editChapterMarker", json!({"marker":id,"name":"A rename is not verification","updated":"2026-11-29T20:00:01.000Z"})).is_err());
        assert_eq!(s.project, before);
        assert_eq!(s.history.undo.len(), undo);
        s.execute("markers.edit", json!({"marker":id,"name":"Native editor repairs evidence"})).unwrap();
        let a = alias(&s, q);
        assert!(!a.props.contains_key("cue_evidence"));
        assert_eq!(a.props["verification"]["status"], "human_placed_unverified");
        assert_eq!(a.basis, (TICKS_PER_SECOND / 2).to_string());
    }
}
