//! Generated synthetic project/legacy JSON fixtures; original work under MIT OR Apache-2.0.
//! These exercise our extension adapter, not the shared crate's serde defaults.
use super::*;
use filmcraft_project::mixer::{LANE_VOLUME_OFFSET, MonoSourceLaw, OffsetCurveIntent, StereoBalanceLaw};
use filmcraft_project::{ClipIdentity, HandoffSpan, ItemKind, Keyframe, Label, Param, ParamValue, ProgramExtentPolicy, SequenceVersion, TrackKind};
use filmcraft_time::{FrameRate, Tick, TimeRange};
use std::{collections::BTreeMap, sync::Arc};

fn audio_audition() -> String {
    serde_json::json!({"state":"proposed","timeline":"q_fixture","rank":1,"reference":"camera","candidate":"recorder","peak":0.75,"confidence_10":7.5,"delta_s":0.25,"rejected":[],"candidates":[{"key":"recorder","asset_ids":["sound"],"delta_s":0.25,"peak":0.75,"rank":1,"reference":"camera","reference_name":"Own generated scratch"}]}).to_string()
}
#[test]
fn current_and_archive_only_audio_auditions_require_v12_and_roundtrip_exactly() {
    let (mut p, mut history) = fixture();
    p.poema_audio_sync.insert("p_fixture".into(), audio_audition());
    for versions in history.versions.values_mut() {
        for version in versions.values_mut() {
            Arc::make_mut(version).snapshot = Arc::new(p.clone());
        }
    }
    for archive_only in [false, true] {
        let live = if archive_only { fixture().0 } else { p.clone() };
        let bytes = try_encode_with_history(&live, None, Some(&history), false).unwrap();
        let loaded = decode(&bytes).unwrap();
        assert_eq!(loaded.project, live);
        assert_eq!(loaded.history, history);
        let mut wire: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(wire["project"].get("poema_audio_sync").is_none());
        assert!(craft_fcproj_format::decode::<Value>(&bytes).is_err());
        for old in [7, 10, 11, 16, 17] {
            wire["poema_extension"]["version"] = serde_json::json!(old);
            assert!(decode(&serde_json::to_vec(&wire).unwrap()).is_err(), "mislabeled version {old}");
        }
    }
}
#[test]
fn invalid_or_unwrapped_audio_audition_state_refuses_instead_of_being_dropped() {
    let (mut p, _) = fixture();
    p.poema_audio_sync.insert("p_fixture".into(), audio_audition());
    let bytes = try_encode_with_history(&p, None, None, false).unwrap();
    let mut wire: Value = serde_json::from_slice(&bytes).unwrap();
    wire["project"]["poema_audio_sync"] = serde_json::to_value(&p.poema_audio_sync).unwrap();
    assert!(decode(&serde_json::to_vec(&wire).unwrap()).unwrap_err().to_string().contains("mandatory Poema extension"));
    wire["format"] = serde_json::json!(FORMAT_ID);
    wire.as_object_mut().unwrap().remove("poema_extension");
    assert!(decode(&serde_json::to_vec(&wire).unwrap()).is_err());
    let mut malformed: Value = serde_json::from_str(&audio_audition()).unwrap();
    malformed["candidate"] = serde_json::json!("missing");
    p.poema_audio_sync.insert("p_fixture".into(), malformed.to_string());
    assert!(try_encode_with_history(&p, None, None, false).is_err());
}
#[test]
fn audio_audition_presentation_order_alone_is_required_current_and_archived_state() {
    let (mut p, mut history) = fixture();
    let q = p.sequences().next().unwrap().id;
    let mut metadata: Value = serde_json::from_str(&p.item(q).unwrap().metadata["poema.editorial.v1"]).unwrap();
    metadata["track_order"] = serde_json::json!(["cap1", "v1", "a1"]);
    p.item_mut(q).unwrap().metadata.insert("poema.editorial.v1".into(), metadata.to_string());
    for versions in history.versions.values_mut() {
        for version in versions.values_mut() {
            Arc::make_mut(version).snapshot = Arc::new(p.clone());
        }
    }
    for live in [p.clone(), fixture().0] {
        let bytes = try_encode_with_history(&live, None, Some(&history), false).unwrap();
        let loaded = decode(&bytes).unwrap();
        assert_eq!(loaded.project, live);
        assert_eq!(loaded.history, history);
        let mut wire: Value = serde_json::from_slice(&bytes).unwrap();
        wire["poema_extension"]["version"] = serde_json::json!(10);
        assert!(decode(&serde_json::to_vec(&wire).unwrap()).unwrap_err().to_string().contains("version 12"));
    }
}

