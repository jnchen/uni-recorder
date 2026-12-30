//! Windows speech notes via the SAPI shared recognizer.
//! If SAPI cannot start (missing language pack), typed notes still work.

use super::{VoiceBackend, VoiceStart};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use windows::core::Interface;
use windows::Win32::Media::Speech::{
    ISpRecoContext, ISpRecoGrammar, ISpRecoResult, ISpRecognizer, SpSharedRecoContext,
    SPEI_RECOGNITION, SPLO_STATIC, SPRS_ACTIVE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};

pub struct WindowsVoice {
    transcript: Arc<Mutex<Option<String>>>,
    limitation: Option<String>,
    running: Arc<AtomicBool>,
}

impl WindowsVoice {
    pub fn new() -> Self {
        Self {
            transcript: Arc::new(Mutex::new(None)),
            limitation: None,
            running: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl VoiceBackend for WindowsVoice {
    fn start(&mut self) -> VoiceStart {
        self.running.store(true, Ordering::SeqCst);
        let transcript = self.transcript.clone();
        let running = self.running.clone();
        std::thread::spawn(move || {
            if let Err(err) = run_sapi(transcript, running) {
                log::warn!("SAPI dictation stopped: {err}");
            }
        });
        VoiceStart::Listening
    }

    fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
    }

    fn poll_transcript(&mut self) -> Option<String> {
        self.transcript.lock().ok()?.take()
    }

    fn limitation(&self) -> Option<String> {
        self.limitation.clone()
    }
}

fn run_sapi(
    transcript: Arc<Mutex<Option<String>>>,
    running: Arc<AtomicBool>,
) -> windows::core::Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let context: ISpRecoContext = CoCreateInstance(&SpSharedRecoContext, None, CLSCTX_ALL)?;
        let _recognizer: ISpRecognizer = context.GetRecognizer()?;
        let grammar: ISpRecoGrammar = context.CreateGrammar(0)?;
        grammar.LoadDictation(windows::core::PCWSTR::null(), SPLO_STATIC)?;
        grammar.SetDictationState(SPRS_ACTIVE)?;
        context.SetInterest(
            1u64 << SPEI_RECOGNITION.0,
            1u64 << SPEI_RECOGNITION.0,
        )?;
        while running.load(Ordering::SeqCst) {
            if let Ok(text) = drain_one(&context) {
                if !text.is_empty() {
                    *transcript.lock().unwrap() = Some(text);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(120));
        }
        let _ = grammar.SetDictationState(windows::Win32::Media::Speech::SPRS_INACTIVE);
        Ok(())
    }
}

unsafe fn drain_one(context: &ISpRecoContext) -> windows::core::Result<String> {
    let mut events = [windows::Win32::Media::Speech::SPEVENT::default(); 1];
    let mut fetched = 0u32;
    context.GetEvents(1, events.as_mut_ptr(), &mut fetched)?;
    if fetched == 0 {
        return Ok(String::new());
    }
    let event_id = events[0]._bitfield & 0xffff;
    if event_id == SPEI_RECOGNITION.0 {
        let result = ISpRecoResult::from_raw(events[0].lParam.0 as *mut _);
        let mut text = windows::core::PWSTR::null();
        result.GetText(0, u32::MAX, true, &mut text, Some(std::ptr::null_mut()))?;
        if text.is_null() {
            return Ok(String::new());
        }
        let spoken = text.to_string().unwrap_or_default();
        windows::Win32::System::Com::CoTaskMemFree(Some(text.0 as *const _));
        return Ok(spoken);
    }
    Ok(String::new())
}
