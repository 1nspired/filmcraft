//! @1nspired. Read the registered displacement, never the baseline between
//! separate recorders. A positive value puts sound later than picture.
use super::{ClipId, HashMap, ItemId};
use filmcraft_project::{ComponentLinks, Project, link_address, link_tick};
use std::collections::HashSet;

fn label(n: i64) -> String {
    format!("{}{}f", if n < 0 { "−" } else { "+" }, n.unsigned_abs())
}
fn labels(links: &ComponentLinks, pictures: &HashSet<ClipId>, frame: i64) -> HashMap<ClipId, String> {
    let mut out = HashMap::new();
    for group in &links.groups {
        let mut picture = None;
        let mut offset = None;
        let mut mixed = false;
        for member in &group.members {
            let Ok(id) = link_address(member).map(ClipId) else { continue };
            if pictures.contains(&id) {
                picture = Some(id);
                continue;
            }
            let Ok(t) = link_tick(&group.sync_offsets[member]) else { continue };
            // Math.round on the audio side, including negative half ties.
            let n = ((i128::from(t.0) * 2 + i128::from(frame)).div_euclid(i128::from(frame) * 2)) as i64;
            if n == 0 {
                continue;
            }
            out.insert(id, label(n));
            mixed |= offset.replace(n).is_some_and(|prior| prior != n);
        }
        if let (Some(id), Some(n)) = (picture, offset) {
            out.insert(id, if mixed { "±sync".to_string() } else { label(-n) });
        }
    }
    out
}

pub(super) fn read(project: &Project, id: ItemId) -> HashMap<ClipId, String> {
    let Ok(Some(links)) = ComponentLinks::read(project, id) else { return HashMap::new() };
    let Some(seq) = project.sequence(id) else { return HashMap::new() };
    let pictures = seq.video_tracks.iter().flat_map(|t| t.items.iter().map(|c| c.id)).collect();
    labels(&links, &pictures, seq.settings.frame_rate.frame_duration().0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_project::ComponentLink;
    fn pair(a: i64, b: i64) -> HashMap<ClipId, String> {
        let links = ComponentLinks {
            schema: 1,
            groups: vec![ComponentLink {
                native: "9".into(),
                id: "pair".into(),
                members: vec!["1".into(), "2".into(), "3".into()],
                offsets: [("2".into(), "900".into()), ("3".into(), "800".into())].into(),
                sync_offsets: [("2".into(), a.to_string()), ("3".into(), b.to_string())].into(),
                provenance: serde_json::Value::Null,
            }],
        };
        labels(&links, &[ClipId(1)].into(), 100)
    }
    #[test]
    fn baseline_and_subframe_displacements_are_silent() {
        assert!(pair(0, 0).is_empty());
        assert!(pair(-50, 49).is_empty());
    }
    #[test]
    fn signs_are_complementary() {
        let m = pair(300, 0);
        assert_eq!(m[&ClipId(1)], "−3f");
        assert_eq!(m[&ClipId(2)], "+3f");
        assert!(!m.contains_key(&ClipId(3)));
        let m = pair(-250, -200);
        assert_eq!(m[&ClipId(1)], "+2f");
        assert_eq!(m[&ClipId(2)], "−2f");
    }
    #[test]
    fn several_sounds_keep_their_own_counts() {
        let m = pair(50, -100);
        assert_eq!(m[&ClipId(1)], "±sync");
        assert_eq!(m[&ClipId(2)], "+1f");
        assert_eq!(m[&ClipId(3)], "−1f");
    }
}
