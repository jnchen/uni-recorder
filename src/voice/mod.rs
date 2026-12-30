#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

/// Result of trying to start speech capture for an annotation.
#[derive(Debug, Clone)]
pub enum VoiceStart {
    Listening,
    Unavailable { reason: String },
}

pub trait VoiceBackend: Send {
    fn start(&mut self) -> VoiceStart;
    fn stop(&mut self);
    /// Latest partial or final transcript, if any new text arrived.
    fn poll_transcript(&mut self) -> Option<String>;
    fn limitation(&self) -> Option<String>;
}

pub fn platform_voice() -> Box<dyn VoiceBackend> {
    #[cfg(target_os = "linux")]
    {
        Box::new(linux::LinuxVoice::new())
    }
    #[cfg(windows)]
    {
        Box::new(windows::WindowsVoice::new())
    }
    #[cfg(target_os = "macos")]
    {
        Box::new(macos::MacosVoice::new())
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        Box::new(NoVoice)
    }
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
struct NoVoice;

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
impl VoiceBackend for NoVoice {
    fn start(&mut self) -> VoiceStart {
        VoiceStart::Unavailable {
            reason: "speech input is not implemented on this OS".into(),
        }
    }
    fn stop(&mut self) {}
    fn poll_transcript(&mut self) -> Option<String> {
        None
    }
    fn limitation(&self) -> Option<String> {
        Some("speech input is not implemented on this OS".into())
    }
}