#[test]
fn programme_envelopes_require_v6_in_live_and_archived_native_graphs() {
    let (mut p, mut history) = fixture();
    let q = p.sequences().next().unwrap().id;
    let clip = p.sequence(q).unwrap().video_tracks[0].items[0].id;
    p.sequence_mut(q).unwrap().program_transitions.push(filmcraft_project::ProgramTransition::Fade { id: "own_terminal".into(), clip, duration_ms: 500 });
    for versions in history.versions.values_mut() {
        for version in versions.values_mut() {
            Arc::make_mut(version).snapshot = Arc::new(p.clone());
        }
    }
    for archive_only in [false, true] {
        let live = if archive_only { fixture().0 } else { p.clone() };
        let bytes = try_encode_with_history(&live, None, Some(&history), false).unwrap();
        let loaded = decode(&bytes).unwrap();
        assert_eq!(loaded.project, live);
        assert_eq!(loaded.history, history);
        let mut wire: Value = serde_json::from_slice(&bytes).unwrap();
        wire["poema_extension"]["version"] = serde_json::json!(5);
        assert!(decode(&serde_json::to_vec(&wire).unwrap()).unwrap_err().to_string().contains("version 6"));
    }
    let bytes = try_encode_with_history(&p, None, None, false).unwrap();
    let mut wire: Value = serde_json::from_slice(&bytes).unwrap();
    let entry = wire["poema_extension"]["state"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|e| e["path"].as_array().unwrap().last().unwrap() == "program_transitions")
        .unwrap();
    entry["value"][0]["clip"] = serde_json::json!(999999);
    assert!(decode(&serde_json::to_vec(&wire).unwrap()).unwrap_err().to_string().contains("picture is missing"));
}

