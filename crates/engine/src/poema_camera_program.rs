//! Original @1nspired mechanical binding for legacy camera-program sound.
//! Audible clips and clocks are ordinary native items. This native intent only
//! distinguishes virtual presentation from stored legacy components and keeps
//! their independent link/sync intent. It never stores a replacement timeline.
use crate::{EngineError, Result, Session, commands::bad};
use filmcraft_project::{ClipId, Project, TrackId, TrackKind};
use filmcraft_time::{TICKS_PER_SECOND, Tick};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const KEY: &str = "poema.cameraProgram.v1";
const BIND: &str = "poema.bindCameraProgram";
const OFFSET: &str = "poema.offsetCameraProgram";
const MIGRATE: &str = "poema.materializeCameraProgram";
const MICRO: i64 = 254016;

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Component {
    picture: u64,
    sound: u64,
    virtual_component: bool,
    host_muted: bool,
    link_offset: Option<String>,
    root_sync_offset: Option<String>,
    clip_sync_offset: Option<String>,
    #[serde(default)]
    conform_residual: String,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Program {
    schema: u8,
    camera_track: u64,
    components: Vec<Component>,
    root_sync_map_present: bool,
    receipts_present: bool,
    receipts: Vec<Value>,
}
fn tick(text: &str) -> Result<Tick> {
    let value = text.parse::<i64>().map_err(|_| bad(OFFSET, "need canonical native tick strings"))?;
    if text.len() > 32 || value.to_string() != text || !(Tick::MIN.0..=Tick::MAX.0).contains(&value) {
        return Err(bad(OFFSET, "camera sound clock exceeds its bounds"));
    }
    Ok(Tick(value))
}
fn intent(text: &Option<String>) -> Result<Tick> {
    let value = text.as_deref().map(tick).transpose()?.unwrap_or(Tick::ZERO);
    if value.0 % MICRO != 0 {
        return Err(bad(OFFSET, "camera link intent needs saved six-decimal seconds"));
    }
    Ok(value)
}
fn sync(component: &Component) -> Result<Tick> {
    intent(if component.root_sync_offset.is_some() { &component.root_sync_offset } else { &component.clip_sync_offset })
}
fn saved(seconds: f64) -> Result<Tick> {
    if !seconds.is_finite() || seconds.abs() > Tick::MAX.seconds() {
        return Err(bad(OFFSET, "camera sound clock exceeds its bounds"));
    }
    let decimal = format!("{seconds:.6}").parse::<f64>().map_err(|_| bad(OFFSET, "invalid saved camera clock"))?;
    Ok(Tick((decimal * 1e6).round() as i64 * MICRO))
}
fn settled(value: i128, rate: filmcraft_time::FrameRate) -> Result<Tick> {
    let unit = i128::from(rate.tick_of(1).0);
    let edge = (2 * value + unit).div_euclid(2 * unit) * unit;
    if (value - edge).abs() < i128::from(MICRO) {
        return i64::try_from(edge)
            .ok()
            .filter(|n| (Tick::MIN.0..=Tick::MAX.0).contains(n))
            .map(Tick)
            .ok_or_else(|| bad(OFFSET, "camera sound clock exceeds its bounds"));
    }
    saved(value as f64 / TICKS_PER_SECOND as f64)
}
fn read(project: &Project, sequence: filmcraft_project::ItemId) -> Result<Program> {
    let raw = project.item(sequence).and_then(|i| i.metadata.get(KEY)).ok_or_else(|| bad(OFFSET, "camera program has no native binding"))?;
    if raw.len() > 128 * 1024 {
        return Err(bad(OFFSET, "camera program exceeds its metadata bound"));
    }
    serde_json::from_str(raw).map_err(|e| bad(OFFSET, e.to_string()))
}
fn store(project: &mut Project, sequence: filmcraft_project::ItemId, program: &Program) -> Result<()> {
    let raw = serde_json::to_string(program).map_err(|e| bad(OFFSET, e.to_string()))?;
    if raw.len() > 128 * 1024 {
        return Err(bad(OFFSET, "camera program exceeds its metadata bound"));
    }
    project.item_mut(sequence).ok_or(EngineError::NoSequence)?.metadata.insert(KEY.into(), raw);
    Ok(())
}
// Receipt ranges and clocks describe past observations, not current geometry.
// Never execute their target or re-census today's cut while importing history.
fn validate_receipts(program: &Program) -> Result<()> {
    const FIELDS: [&str; 13] = [
        "id",
        "range_in",
        "range_out",
        "fps",
        "target_frames",
        "expected",
        "already_correct",
        "corrected",
        "materialized",
        "unresolved",
        "verified_after",
        "complete",
        "because",
    ];
    if program.receipts.len() > 256 || !program.receipts_present && !program.receipts.is_empty() {
        return Err(bad(BIND, "camera receipt history needs a bounded array with explicit field presence"));
    }
    for r in &program.receipts {
        let valid = r.as_object().is_some_and(|m| m.len() == FIELDS.len() && FIELDS.iter().all(|key| m.contains_key(*key)))
            && r["id"].as_str().is_some_and(|id| !id.is_empty() && id.len() <= 160)
            && r["range_in"].as_f64().is_some_and(|v| v.is_finite() && v >= 0.0)
            && r["range_out"].as_f64().is_some_and(|v| v.is_finite() && v > r["range_in"].as_f64().unwrap_or(f64::INFINITY))
            && r["fps"].as_f64().is_some_and(|v| v.is_finite() && v > 0.0)
            && r["target_frames"].as_i64().is_some_and(|v| v.unsigned_abs() <= 240)
            && r["complete"].is_boolean()
            && (r["because"].is_null() || r["because"].as_str().is_some_and(|v| v.len() <= 4096));
        let count = |key: &str| r[key].as_u64().filter(|v| *v <= 9_007_199_254_740_991);
        let [Some(expected), Some(already), Some(corrected), Some(materialized), Some(unresolved), Some(verified)] =
            [count("expected"), count("already_correct"), count("corrected"), count("materialized"), count("unresolved"), count("verified_after")]
        else {
            return Err(bad(BIND, "camera receipt history has invalid census counts"));
        };
        if !valid
            || expected == 0
            || already + corrected != expected
            || verified + unresolved != expected
            || materialized > expected
            || r["complete"] != (unresolved == 0)
        {
            return Err(bad(BIND, "camera receipt history needs the proved census schema and counts"));
        }
    }
    Ok(())
}
fn validate(project: &Project, sequence: filmcraft_project::ItemId, program: &Program) -> Result<()> {
    validate_receipts(program)?;
    let q = project.sequence(sequence).ok_or(EngineError::NoSequence)?;
    if program.schema != 1 || program.components.is_empty() || program.components.len() > 256 || program.receipts.len() > 256 {
        return Err(bad(BIND, "need a bounded native camera program"));
    }
    if !project.item(sequence).is_some_and(|i| i.metadata.contains_key("poema.editorial.v1"))
        || q.track(TrackId(program.camera_track))
            .is_none_or(|t| t.kind != TrackKind::Audio || t.volume_db != 0.0 || t.pan != 0.0 || !t.effects.is_empty() || !t.mixer.lanes.is_empty())
        || !q.audio_crossfades.is_empty()
        || !q.program_transitions.is_empty()
    {
        return Err(bad(BIND, "need the proved Poema camera lane without transitions"));
    }
    let mut sounds = BTreeSet::new();
    let mut pictures = BTreeMap::new();
    for entry in &program.components {
        if !sounds.insert(entry.sound) || pictures.insert(entry.picture, entry.host_muted).is_some_and(|old| old != entry.host_muted) {
            return Err(bad(BIND, "camera components have duplicate or conflicting identities"));
        }
        let (picture_track, picture) = q.find_item(ClipId(entry.picture)).ok_or_else(|| bad(BIND, "camera picture is missing"))?;
        let (sound_track, sound) = q.find_item(ClipId(entry.sound)).ok_or_else(|| bad(BIND, "camera sound is missing"))?;
        let media = project.item(sound.item).and_then(|i| i.as_media()).ok_or_else(|| bad(BIND, "camera sound source is missing"))?;
        if media.offline
            || media.interpret.frame_rate.is_some()
            || media.interpret.audio_channels.is_some()
            || media.info.audio_streams.first().is_none_or(|a| a.channels != 2 || a.sample_rate != 48000)
        {
            return Err(bad(BIND, "camera program needs proved online stereo 48 kHz source clocks"));
        }
        if q.video_tracks.first().is_none_or(|t| t.id != picture_track)
            || sound_track != TrackId(program.camera_track)
            || picture.identity.is_none()
            || sound.identity.is_none()
            || picture.speed != 1.0
            || sound.speed != 1.0
            || picture.reverse
            || sound.reverse
            || picture.link.is_some()
            || sound.link.is_some()
            || picture.group.is_some()
            || sound.group.is_some()
            || picture.frame_hold.is_some()
            || sound.frame_hold.is_some()
            || picture.audio_stream != 0
            || sound.audio_stream != 0
            || !picture.source_channels.is_empty()
            || !sound.source_channels.is_empty()
        {
            return Err(bad(BIND, "camera program needs plain independent picture and sound components"));
        }
        let offset = intent(&entry.link_offset)?;
        let sync = sync(entry)?;
        if entry.virtual_component {
            if entry.link_offset.is_some()
                || entry.root_sync_offset.is_some()
                || entry.clip_sync_offset.is_some()
                || entry.conform_residual != "0"
                || sound.item != picture.item
                || sound.start != picture.start
                || sound.duration != picture.duration
                || sound.source_in != picture.source_in
                || sound.source_out() != picture.source_out()
                || sound.gain_db != picture.gain_db
                || sound.enabled != (picture.enabled && !entry.host_muted)
            {
                return Err(bad(BIND, "virtual camera sound differs from its native picture clock or audibility"));
            }
        } else {
            let wanted = settled(i128::from(picture.start.0) + i128::from(offset.0) + i128::from(sync.0), q.settings.frame_rate)?;
            let residual = tick(&entry.conform_residual)?;
            // Each imported edge moves at most half a frame. Their relative
            // relationship can therefore move by one frame; no edge is moved
            // here and the saved link/sync intent remains exact.
            if residual.0.unsigned_abs() > (q.settings.frame_rate.tick_of(1).0 as u64 + MICRO as u64)
                || i128::from(sound.start.0) != i128::from(wanted.0) + i128::from(residual.0)
            {
                return Err(bad(BIND, "camera sound changed outside its checked native relationship"));
            }
        }
    }
    if program.components.iter().any(|a| a.virtual_component && program.components.iter().filter(|b| a.picture == b.picture).count() != 1)
        || q.track(TrackId(program.camera_track)).is_none_or(|t| t.items.len() != sounds.len())
        || q.video_tracks.first().is_none_or(|t| t.items.len() != pictures.len())
    {
        return Err(bad(BIND, "a stored camera component must replace its virtual copy"));
    }
    Ok(())
}

/// Convert the checked legacy presentation into independent physical audio.
/// Geometry, source ranges and carriers come only from the native project.
/// The host's guarded project transaction adds canonical links/editorial
/// receipts before publishing this private clone; it cannot supply a cut.
pub(crate) fn materialize(s: &mut Session, params: &Value) -> Result<Value> {
    if params.as_object().is_none_or(|p| !p.is_empty()) {
        return Err(bad(MIGRATE, "camera migration takes no replacement state"));
    }
    let sequence = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let program = read(&s.project, sequence)?;
    validate(&s.project, sequence, &program)?;
    s.edit("Materialize camera-program sound", move |p, _| {
        let program = read(p, sequence)?;
        validate(p, sequence, &program)?;
        let q = p.sequence(sequence).ok_or(EngineError::NoSequence)?;
        if q.all_tracks().any(|t| t.locked) || program.components.iter().any(|entry| entry.conform_residual != "0") {
            return Err(bad(MIGRATE, "camera migration needs unlocked lanes and exact component relationships"));
        }
        let mut used: BTreeSet<_> = q.all_tracks().flat_map(|t| t.items.iter()).filter_map(|c| c.identity.as_ref().map(|i| i.id.clone())).collect();
        let mut aliases = BTreeMap::new();
        let mut dropped = BTreeSet::new();
        for entry in program.components.iter().filter(|e| e.virtual_component) {
            let (_, picture) = q.find_item(ClipId(entry.picture)).ok_or_else(|| bad(MIGRATE, "camera picture is missing"))?;
            if !picture.enabled {
                dropped.insert(entry.sound);
                continue;
            }
            let picture_id = &picture.identity.as_ref().ok_or_else(|| bad(MIGRATE, "camera picture lost its carrier"))?.id;
            let digest = format!("{:x}", Sha256::digest(picture_id.as_bytes()));
            let alias = format!("a_{}", &digest[..20]);
            if !used.insert(alias.clone()) {
                return Err(bad(MIGRATE, "materialized camera identity collides"));
            }
            aliases.insert(entry.sound, alias);
        }
        let q = p.sequence_mut(sequence).ok_or(EngineError::NoSequence)?;
        for track in &mut q.audio_tracks {
            track.items.retain(|c| !dropped.contains(&c.id.0));
            for sound in &mut track.items {
                if let Some(alias) = aliases.get(&sound.id.0) {
                    sound.identity.as_mut().ok_or_else(|| bad(MIGRATE, "camera sound lost its carrier"))?.id.clone_from(alias);
                }
            }
        }
        q.check().map_err(|e| bad(MIGRATE, e))?;
        p.item_mut(sequence).ok_or(EngineError::NoSequence)?.metadata.remove(KEY);
        Ok(json!({"aliases":aliases,"dropped":dropped}))
    })
}

/// An ordinary editor command must not strand Poema's bound camera sound.
/// Check the private edit clone before either project state or Undo is published.
pub(crate) fn validate_project(project: &Project) -> Result<()> {
    for item in project.items.values().filter(|item| item.metadata.contains_key(KEY)) {
        validate(project, item.id, &read(project, item.id)?).map_err(|error| {
            bad(BIND, format!("{error}; edit picture and bound camera sound together, or materialize camera audio before editing them independently"))
        })?;
    }
    Ok(())
}

/// Keep a bounded recent suffix in the current cut. Prior project snapshots in
/// Undo and essential version history retain their own complete receipt values.
fn append_receipt(program: &mut Program, receipt: Value) -> Result<()> {
    program.receipts.push(receipt);
    if program.receipts.len() > 256 {
        program.receipts.drain(..program.receipts.len() - 256);
    }
    while serde_json::to_vec(program).map_err(|error| bad(OFFSET, error.to_string()))?.len() > 128 * 1024 {
        if program.receipts.len() <= 1 {
            return Err(bad(OFFSET, "camera program exceeds its metadata bound; use fewer camera components"));
        }
        program.receipts.remove(0);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_project::{ItemId, SequenceSettings};
    use filmcraft_time::FrameRate;
    use std::sync::Arc;

    // Original generated native Bars and Tone; no client media or saved film.
    fn fixture() -> (Session, ItemId, u64, u64, Value) {
        let mut s = Session::default();
        let (mut p, _) = crate::demo::demo_project(&s.media);
        let item = p.items.values().find(|i| i.name == "Bars and Tone").unwrap().id;
        let q = p.new_sequence("Synthetic camera program", SequenceSettings { frame_rate: FrameRate::FPS_24, ..Default::default() }, 1, 1, None);
        s.project = Arc::new(p);
        s.state.active_sequence = Some(q);
        s.state.open_sequences = vec![q];
        s.execute("poema.setExtentPolicy", json!({"policy":"poema"})).unwrap();
        let video = s.active_sequence().unwrap().video_tracks[0].id;
        let audio = s.active_sequence().unwrap().audio_tracks[0].id;
        let v = s.execute("poema.insertComponents", json!({"item":item.0,"video":true,"audio":false,"videoTrack":video.0,"position":0,"sourceIn":"0","sourceOut":TICKS_PER_SECOND.to_string(),"durationFrames":24})).unwrap()["video"].as_u64().unwrap();
        let a = s
            .execute(
                "poema.insertComponents",
                json!({"item":item.0,"video":false,"audio":true,"audioTrack":audio.0,"sourceIn":"0","sourceOut":TICKS_PER_SECOND.to_string(),"start":"0"}),
            )
            .unwrap()["audio"]
            .as_u64()
            .unwrap();
        for (clip, alias) in [(v, "c_camera"), (a, "embedded_audio__c_camera")] {
            s.execute("poema.setCarrier", json!({"clip":clip,"identity":{"id":alias,"handoffSpans":[{"carrier":"poema:sel_camera poema:bite_camera","sourceIn":"0","sourceOut":TICKS_PER_SECOND.to_string()}]}})).unwrap();
        }
        s.execute("poema.setSequenceMetadata", json!({"sequence":q.0,"metadata":{"schema":1,"project_id":"p_camera","sequence_id":"q_camera","root":{"version":1},"settings":{"width":1920,"height":1080,"fps":24},"fields":["version"],"tracks":{},"assets":{},"links":{}}})).unwrap();
        let binding = json!({"schema":1,"cameraTrack":audio.0,"components":[{"picture":v,"sound":a,"virtualComponent":true,"hostMuted":false,"linkOffset":null,"rootSyncOffset":null,"clipSyncOffset":null}],"rootSyncMapPresent":false,"receiptsPresent":false,"receipts":[]});
        (s, q, v, a, binding)
    }
    fn request(sound: u64, frames: i32, materialize: bool) -> Value {
        json!({"rangeIn":"0","rangeOut":TICKS_PER_SECOND.to_string(),"frames":frames,"author":"human","aliases":if materialize {json!({sound.to_string():"b_1234abcd"})} else {json!({})},"receiptId":"csr_generated"})
    }
    #[test]
    fn virtual_camera_materialization_has_one_undo_preserves_source_carriers_and_journal() {
        let (mut s, q, v, a, binding) = fixture();
        s.execute(BIND, binding).unwrap();
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let (_, events, _lease) = s.command_journal.subscribe().unwrap();
        let result = s.execute(OFFSET, request(a, 7, true)).unwrap();
        let old = before.sequence(q).unwrap().find_item(ClipId(a)).unwrap().1;
        let actual = s.project.sequence(q).unwrap().find_item(ClipId(a)).unwrap().1;
        let mut expected = old.clone();
        expected.start = FrameRate::FPS_24.tick_of(7);
        expected.identity.as_mut().unwrap().id = "b_1234abcd".into();
        expected.identity.as_mut().unwrap().protection = Some("human".into());
        assert_eq!(actual, &expected);
        assert_eq!(s.project.sequence(q).unwrap().find_item(ClipId(v)), before.sequence(q).unwrap().find_item(ClipId(v)));
        assert_eq!(result["receipt"]["materialized"], 1);
        assert_eq!(result["receipt"]["verified_after"], 1);
        assert_eq!(s.history.undo.len(), depth + 1);
        assert_eq!(events.try_recv().unwrap()["command"], OFFSET);
        let after = s.project.clone();
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, before);
        assert_eq!(events.try_recv().unwrap()["command"], "edit.undo");
        s.execute("edit.redo", json!({})).unwrap();
        assert_eq!(s.project, after);
        assert_eq!(events.try_recv().unwrap()["command"], "edit.redo");
        assert!(events.try_recv().is_err());
        let bytes = filmcraft_format::try_encode_with_history(&s.project, None, None, false).unwrap();
        assert_eq!(filmcraft_format::decode(&bytes).unwrap().project, *after);
        let mut wire: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(wire["poema_extension"]["version"], 14);
        wire["poema_extension"]["version"] = json!(13);
        assert!(filmcraft_format::decode(&serde_json::to_vec(&wire).unwrap()).unwrap_err().to_string().contains("version 14"));
    }
    #[test]
    fn signed_repeated_offsets_are_absolute_and_do_not_move_sources_or_invent_components() {
        let (mut s, q, _, a, binding) = fixture();
        s.execute(BIND, binding).unwrap();
        let old = s.project.sequence(q).unwrap().find_item(ClipId(a)).unwrap().1.clone();
        for (index, frames) in [240, -240, 0, 7, -3].into_iter().enumerate() {
            let result = s.execute(OFFSET, request(a, frames, index == 0)).unwrap();
            let clip = s.project.sequence(q).unwrap().find_item(ClipId(a)).unwrap().1;
            assert_eq!(clip.start, FrameRate::FPS_24.tick_of(i64::from(frames)));
            assert_eq!(
                (clip.source_in, clip.source_out(), &clip.identity.as_ref().unwrap().handoff_spans),
                (old.source_in, old.source_out(), &old.identity.as_ref().unwrap().handoff_spans)
            );
            assert_eq!(result["materialized"], usize::from(index == 0));
            assert_eq!(s.project.sequence(q).unwrap().audio_tracks[0].items.len(), 1);
        }
    }
    #[test]
    fn camera_hostile_or_unquoted_requests_leave_the_complete_native_state_and_undo_unchanged() {
        let (mut s, _, _, a, binding) = fixture();
        s.execute(BIND, binding).unwrap();
        for mutation in ["frames", "author", "range", "identity", "extra"] {
            let mut r = request(a, 1, true);
            match mutation {
                "frames" => r["frames"] = json!(241),
                "author" => r["author"] = json!("agent"),
                "range" => r["rangeOut"] = json!((2 * TICKS_PER_SECOND).to_string()),
                "identity" => r["aliases"] = json!({a.to_string():"c_camera"}),
                _ => r["timeline"] = json!({"tracks":[]}),
            }
            let before = s.project.clone();
            let depth = s.history.undo.len();
            assert!(s.execute(OFFSET, r).is_err(), "{mutation}");
            assert_eq!(s.project, before);
            assert_eq!(s.history.undo.len(), depth);
        }
    }
    #[test]
    fn camera_binding_refuses_clock_mismatch_or_duplicate_sound_without_a_prefix() {
        for mutation in ["clock", "duplicate", "mute", "foreign", "receipt"] {
            let (mut s, q, _, a, mut binding) = fixture();
            match mutation {
                "clock" => Arc::make_mut(&mut s.project).sequence_mut(q).unwrap().find_item_mut(ClipId(a)).unwrap().1.start = Tick(1),
                "duplicate" => {
                    let entry = binding["components"][0].clone();
                    binding["components"].as_array_mut().unwrap().push(entry);
                }
                "mute" => binding["components"][0]["hostMuted"] = json!(true),
                "receipt" => binding["receipts"] = json!([{"id":"invented"}]),
                _ => binding["components"][0]["picture"] = json!(u64::MAX),
            }
            let before = s.project.clone();
            let depth = s.history.undo.len();
            assert!(s.execute(BIND, binding).is_err(), "{mutation}");
            assert_eq!(s.project, before);
            assert_eq!(s.history.undo.len(), depth);
        }
    }
    #[test]
    fn ordinary_picture_trim_refuses_bound_sound_drift_without_stranding_reads_or_undo() {
        let (mut s, q, picture, _, binding) = fixture();
        s.execute(BIND, binding).unwrap();
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let revision = s.revision;
        let (_, events, _lease) = s.command_journal.subscribe().unwrap();
        let error = s.execute("timeline.trim", json!({"clip":picture,"edge":"out","mode":"regular","deltaFrames":-1})).unwrap_err();
        assert!(error.to_string().contains("bound camera sound"));
        assert_eq!(s.project, before);
        assert_eq!(s.history.undo.len(), depth);
        assert_eq!(s.revision, revision);
        assert!(events.try_recv().is_err());
        validate(&s.project, q, &read(&s.project, q).unwrap()).unwrap();
        // An unbound ordinary project still takes FilmCraft's original trim.
        Arc::make_mut(&mut s.project).item_mut(q).unwrap().metadata.remove(KEY);
        s.execute("timeline.trim", json!({"clip":picture,"edge":"out","mode":"regular","deltaFrames":-1})).unwrap();
        assert!(
            s.project.sequence(q).unwrap().find_item(ClipId(picture)).unwrap().1.duration
                < before.sequence(q).unwrap().find_item(ClipId(picture)).unwrap().1.duration
        );
    }
    #[test]
    fn full_camera_receipt_ring_keeps_editing_and_undo_restores_the_discarded_prefix() {
        let (mut s, q, _, sound, binding) = fixture();
        s.execute(BIND, binding).unwrap();
        let receipt = s.execute(OFFSET, request(sound, 1, true)).unwrap()["receipt"].clone();
        let mut program = read(&s.project, q).unwrap();
        // Fill the boundary directly; the regression needs two edits, not 256.
        program.receipts = (0..256)
            .map(|i| {
                let mut entry = receipt.clone();
                entry["id"] = json!(format!("receipt_{i}"));
                entry
            })
            .collect();
        store(Arc::make_mut(&mut s.project), q, &program).unwrap();
        let before = s.project.clone();
        Arc::make_mut(&mut s.sequence_history)
            .insert(filmcraft_project::SequenceVersion {
                project_id: "p_camera".into(),
                sequence_id: "q_camera".into(),
                native_sequence: q,
                version: 1,
                snapshot: before.clone(),
                signature: crate::poema_versions::signature(&before, q).unwrap(),
            })
            .unwrap();
        let archive = s.sequence_history.clone();
        let depth = s.history.undo.len();
        let (_, events, _lease) = s.command_journal.subscribe().unwrap();
        s.execute(OFFSET, request(sound, 2, false)).unwrap();
        let after = s.project.clone();
        let actual = read(&after, q).unwrap();
        assert_eq!(actual.receipts.len(), program.receipts.len());
        assert_eq!(&actual.receipts[..255], &program.receipts[1..]);
        assert_eq!(actual.receipts.last().unwrap()["target_frames"], 2);
        assert_eq!(s.history.undo.len(), depth + 1);
        assert_eq!(events.try_recv().unwrap()["command"], OFFSET);
        assert_eq!(s.sequence_history, archive);
        let bytes = filmcraft_format::try_encode_with_history(&after, None, Some(&archive), false).unwrap();
        let restored = filmcraft_format::decode(&bytes).unwrap();
        assert_eq!(restored.project, *after);
        assert_eq!(restored.history, *archive);
        assert_eq!(read(&restored.history.versions["p_camera|q_camera"][&1].snapshot, q).unwrap().receipts, program.receipts);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, before);
        assert_eq!(read(&s.project, q).unwrap().receipts, program.receipts);
        s.execute("edit.redo", json!({})).unwrap();
        assert_eq!(s.project, after);
        // Byte pressure also rotates old receipts before the count cap.
        let mut large = read(&s.project, q).unwrap();
        let mut long_receipt = receipt;
        long_receipt["because"] = json!("x".repeat(4096));
        large.receipts = vec![long_receipt.clone(); 32];
        while serde_json::to_vec(&large).unwrap().len() > 128 * 1024 {
            large.receipts.pop();
        }
        let count = large.receipts.len();
        assert!(count < 256);
        long_receipt["id"] = json!("new_receipt");
        append_receipt(&mut large, long_receipt.clone()).unwrap();
        assert_eq!(large.receipts.len(), count);
        assert_eq!(large.receipts.last().unwrap(), &long_receipt);
        assert!(serde_json::to_vec(&large).unwrap().len() <= 128 * 1024);
    }
    #[test]
    fn receipt_rotation_does_not_strand_camera_audio_materialization() {
        let (mut s, q, _, sound, binding) = fixture();
        s.execute(BIND, binding).unwrap();
        let receipt = s.execute(OFFSET, request(sound, 1, true)).unwrap()["receipt"].clone();
        let mut program = read(&s.project, q).unwrap();
        program.receipts = vec![receipt; 256];
        store(Arc::make_mut(&mut s.project), q, &program).unwrap();
        let before = s.project.clone();
        let depth = s.history.undo.len();
        s.execute(OFFSET, request(sound, 2, false)).unwrap();
        let rotated = s.project.clone();
        assert_eq!(read(&s.project, q).unwrap().receipts.len(), 256);
        s.execute(MIGRATE, json!({})).unwrap();
        assert!(!s.project.item(q).unwrap().metadata.contains_key(KEY));
        assert_eq!(s.project.sequence(q), rotated.sequence(q));
        assert_eq!(s.history.undo.len(), depth + 2);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, rotated);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, before);
    }
    #[test]
    fn independent_edge_conform_keeps_link_intent_with_one_frame_relationship_residual() {
        let (mut s, sequence, picture, sound, mut binding) = fixture();
        let rate = FrameRate::FPS_59_94;
        let saved_picture = Tick(1_011_000 * MICRO);
        let saved_sound = Tick(1_021_000 * MICRO);
        let picture_edge = rate.snap_nearest(saved_picture);
        let sound_edge = rate.snap_nearest(saved_sound);
        assert!((picture_edge.0 - saved_picture.0).unsigned_abs() <= rate.tick_of(1).0 as u64 / 2);
        assert!((sound_edge.0 - saved_sound.0).unsigned_abs() <= rate.tick_of(1).0 as u64 / 2);
        let q = Arc::make_mut(&mut s.project).sequence_mut(sequence).unwrap();
        q.settings.frame_rate = rate;
        q.find_item_mut(ClipId(picture)).unwrap().1.start = picture_edge;
        q.find_item_mut(ClipId(sound)).unwrap().1.start = sound_edge;
        binding["components"][0]["virtualComponent"] = json!(false);
        binding["components"][0]["linkOffset"] = json!((10_000 * MICRO).to_string());
        let before = s.project.clone();
        s.execute(BIND, binding).unwrap();
        assert_eq!(s.project.sequence(sequence), before.sequence(sequence));
        let program = read(&s.project, sequence).unwrap();
        assert_eq!(program.components[0].link_offset.as_deref(), Some("2540160000"));
        let residual = tick(&program.components[0].conform_residual).unwrap().0.unsigned_abs();
        assert!(residual > rate.tick_of(1).0 as u64 / 2);
        assert!(residual <= rate.tick_of(1).0 as u64);
    }
    #[test]
    fn materialized_camera_names_are_deterministic_without_changing_clocks_or_carriers() {
        let (mut s, q, v, a, binding) = fixture();
        s.execute(BIND, binding).unwrap();
        let before = s.project.clone();
        let depth = s.history.undo.len();
        let result = s.execute(MIGRATE, json!({})).unwrap();
        let sound = &s.project.sequence(q).unwrap().find_item(ClipId(a)).unwrap().1;
        assert_eq!(sound.identity.as_ref().unwrap().id, "a_cdfdee8447ac48e3d323");
        assert_eq!(result["dropped"], json!([]));
        let mut expected = before.sequence(q).unwrap().clone();
        expected.find_item_mut(ClipId(a)).unwrap().1.identity.as_mut().unwrap().id.clone_from(&sound.identity.as_ref().unwrap().id);
        assert_eq!(&expected, s.project.sequence(q).unwrap());
        assert_eq!(s.history.undo.len(), depth + 1);
        assert!(!s.project.item(q).unwrap().metadata.contains_key(KEY));
        assert_eq!(s.project.sequence(q).unwrap().find_item(ClipId(v)).unwrap(), before.sequence(q).unwrap().find_item(ClipId(v)).unwrap());
        s.execute("edit.undo", json!({})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.project));
    }
    #[test]
    fn disabled_virtual_camera_sound_is_removed_but_a_hostile_migration_has_no_prefix() {
        let (mut s, q, v, a, binding) = fixture();
        let native = Arc::make_mut(&mut s.project).sequence_mut(q).unwrap();
        native.find_item_mut(ClipId(v)).unwrap().1.enabled = false;
        native.find_item_mut(ClipId(a)).unwrap().1.enabled = false;
        s.execute(BIND, binding).unwrap();
        let before = s.project.clone();
        let depth = s.history.undo.len();
        for params in [json!({"timeline":{}}), Value::Null, json!({"aliases":{}})] {
            assert!(s.execute(MIGRATE, params).is_err());
            assert!(Arc::ptr_eq(&before, &s.project));
            assert_eq!(s.history.undo.len(), depth);
        }
        let result = s.execute(MIGRATE, json!({})).unwrap();
        assert_eq!(result["dropped"], json!([a]));
        assert!(s.project.sequence(q).unwrap().find_item(ClipId(a)).is_none());
        assert_eq!(s.project.sequence(q).unwrap().find_item(ClipId(v)).unwrap(), before.sequence(q).unwrap().find_item(ClipId(v)).unwrap());
        assert_eq!(s.history.undo.len(), depth + 1);
        s.execute("edit.undo", json!({})).unwrap();
        assert!(Arc::ptr_eq(&before, &s.project));
    }
    fn historical_receipt() -> Value {
        // Original synthetic historical census; deliberately outside today's 0..1s cut.
        json!({"id":"csr_own_history","range_in":3.01,"range_out":4.01,"fps":59.94,"target_frames":240,"expected":2,"already_correct":1,"corrected":1,"materialized":1,"unresolved":1,"verified_after":1,"complete":false,"because":"Own retained historical decision"})
    }
    #[test]
    fn a_full_imported_receipt_history_can_rotate_without_replaying_old_offsets() {
        let (mut s, q, _, sound, mut binding) = fixture();
        let receipts: Vec<_> = (0..256)
            .map(|index| {
                let mut receipt = historical_receipt();
                receipt["id"] = json!(format!("csr_history_{index}"));
                receipt
            })
            .collect();
        binding["receiptsPresent"] = json!(true);
        binding["receipts"] = json!(receipts);
        s.execute(BIND, binding).unwrap();
        let before = s.project.clone();
        let source = before.sequence(q).unwrap().find_item(ClipId(sound)).unwrap().1.clone();
        s.execute(OFFSET, request(sound, -1, true)).unwrap();
        let after = s.project.clone();
        let actual = read(&after, q).unwrap();
        assert_eq!(actual.receipts.len(), receipts.len());
        assert_eq!(&actual.receipts[..255], &receipts[1..]);
        assert_eq!(actual.receipts.last().unwrap()["target_frames"], -1);
        let sound = after.sequence(q).unwrap().find_item(ClipId(sound)).unwrap().1;
        assert_eq!(sound.start, FrameRate::FPS_24.tick_of(-1));
        assert_eq!((sound.source_in, sound.source_out()), (source.source_in, source.source_out()));
        let bytes = filmcraft_format::try_encode_with_history(&after, None, None, false).unwrap();
        assert_eq!(filmcraft_format::decode(&bytes).unwrap().project, *after);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, before);
        assert_eq!(read(&s.project, q).unwrap().receipts, receipts);
    }
    #[test]
    fn imported_camera_receipts_remain_historical_through_new_offsets_undo_and_file_round_trip() {
        let (mut s, q, v, a, mut binding) = fixture();
        let original = s.project.clone();
        let mut second = historical_receipt();
        second["target_frames"] = json!(-240);
        // Existing native callers may reuse an opaque receipt id: preserve the ordered records.
        let receipts = json!([historical_receipt(), second]);
        binding["receiptsPresent"] = json!(true);
        binding["receipts"] = receipts.clone();
        let depth = s.history.undo.len();
        let (_, events, _lease) = s.command_journal.subscribe().unwrap();
        s.execute(BIND, binding).unwrap();
        assert_eq!(s.project.sequence(q).unwrap(), original.sequence(q).unwrap());
        assert_eq!(read(&s.project, q).unwrap().receipts, receipts.as_array().unwrap().clone());
        assert_eq!(s.history.undo.len(), depth + 1);
        let bound = s.project.clone();
        s.execute(OFFSET, request(a, 0, true)).unwrap();
        let after = s.project.clone();
        let program = read(&after, q).unwrap();
        assert_eq!(&program.receipts[..2], receipts.as_array().unwrap());
        assert_eq!(program.receipts[2]["target_frames"], 0);
        assert_eq!(after.sequence(q).unwrap().find_item(ClipId(a)).unwrap().1.start, Tick::ZERO);
        assert_eq!(after.sequence(q).unwrap().find_item(ClipId(v)), original.sequence(q).unwrap().find_item(ClipId(v)));
        let bytes = filmcraft_format::try_encode_with_history(&after, None, None, false).unwrap();
        let decoded = filmcraft_format::decode(&bytes).unwrap();
        assert_eq!(decoded.project, *after);
        let wire: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(wire["poema_extension"]["version"], 14);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, bound);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.project, original);
        for expected in [BIND, OFFSET, "edit.undo", "edit.undo"] {
            assert_eq!(events.try_recv().unwrap()["command"], expected);
        }
        assert!(events.try_recv().is_err());
    }
    #[test]
    fn malformed_or_oversized_camera_history_refuses_without_changing_project_or_undo() {
        for fault in ["presence", "schema", "foreign", "range", "fraction", "counts", "complete", "capacity", "bytes"] {
            let (mut s, _, _, _, mut binding) = fixture();
            binding["receiptsPresent"] = json!(true);
            let mut row = historical_receipt();
            match fault {
                "presence" => binding["receiptsPresent"] = json!(false),
                "schema" => {
                    row.as_object_mut().unwrap().remove("because");
                }
                "foreign" => row["timeline"] = json!({"tracks":[]}),
                "range" => row["range_out"] = json!(-1),
                "fraction" => row["verified_after"] = json!(1.5),
                "counts" => row["corrected"] = json!(2),
                "complete" => row["complete"] = json!(true),
                "bytes" => row["because"] = json!("x".repeat(4096)),
                _ => {}
            }
            binding["receipts"] = match fault {
                "capacity" => json!(vec![row; 257]),
                "bytes" => json!(vec![row; 64]),
                _ => json!([row]),
            };
            let before = s.project.clone();
            let depth = s.history.undo.len();
            assert!(s.execute(BIND, binding).is_err(), "{fault}");
            assert_eq!(s.project, before, "{fault}");
            assert_eq!(s.history.undo.len(), depth, "{fault}");
        }
    }
}
/// Bind already placed native components. No replacement cut or numeric clip
/// document is accepted. Import conformance residuals are computed natively.
pub(crate) fn bind(s: &mut Session, params: &Value) -> Result<Value> {
    let mut program: Program = serde_json::from_value(params.clone()).map_err(|e| bad(BIND, e.to_string()))?;
    let sequence = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    if s.project.item(sequence).is_some_and(|i| i.metadata.contains_key(KEY))
        || program.schema != 1
        || program.components.is_empty()
        || program.components.len() > 256
    {
        return Err(bad(BIND, "camera import needs an unbound, bounded program"));
    }
    let q = s.project.sequence(sequence).ok_or(EngineError::NoSequence)?;
    for entry in &mut program.components {
        if !entry.conform_residual.is_empty() {
            return Err(bad(BIND, "import conform residuals are computed by the native engine"));
        }
        let (_, picture) = q.find_item(ClipId(entry.picture)).ok_or_else(|| bad(BIND, "camera picture is missing"))?;
        let (_, sound) = q.find_item(ClipId(entry.sound)).ok_or_else(|| bad(BIND, "camera sound is missing"))?;
        let wanted = settled(i128::from(picture.start.0) + i128::from(intent(&entry.link_offset)?.0) + i128::from(sync(entry)?.0), q.settings.frame_rate)?;
        entry.conform_residual = if entry.virtual_component { "0".into() } else { (i128::from(sound.start.0) - i128::from(wanted.0)).to_string() };
    }
    validate(&s.project, sequence, &program)?;
    s.edit("Bind camera-program components", move |p, _| {
        validate(p, sequence, &program)?;
        store(p, sequence, &program)?;
        Ok(json!({"components":program.components.len()}))
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Offset {
    range_in: String,
    range_out: String,
    frames: i32,
    author: String,
    because: Option<String>,
    aliases: BTreeMap<String, String>,
    receipt_id: String,
}
pub(crate) fn offset(s: &mut Session, params: &Value) -> Result<Value> {
    let request: Offset = serde_json::from_value(params.clone()).map_err(|e| bad(OFFSET, e.to_string()))?;
    let start = tick(&request.range_in)?;
    let end = tick(&request.range_out)?;
    if start < Tick::ZERO
        || start >= end
        || request.frames.unsigned_abs() > 240
        || !["human", "agent"].contains(&request.author.as_str())
        || request.author == "agent" && request.because.as_ref().is_none_or(|v| v.is_empty())
        || request.because.as_ref().is_some_and(|v| v.len() > 4096)
        || request.receipt_id.len() > 160
        || request.receipt_id.is_empty()
        || request.aliases.len() > 256
    {
        return Err(bad(OFFSET, "need a bounded range, ±240 frames and an editor-grounded author"));
    }
    let sequence = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let program = read(&s.project, sequence)?;
    validate(&s.project, sequence, &program)?;
    s.edit("Set camera scratch offset", move |p, _| {
        let mut state = read(p, sequence)?;
        validate(p, sequence, &state)?;
        let mut q = p.sequence(sequence).ok_or(EngineError::NoSequence)?.clone();
        let meta: Value = serde_json::from_str(p.item(sequence).and_then(|i| i.metadata.get("poema.editorial.v1")).ok_or_else(|| bad(OFFSET, "missing editorial clock"))?).map_err(|e| bad(OFFSET, e.to_string()))?;
        let fps = meta["settings"]["fps"].as_f64().filter(|v| v.is_finite() && *v > 0.0).ok_or_else(|| bad(OFFSET, "camera offset needs a numeric saved frame clock"))?;
        let program_end = q.video_tracks.first().and_then(|t| t.items.last()).map(|c| c.end()).unwrap_or(Tick::ZERO);
        if q.program_extent != Some(filmcraft_project::ProgramExtentPolicy::Poema) || end.0 as f64 > program_end.0 as f64 + TICKS_PER_SECOND as f64 / 1e6 || q.track(TrackId(state.camera_track)).is_none_or(|t| t.locked) {
            return Err(bad(OFFSET, "camera range exceeds the picture or its sound lane is locked"));
        }
        let desired = saved(f64::from(request.frames) / fps)?;
        let hosts: BTreeSet<_> = q.video_tracks.first().ok_or_else(|| bad(OFFSET, "picture lane missing"))?.items.iter().filter(|c| c.start.seconds() < end.seconds() - 1e-6 && c.end().seconds() > start.seconds() + 1e-6).map(|c| c.id.0).collect();
        let mut materialized = 0;
        let mut expected = 0;
        let mut at_target = 0;
        let mut used_aliases = BTreeSet::new();
        let all_aliases: BTreeSet<_> = q.all_tracks().flat_map(|t| t.items.iter()).filter_map(|c| c.identity.as_ref().map(|i| i.id.clone())).collect();
        let mut new_aliases = BTreeSet::new();
        let rate = q.settings.frame_rate;
        for entry in state.components.iter_mut().filter(|e| hosts.contains(&e.picture)) {
            let (_, picture) = q.find_item(ClipId(entry.picture)).ok_or_else(|| bad(OFFSET, "picture disappeared"))?;
            if entry.virtual_component && !picture.enabled {
                continue;
            }
            let picture_start = picture.start;
            if entry.virtual_component && request.author == "agent" && picture.identity.as_ref().is_some_and(|i| i.protection.as_deref() == Some("human")) && request.because.is_none() {
                return Err(bad(OFFSET, "camera picture is pinned by the editor"));
            }
            expected += 1;
            if (sync(entry)?.seconds() * fps - f64::from(request.frames)).abs() < 0.001 {
                at_target += 1;
            }
            let (_, sound) = q.find_item_mut(ClipId(entry.sound)).ok_or_else(|| bad(OFFSET, "camera component disappeared"))?;
            if request.author == "agent" && sound.identity.as_ref().is_some_and(|i| i.protection.as_deref() == Some("human")) && request.because.is_none() {
                return Err(bad(OFFSET, "camera sound is pinned by the editor"));
            }
            if entry.virtual_component {
                let key = entry.sound.to_string();
                let alias = request.aliases.get(&key).filter(|id| id.starts_with("b_") && id.len() == 10 && id[2..].bytes().all(|b| b.is_ascii_hexdigit())).ok_or_else(|| bad(OFFSET, "materialized camera sound needs one fresh component identity"))?;
                if all_aliases.contains(alias) || !new_aliases.insert(alias.clone()) {
                    return Err(bad(OFFSET, "materialized camera identity collides"));
                }
                used_aliases.insert(key);
                sound.identity.as_mut().ok_or_else(|| bad(OFFSET, "camera component lost its identity"))?.id.clone_from(alias);
                sound.identity.as_mut().ok_or_else(|| bad(OFFSET, "camera component lost its identity"))?.protection = None;
                entry.virtual_component = false;
                entry.link_offset = Some("0".into());
                materialized += 1;
            }
            if request.author == "human" {
                sound.identity.as_mut().ok_or_else(|| bad(OFFSET, "camera component lost its identity"))?.protection = Some("human".into());
            }
            let output = sound.source_out();
            let new_start = settled(i128::from(picture_start.0) + i128::from(intent(&entry.link_offset)?.0) + i128::from(desired.0), rate)?;
            let new_end = settled(i128::from(new_start.0) + i128::from(sound.duration.0), rate)?;
            if new_end <= new_start {
                return Err(bad(OFFSET, "camera sound became empty"));
            }
            sound.start = new_start;
            sound.duration = new_end - new_start;
            sound.set_source_out(output);
            entry.root_sync_offset = Some(desired.0.to_string());
            entry.conform_residual = "0".into();
        }
        if expected == 0 || used_aliases.len() != request.aliases.len() {
            return Err(bad(OFFSET, "camera range has no editable components or has unused identities"));
        }
        for track in &mut q.audio_tracks {
            track.items.sort_by_key(|c| c.start);
            if track.items.windows(2).any(|pair| pair[0].end() > pair[1].start) {
                return Err(bad(OFFSET, "camera offset would overlap sound on its lane"));
            }
        }
        let receipt = json!({"id":request.receipt_id,"range_in":start.seconds(),"range_out":end.seconds(),"fps":fps,"target_frames":request.frames,"expected":expected,"already_correct":at_target,"corrected":expected-at_target,"materialized":materialized,"unresolved":0,"verified_after":expected,"complete":true,"because":request.because});
        state.root_sync_map_present = true;
        state.receipts_present = true;
        append_receipt(&mut state, receipt.clone())?;
        q.check().map_err(|e| bad(OFFSET, e))?;
        *p.sequence_mut(sequence).ok_or(EngineError::NoSequence)? = q;
        store(p, sequence, &state)?;
        validate(p, sequence, &state)?;
        Ok(json!({"components":expected,"materialized":materialized,"receipt":receipt}))
    })
}
