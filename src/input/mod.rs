use crate::config::Shortcut;
use crate::model::{MouseButton, Point};
use crossbeam_channel::Receiver;
use std::sync::atomic::{AtomicBool, Ordering};

static ANNOTATION_CAPTURE: AtomicBool = AtomicBool::new(false);

/// While an annotation is open, typed keys belong to the note and must not
/// also edit the application under the pointer.
pub fn set_annotation_capture(active: bool) {
    ANNOTATION_CAPTURE.store(active, Ordering::SeqCst);
}

pub fn annotation_capture() -> bool {
    ANNOTATION_CAPTURE.load(Ordering::SeqCst)
}

static RECORDING_ACTIVE: AtomicBool = AtomicBool::new(false);
static NOTE_CHORD_HELD: AtomicBool = AtomicBool::new(false);

pub fn set_recording_active(active: bool) {
    RECORDING_ACTIVE.store(active, Ordering::SeqCst);
}

pub fn recording_active() -> bool {
    RECORDING_ACTIVE.load(Ordering::SeqCst)
}

pub fn set_note_chord_held(held: bool) {
    NOTE_CHORD_HELD.store(held, Ordering::SeqCst);
}

pub fn note_chord_held() -> bool {
    NOTE_CHORD_HELD.load(Ordering::SeqCst)
}

/// Replay a click that was held back until its note was written.
pub fn release_deferred_click() {
    #[cfg(windows)]
    windows::release_deferred_click();
}

pub fn discard_deferred_click() {
    #[cfg(windows)]
    windows::discard_deferred_click();
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

/// Low-level input captured from the operating system.
/// Mouse motion without a click is intentionally omitted.
#[derive(Debug, Clone)]
pub enum InputEvent {
    PointerMoved {
        point: Point,
    },
    Button {
        button: MouseButton,
        pressed: bool,
        point: Point,
    },
    Scroll {
        delta_x: i32,
        delta_y: i32,
        point: Point,
    },
    Key {
        key: String,
        text: Option<String>,
        pressed: bool,
        ctrl: bool,
        shift: bool,
        alt: bool,
        meta: bool,
    },
}

pub struct InputHandle {
    pub events: Receiver<InputEvent>,
}

pub fn start_input_hook(
    record: Shortcut,
    annotate: Shortcut,
) -> anyhow::Result<InputHandle> {
    #[cfg(target_os = "linux")]
    {
        linux::start(record, annotate)
    }
    #[cfg(windows)]
    {
        windows::start(record, annotate)
    }
    #[cfg(target_os = "macos")]
    {
        macos::start(record, annotate)
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        let _ = (record, annotate);
        anyhow::bail!("input hooks are not implemented on this OS");
    }
}

/// Classify a key event as typing text, a named key, or a shortcut chord.
pub fn classify_key(
    key: &str,
    text: Option<&str>,
    ctrl: bool,
    shift: bool,
    alt: bool,
    meta: bool,
) -> KeyClass {
    let modifier_chord = ctrl || alt || meta;
    if modifier_chord {
        let mut parts = Vec::new();
        if ctrl {
            parts.push("Ctrl");
        }
        if alt {
            parts.push("Alt");
        }
        if shift {
            parts.push("Shift");
        }
        if meta {
            parts.push("Meta");
        }
        parts.push(key);
        return KeyClass::Shortcut(parts.join("+"));
    }
    if let Some(text) = text {
        if !text.is_empty() && text.chars().all(|c| !c.is_control()) {
            return KeyClass::Text(text.to_string());
        }
    }
    KeyClass::Named(key.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyClass {
    Text(String),
    Named(String),
    Shortcut(String),
}