#[test]
fn old_v5_files_and_opaque_programme_words_do_not_acquire_a_new_envelope() {
    let mut ordinary = Project::new("Own ordinary metadata");
    let seq = ordinary.new_sequence("ordinary", Default::default(), 1, 0, None);
    ordinary.item_mut(seq).unwrap().metadata.insert("program_transitions".into(), "ordinary notes, not a sequence envelope".into());
    let bytes = try_encode_with_history(&ordinary, None, None, false).unwrap();
    let plain: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(plain["format"], FORMAT_ID, "an ordinary metadata spelling must not require Poema support");
    assert!(plain.get("poema_extension").is_none());
    assert_eq!(decode(&bytes).unwrap().project, ordinary);

    let (mut p, history) = fixture();
    let q = p.sequences().next().unwrap().id;
    p.item_mut(q).unwrap().metadata.insert("poema.notes.v1".into(), "program_transitions are ordinary words here".into());
    let bytes = try_encode_with_history(&p, None, Some(&history), false).unwrap();
    let mut wire: Value = serde_json::from_slice(&bytes).unwrap();
    wire["poema_extension"]["version"] = serde_json::json!(5);
    let loaded = decode(&serde_json::to_vec(&wire).unwrap()).unwrap();
    assert_eq!(loaded.project, p);
    assert_eq!(loaded.history, history);
}
fn fixture() -> (Project, SequenceHistory) {
    let mut p = Project::new("synthetic extension migration");
    let rate = FrameRate::FPS_24;
    let source = p.add_item("own generated blank", Label::Iris, ItemKind::AdjustmentLayer { width: 96, height: 64, rate, duration: rate.tick_of(96) }, None);
    let q = p.new_sequence("native fixture", Default::default(), 1, 1, None);
    let mut c = p.make_track_item(source, TrackKind::Video, Tick::ZERO, TimeRange::new(Tick::ZERO, rate.tick_of(48)), rate).unwrap();
    for effect in &mut c.effects {
        for param in effect.params.values_mut() {
            if let ParamValue::Vec2(v) = &mut param.value {
                if !v.x.is_finite() {
                    v.x = 48.0;
                }
                if !v.y.is_finite() {
                    v.y = 32.0;
                }
            }
        }
    }
    let mut a = Keyframe::new(Tick::ZERO, ParamValue::Float(100.0));
    a.interp = filmcraft_project::Interpolation::Cubic;
    a.out_handle = Some([0.3, 6.0]);
    let mut b = Keyframe::new(rate.tick_of(24), ParamValue::Float(120.0));
    b.in_handle = Some([-0.3, -6.0]);
    c.effects.iter_mut().find(|e| e.effect == "motion").unwrap().params.get_mut("scale").unwrap().keyframes = vec![a, b];
    c.set_source_out(rate.tick_of(48) + Tick(1));
    c.identity = Some(Box::new(ClipIdentity {
        id: "c_synthetic".into(),
        parent: Some("c_parent".into()),
        annotations: BTreeMap::from([("poema.gainCurve.by.v1".into(), "fixture".into())]),
        protection: Some("human".into()),
        handoff_offset: filmcraft_time::Tick::ZERO,
        handoff_spans: vec![HandoffSpan { carrier: "poema:sel_synthetic poema:bite_synthetic".into(), source_in: Tick::ZERO, source_out: rate.tick_of(48) }],
    }));
    let seq = p.sequence_mut(q).unwrap();
    seq.program_extent = Some(ProgramExtentPolicy::Poema);
    seq.video_tracks[0].items.push(c);
    let mixer = &mut seq.audio_tracks[0].mixer;
    // The enum names are read from the same published model; choose the nondefault
    // laws by their actual variants below, and keep every value exact on reopen.
    mixer.stereo_balance = StereoBalanceLaw::Linear;
    mixer.mono_source = MonoSourceLaw::EqualPower;
    mixer.lanes.insert(
        LANE_VOLUME_OFFSET.into(),
        Param {
            value: ParamValue::Float(-3.0),
            keyframes: vec![Keyframe::new(Tick::ZERO, ParamValue::Float(-12.0)), Keyframe::new(rate.tick_of(48), ParamValue::Float(-3.0))],
        },
    );
    mixer.offset_intents.insert(LANE_VOLUME_OFFSET.into(), OffsetCurveIntent { by: "fixture".into(), basis: "a".repeat(64) });
    p.item_mut(q).unwrap().metadata.insert("poema.editorial.v1".into(), "{\"schema\":1}".into());
    let mut history = SequenceHistory::default();
    history
        .insert(SequenceVersion {
            project_id: "p_fixture".into(),
            sequence_id: "q_fixture".into(),
            native_sequence: q,
            version: 1,
            snapshot: Arc::new(p.clone()),
            signature: "a".repeat(64),
        })
        .unwrap();
    (p, history)
}
#[test]
fn required_extension_preserves_essential_state_and_unmodified_upstream_refuses_before_loading() {
    let (p, history) = fixture();
    for pretty in [false, true] {
        let bytes = encode_with_history(&p, None, Some(&history), pretty);
        let wire: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(wire["schema_version"], craft_fcproj_format::SCHEMA_VERSION);
        assert!(wire.get("history").is_none());
        assert!(wire["poema_extension"]["state"].as_array().unwrap().len() > 4);
        let refusal = match craft_fcproj_format::decode::<Value>(&bytes) {
            Err(e) => e.to_string(),
            Ok(_) => panic!("unchanged upstream must refuse required Poema state"),
        };
        assert!(refusal.contains("requires Poema extension support"), "{refusal}");
        let loaded = decode(&bytes).unwrap();
        assert_eq!(loaded.project, p);
        assert_eq!(loaded.history, history);
        assert!(!loaded.migrated());
        assert_eq!(encode_with_history(&loaded.project, None, Some(&loaded.history), pretty), bytes);
    }
    // Ordinary upstream files remain ordinary and readable by its unchanged crate.
    let plain = Project::new("ordinary upstream");
    let bytes = encode(&plain, false);
    let upstream = craft_fcproj_format::decode::<Value>(&bytes).unwrap();
    assert_eq!(upstream.0.project, serde_json::to_value(&plain).unwrap());
    assert_eq!(decode(&bytes).unwrap().project, plain);
}
#[test]
fn each_historical_fork_number_reads_without_reinterpreting_or_dropping_its_state() {
    let (p, history) = fixture();
    for version in 16..=22 {
        // Independently assemble the historical envelope. Later features are
        // absent in versions whose writer did not have them; current defaults
        // must restore that absence without changing earlier state.
        let mut expected = p.clone();
        for item in expected.items.values_mut() {
            if let ItemKind::Sequence(q) = &mut item.kind {
                let q = Arc::make_mut(q);
                if version < 20 {
                    q.program_extent = None;
                }
                for track in q.all_tracks_mut() {
                    if version < 18 {
                        track.mixer.stereo_balance = Default::default();
                        track.mixer.mono_source = Default::default();
                    }
                    if version < 21 {
                        track.mixer.offset_intents.clear();
                        track.mixer.lanes.remove(LANE_VOLUME_OFFSET);
                    }
                    if version < 19 {
                        for clip in &mut track.items {
                            for effect in &mut clip.effects {
                                for param in effect.params.values_mut() {
                                    param.keyframes.clear();
                                }
                            }
                        }
                    }
                }
            }
        }
        let expected_history = if version >= 22 { history.clone() } else { SequenceHistory::default() };
        let mut old = serde_json::json!({"format":"filmcraft.project","schema_version":version,"generator":"FilmCraft 0.9.0","project":&expected});
        if version >= 22 {
            old["history"] = serde_json::to_value(&expected_history).unwrap();
        }
        for item in old["project"]["items"].as_object_mut().unwrap().values_mut() {
            if let Some(q) = item["kind"].get_mut("Sequence") {
                for kind in ["video_tracks", "audio_tracks"] {
                    for track in q[kind].as_array_mut().unwrap() {
                        for clip in track["items"].as_array_mut().unwrap() {
                            clip.as_object_mut().unwrap().remove("maintain_pitch");
                        }
                    }
                }
            }
        }
        let bytes = serde_json::to_vec(&old).unwrap();
        let loaded = decode(&bytes).unwrap();
        assert!(loaded.migrated());
        assert_eq!(loaded.schema_version, version);
        assert_eq!(loaded.project, expected);
        assert_eq!(loaded.history, expected_history);
        let again = decode(&encode_with_history(&loaded.project, None, Some(&loaded.history), false)).unwrap();
        assert_eq!(again.project, expected);
        assert_eq!(again.history, expected_history);
    }
    // Empty old v22 is ambiguous with a future upstream number: only an explicit
    // one-time legacy import may open it, never the normal future-file reader.
    let p = Project::new("ambiguous empty historical fixture");
    let wire = serde_json::json!({"format":"filmcraft.project","schema_version":22,"project":p});
    let bytes = serde_json::to_vec(&wire).unwrap();
    assert!(matches!(decode(&bytes), Err(FormatError::TooNew { .. })));
    assert_eq!(decode_legacy_poema(&bytes).unwrap().project, p);
}
#[test]
fn corrupt_unknown_or_missing_essential_extension_never_falls_back_to_upstream() {
    let (p, h) = fixture();
    let original: Value = serde_json::from_slice(&encode_with_history(&p, None, Some(&h), false)).unwrap();
    for mutation in 0..7 {
        let mut wire = original.clone();
        match mutation {
            0 => {
                wire.as_object_mut().unwrap().remove("poema_extension");
            }
            // The reserved v11 must still refuse.
            1 => wire["poema_extension"]["version"] = serde_json::json!(11),
            2 => wire["poema_extension"]["history"] = serde_json::json!({"versions":"bad"}),
            3 => wire["poema_extension"]["state"][0]["path"] = serde_json::json!(["items", "missing", "identity"]),
            4 => {
                let duplicate = wire["poema_extension"]["state"][0].clone();
                wire["poema_extension"]["state"].as_array_mut().unwrap().push(duplicate);
            }
            5 => wire["format"] = serde_json::json!("filmcraft.project"),
            _ => wire["poema_extension"]["unknown_essential"] = serde_json::json!(true),
        }
        let bytes = serde_json::to_vec(&wire).unwrap();
        let r = std::panic::catch_unwind(|| decode(&bytes));
        assert!(r.is_ok());
        assert!(r.unwrap().is_err(), "mutation {mutation}");
    }
}

