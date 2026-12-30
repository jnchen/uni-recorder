//! macOS speech notes.
//!
//! Spoken notes use the Speech framework through the helper in
//! `macos/SpeechNote.swift` when that helper has been built. If the helper,
//! microphone permission, or an offline model is missing, typed notes still
//! work and this backend reports the limitation. It never invents a transcript.

use super::{VoiceBackend, VoiceStart};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

pub struct MacosVoice {
    child: Option<Child>,
    transcript: Arc<Mutex<Option<String>>>,
    limitation: String,
}

impl MacosVoice {
    pub fn new() -> Self {
        let helper = helper_path();
        let limitation = if helper.is_some() {
            "macOS Speech helper found. Microphone and Speech Recognition permission are required.".into()
        } else {
            "Spoken notes on macOS need the Speech helper. From the repo: `swiftc -O macos/SpeechNote.swift -o speech-note`. Grant Microphone and Speech Recognition permission. Until then, type the note.".into()
        };
        Self {
            child: None,
            transcript: Arc::new(Mutex::new(None)),
            limitation,
        }
    }
}

impl VoiceBackend for MacosVoice {
    fn start(&mut self) -> VoiceStart {
        let Some(helper) = helper_path() else {
            return VoiceStart::Unavailable {
                reason: self.limitation.clone(),
            };
        };
        self.stop();
        match Command::new(helper)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => {
                self.child = Some(child);
                VoiceStart::Listening
            }
            Err(err) => VoiceStart::Unavailable {
                reason: format!("could not start macOS speech helper: {err}"),
            },
        }
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            if let Ok(output) = child.wait_with_output() {
                let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !text.is_empty() {
                    *self.transcript.lock().unwrap() = Some(text);
                }
            }
        }
    }

    fn poll_transcript(&mut self) -> Option<String> {
        if let Some(child) = self.child.as_mut() {
            if let Ok(Some(_)) = child.try_wait() {
                self.stop();
            }
        }
        self.transcript.lock().ok()?.take()
    }

    fn limitation(&self) -> Option<String> {
        Some(self.limitation.clone())
    }
}

fn helper_path() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("UNI_RECORDER_SPEECH_HELPER") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    let candidates = [
        PathBuf::from("speech-note"),
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("speech-note")))
            .unwrap_or_default(),
    ];
    candidates.into_iter().find(|p| p.is_file())
}
