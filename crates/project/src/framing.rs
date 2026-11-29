//! Native Poema framing intent; visible transforms remain ordinary Motion
//! intrinsics. The intent also retains a pan on an axis without overflow,
//! which becomes visible when a later sequence-format edit changes its aspect.
use crate::{ItemId, Project, Sequence, TrackItem, TrackKind};
use serde::{Deserialize, Serialize};

pub const FRAME_LAYOUT_KEY: &str = "poema.frameLayout.v1";
pub const REFRAME_KEY: &str = "poema.reframe.v1";
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FrameLayout {
    pub schema: u32,
    pub base_width: u32,
    pub base_height: u32,
    pub frame_override: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reframe {
    pub scale: f64,
    pub x: f64,
    pub y: f64,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PicturePose {
    pub anchor: (f64, f64),
    pub position: (f64, f64),
    pub scale: f64,
}
fn even_size(w: u32, h: u32) -> bool {
    (2..=7680).contains(&w) && (2..=7680).contains(&h) && w.is_multiple_of(2) && h.is_multiple_of(2)
}
impl FrameLayout {
    pub fn check(self) -> Result<(), String> {
        if self.schema != 1 || !even_size(self.base_width, self.base_height) {
            return Err("unknown or invalid native frame layout".into());
        }
        Ok(())
    }
    pub fn read(p: &Project, id: ItemId) -> Result<Option<Self>, String> {
        let Some(raw) = p.item(id).and_then(|i| i.metadata.get(FRAME_LAYOUT_KEY)) else { return Ok(None) };
        if raw.len() > 512 {
            return Err("native frame layout exceeds its bound".into());
        }
        let value: Self = serde_json::from_str(raw).map_err(|e| format!("invalid native frame layout: {e}"))?;
        value.check()?;
        Ok(Some(value))
    }
    /// Structural validation preserves arbitrary ordinary native Motion edits.
    /// The Poema reader checks whether the physical pose still represents its
    /// narrower framing vocabulary; it never substitutes the intent for pixels.
    pub fn validate_project(p: &Project) -> Result<(), String> {
        for &id in p.items.keys() {
            let state = Self::read(p, id)?;
            let Some(q) = p.sequence(id) else {
                if state.is_some() {
                    return Err("frame layout requires a sequence".into());
                }
                continue;
            };
            for track in q.all_tracks() {
                for clip in &track.items {
                    if Reframe::read(clip)?.is_some() && (state.is_none() || track.kind != TrackKind::Video) {
                        return Err("picture reframe requires a native frame layout and video clip".into());
                    }
                }
            }
        }
        Ok(())
    }
    pub fn pose(self, p: &Project, q: &Sequence, c: &TrackItem, reframe: Option<Reframe>) -> Result<PicturePose, String> {
        self.check()?;
        if let Some(r) = reframe {
            r.check()?;
        }
        if !even_size(q.settings.width, q.settings.height) || crate::sane_par(q.settings.par) != (1, 1) {
            return Err("picture framing needs the proved square-pixel native canvas".into());
        }
        let media = p.item(c.item).and_then(|i| i.as_media()).ok_or("picture framing requires a native media source")?;
        if media.offline || media.interpret.frame_rate.is_some() || p.source_par(c.item).is_some_and(|par| crate::sane_par(par) != (1, 1)) {
            return Err("picture framing needs available uninterpreted square-pixel media".into());
        }
        let source = media.info.video.as_ref().ok_or("picture source dimensions unavailable")?;
        let (sw, sh) = (f64::from(source.width), f64::from(source.height));
        if !(sw >= 1.0 && sh >= 1.0 && sw <= 32768.0 && sh <= 32768.0) {
            return Err("picture source dimensions outside framing bounds".into());
        }
        let (w, h) = (f64::from(q.settings.width), f64::from(q.settings.height));
        let r = reframe.unwrap_or(Reframe { scale: 1.0, x: 0.0, y: 0.0 });
        let zoom = if r.scale > 1.001 { r.scale } else { 1.0 };
        let base = if self.frame_override { (w / sw).max(h / sh) } else { (w / sw).min(h / sh) };
        let (dx, dy) = if self.frame_override {
            ((sw * base - w) * zoom * r.x / 2.0, (sh * base - h) * zoom * r.y / 2.0)
        } else {
            (w * (zoom - 1.0) * r.x / 2.0, h * (zoom - 1.0) * r.y / 2.0)
        };
        Ok(PicturePose { anchor: (sw / 2.0, sh / 2.0), position: (w / 2.0 - dx, h / 2.0 - dy), scale: base * zoom * 100.0 })
    }
}
impl Reframe {
    pub fn check(self) -> Result<(), String> {
        let canonical = |v: f64| v.is_finite() && format!("{v:.3}").parse::<f64>().ok() == Some(v);
        if !canonical(self.scale)
            || !(1.0..=3.0).contains(&self.scale)
            || !canonical(self.x)
            || !canonical(self.y)
            || !(-1.0..=1.0).contains(&self.x)
            || !(-1.0..=1.0).contains(&self.y)
        {
            return Err("reframe needs bounded canonical scale/x/y intent".into());
        }
        Ok(())
    }
    pub fn read(c: &TrackItem) -> Result<Option<Self>, String> {
        let Some(raw) = c.identity.as_ref().and_then(|i| i.annotations.get(REFRAME_KEY)) else { return Ok(None) };
        if raw.len() > 512 {
            return Err("native picture reframe exceeds its bound".into());
        }
        let value: Self = serde_json::from_str(raw).map_err(|e| format!("invalid native picture reframe: {e}"))?;
        value.check()?;
        Ok(Some(value))
    }
}