#[test]
fn extension_v1_migrates_carriers_with_zero_mapping_without_changing_upstream_schema() {
    let (p, h) = fixture();
    let mut v1: Value = serde_json::from_slice(&encode_with_history(&p, None, Some(&h), false)).unwrap();
    // v1 used the same essential paths and omitted source mappings entirely.
    v1["poema_extension"]["version"] = serde_json::json!(1);
    let loaded = decode(&serde_json::to_vec(&v1).unwrap()).unwrap();
    assert_eq!(loaded.project, p);
    assert_eq!(loaded.history, h);
    let upgraded: Value = serde_json::from_slice(&encode_with_history(&loaded.project, None, Some(&loaded.history), false)).unwrap();
    assert_eq!(upgraded["schema_version"], craft_fcproj_format::SCHEMA_VERSION);
    assert_eq!(upgraded["poema_extension"]["version"], 7);
    assert_eq!(upgraded["poema_extension"]["state"], v1["poema_extension"]["state"]);
    assert_eq!(upgraded["poema_extension"]["history"], v1["poema_extension"]["history"]);
}
fn mapped_fixture() -> (Project, SequenceHistory) {
    let (mut p, mut h) = fixture();
    for item in p.items.values_mut() {
        if let ItemKind::Sequence(q) = &mut item.kind {
            for track in Arc::make_mut(q).all_tracks_mut() {
                for clip in &mut track.items {
                    let end = clip.source_out();
                    clip.identity.as_mut().unwrap().offset_carrier(Tick(-1)).unwrap();
                    // The independent source tail, named curve handles and every
                    // original evidence interval remain exactly as in fixture().
                    assert_eq!(clip.source_out(), end);
                }
            }
        }
    }
    for versions in h.versions.values_mut() {
        for version in versions.values_mut() {
            Arc::make_mut(version).snapshot = Arc::new(p.clone());
        }
    }
    (p, h)
}
#[test]
fn extension_v2_preserves_exact_signed_carrier_mapping_in_live_project_and_essential_history() {
    let (p, h) = mapped_fixture();
    let bytes = try_encode_with_history(&p, None, Some(&h), true).unwrap();
    let wire: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(wire["schema_version"], craft_fcproj_format::SCHEMA_VERSION);
    assert_eq!(wire["poema_extension"]["version"], 7);
    assert!(wire["poema_extension"]["state"].as_array().unwrap().iter().any(|entry| entry["value"]["handoffOffset"] == "-1"));
    let loaded = decode(&bytes).unwrap();
    assert_eq!(loaded.project, p);
    assert_eq!(loaded.history, h);
    assert_eq!(try_encode_with_history(&loaded.project, None, Some(&loaded.history), true).unwrap(), bytes);
    // Actual v2 input remains covered after the writer advances to v3.
    let mut v2 = wire.clone();
    v2["poema_extension"]["version"] = serde_json::json!(2);
    let old = decode(&serde_json::to_vec(&v2).unwrap()).unwrap();
    assert_eq!(old.project, p);
    assert_eq!(old.history, h);
    assert_eq!(try_encode_with_history(&old.project, None, Some(&old.history), true).unwrap(), bytes);
    let refusal = match craft_fcproj_format::decode::<Value>(&bytes) {
        Err(e) => e.to_string(),
        Ok(_) => panic!("upstream must refuse required Poema state"),
    };
    assert!(refusal.contains("requires Poema extension support"), "{refusal}");
}
#[test]
fn extension_v1_refuses_mislabeled_source_mapping_in_either_live_state_or_archive() {
    let (p, h) = mapped_fixture();
    let wire: Value = serde_json::from_slice(&try_encode_with_history(&p, None, Some(&h), false).unwrap()).unwrap();
    for archive_only in [false, true] {
        let mut bad = wire.clone();
        bad["poema_extension"]["version"] = serde_json::json!(1);
        if archive_only {
            for entry in bad["poema_extension"]["state"].as_array_mut().unwrap() {
                if let Some(identity) = entry["value"].as_object_mut() {
                    identity.remove("handoffOffset");
                }
            }
        }
        let error = decode(&serde_json::to_vec(&bad).unwrap()).unwrap_err().to_string();
        assert!(error.contains("version 2 is required"), "{error}");
    }
}

