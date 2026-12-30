//! Linux speech notes.
//!
//! There is no OS-wide offline speech recognizer on typical Linux desktops.
//! If a local engine is installed (`whisper`, `whisper-cli`, or `vosk-transcriber`)
//! this backend records a short clip with `arecord`/`pw-record` and transcribes
//! it. Otherwise typed notes keep working and the limitation is reported.
//! Transcription is never faked.

use super::{VoiceBackend, VoiceStart};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

pub struct LinuxVoice {
    engine: Option<Engine>,
    child: Option<Child>,
    wav: PathBuf,
    transcript: Arc<Mutex<Option<String>>>,
    limitation: String,
}

enum Engine {
    Whisper(PathBuf),
    Vosk(PathBuf),
}

impl LinuxVoice {
    pub fn new() -> Self {
        let engine = detect_engine();
        let limitation = match &engine {
            Some(Engine::Whisper(path)) => {
                format!("using local Whisper at {}", path.display())
            }
            Some(Engine::Vosk(path)) => format!("using local Vosk at {}", path.display()),
            None => "Linux has no built-in offline speech recognizer. Typed notes work. Install whisper.cpp (`whisper` or `whisper-cli`) or `vosk-transcriber` to enable spoken notes.".into(),
        };
        Self {
            engine,
            child: None,
            wav: std::env::temp_dir().join("uni-recorder-note.wav"),
            transcript: Arc::new(Mutex::new(None)),
            limitation,
        }
    }
}

impl VoiceBackend for LinuxVoice {
    fn start(&mut self) -> VoiceStart {
        if self.engine.is_none() {
            return VoiceStart::Unavailable {
                reason: self.limitation.clone(),
            };
        }
        self.stop();
        let wav = self.wav.clone();
        let recorder = if which("pw-record") {
            Command::new("pw-record")
                .args(["--rate", "16000", "--channels", "1", wav.to_str().unwrap_or("uni-recorder-note.wav")])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        } else if which("arecord") {
            Command::new("arecord")
                .args(["-q", "-f", "S16_LE", "-r", "16000", "-c", "1", wav.to_str().unwrap_or("uni-recorder-note.wav")])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        } else {
            return VoiceStart::Unavailable {
                reason: "neither pw-record nor arecord is installed, so audio cannot be captured".into(),
            };
        };
        match recorder {
            Ok(child) => {
                self.child = Some(child);
                VoiceStart::Listening
            }
            Err(err) => VoiceStart::Unavailable {
                reason: format!("could not start audio capture: {err}"),
            },
        }
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(engine) = &self.engine {
                let wav = self.wav.clone();
                let transcript = self.transcript.clone();
                let engine_cmd = match engine {
                    Engine::Whisper(path) => EngineCmd::Whisper(path.clone()),
                    Engine::Vosk(path) => EngineCmd::Vosk(path.clone()),
                };
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(150));
                    if let Some(text) = transcribe(&engine_cmd, &wav) {
                        *transcript.lock().unwrap() = Some(text);
                    }
                });
            }
        }
    }

    fn poll_transcript(&mut self) -> Option<String> {
        self.transcript.lock().ok()?.take()
    }

    fn limitation(&self) -> Option<String> {
        Some(self.limitation.clone())
    }
}

enum EngineCmd {
    Whisper(PathBuf),
    Vosk(PathBuf),
}

fn detect_engine() -> Option<Engine> {
    for name in ["whisper-cli", "whisper"] {
        if let Some(path) = which_path(name) {
            return Some(Engine::Whisper(path));
        }
    }
    which_path("vosk-transcriber").map(Engine::Vosk)
}

fn transcribe(engine: &EngineCmd, wav: &Path) -> Option<String> {
    if !wav.exists() {
        return None;
    }
    let output = match engine {
        EngineCmd::Whisper(path) => Command::new(path)
            .args(["-f", wav.to_str()?, "-nt", "-np"])
            .output()
            .ok()?,
        EngineCmd::Vosk(path) => Command::new(path)
            .args(["-i", wav.to_str()?])
            .output()
            .ok()?,
    };
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn which(name: &str) -> bool {
    which_path(name).is_some()
}

fn which_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}
