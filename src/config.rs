use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Chord that starts and stops recording, e.g. "alt+r".
    pub record_shortcut: String,
    /// Chord that opens an annotation on the hovered element.
    pub annotate_shortcut: String,
    /// Seconds of silence after speech before a spoken note is saved.
    pub speech_pause_secs: f32,
    /// Directory for exported logs. Empty means the user's Documents/uni-recorder folder.
    pub export_dir: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            record_shortcut: "alt+r".into(),
            annotate_shortcut: "alt+e".into(),
            speech_pause_secs: 1.4,
            export_dir: None,
        }
    }
}

impl Config {
    pub fn load() -> Self {
        let path = config_path();
        match fs::read_to_string(&path) {
            Ok(text) => {
                let mut cfg: Self = toml::from_str(&text).unwrap_or_else(|err| {
                    log::warn!("invalid config {}: {err}", path.display());
                    Self::default()
                });
                if cfg.migrate_legacy_defaults() {
                    let _ = cfg.save();
                }
                cfg
            }
            Err(_) => {
                let cfg = Self::default();
                let _ = cfg.save();
                cfg
            }
        }
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let path = config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, toml::to_string_pretty(self)?)
            .with_context(|| format!("write {}", path.display()))?;
        Ok(())
    }

    /// Old installs stored the three-key defaults. Move those to the two-key defaults.
    /// A shortcut the user changed is left alone.
    pub fn migrate_legacy_defaults(&mut self) -> bool {
        let mut changed = false;
        if is_legacy_default(&self.record_shortcut, "ctrl+shift+f9") {
            self.record_shortcut = "alt+r".into();
            changed = true;
        }
        if is_legacy_default(&self.annotate_shortcut, "ctrl+shift+f10") {
            self.annotate_shortcut = "alt+e".into();
            changed = true;
        }
        changed
    }

    pub fn export_directory(&self) -> PathBuf {
        if let Some(dir) = &self.export_dir {
            return PathBuf::from(dir);
        }
        dirs::document_dir()
            .or_else(|| dirs::home_dir().map(|home| home.join("Documents")))
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("uni-recorder")
    }
}

fn is_legacy_default(value: &str, legacy: &str) -> bool {
    value.trim().eq_ignore_ascii_case(legacy)
}

pub fn config_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("uni-recorder")
        .join("config.toml")
}

/// Parsed shortcut used by the input hooks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shortcut {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub meta: bool,
    pub key: String,
}

impl Shortcut {
    pub fn parse(spec: &str) -> Self {
        let mut shortcut = Self {
            ctrl: false,
            shift: false,
            alt: false,
            meta: false,
            key: String::new(),
        };
        for part in spec.split('+') {
            match part.trim().to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "ctl" => shortcut.ctrl = true,
                "shift" => shortcut.shift = true,
                "alt" | "option" => shortcut.alt = true,
                "meta" | "win" | "super" | "cmd" | "command" => shortcut.meta = true,
                other => shortcut.key = other.to_string(),
            }
        }
        shortcut
    }

    pub fn matches(&self, ctrl: bool, shift: bool, alt: bool, meta: bool, key: &str) -> bool {
        self.ctrl == ctrl
            && self.shift == shift
            && self.alt == alt
            && self.meta == meta
            && self.key.eq_ignore_ascii_case(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_default_record_shortcut() {
        let s = Shortcut::parse("alt+r");
        assert!(s.matches(false, false, true, false, "r"));
        assert!(!s.matches(false, false, false, false, "r"));
        assert!(!s.matches(true, true, false, false, "F9"));
    }

    #[test]
    fn migrates_only_the_old_default_shortcuts() {
        let mut cfg = Config {
            record_shortcut: "Ctrl+Shift+F9".into(),
            annotate_shortcut: "ctrl+shift+f10".into(),
            speech_pause_secs: 1.4,
            export_dir: None,
        };
        assert!(cfg.migrate_legacy_defaults());
        assert_eq!(cfg.record_shortcut, "alt+r");
        assert_eq!(cfg.annotate_shortcut, "alt+e");

        let mut custom = Config {
            record_shortcut: "ctrl+shift+f8".into(),
            annotate_shortcut: "alt+e".into(),
            speech_pause_secs: 1.4,
            export_dir: None,
        };
        assert!(!custom.migrate_legacy_defaults());
        assert_eq!(custom.record_shortcut, "ctrl+shift+f8");
    }
}
