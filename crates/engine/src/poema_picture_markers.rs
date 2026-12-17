//! Original @1nspired. Carry Comment markers from the old picture, never
//! from an already rippled marker clock. Chapters keep their own evidence.
use filmcraft_project::{MarkerKind, ProgramExtentPolicy, Project, TrackItem};
use filmcraft_time::Tick;
use std::collections::BTreeMap;

pub(super) fn reconcile(project: &mut Project, before: &Project, lift: bool) {
    if lift {
        return;
    }
    for item in before.sequences() {
        let (Some(old), Some(new)) = (before.sequence(item.id), project.sequence(item.id)) else { continue };
        if old.program_extent != Some(ProgramExtentPolicy::Poema) || !old.markers.iter().any(|m| m.kind == MarkerKind::Comment) {
            continue;
        }
        let (Some(a), Some(b)) = (old.video_tracks.first(), new.video_tracks.first()) else { continue };
        if a.items == b.items {
            continue;
        }
        let mut kept = BTreeMap::new();
        for c in &b.items {
            kept.insert(c.id, c);
        }
        let mut markers: Vec<_> = new.markers.iter().filter(|m| m.kind != MarkerKind::Comment).cloned().collect();
        for m in old.markers.iter().filter(|m| m.kind == MarkerKind::Comment) {
            let mut copy = m.clone();
            if let Some(i) = a.items.iter().position(|c| c.start <= m.start && m.start < c.end()) {
                let host = &a.items[i];
                let surviving = kept.get(&host.id).copied();
                let into = m.start - host.start;
                let frame = host.source_time_at(m.start);
                let plays = |c: &TrackItem| c.item == host.item && c.source_in <= frame && frame < c.source_out();
                // A blade can give the same source frame a new clip id. Only
                // consider descendants, never a different use of that asset.
                let piece = surviving.filter(|c| plays(c)).or_else(|| {
                    b.items
                        .iter()
                        .find(|c| plays(c) && host.identity.as_ref().is_some_and(|id| c.identity.as_ref().and_then(|x| x.parent.as_ref()) == Some(&id.id)))
                });
                let next_piece = b.items.iter().find(|c| {
                    c.item == host.item
                        && c.source_in > frame
                        && host.identity.as_ref().is_some_and(|id| c.identity.as_ref().and_then(|x| x.parent.as_ref()) == Some(&id.id))
                });
                copy.start = if let Some(c) = surviving
                    && into.0 < old.settings.frame_rate.frame_duration().0 / 2
                {
                    c.start + into
                } else if let Some(c) = piece {
                    let offset = if c.reverse { c.source_out().0 - 1 - frame.0 } else { frame.0 - c.source_in.0 };
                    c.start + Tick((offset as f64 / c.speed.abs()).round() as i64)
                } else if let Some(c) = surviving
                    && frame < c.source_in
                {
                    c.start
                } else if let Some(c) = next_piece {
                    c.start
                } else if let Some(next) = a.items[i + 1..].iter().find_map(|c| kept.get(&c.id)) {
                    next.start
                } else {
                    continue;
                };
            }
            markers.push(copy);
        }
        markers.sort_by_key(|m| m.start);
        if let Some(sequence) = project.sequence_mut(item.id) {
            sequence.markers = markers;
        }
    }
}
