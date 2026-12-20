//! Poema's film-wide defaults are snapshot data. Upstream project preferences
//! stay upstream; persistence moves this optional state into the required
//! Poema extension, with its own version and refusal boundary.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoemaFilmFormat {
    pub project_id: String,
    /// Preserve Poema's exact JSON numbers and absent/null aspect presentation.
    /// Only fps, width, height and aspect belong here; never provider settings.
    pub settings: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedFilmFormat {
    pub fps: f64,
    pub width: u32,
    pub height: u32,
}

impl PoemaFilmFormat {
    pub fn validate_project(project: &crate::Project) -> Result<(), String> {
        let Some(format) = &project.poema_film_format else { return Ok(()) };
        format.resolve()?;
        for item in project.sequences() {
            if let Some(text) = item.metadata.get("poema.editorial.v1") {
                let metadata: Value = serde_json::from_str(text).map_err(|_| "Poema film format has invalid sequence aliases")?;
                if metadata["project_id"].as_str() != Some(format.project_id.as_str()) {
                    return Err("Poema film format belongs to another project".into());
                }
            }
        }
        Ok(())
    }
    pub fn resolve(&self) -> Result<ResolvedFilmFormat, String> {
        if self.project_id.is_empty() || self.project_id.len() > 160 || self.project_id.chars().any(char::is_control) || self.settings.len() > 4096 {
            return Err("Poema film format exceeds its identity/input bounds".into());
        }
        let value: Value = serde_json::from_str(&self.settings).map_err(|_| "Poema film format is not valid JSON")?;
        let object = value.as_object().ok_or("Poema film format must be an object")?;
        if object.keys().any(|key| !matches!(key.as_str(), "fps" | "width" | "height" | "aspect")) {
            return Err("Poema film format contains a non-format field".into());
        }
        let fps = value["fps"].as_f64().ok_or("Poema film format needs a rate")?;
        if ![23.976, 23.98, 24.0, 25.0, 29.97, 30.0, 59.94, 60.0, 24000.0 / 1001.0, 30000.0 / 1001.0, 60000.0 / 1001.0]
            .iter()
            .any(|candidate| (fps - candidate).abs() < 1e-9)
        {
            return Err("Poema film format needs a supported sequence rate".into());
        }
        let dimension = |key: &str| -> Result<u32, String> {
            let n = value[key].as_u64().ok_or_else(|| format!("Poema film format needs an integer {key}"))?;
            // Existing tiny synthetic/imported canvases can keep their size on
            // an fps-only change. New size requests have the caller's stricter law.
            if !(1..=7680).contains(&n) {
                return Err(format!("Poema film format {key} is out of bounds"));
            }
            u32::try_from(n).map_err(|_| "Poema film format dimension overflow".into())
        };
        if let Some(aspect) = object.get("aspect")
            && !aspect.is_null()
            && aspect.as_str().is_none_or(|s| s.len() > 64 || s.chars().any(char::is_control))
        {
            return Err("Poema film format aspect needs bounded text or null".into());
        }
        Ok(ResolvedFilmFormat { fps, width: dimension("width")?, height: dimension("height")? })
    }
}