#[test]
fn extension_v3_preserves_append_only_ruling_records_without_changing_upstream_numbers() {
    let (p, mut history) = mapped_fixture();
    let entry = serde_json::json!({"key":"c_synthetic|sort:moved:ceremony","clip_id":"c_synthetic","action":"removed","version":2,"from":"prep","to":"ceremony","ts":"synthetic time"});
    history.follow_records.insert(SequenceHistory::key("p_fixture", "q_fixture").unwrap(), vec![entry.clone()]);
    let bytes = try_encode_with_history(&p, None, Some(&history), false).unwrap();
    let wire: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(wire["schema_version"], craft_fcproj_format::SCHEMA_VERSION);
    assert_eq!(wire["poema_extension"]["version"], 7);
    let loaded = decode(&bytes).unwrap();
    assert_eq!(loaded.project, p);
    assert_eq!(loaded.history, history);
    assert_eq!(loaded.history.follow_records["p_fixture|q_fixture"], vec![entry]);
    assert_eq!(try_encode_with_history(&loaded.project, None, Some(&loaded.history), false).unwrap(), bytes);
    assert!(craft_fcproj_format::decode::<Value>(&bytes).is_err());
    for version in [1, 2] {
        let mut mislabeled = wire.clone();
        mislabeled["poema_extension"]["version"] = serde_json::json!(version);
        // v1 also correctly refuses the independent source mapping first.
        assert!(decode(&serde_json::to_vec(&mislabeled).unwrap()).is_err());
    }
}
#[test]
fn extension_v3_validates_ruling_record_shape_and_capacity_before_installing_history() {
    let (p, h) = fixture();
    let mut wire: Value = serde_json::from_slice(&encode_with_history(&p, None, Some(&h), false)).unwrap();
    wire["poema_extension"]["history"]["follow_records"] = serde_json::json!({"p_fixture|q_fixture":[{"key":"c","action":"replace","version":2}]});
    assert!(decode(&serde_json::to_vec(&wire).unwrap()).is_err());
    wire["poema_extension"]["history"]["follow_records"] = serde_json::json!({"p_fixture|q_fixture":[{"key":"c","action":"flagged","version":2}]});
    let mut v2 = wire.clone();
    v2["poema_extension"]["version"] = serde_json::json!(2);
    assert!(decode(&serde_json::to_vec(&v2).unwrap()).unwrap_err().to_string().contains("version 3"));
    let restored = decode(&serde_json::to_vec(&wire).unwrap()).unwrap();
    assert_eq!(restored.project, p);
}

#[test]
fn v3_unrelated_ruling_words_do_not_enable_component_link_state() {
    let (p, mut history) = fixture();
    history.follow_records.insert(SequenceHistory::key("p_fixture","q_fixture").unwrap(),vec![serde_json::json!({"key":"c_words","action":"flagged","version":1,"words":["poema.componentLinks.v1"],"notes":{"poema.componentLinks.v1":"ordinary words, not sequence metadata"}})]);
    let bytes = try_encode_with_history(&p, None, Some(&history), false).unwrap();
    let mut wire: Value = serde_json::from_slice(&bytes).unwrap();
    wire["poema_extension"]["version"] = serde_json::json!(3);
    let loaded = decode(&serde_json::to_vec(&wire).unwrap()).unwrap();
    assert_eq!(loaded.project, p);
    assert_eq!(loaded.history, history);
}

#[test]
fn framing_intent_requires_its_own_version_in_live_and_archive_state() {
    let (mut framed, mut history) = fixture();
    let q = framed.items.values().find(|i| matches!(i.kind, ItemKind::Sequence(_))).unwrap().id;
    framed.item_mut(q).unwrap().metadata.insert(
        filmcraft_project::FRAME_LAYOUT_KEY.into(),
        serde_json::json!({"schema":1,"baseWidth":1920,"baseHeight":1080,"frameOverride":false}).to_string(),
    );
    framed.sequence_mut(q).unwrap().video_tracks[0].items[0]
        .identity
        .as_mut()
        .unwrap()
        .annotations
        .insert(filmcraft_project::REFRAME_KEY.into(), serde_json::json!({"scale":1.333,"x":-0.25,"y":0.5}).to_string());
    for versions in history.versions.values_mut() {
        for v in versions.values_mut() {
            Arc::make_mut(v).snapshot = Arc::new(framed.clone());
        }
    }
    for archive_only in [false, true] {
        let live = if archive_only { fixture().0 } else { framed.clone() };
        let bytes = try_encode_with_history(&live, None, Some(&history), false).unwrap();
        let mut wire: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(wire["schema_version"], craft_fcproj_format::SCHEMA_VERSION);
        assert_eq!(wire["poema_extension"]["version"], 7);
        let decoded = decode(&bytes).unwrap();
        assert_eq!(decoded.project, live);
        assert_eq!(decoded.history, history);
        assert!(craft_fcproj_format::decode::<Value>(&bytes).is_err());
        wire["poema_extension"]["version"] = serde_json::json!(4);
        let e = decode(&serde_json::to_vec(&wire).unwrap()).unwrap_err().to_string();
        assert!(e.contains("framing requires Poema extension version 5"), "{e}");
    }
}
#[test]
fn v4_opaque_framing_words_remain_ordinary_words_and_malformed_typed_intent_refuses() {
    let (mut p, history) = fixture();
    p.name = "poema.frameLayout.v1 is a title".into();
    let mut wire: Value = serde_json::from_slice(&try_encode_with_history(&p, None, Some(&history), false).unwrap()).unwrap();
    wire["poema_extension"]["version"] = serde_json::json!(4);
    let loaded = decode(&serde_json::to_vec(&wire).unwrap()).unwrap();
    assert_eq!(loaded.project, p);
    assert_eq!(loaded.history, history);
    let q = p.items.values().find(|i| matches!(i.kind, ItemKind::Sequence(_))).unwrap().id;
    p.item_mut(q).unwrap().metadata.insert(
        filmcraft_project::FRAME_LAYOUT_KEY.into(),
        serde_json::json!({"schema":1,"baseWidth":1920,"baseHeight":1080,"frameOverride":false}).to_string(),
    );
    p.sequence_mut(q).unwrap().video_tracks[0].items[0]
        .identity
        .as_mut()
        .unwrap()
        .annotations
        .insert(filmcraft_project::REFRAME_KEY.into(), serde_json::json!({"scale":9,"x":0,"y":0}).to_string());
    assert!(try_encode_with_history(&p, None, None, false).is_err());
}

