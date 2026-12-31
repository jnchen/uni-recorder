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
    /// Chord held while clicking/typing to attach a note to that operation.
    /// Default is "f8". Supports modifiers, e.g. "ctrl+alt+n".
    #[serde(default = "default_note_shortcut")]
    pub note_shortcut: String,
    /// Seconds of silence after speech before a spoken note is saved.
    pub speech_pause_secs: f32,
    /// Directory for exported logs. Empty means the user's Documents/uni-recorder folder.
    pub export_dir: Option<String>,
    /// Language of the exported prompt and step list: "zh" or "en". Default is Chinese.
    #[serde(default = "default_export_language")]
    pub export_language: String,
    /// Milliseconds a recorded click or annotation waits for the Chromium
    /// extension to return a DOM selector. Hover picking keeps its own short wait.
    #[serde(default = "default_dom_timeout_ms")]
    pub dom_timeout_ms: u64,
    /// Whether new steps capture desktop and element screenshots. Default on.
    #[serde(default = "default_capture_screenshots")]
    pub capture_screenshots: bool,
    /// Hide Uni-Recorder windows from screenshots and screen recorders on Windows. Default off.
    #[serde(default)]
    pub exclude_from_capture: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            record_shortcut: "alt+r".into(),
            annotate_shortcut: "alt+e".into(),
            note_shortcut: default_note_shortcut(),
            speech_pause_secs: 1.4,
            export_dir: None,
            export_language: default_export_language(),
            dom_timeout_ms: default_dom_timeout_ms(),
            capture_screenshots: default_capture_screenshots(),
            exclude_from_capture: false,
        }
    }
}

fn default_note_shortcut() -> String {
    "f8".into()
}

fn default_dom_timeout_ms() -> u64 {
    5000
}

fn default_capture_screenshots() -> bool {
    true
}

