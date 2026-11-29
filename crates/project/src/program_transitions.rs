//! Programme envelopes belong to the completed native composite/mix, rather
//! than to one picture layer. Endpoints follow native clip geometry; no saved
//! host timestamps supply playback state. Ordinary sequences have none.
use crate::{ClipId, Project, Sequence, TrackItem};
use filmcraft_time::{TICKS_PER_SECOND, Tick};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProgramTransition {
    Dip { id: String, outgoing: ClipId, incoming: ClipId, duration_ms: u32 },
    Fade { id: String, clip: ClipId, duration_ms: u32 },
}
impl ProgramTransition {
    pub fn id(&self) -> &str {
        match self {
            Self::Dip { id, .. } | Self::Fade { id, .. } => id,
        }
    }
    pub fn touches(&self, clip: ClipId) -> bool {
        match self {
            Self::Dip { outgoing, incoming, .. } => *outgoing == clip || *incoming == clip,
            Self::Fade { clip: c, .. } => *c == clip,
        }
    }
    fn picture(q: &Sequence, id: ClipId) -> Option<(usize, &TrackItem)> {
        q.video_tracks.first()?.items.iter().enumerate().find(|(_, c)| c.id == id)
    }
    pub fn duration(&self) -> Tick {
        let ms = match self {
            Self::Dip { duration_ms, .. } | Self::Fade { duration_ms, .. } => *duration_ms,
        };
        Tick::from_units(i64::from(ms), 1000)
    }
    /// (start, black seam/end, restore/end). A terminal envelope holds black
    /// and silence until the next native spine clip, not until an audio tail.
    pub fn window(&self, q: &Sequence) -> Option<(Tick, Tick, Tick)> {
        match self {
            Self::Dip { outgoing, .. } => {
                let (_, a) = Self::picture(q, *outgoing)?;
                let half = Tick(self.duration().0 / 2);
                Some((Tick::ZERO.max(a.end() - half), a.end(), a.end() + half))
            }
            Self::Fade { clip, .. } => {
                let (i, a) = Self::picture(q, *clip)?;
                let restore = q.video_tracks.first()?.items.get(i + 1).map_or_else(|| q.duration(), |c| c.start).max(a.end());
                Some((a.end() - self.duration(), a.end(), restore))
            }
        }
    }
    pub fn gain(&self, q: &Sequence, t: Tick) -> f64 {
        self.window(q).map_or(1.0, |window| self.gain_in_window(window, t))
    }
    /// Evaluate a resolved immutable block window without looking up clips at
    /// audio sample rate. The next block resolves against its current sequence.
    pub fn gain_in_window(&self, (start, end, restore): (Tick, Tick, Tick), t: Tick) -> f64 {
        if matches!(self, Self::Fade { .. }) && t == end {
            return 0.0;
        }
        if t < start || t >= restore {
            return 1.0;
        }
        if t < end {
            return ((end - t).0 as f64 / (end - start).0.max(1) as f64).clamp(0.0, 1.0);
        }
        match self {
            Self::Dip { .. } => ((t - end).0 as f64 / (restore - end).0.max(1) as f64).clamp(0.0, 1.0),
            Self::Fade { .. } => 0.0,
        }
    }
    pub fn picture_gain(q: &Sequence, t: Tick) -> f64 {
        q.program_transitions.iter().map(|f| f.gain(q, t)).product()
    }
    pub fn audio_gain(q: &Sequence, t: Tick) -> f64 {
        q.program_transitions.iter().filter(|f| matches!(f, Self::Fade { .. })).map(|f| f.gain(q, t)).product()
    }
    pub fn check_sequence(q: &Sequence) -> Result<(), String> {
        if q.program_transitions.len() > 128 {
            return Err("native programme transition bound".into());
        }
        if !q.program_transitions.is_empty() {
            q.check_bounds()?;
        }
        let mut ids = BTreeSet::new();
        let mut outgoing = BTreeSet::new();
        let mut incoming = BTreeSet::new();
        let mut fades = BTreeSet::new();
        // Poema's public duration is stored at millisecond precision. Its
        // pre-rounding source-fit check may round out by at most half a ms.
        let epsilon = Tick(TICKS_PER_SECOND / 2000 + 1);
        for f in &q.program_transitions {
            if f.id().is_empty()
                || f.id().len() > 64
                || !f.id().bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                || !ids.insert(f.id())
                || f.duration() <= Tick::ZERO
                || f.duration() > Tick(10 * TICKS_PER_SECOND)
            {
                return Err("invalid native programme transition identity/duration".into());
            }
            match f {
                Self::Dip { outgoing: a, incoming: b, .. } => {
                    let (ai, ac) = Self::picture(q, *a).ok_or("native dip outgoing picture is missing")?;
                    let (bi, bc) = Self::picture(q, *b).ok_or("native dip incoming picture is missing")?;
                    let half = Tick(f.duration().0 / 2);
                    if !outgoing.insert(a)
                        || !incoming.insert(b)
                        || ai + 1 != bi
                        || (ac.end() - bc.start).0.unsigned_abs() > (3 * TICKS_PER_SECOND / 1000) as u64
                        || half > ac.duration + epsilon
                        || half > bc.duration + epsilon
                    {
                        return Err("native dip needs neighboring pictures and available programme span".into());
                    }
                }
                Self::Fade { clip, .. } => {
                    let (i, c) = Self::picture(q, *clip).ok_or("native terminal fade picture is missing")?;
                    if !fades.insert(clip)
                        || f.duration() > c.duration + epsilon
                        || q.video_tracks[0].items.get(i + 1).is_some_and(|next| next.start - c.end() <= Tick(3 * TICKS_PER_SECOND / 1000))
                    {
                        return Err("native terminal fade needs a programme end or recording gap".into());
                    }
                }
            }
        }
        Ok(())
    }
    pub fn validate_project(p: &Project) -> Result<(), String> {
        for item in p.sequences() {
            if let Some(q) = item.as_sequence() {
                Self::check_sequence(q)?;
            }
        }
        Ok(())
    }
}