// Original synthetic candidate-pick receipt by @1nspired. No client data.
#[test]
fn native_fit_pick_receipts_use_only_their_own_extension_and_refuse_old_numbering() {
    let (p, mut h) = mapped_fixture();
    let row = serde_json::json!({"schema":2,"id":"fr_synthetic_choice","via":"candidate-pick","kind":"pick","op":"fit_window","class":"taste","train":true,
        "source":{"timeline_id":"q_fixture"},"proposal":{"sequence":"q_fixture","candidates":[{"in":0,"out":1}]},
        "result":{"version":1,"chosen":0},"before":[{}],"after":[{}],"provenance":{"by":"human"}});
    h.fit_pick_records.insert("p_fixture|q_fixture".into(), vec![row]);
    let bytes = try_encode_with_history(&p, None, Some(&h), true).unwrap();
    let wire: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(wire["schema_version"], craft_fcproj_format::SCHEMA_VERSION);
    assert_eq!(wire["poema_extension"]["version"], 10);
    let loaded = decode(&bytes).unwrap();
    assert_eq!(loaded.project, p);
    assert_eq!(loaded.history, h);
    assert_eq!(try_encode_with_history(&loaded.project, None, Some(&loaded.history), true).unwrap(), bytes);
    let mut mislabeled = wire;
    mislabeled["poema_extension"]["version"] = serde_json::json!(9);
    let error = decode(&serde_json::to_vec(&mislabeled).unwrap()).unwrap_err().to_string();
    assert!(error.contains("fit-pick receipts require Poema extension version 10"), "{error}");
}

