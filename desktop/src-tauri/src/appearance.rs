//! Persisted desktop appearance (theme preference, resolved canvas, and UI zoom),
//! updated via explicit local Tauri IPC rather than DOM polling.

use std::{
    io::Read,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use tauri::{Theme, WebviewWindow};

pub const FILE_NAME: &str = "desktop-appearance.json";
pub const ZOOM_MIN: f64 = 0.8;
pub const ZOOM_MAX: f64 = 1.5;
pub const ZOOM_EPSILON: f64 = 0.001;
const MAX_APPEARANCE_BYTES: u64 = 4_096;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Preference {
    System,
    Light,
    Dark,
}

impl Preference {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "system" => Some(Self::System),
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Resolved {
    Light,
    Dark,
}

impl Resolved {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Appearance {
    pub preference: Preference,
    pub resolved: Resolved,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct SavedAppearance {
    pub appearance: Appearance,
    pub zoom: f64,
    #[serde(skip)]
    persisted: bool,
}

impl Default for SavedAppearance {
    fn default() -> Self {
        Self {
            appearance: Appearance {
                preference: Preference::System,
                resolved: Resolved::Light,
            },
            zoom: 1.0,
            persisted: false,
        }
    }
}

impl SavedAppearance {
    pub fn load(path: &Path) -> Self {
        let mut saved: Self = read_saved(path)
            .map(|mut saved| {
                saved.persisted = true;
                saved
            })
            .unwrap_or_default();
        if !saved.zoom.is_finite() {
            saved.zoom = 1.0;
        }
        saved.zoom = saved.zoom.clamp(ZOOM_MIN, ZOOM_MAX);
        saved
    }

    pub fn theme(&self) -> Option<Theme> {
        match self.appearance.preference {
            Preference::System => None,
            Preference::Light => Some(Theme::Light),
            Preference::Dark => Some(Theme::Dark),
        }
    }

    pub fn canvas(&self) -> tauri::window::Color {
        match self.appearance.resolved {
            Resolved::Light => crate::CANVAS_LIGHT,
            Resolved::Dark => crate::CANVAS_DARK,
        }
    }

    pub fn zoom(&self) -> f64 {
        self.zoom
    }

    pub fn preference(&self) -> Preference {
        self.appearance.preference
    }

    pub fn resolved(&self) -> Resolved {
        self.appearance.resolved
    }
}

fn read_saved(path: &Path) -> Option<SavedAppearance> {
    let file = crate::connection::open_regular_file_nofollow(path).ok()?;
    let metadata = file.metadata().ok()?;
    if metadata.len() > MAX_APPEARANCE_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_APPEARANCE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_APPEARANCE_BYTES {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

#[derive(Debug)]
pub struct AppearanceController {
    path: PathBuf,
    saved: SavedAppearance,
    applied_preference: Option<Preference>,
    applied_resolved: Option<Resolved>,
    applied_zoom: Option<f64>,
}

impl AppearanceController {
    pub fn new(path: PathBuf, saved: SavedAppearance) -> Self {
        let initial_preference = saved.appearance.preference;
        let initial_resolved = saved.appearance.resolved;
        let initial_zoom = saved.zoom;
        Self {
            path,
            saved,
            applied_preference: Some(initial_preference),
            applied_resolved: Some(initial_resolved),
            applied_zoom: Some(initial_zoom),
        }
    }

    pub fn current(&self) -> &SavedAppearance {
        &self.saved
    }

    pub fn apply(
        &mut self,
        window: &WebviewWindow,
        preference: Preference,
        resolved: Resolved,
        ui_zoom: f64,
    ) -> Result<(), String> {
        if !ui_zoom.is_finite() {
            return Err("无效的界面缩放比例。".into());
        }
        let factor = ui_zoom.clamp(ZOOM_MIN, ZOOM_MAX);

        let preference_changed = self.applied_preference != Some(preference);
        let theme = match preference {
            Preference::System => None,
            Preference::Light => Some(Theme::Light),
            Preference::Dark => Some(Theme::Dark),
        };
        if preference_changed && window.set_theme(theme).is_ok() {
            self.applied_preference = Some(preference);
        }

        let background_changed = self.applied_resolved != Some(resolved);
        let color = match resolved {
            Resolved::Light => crate::CANVAS_LIGHT,
            Resolved::Dark => crate::CANVAS_DARK,
        };
        if background_changed && window.set_background_color(Some(color)).is_ok() {
            self.applied_resolved = Some(resolved);
        }

        let zoom_changed = self
            .applied_zoom
            .is_none_or(|old| (old - factor).abs() > ZOOM_EPSILON);
        if zoom_changed && window.set_zoom(factor).is_ok() {
            self.applied_zoom = Some(factor);
        }

        let updated = SavedAppearance {
            appearance: Appearance {
                preference,
                resolved,
            },
            zoom: factor,
            persisted: true,
        };
        if updated != self.saved {
            match crate::close_behavior::write_atomic(&self.path, &updated) {
                Ok(()) => self.saved = updated,
                Err(error) => {
                    eprintln!("PrismLab Desktop: could not save appearance: {error}");
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Preference, Resolved, SavedAppearance, ZOOM_MAX, ZOOM_MIN};

    #[test]
    fn parses_known_theme_preferences_and_rejects_unknown() {
        assert_eq!(Preference::parse("system"), Some(Preference::System));
        assert_eq!(Preference::parse("light"), Some(Preference::Light));
        assert_eq!(Preference::parse("dark"), Some(Preference::Dark));
        assert_eq!(Preference::parse("auto"), None);

        assert_eq!(Resolved::parse("light"), Some(Resolved::Light));
        assert_eq!(Resolved::parse("dark"), Some(Resolved::Dark));
        assert_eq!(Resolved::parse("system"), None);
    }

    #[test]
    fn saved_appearance_clamps_zoom_and_falls_back_on_corrupt_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(super::FILE_NAME);

        std::fs::write(&path, "not-json").unwrap();
        let fallback = SavedAppearance::load(&path);
        assert_eq!(fallback.preference(), Preference::System);
        assert_eq!(fallback.resolved(), Resolved::Light);
        assert_eq!(fallback.zoom(), 1.0);

        std::fs::write(
            &path,
            r#"{"appearance":{"preference":"dark","resolved":"dark"},"zoom":9.0}"#,
        )
        .unwrap();
        assert_eq!(SavedAppearance::load(&path).zoom(), ZOOM_MAX);

        std::fs::write(
            &path,
            r#"{"appearance":{"preference":"light","resolved":"light"},"zoom":0.1}"#,
        )
        .unwrap();
        assert_eq!(SavedAppearance::load(&path).zoom(), ZOOM_MIN);
    }
}
