//! Explicit frame-duration/source-range intent, through the ordinary native
//! clone/check/history door. This never ripples another lane or changes links.
use crate::{Result, Session, commands::bad};
use filmcraft_project::{ClipId, TrackKind};
use filmcraft_time::Tick;
use serde::Deserialize;
use serde_json::{Value, json};

const CMD: &str = "poema.retimePicture";
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Intent {
    clip: u64,
    speed_milli: u16,
    duration_frames: u64,
    source_in: String,
    source_out: String,
}
pub(crate) fn set(s: &mut Session, p: &Value) -> Result<Value> {
    let intent: Intent = serde_json::from_value(p.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    if !(100..=4000).contains(&intent.speed_milli) || intent.duration_frames == 0 || intent.duration_frames > i64::MAX as u64 {
        return Err(bad(CMD, "need positive bounded frames and speedMilli in 100..4000"));
    }
    let tick = |value: &str| -> Result<Tick> {
        if value.len() > 32 {
            return Err(bad(CMD, "source tick string too long"));
        }
        let n = value.parse::<i64>().map_err(|_| bad(CMD, "source bounds must be decimal tick strings"))?;
        if !(0..=Tick::MAX.0).contains(&n) {
            return Err(bad(CMD, "source bound outside native range"));
        }
        Ok(Tick(n))
    };
    let source_in = tick(&intent.source_in)?;
    let source_out = tick(&intent.source_out)?;
    if source_out <= source_in {
        return Err(bad(CMD, "source interval must be positive"));
    }
    let id = ClipId(intent.clip);
    s.edit_sequence("Retime picture to frame duration", |q, ctx, _| {
        let (track_id, clip) = q.find_item(id).ok_or_else(|| bad(CMD, "unknown clip"))?;
        let track = q.track(track_id).ok_or_else(|| bad(CMD, "unknown track"))?;
        if track.locked || track.kind != TrackKind::Video || clip.link.is_some() || clip.group.is_some() || clip.reverse {
            return Err(bad(CMD, "need unlocked unlinked forward picture"));
        }
        let rate = q.settings.frame_rate;
        let duration = rate.tick_of(intent.duration_frames as i64);
        let end = clip.start.0.checked_add(duration.0).filter(|n| *n <= Tick::MAX.0).ok_or_else(|| bad(CMD, "record interval outside native range"))?;
        if duration <= Tick::ZERO
            || rate.frame_at(duration) != intent.duration_frames as i64
            || rate.tick_of(rate.frame_at(duration)) != duration
            || rate.snap_nearest(clip.start) != clip.start
            || rate.snap_nearest(Tick(end)) != Tick(end)
        {
            return Err(bad(CMD, "record edges must be exact native frames"));
        }
        // Integer milli-speed, never f64 seconds for edit arithmetic. Source
        // endpoints supplied by the policy must describe this very interval.
        let nominal = (i128::from(duration.0) * i128::from(intent.speed_milli) + 500) / 1000;
        if (i128::from(source_out.0) - i128::from(source_in.0) - nominal).abs() > 1 {
            return Err(bad(CMD, "source span does not match frame duration and speed"));
        }
        let media_end = (ctx.media_duration)(clip.item).ok_or_else(|| bad(CMD, "source duration unavailable"))?;
        if source_in < (ctx.media_start)(clip.item) || source_out > media_end {
            return Err(bad(CMD, "source interval exceeds available media"));
        }
        let (_, clip) = q.find_item_mut(id).ok_or_else(|| bad(CMD, "unknown clip"))?;
        clip.speed = f64::from(intent.speed_milli) / 1000.0;
        clip.duration = duration;
        clip.source_in = source_in;
        clip.set_source_out(source_out);
        q.check().map_err(crate::EngineError::Other)?;
        Ok(())
    })?;
    Ok(
        json!({"clip":intent.clip,"durationFrames":intent.duration_frames,"speedMilli":intent.speed_milli,"sourceIn":intent.source_in,"sourceOut":intent.source_out}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    fn demo() -> Session {
        let mut s = Session::default();
        let (mut p, q) = crate::demo::demo_project(&s.media);
        for track in p.sequence_mut(q).unwrap().all_tracks_mut() {
            track.transitions.clear();
            for clip in &mut track.items {
                clip.link = None;
                clip.group = None;
            }
        }
        s.project = Arc::new(p);
        s.state.active_sequence = Some(q);
        s
    }
    fn intent(s: &Session, speed: u16) -> Value {
        let q = s.active_sequence().unwrap();
        let c = &q.video_tracks[0].items[0];
        let duration = q.settings.frame_rate.tick_of(6);
        let source_out = c.source_in.0 + ((i128::from(duration.0) * i128::from(speed) + 500) / 1000) as i64;
        json!({"clip":c.id.0,"speedMilli":speed,"durationFrames":6,"sourceIn":c.source_in.0.to_string(),"sourceOut":source_out.to_string()})
    }
    #[test]
    fn exact_frame_retime_preserves_every_other_project_field_and_undo() {
        for speed in [100, 400, 500, 1000, 1333, 4000] {
            let mut s = demo();
            let p = intent(&s, speed);
            let before = s.project.clone();
            let id = s.state.active_sequence.unwrap();
            let mut expected = (*before).clone();
            let q = expected.sequence_mut(id).unwrap();
            let duration = q.settings.frame_rate.tick_of(6);
            let c = &mut q.video_tracks[0].items[0];
            c.speed = f64::from(speed) / 1000.0;
            c.duration = duration;
            c.set_source_out(Tick(p["sourceOut"].as_str().unwrap().parse().unwrap()));
            s.execute(CMD, p).unwrap();
            assert_eq!(*s.project, expected);
            s.execute("edit.undo", json!({})).unwrap();
            assert!(Arc::ptr_eq(&s.project, &before));
            s.execute("edit.redo", json!({})).unwrap();
            assert_eq!(*s.project, expected);
        }
    }
    #[test]
    fn hostile_and_colliding_retime_intents_leave_the_native_owner_unchanged() {
        let mut s = demo();
        let p = intent(&s, 500);
        let before = s.project.clone();
        for (key, value) in [
            ("speedMilli", json!(99)),
            ("speedMilli", json!(4001)),
            ("speedMilli", json!(0.5)),
            ("durationFrames", json!(0)),
            ("durationFrames", json!(u64::MAX)),
            ("sourceIn", json!("-1")),
            ("sourceOut", json!("9223372036854775807")),
            ("sourceOut", json!("0")),
            ("sourceOut", json!(123)),
            ("clip", json!(u64::MAX)),
            ("extra", json!(true)),
        ] {
            let mut invalid = p.clone();
            invalid[key] = value;
            assert!(s.execute(CMD, invalid).is_err(), "{key}");
            assert!(Arc::ptr_eq(&s.project, &before));
        }
        let mut mismatch = p.clone();
        mismatch["sourceOut"] = json!("254016000000");
        assert!(s.execute(CMD, mismatch).is_err());
        assert!(Arc::ptr_eq(&s.project, &before));
        let q = s.active_sequence().unwrap();
        let mut overlap = intent(&s, 1000);
        let frames = q.settings.frame_rate.frame_at(q.duration()) + 240;
        overlap["durationFrames"] = json!(frames);
        overlap["sourceOut"] = json!((q.video_tracks[0].items[0].source_in + q.settings.frame_rate.tick_of(frames)).0.to_string());
        assert!(s.execute(CMD, overlap).is_err());
        assert!(Arc::ptr_eq(&s.project, &before));
    }
    #[test]
    fn guarded_retime_is_one_private_commit_and_a_bad_suffix_never_publishes() {
        let mut s = demo();
        let p = intent(&s, 400);
        let before = s.project.clone();
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        let read = s.execute("agent.snapshot", json!({})).unwrap();
        assert_eq!(basis["token"], read["token"]);
        let operations = json!([{"command":CMD,"params":p}]);
        let preview = s.execute("agent.preview", json!({"token":basis["token"],"operations":operations})).unwrap();
        assert!(Arc::ptr_eq(&s.project, &before));
        let committed = s.execute("agent.commitPreview", json!({"token":basis["token"],"preview":preview["preview"]})).unwrap();
        assert_eq!(committed["changed"], true);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(*s.project, *before);
        let basis = s.execute("agent.snapshot", json!({})).unwrap();
        let invalid = json!([{"command":CMD,"params":p},{"command":CMD,"params":{"clip":0,"speedMilli":0}}]);
        assert!(s.execute("agent.preview", json!({"token":basis["token"],"operations":invalid})).is_err());
        assert_eq!(*s.project, *before);
    }
    #[test]
    fn locks_and_native_links_are_not_bypassed_by_explicit_retime() {
        for kind in ["lock", "link", "group", "reverse"] {
            let mut s = demo();
            let p = intent(&s, 500);
            let id = s.state.active_sequence.unwrap();
            let q = Arc::make_mut(&mut s.project).sequence_mut(id).unwrap();
            let track = &mut q.video_tracks[0];
            match kind {
                "lock" => track.locked = true,
                "link" => track.items[0].link = Some(8),
                "group" => track.items[0].group = Some(8),
                _ => track.items[0].reverse = true,
            }
            let before = s.project.clone();
            assert!(s.execute(CMD, p).is_err());
            assert!(Arc::ptr_eq(&s.project, &before));
        }
    }
}