fn film_format_fixture() -> (Project, SequenceHistory) {
    let (mut project, mut history) = fixture();
    let ids: Vec<_> = project.sequences().map(|item| item.id).collect();
    for id in ids {
        project.item_mut(id).unwrap().metadata.insert("poema.editorial.v1".into(), r#"{"schema":1,"project_id":"p_fixture"}"#.into());
    }
    for version in history.versions.values_mut().flat_map(|versions| versions.values_mut()) {
        Arc::make_mut(version).snapshot = Arc::new(project.clone());
    }
    (project, history)
}
fn own_film_format(project: &Project) -> filmcraft_project::PoemaFilmFormat {
    let project_id = project
        .sequences()
        .find_map(|item| {
            item.metadata
                .get("poema.editorial.v1")
                .and_then(|text| serde_json::from_str::<Value>(text).ok())
                .and_then(|meta| meta["project_id"].as_str().map(str::to_owned))
        })
        .unwrap_or_else(|| "own_film".into());
    filmcraft_project::PoemaFilmFormat { project_id, settings: r#"{"fps":23.976,"width":1280,"height":720,"aspect":"16:9"}"#.into() }
}
#[test]
fn film_format_is_required_v16_snapshot_state_without_upstream_number_changes() {
    let (mut project, mut history) = film_format_fixture();
    project.poema_film_format = Some(own_film_format(&project));
    for version in history.versions.values_mut().flat_map(|versions| versions.values_mut()) {
        Arc::make_mut(version).snapshot = Arc::new(project.clone());
    }
    for archive_only in [false, true] {
        let live = if archive_only { film_format_fixture().0 } else { project.clone() };
        let bytes = try_encode_with_history(&live, None, Some(&history), false).unwrap();
        let wire: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(wire["schema_version"], craft_fcproj_format::SCHEMA_VERSION);
        assert_eq!(wire["poema_extension"]["version"], 16);
        assert!(wire["project"].get("poema_film_format").is_none());
        let refused = match craft_fcproj_format::decode::<Value>(&bytes) {
            Err(error) => error.to_string(),
            Ok(_) => panic!("unchanged upstream must refuse native film defaults"),
        };
        assert!(refused.contains("requires Poema extension support"), "{refused}");
        let restored = decode(&bytes).unwrap();
        assert_eq!(restored.project, live);
        assert_eq!(restored.history, history);
        assert_eq!(try_encode_with_history(&restored.project, None, Some(&restored.history), false).unwrap(), bytes);
        let mut mislabeled = wire;
        mislabeled["poema_extension"]["version"] = serde_json::json!(15);
        assert!(decode(&serde_json::to_vec(&mislabeled).unwrap()).unwrap_err().to_string().contains("version 16"));
    }
}
#[test]
fn film_format_cannot_hide_in_a_plain_envelope_or_an_unrelated_root_address() {
    let (mut project, history) = film_format_fixture();
    project.poema_film_format = Some(own_film_format(&project));
    let plain = craft_fcproj_format::encode(&project, Option::<&ProjectView>::None, generator(), false);
    assert!(decode(&plain).unwrap_err().to_string().contains("mandatory Poema extension"));
    let bytes = try_encode_with_history(&project, None, Some(&history), false).unwrap();
    let original: Value = serde_json::from_slice(&bytes).unwrap();
    for key in ["name", "settings", "next_id", "items"] {
        let mut wire = original.clone();
        let entry = wire["poema_extension"]["state"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|entry| entry["path"] == serde_json::json!(["poema_film_format"]))
            .unwrap();
        entry["path"] = serde_json::json!([key]);
        assert!(decode(&serde_json::to_vec(&wire).unwrap()).is_err(), "cannot replace root {key}");
    }
}
#[test]
fn film_format_rejects_foreign_invalid_and_non_format_state_before_persistence() {
    let (mut project, history) = film_format_fixture();
    let base = own_film_format(&project);
    for settings in [
        "null",
        "{}",
        r#"{"fps":24,"width":0,"height":720}"#,
        r#"{"fps":24,"width":1280.5,"height":720}"#,
        r#"{"fps":26,"width":1280,"height":720}"#,
        r#"{"fps":24,"width":1280,"height":720,"provider":"not-a-provider"}"#,
        r#"{"fps":24,"width":1280,"height":720,"aspect":false}"#,
    ] {
        project.poema_film_format = Some(filmcraft_project::PoemaFilmFormat { settings: settings.into(), ..base.clone() });
        assert!(try_encode_with_history(&project, None, Some(&history), false).is_err(), "{settings}");
    }
    project.poema_film_format = Some(filmcraft_project::PoemaFilmFormat { project_id: "another_own_film".into(), ..base });
    assert!(try_encode_with_history(&project, None, Some(&history), false).is_err());
}
#[test]
fn ordinary_and_old_extension_projects_do_not_acquire_film_format_defaults() {
    let plain = Project::new("Own unchanged defaults");
    let bytes = try_encode_with_history(&plain, None, None, false).unwrap();
    let wire: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(wire["format"], FORMAT_ID);
    assert!(wire["project"].get("poema_film_format").is_none());
    assert_eq!(decode(&bytes).unwrap().project.poema_film_format, None);
    let (project, history) = film_format_fixture();
    let bytes = try_encode_with_history(&project, None, Some(&history), false).unwrap();
    let wire: Value = serde_json::from_slice(&bytes).unwrap();
    assert_ne!(wire["poema_extension"]["version"], 16);
    let loaded = decode(&bytes).unwrap();
    assert_eq!(loaded.project, project);
    assert_eq!(loaded.history, history);
}

#[test]
fn trip_state_is_required_in_current_and_archive_only_files_and_never_accepted_by_older_readers() {
    let (mut p, mut history) = fixture();
    let id = p.sequences().next().unwrap().id;
    let meta: Value = serde_json::from_str(&p.item(id).unwrap().metadata["poema.editorial.v1"]).unwrap();
    let mut meta = meta;
    meta["project_id"] = serde_json::json!("p_fixture");
    meta["sequence_id"] = serde_json::json!("q_fixture");
    p.item_mut(id).unwrap().metadata.insert("poema.editorial.v1".into(), meta.to_string());
    let state = serde_json::json!({"schema":1,"project_id":meta["project_id"],"sequence_id":meta["sequence_id"],"walk":{"stops":[{"label":"Own section","status":"passed"}],"cursor":1,"done":true,"flagged":0,"tally":{"uses":{},"names":{},"spans":[],"story_tod":null}}});
    p.item_mut(id).unwrap().metadata.insert("poema.walk.v1".into(), state.to_string());
    for versions in history.versions.values_mut() {
        for v in versions.values_mut() {
            Arc::make_mut(v).snapshot = Arc::new(p.clone());
        }
    }
    for live in [p.clone(), fixture().0] {
        let bytes = try_encode_with_history(&live, None, Some(&history), false).unwrap();
        let loaded = decode(&bytes).unwrap();
        assert_eq!(loaded.project, live);
        assert_eq!(loaded.history, history);
        assert!(craft_fcproj_format::decode::<Value>(&bytes).is_err());
        let mut wire: Value = serde_json::from_slice(&bytes).unwrap();
        wire["poema_extension"]["version"] = serde_json::json!(12);
        assert!(decode(&serde_json::to_vec(&wire).unwrap()).unwrap_err().to_string().contains("version 13"));
    }
    p.item_mut(id).unwrap().metadata.insert("poema.walk.v1".into(), "{}".into());
    assert!(try_encode_with_history(&p, None, None, false).is_err());
}

// Original synthetic codec-only metadata. Engine/host proofs independently
// establish the actual physical binding; this guards loss through archives.
#[test]
fn current_and_archive_only_camera_program_state_requires_v14_and_keeps_core_schema() {
    use filmcraft_media::{Generator, MediaSource, generators::GeneratorSource};
    use filmcraft_project::{MediaClip, MediaRef};
    let (mut p, mut history) = fixture();
    let id = p.sequences().next().unwrap().id;
    let rate = FrameRate::FPS_24;
    let generated = GeneratorSource::new(Generator::BarsAndTone, 96, 64, rate, rate.tick_of(96));
    let media = MediaClip {
        media: MediaRef::Generator(generated.generator.clone()),
        info: generated.info().clone(),
        interpret: Default::default(),
        mark_in: None,
        mark_out: None,
        markers: vec![],
        offline: false,
        proxy: None,
        identity: None,
    };
    let item = p.add_item("Own generated codec sound", Label::Iris, ItemKind::Media(Box::new(media)), None);
    let sound = p.make_track_item(item, TrackKind::Audio, Tick::ZERO, TimeRange::new(Tick::ZERO, rate.tick_of(48)), rate).unwrap();
    p.sequence_mut(id).unwrap().audio_tracks[0].items.push(sound);
    let q = p.sequence(id).unwrap();
    let state = serde_json::json!({"schema":1,"cameraTrack":q.audio_tracks[0].id.0,"components":[{"picture":q.video_tracks[0].items[0].id.0,"sound":q.audio_tracks[0].items[0].id.0,"virtualComponent":false,"hostMuted":true,"linkOffset":"0","rootSyncOffset":"254016","clipSyncOffset":null,"conformResidual":"0"}],"rootSyncMapPresent":true,"receiptsPresent":false,"receipts":[]}).to_string();
    p.item_mut(id).unwrap().metadata.insert("poema.cameraProgram.v1".into(), state.clone());
    for versions in history.versions.values_mut() {
        for version in versions.values_mut() {
            Arc::make_mut(version).snapshot = Arc::new(p.clone());
        }
    }
    for archive_only in [false, true] {
        let live = if archive_only { fixture().0 } else { p.clone() };
        let bytes = try_encode_with_history(&live, None, Some(&history), false).unwrap();
        let loaded = decode(&bytes).unwrap();
        assert_eq!(loaded.project, live);
        assert_eq!(loaded.history, history);
        assert!(craft_fcproj_format::decode::<Value>(&bytes).is_err());
        let mut wire: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(wire["schema_version"], SCHEMA_VERSION);
        assert_eq!(wire["poema_extension"]["version"], 14);
        wire["poema_extension"]["version"] = serde_json::json!(13);
        assert!(decode(&serde_json::to_vec(&wire).unwrap()).unwrap_err().to_string().contains("version 14"));
        wire["format"] = serde_json::json!(FORMAT_ID);
        wire.as_object_mut().unwrap().remove("poema_extension");
        wire["project"]["items"][id.0.to_string()]["metadata"]["poema.cameraProgram.v1"] = serde_json::json!(state);
        assert!(decode(&serde_json::to_vec(&wire).unwrap()).is_err());
    }
}

#[test]
fn unresolved_link_marks_require_v15_in_current_and_archived_state() {
    let (mut p, mut history) = fixture();
    let id = p.sequences().next().unwrap().id;
    p.item_mut(id).unwrap().metadata.insert(filmcraft_project::LINK_TIMING_AMBIGUITY_KEY.into(), serde_json::json!({"schema":1,"groups":["99"]}).to_string());
    for versions in history.versions.values_mut() {
        for version in versions.values_mut() {
            Arc::make_mut(version).snapshot = Arc::new(p.clone());
        }
    }
    for live in [p.clone(), fixture().0] {
        let bytes = try_encode_with_history(&live, None, Some(&history), false).unwrap();
        let loaded = decode(&bytes).unwrap();
        assert_eq!(loaded.project, live);
        assert_eq!(loaded.history, history);
        let mut wire: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(wire["poema_extension"]["version"], 15);
        wire["poema_extension"]["version"] = serde_json::json!(14);
        assert!(decode(&serde_json::to_vec(&wire).unwrap()).unwrap_err().to_string().contains("unresolved linked timing"));
        assert!(craft_fcproj_format::decode::<Value>(&bytes).is_err());
    }
}

#[test]
fn film_defaults_roundtrip_with_audio_auditions_and_unresolved_timing() {
    let (mut project, mut history) = film_format_fixture();
    project.poema_film_format = Some(own_film_format(&project));
    project.poema_audio_sync.insert("p_fixture".into(), audio_audition());
    let id = project.sequences().next().unwrap().id;
    project
        .item_mut(id)
        .unwrap()
        .metadata
        .insert(filmcraft_project::LINK_TIMING_AMBIGUITY_KEY.into(), serde_json::json!({"schema":1,"groups":["99"]}).to_string());
    for version in history.versions.values_mut().flat_map(|versions| versions.values_mut()) {
        Arc::make_mut(version).snapshot = Arc::new(project.clone());
    }
    for live in [project.clone(), film_format_fixture().0] {
        let bytes = try_encode_with_history(&live, None, Some(&history), false).unwrap();
        let restored = decode(&bytes).unwrap();
        assert_eq!(restored.project, live);
        assert_eq!(restored.history, history);
        let mut wire: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(wire["poema_extension"]["version"], 16);
        for version in [11, 12, 13, 14, 15, 17] {
            wire["poema_extension"]["version"] = serde_json::json!(version);
            assert!(decode(&serde_json::to_vec(&wire).unwrap()).is_err(), "mislabeled version {version}");
        }
    }
}