/// Allowed range for the recorded DOM query wait.
pub const DOM_TIMEOUT_MIN_MS: u64 = 500;
pub const DOM_TIMEOUT_MAX_MS: u64 = 60_000;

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
        self.save_to(&config_path())
    }

    /// Write this config to `path`. Keys the file already has that this struct
    /// does not know about are kept, so saving from the settings screen does
    /// not drop anything another version or the user put in the file.
    pub fn save_to(&self, path: &std::path::Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut table = match fs::read_to_string(path) {
            Ok(text) => text.parse::<toml::Table>().unwrap_or_default(),
            Err(_) => toml::Table::new(),
        };
        let ours = toml::Value::try_from(self)?;
        if let toml::Value::Table(ours) = ours {
            for (key, value) in ours {
                table.insert(key, value);
            }
        }
        // `None` is not written by TOML, so a cleared export folder must be removed.
        if self.export_dir.is_none() {
            table.remove("export_dir");
        }
        fs::write(path, toml::to_string_pretty(&table)?)
            .with_context(|| format!("write {}", path.display()))?;
        Ok(())
    }

    /// Re-read the file before changing one setting, so an edit made to the
    /// file while the app is open is not overwritten by the older copy in memory.
    pub fn reload_for_update(&self) -> Self {
        Self::reload_for_update_from(self, &config_path())
    }

    pub fn reload_for_update_from(&self, path: &std::path::Path) -> Self {
        match fs::read_to_string(path) {
            Ok(text) => toml::from_str::<Self>(&text).unwrap_or_else(|_| self.clone()),
            Err(_) => self.clone(),
        }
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

fn default_export_language() -> String {
    "zh".into()
}

impl Config {
    pub fn export_in_chinese(&self) -> bool {
        !self.export_language.trim().eq_ignore_ascii_case("en")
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

    /// True when the spec names a real key (not only modifiers).
    pub fn is_valid_spec(spec: &str) -> bool {
        let parsed = Self::parse(spec);
        !parsed.key.is_empty()
            && !matches!(
                parsed.key.as_str(),
                "ctrl" | "control" | "shift" | "alt" | "meta" | "win" | "super" | "cmd"
            )
    }

    /// Whether releasing this key or the current modifier state should end a held chord.
    pub fn chord_released(&self, key: &str, ctrl: bool, shift: bool, alt: bool, meta: bool) -> bool {
        self.key.eq_ignore_ascii_case(key)
            || (self.ctrl && !ctrl)
            || (self.alt && !alt)
            || (self.shift && !shift)
            || (self.meta && !meta)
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
    fn parses_note_chord_and_release() {
        let bare = Shortcut::parse("f8");
        assert!(bare.matches(false, false, false, false, "f8"));
        assert!(!bare.matches(true, false, false, false, "f8"));
        assert!(bare.chord_released("f8", false, false, false, false));
        assert!(!bare.chord_released("a", false, false, false, false));

        let chord = Shortcut::parse("ctrl+alt+n");
        assert!(chord.matches(true, false, true, false, "n"));
        assert!(!chord.matches(false, false, false, false, "n"));
        assert!(chord.chord_released("n", true, false, true, false));
        assert!(chord.chord_released("x", false, false, true, false)); // ctrl released
        assert!(chord.chord_released("x", true, false, false, false)); // alt released
        assert!(!chord.chord_released("x", true, false, true, false));
        assert!(Shortcut::is_valid_spec("ctrl+alt+n"));
        assert!(!Shortcut::is_valid_spec("ctrl+alt"));
        assert!(!Shortcut::is_valid_spec(""));
    }

    #[test]
    fn missing_note_shortcut_defaults_to_f8() {
        let cfg: Config = toml::from_str(
            "record_shortcut = \"alt+r\"\nannotate_shortcut = \"alt+e\"\nspeech_pause_secs = 1.4\n",
        )
        .unwrap();
        assert_eq!(cfg.note_shortcut, "f8");
    }

    #[test]
    fn migrates_only_the_old_default_shortcuts() {
        let mut cfg = Config {
            record_shortcut: "Ctrl+Shift+F9".into(),
            annotate_shortcut: "ctrl+shift+f10".into(),
            note_shortcut: "f8".into(),
            speech_pause_secs: 1.4,
            export_dir: None,
            export_language: "zh".into(),
            dom_timeout_ms: 5000,
            capture_screenshots: true,
            exclude_from_capture: false,
        };
        assert!(cfg.migrate_legacy_defaults());
        assert_eq!(cfg.record_shortcut, "alt+r");
        assert_eq!(cfg.annotate_shortcut, "alt+e");

        let mut custom = Config {
            record_shortcut: "ctrl+shift+f8".into(),
            annotate_shortcut: "alt+e".into(),
            note_shortcut: "f8".into(),
            speech_pause_secs: 1.4,
            export_dir: None,
            export_language: "zh".into(),
            dom_timeout_ms: 5000,
            capture_screenshots: true,
            exclude_from_capture: false,
        };
        assert!(!custom.migrate_legacy_defaults());
        assert_eq!(custom.record_shortcut, "ctrl+shift+f8");
    }

    #[test]
    fn saving_one_setting_keeps_other_and_unknown_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(
            &path,
            "record_shortcut = \"ctrl+alt+r\"\nannotate_shortcut = \"alt+e\"\nspeech_pause_secs = 2.0\nexport_dir = \"/tmp/out\"\nexport_language = \"zh\"\nfuture_option = \"keep\"\n",
        )
        .unwrap();
        let memory = Config::default();
        let mut cfg = memory.reload_for_update_from(&path);
        cfg.export_language = "en".into();
        cfg.save_to(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back.export_language, "en");
        assert!(!back.export_in_chinese());
        assert_eq!(back.record_shortcut, "ctrl+alt+r");
        assert_eq!(back.speech_pause_secs, 2.0);
        assert_eq!(back.export_dir.as_deref(), Some("/tmp/out"));
        assert!(text.contains("future_option"), "{text}");

        let mut cleared = back.clone();
        cleared.export_dir = None;
        cleared.save_to(&path).unwrap();
        let back: Config = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(back.export_dir, None);
        assert_eq!(back.export_language, "en");
    }

    #[test]
    fn missing_language_defaults_to_chinese() {
        let cfg: Config = toml::from_str(
            "record_shortcut = \"alt+r\"\nannotate_shortcut = \"alt+e\"\nspeech_pause_secs = 1.4\n",
        )
        .unwrap();
        assert!(cfg.export_in_chinese());
    }
}
