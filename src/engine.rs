use crate::a11y::{platform_backend, AccessibilityBackend};
use crate::config::{Config, Shortcut};
use crate::export::{export_session, ExportPaths};
use crate::input::{classify_key, start_input_hook, InputEvent, KeyClass};
use crate::merge::merge_consecutive_typing;
use crate::model::{Action, MouseButton, Point, RecordingSession, Step, Target};
use crate::redact::{is_secure_target, redact_typed_text};
use crate::voice::{platform_voice, VoiceBackend, VoiceStart};
use chrono::Utc;
use parking_lot::Mutex;
use std::path::Path;
use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineMode {
    Idle,
    Recording,
    Annotating,
    Review,
}

#[derive(Debug, Clone)]
pub enum EngineCommand {
    ToggleRecord,
    Annotate,
    AnnotationText(String),
    AnnotationCommit,
    AnnotationCancel,
    DeleteStep(usize),
    MoveStep { from: usize, to: usize },
    EditNote { index: usize, note: String },
    Export,
    ExportTo(std::path::PathBuf),
    NewSession,
    /// Change one setting from the settings screen and save it to config.toml.
    UpdateSettings(SettingsChange),
}

#[derive(Debug, Clone)]
pub enum SettingsChange {
    /// "zh" or "en".
    ExportLanguage(String),
    /// Empty or None restores the default Documents/uni-recorder folder.
    ExportDir(Option<String>),
    SpeechPause(f32),
    /// Milliseconds a recorded query waits for the Chromium extension.
    DomTimeoutMs(u64),
    CaptureScreenshots(bool),
    ExcludeFromCapture(bool),
    RecordShortcut(String),
    AnnotateShortcut(String),
    NoteShortcut(String),
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    ModeChanged(EngineMode),
    Status(String),
    Exported(ExportPaths),
}

struct TypingBuffer {
    target: Target,
    text: String,
    redacted: bool,
    pointer: Option<Point>,
}

struct AnnotationState {
    target: Target,
    pointer: Point,
    draft: String,
    last_voice_change: Option<Instant>,
    voice_active: bool,
    heard_voice: bool,
    saved: bool,
    saved_marker: bool,
    saved_at: Option<Instant>,
    /// When set, the note belongs to this operation instead of a new marker.
    step_id: Option<Uuid>,
}

const ANNOTATION_CONFIRM_HOLD: Duration = Duration::from_millis(1200);

pub struct Engine {
    inner: Arc<Mutex<EngineInner>>,
}

struct EngineInner {
    config: Config,
    mode: EngineMode,
    session: Option<RecordingSession>,
    typing: Option<TypingBuffer>,
    annotation: Option<AnnotationState>,
    hover: Point,
    hover_target: Option<Target>,
    last_hover_sample: Option<(Instant, Point)>,
    last_click: Option<(Instant, MouseButton, Point)>,
    status: String,
    a11y_status: String,
    voice_limitation: Option<String>,
    last_export: Option<ExportPaths>,
    /// Enter/Escape that closed an annotation must not also become a recorded step.
    /// The review window and the global hook can both observe that key.
    suppress_confirm_until: Option<Instant>,
    /// X11 key repeat sends another press while the shortcut is still held.
    record_shortcut_held: bool,
    annotate_shortcut_held: bool,
    /// Some X11 stacks emit press/release pairs for key repeat. A short cooldown
    /// keeps Alt+E from opening a note and immediately saving it.
    record_shortcut_at: Option<Instant>,
    annotate_shortcut_at: Option<Instant>,
    /// Hit-testing and browser lookup can outlast key repeat. Ignore Alt+E until
    /// the press that is already being resolved has opened or closed the note.
    annotate_shortcut_busy: bool,
    /// Note shortcut held while an operation happens opens a note for that operation.
    note_chord_held: bool,
    settings_error: Option<String>,
    typing_wants_note: bool,
    /// Keys currently held. A later press of the same key before release is auto-repeat.
    keys_down: HashSet<String>,
    enrich: EnrichQueue,
}

const SHORTCUT_REPEAT_GUARD: Duration = Duration::from_millis(420);

fn shortcut_repeated(last: Option<Instant>) -> bool {
    last.is_some_and(|when| when.elapsed() < SHORTCUT_REPEAT_GUARD)
}

enum EnrichDone {
    Step { id: Uuid, target: Target },
    Annotation { pointer: Point, target: Target },
}

#[derive(Clone)]
struct EnrichQueue {
    tx: crossbeam_channel::Sender<EnrichDone>,
    pending: Arc<AtomicUsize>,
}

impl EnrichQueue {
    fn spawn_step(&self, id: Uuid, mut target: Target, point: Point) {
        if !crate::browser::is_chromium_browser(&target) || target.dom.is_some() {
            return;
        }
        self.pending.fetch_add(1, Ordering::SeqCst);
        let tx = self.tx.clone();
        let pending = self.pending.clone();
        thread::spawn(move || {
            crate::browser::enrich(&mut target, point);
            let _ = tx.send(EnrichDone::Step { id, target });
            pending.fetch_sub(1, Ordering::SeqCst);
        });
    }

    fn spawn_annotation(&self, mut target: Target, point: Point) {
        if !crate::browser::is_chromium_browser(&target) {
            return;
        }
        self.pending.fetch_add(1, Ordering::SeqCst);
        let tx = self.tx.clone();
        let pending = self.pending.clone();
        thread::spawn(move || {
            crate::browser::enrich(&mut target, point);
            let _ = tx.send(EnrichDone::Annotation {
                pointer: point,
                target,
            });
            pending.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

fn apply_enrich(engine: &Arc<Mutex<EngineInner>>, done: EnrichDone) {
    let mut inner = engine.lock();
    match done {
        EnrichDone::Step { id, target } => {
            if let Some(step) = inner
                .session
                .as_mut()
                .and_then(|session| session.steps.iter_mut().find(|step| step.id == id))
            {
                step.target = target;
            }
        }
        EnrichDone::Annotation { pointer, target } => {
            if let Some(annotation) = inner.annotation.as_mut() {
                if annotation.pointer == pointer {
                    annotation.target = target.clone();
                }
            }
            if let Some(step) = inner
                .session
                .as_mut()
                .and_then(|session| session.steps.iter_mut().rev().find(|step| step.pointer == Some(pointer)))
            {
                if matches!(step.action, Action::Marker) && step.target.dom.is_none() {
                    step.target = target;
                }
            }
        }
    }
}

fn drain_enrich(engine: &Arc<Mutex<EngineInner>>, rx: &crossbeam_channel::Receiver<EnrichDone>) {
    while let Ok(done) = rx.try_recv() {
        apply_enrich(engine, done);
    }
}

fn wait_for_enrich(
    engine: &Arc<Mutex<EngineInner>>,
    rx: &crossbeam_channel::Receiver<EnrichDone>,
    pending: &AtomicUsize,
) {
    let deadline = Instant::now() + Duration::from_millis(1400);
    while pending.load(Ordering::SeqCst) > 0 && Instant::now() < deadline {
        drain_enrich(engine, rx);
        thread::sleep(Duration::from_millis(15));
    }
    drain_enrich(engine, rx);
}

fn cached_target(inner: &EngineInner, point: Point) -> Option<Target> {
    let target = inner.hover_target.clone()?;
    if target.reliability == crate::model::Reliability::Low {
        return None;
    }
    // Fast hover snapshots skip tree_path/MSAA/ValuePattern on Windows; force a
    // full element_at snapshot on actual clicks, scrolls, and annotations.
    if target.tree_path.is_empty() {
        return None;
    }
    // A recent hover sample can already be the new pointer position while
    // hover_target is still the previous element. After a page change the
    // pointer can also land somewhere else without a fresh hit test.
    // Only reuse the cached element when the click is inside its bounds.
    let inside = target.bounds.is_some_and(|bounds| {
        point.x >= bounds.x - 8
            && point.y >= bounds.y - 8
            && point.x < bounds.x + bounds.width + 8
            && point.y < bounds.y + bounds.height + 8
    });
    if inside {
        Some(target)
    } else {
        None
    }
}

impl Engine {
    pub fn start(config: Config) -> anyhow::Result<Self> {
        crate::browser::set_recorded_timeout_ms(config.dom_timeout_ms);
        let record = Shortcut::parse(&config.record_shortcut);
        let annotate = Shortcut::parse(&config.annotate_shortcut);
        let input = start_input_hook(record, annotate)?;
        crate::browser::start();
        let mut a11y = platform_backend();
        let mut voice = platform_voice();
        let (enrich_tx, enrich_rx) = crossbeam_channel::unbounded();
        let enrich = EnrichQueue {
            tx: enrich_tx,
            pending: Arc::new(AtomicUsize::new(0)),
        };
        let inner = Arc::new(Mutex::new(EngineInner {
            status: format!("Ready. Press {} to record.", config.record_shortcut),
            a11y_status: a11y.status(),
            voice_limitation: voice.limitation(),
            config,
            mode: EngineMode::Idle,
            session: None,
            typing: None,
            annotation: None,
            hover: Point { x: 0, y: 0 },
            hover_target: None,
            last_hover_sample: None,
            last_click: None,
            last_export: None,
            suppress_confirm_until: None,
            record_shortcut_held: false,
            annotate_shortcut_held: false,
            record_shortcut_at: None,
            annotate_shortcut_at: None,
            annotate_shortcut_busy: false,
            note_chord_held: false,
            typing_wants_note: false,
            keys_down: HashSet::new(),
            settings_error: None,
            enrich: enrich.clone(),
        }));

        let worker = inner.clone();
        let (hover_req_tx, hover_req_rx) = crossbeam_channel::unbounded::<Point>();
        let (hover_res_tx, hover_res_rx) = crossbeam_channel::unbounded::<(Point, Target)>();
        let (hover_dom_tx, hover_dom_rx) = crossbeam_channel::unbounded::<(Point, Target)>();
        let hover_res_dom = hover_res_tx.clone();
        thread::Builder::new()
            .name("uni-recorder-hover".into())
            .spawn(move || {
                let mut hover_a11y = platform_backend();
                while let Ok(mut point) = hover_req_rx.recv() {
                    while let Ok(next) = hover_req_rx.try_recv() {
                        point = next;
                    }
                    let mut target = hover_a11y.hover_element_at(point);
                    if is_own_window(&target) {
                        target = Target::unavailable("pointer is over the recorder overlay", Some(point));
                        if hover_res_tx.send((point, target)).is_err() {
                            break;
                        }
                        continue;
                    }
                    if crate::browser::is_chromium_browser(&target) {
                        // UIA/MSAA often names the document/pane first. Hide that
                        // oversized box until the extension returns DOM bounds.
                        if coarse_web_container(&target) {
                            target.bounds = None;
                        }
                        // Publish accessibility immediately. DOM enrichment runs on
                        // a side thread so a slow or timed-out plugin query cannot
                        // stall the next hover sample.
                        if hover_res_tx.send((point, target.clone())).is_err() {
                            break;
                        }
                        let _ = hover_dom_tx.send((point, target));
                    } else if hover_res_tx.send((point, target)).is_err() {
                        break;
                    }
                }
            })?;
        thread::Builder::new()
            .name("uni-recorder-hover-dom".into())
            .spawn(move || {
                while let Ok(mut item) = hover_dom_rx.recv() {
                    while let Ok(next) = hover_dom_rx.try_recv() {
                        item = next;
                    }
                    let (point, mut target) = item;
                    crate::browser::enrich_hover(&mut target, point);
                    // Only push an update when the extension improved the target.
                    // A failed hover query must not clear the accessibility result.
                    if target.dom.is_some() || target.bounds.is_some() {
                        if hover_res_dom.send((point, target)).is_err() {
                            break;
                        }
                    }
                }
            })?;
        thread::Builder::new()
            .name("uni-recorder-engine".into())
            .spawn(move || {
                loop {
                    drain_enrich(&worker, &enrich_rx);
                    drain_hover(&worker, &hover_res_rx);
                    match input.events.recv_timeout(Duration::from_millis(16)) {
                        Ok(event) => {
                            handle_input(
                                &worker,
                                &mut *a11y,
                                &mut *voice,
                                &enrich,
                                &enrich_rx,
                                event,
                            );
                            while let Ok(event) = input.events.try_recv() {
                                handle_input(
                                    &worker,
                                    &mut *a11y,
                                    &mut *voice,
                                    &enrich,
                                    &enrich_rx,
                                    event,
                                );
                            }
                        }
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                    }
                    drain_enrich(&worker, &enrich_rx);
                    tick_voice(&worker, &mut *voice);
                    tick_annotation_hold(&worker);
                    tick_pointer(&worker, &mut *a11y);
                    drain_hover(&worker, &hover_res_rx);
                    // Always sample hover. PointerMoved keeps the input queue
                    // non-empty while the mouse moves, so gating on is_empty()
                    // skipped hit-testing exactly when the highlight must follow.
                    request_hover(&worker, &hover_req_tx);
                }
            })?;

        Ok(Self { inner })
    }

    pub fn snapshot(&self) -> EngineView {
        let inner = self.inner.lock();
        EngineView {
            mode: inner.mode,
            status: inner.status.clone(),
            a11y_status: inner.a11y_status.clone(),
            voice_limitation: inner.voice_limitation.clone(),
            session: inner.session.clone(),
            annotation_draft: inner.annotation.as_ref().map(|a| a.draft.clone()),
            annotation_target: inner.annotation.as_ref().map(|a| a.target.clone()),
            annotation_pointer: inner.annotation.as_ref().map(|a| a.pointer),
            annotation_voice_active: inner
                .annotation
                .as_ref()
                .is_some_and(|annotation| annotation.voice_active && !annotation.saved),
            annotation_heard_voice: inner
                .annotation
                .as_ref()
                .is_some_and(|annotation| annotation.heard_voice),
            annotation_saved: inner
                .annotation
                .as_ref()
                .is_some_and(|annotation| annotation.saved),
            annotation_saved_marker: inner
                .annotation
                .as_ref()
                .is_some_and(|annotation| annotation.saved_marker),
            hover: inner.hover,
            hover_target: if inner.mode == EngineMode::Annotating {
                inner
                    .annotation
                    .as_ref()
                    .map(|annotation| annotation.target.clone())
            } else {
                inner.hover_target.clone()
            },
            last_export: inner.last_export.clone(),
            record_shortcut: inner.config.record_shortcut.clone(),
            annotate_shortcut: inner.config.annotate_shortcut.clone(),
            note_shortcut: inner.config.note_shortcut.clone(),
            export_language: if inner.config.export_in_chinese() {
                "zh".into()
            } else {
                "en".into()
            },
            export_dir: inner.config.export_dir.clone(),
            export_directory: inner.config.export_directory().display().to_string(),
            speech_pause_secs: inner.config.speech_pause_secs,
            config_path: crate::config::config_path().display().to_string(),
            settings_error: inner.settings_error.clone(),
            dom_timeout_ms: inner.config.dom_timeout_ms,
            capture_screenshots: inner.config.capture_screenshots,
            exclude_from_capture: inner.config.exclude_from_capture,
        }
    }

    pub fn command(&self, command: EngineCommand) {
        let mut inner = self.inner.lock();
        match command {
            EngineCommand::ToggleRecord => toggle_record(&mut inner),
            EngineCommand::Annotate => begin_or_finish_annotation(&mut inner, None),
            EngineCommand::AnnotationText(text) => {
                if let Some(annotation) = inner.annotation.as_mut() {
                    if !annotation.saved {
                        annotation.draft = text;
                    }
                }
            }
            EngineCommand::AnnotationCommit => commit_annotation(&mut inner, true),
            EngineCommand::AnnotationCancel => cancel_annotation(&mut inner),
            EngineCommand::DeleteStep(index) => {
                if let Some(session) = inner.session.as_mut() {
                    session.delete_step(index);
                }
            }
            EngineCommand::MoveStep { from, to } => {
                if let Some(session) = inner.session.as_mut() {
                    session.move_step(from, to);
                }
            }
            EngineCommand::EditNote { index, note } => {
                if let Some(session) = inner.session.as_mut() {
                    session.set_note(index, Some(note));
                }
            }
            EngineCommand::Export | EngineCommand::ExportTo(_) => {
                if let Some(session) = inner.session.as_ref() {
                    let dir = match &command {
                        EngineCommand::ExportTo(path) => path.clone(),
                        _ => inner.config.export_directory(),
                    };
                    match export_session(session, Path::new(&dir), inner.config.export_in_chinese()) {
                        Ok(paths) => {
                            inner.status = format!(
                                "Exported {} and {}",
                                paths.json.display(),
                                paths.readable.display()
                            );
                            inner.last_export = Some(paths);
                        }
                        Err(err) => inner.status = format!("Export failed: {err}"),
                    }
                }
            }
            EngineCommand::NewSession => {
                inner.session = None;
                inner.mode = EngineMode::Idle;
                inner.status = format!(
                    "Ready. Press {} to record.",
                    inner.config.record_shortcut
                );
            }
            EngineCommand::UpdateSettings(change) => {
                let mut config = inner.config.reload_for_update();
                match change {
                    SettingsChange::ExportLanguage(language) => {
                        config.export_language = if language.trim().eq_ignore_ascii_case("en") {
                            "en".into()
                        } else {
                            "zh".into()
                        };
                    }
                    SettingsChange::ExportDir(dir) => {
                        config.export_dir = dir
                            .map(|dir| dir.trim().to_string())
                            .filter(|dir| !dir.is_empty());
                    }
                    SettingsChange::SpeechPause(secs) => {
                        if secs.is_finite() {
                            config.speech_pause_secs = secs.clamp(0.4, 10.0);
                        }
                    }
                    SettingsChange::DomTimeoutMs(ms) => {
                        config.dom_timeout_ms = ms.clamp(
                            crate::config::DOM_TIMEOUT_MIN_MS,
                            crate::config::DOM_TIMEOUT_MAX_MS,
                        );
                    }
                    SettingsChange::CaptureScreenshots(on) => {
                        config.capture_screenshots = on;
                    }
                    SettingsChange::ExcludeFromCapture(on) => {
                        config.exclude_from_capture = on;
                    }
                    SettingsChange::RecordShortcut(spec) => {
                        let trimmed = spec.trim().to_string();
                        if Shortcut::is_valid_spec(&trimmed) {
                            config.record_shortcut = trimmed.to_ascii_lowercase();
                        }
                    }
                    SettingsChange::AnnotateShortcut(spec) => {
                        let trimmed = spec.trim().to_string();
                        if Shortcut::is_valid_spec(&trimmed) {
                            config.annotate_shortcut = trimmed.to_ascii_lowercase();
                        }
                    }
                    SettingsChange::NoteShortcut(spec) => {
                        let trimmed = spec.trim().to_string();
                        if Shortcut::is_valid_spec(&trimmed) {
                            config.note_shortcut = trimmed.to_ascii_lowercase();
                        }
                    }
                }
                crate::browser::set_recorded_timeout_ms(config.dom_timeout_ms);
                inner.settings_error = config.save().err().map(|err| format!("{err:#}"));
                inner.config = config;
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct EngineView {
    pub mode: EngineMode,
    pub status: String,
    pub a11y_status: String,
    pub voice_limitation: Option<String>,
    pub session: Option<RecordingSession>,
    pub annotation_draft: Option<String>,
    pub annotation_target: Option<Target>,
    pub annotation_pointer: Option<Point>,
    pub annotation_voice_active: bool,
    pub annotation_heard_voice: bool,
    pub annotation_saved: bool,
    pub annotation_saved_marker: bool,
    pub hover: Point,
    pub hover_target: Option<Target>,
    pub last_export: Option<ExportPaths>,
    pub record_shortcut: String,
    pub annotate_shortcut: String,
    pub note_shortcut: String,
    /// "zh" unless the config says "en".
    pub export_language: String,
    /// Configured export folder, or None for the default.
    pub export_dir: Option<String>,
    /// Folder exports go to when no folder is picked in the dialog.
    pub export_directory: String,
    pub speech_pause_secs: f32,
    pub config_path: String,
    /// Why the last settings change could not be written, if it failed.
    pub settings_error: Option<String>,
    pub dom_timeout_ms: u64,
    pub capture_screenshots: bool,
    pub exclude_from_capture: bool,
}

fn handle_input(
    engine: &Arc<Mutex<EngineInner>>,
    a11y: &mut dyn AccessibilityBackend,
    voice: &mut dyn VoiceBackend,
    enrich: &EnrichQueue,
    enrich_rx: &crossbeam_channel::Receiver<EnrichDone>,
    event: InputEvent,
) {
    match event {
        InputEvent::PointerMoved { point } => {
            engine.lock().hover = point;
        }
        InputEvent::Button {
            button,
            pressed,
            point,
        } => {
            if !pressed {
                return;
            }
            let cached = {
                let mut inner = engine.lock();
                inner.hover = point;
                if inner.mode != EngineMode::Recording {
                    return;
                }
                flush_typing(&mut inner);
                cached_target(&inner, point)
            };
            // Accessibility queries can message the overlay window. Do not hold
            // the engine lock while that happens, or the UI thread deadlocks in snapshot.
            let target = cached.unwrap_or_else(|| a11y.element_at(point));
            let mut inner = engine.lock();
            if inner.mode != EngineMode::Recording {
                return;
            }
            if is_own_window(&target) {
                return;
            }
            let count = double_click_count(&mut inner, button, point);
            let step = Step::new(Action::Click { button, count }, target.clone(), Some(point));
            let step_id = step.id;
            push_step(&mut inner, step);
            inner.enrich.spawn_step(step_id, target, point);
            if inner.note_chord_held {
                open_note_for_step(&mut inner, step_id);
            }
        }
        InputEvent::Scroll {
            delta_x,
            delta_y,
            point,
        } => {
            let cached = {
                let mut inner = engine.lock();
                inner.hover = point;
                if inner.mode != EngineMode::Recording {
                    return;
                }
                flush_typing(&mut inner);
                cached_target(&inner, point)
            };
            let target = cached.unwrap_or_else(|| a11y.element_at(point));
            let mut inner = engine.lock();
            if inner.mode != EngineMode::Recording {
                return;
            }
            // Precision touchpads can emit wheel messages that round to no movement.
            if delta_x == 0 && delta_y == 0 {
                return;
            }
            if is_own_window(&target) {
                return;
            }
            let step = Step::new(
                Action::Scroll { delta_x, delta_y },
                target.clone(),
                Some(point),
            );
            let step_id = step.id;
            push_step(&mut inner, step);
            inner.enrich.spawn_step(step_id, target, point);
            if inner.note_chord_held {
                open_note_for_step(&mut inner, step_id);
            }
        }
        InputEvent::Key {
            key,
            text,
            pressed,
            ctrl,
            shift,
            alt,
            meta,
        } => {
            let (record, annotate, note) = {
                let inner = engine.lock();
                (
                    Shortcut::parse(&inner.config.record_shortcut),
                    Shortcut::parse(&inner.config.annotate_shortcut),
                    Shortcut::parse(&inner.config.note_shortcut),
                )
            };
            let normalized = normalize_key(&key);
            if !pressed {
                let mut inner = engine.lock();
                inner.keys_down.remove(&normalized);
                if normalized == record.key {
                    inner.record_shortcut_held = false;
                }
                if normalized == annotate.key {
                    inner.annotate_shortcut_held = false;
                }
                // End the held note chord when the key or a required modifier lifts.
                if inner.note_chord_held
                    && note.chord_released(&normalized, ctrl, shift, alt, meta)
                {
                    inner.note_chord_held = false;
                    crate::input::set_note_chord_held(false);
                }
                return;
            }
            let repeat = {
                let mut inner = engine.lock();
                !inner.keys_down.insert(normalized.clone())
            };
            if repeat {
                let produces_text = matches!(
                    classify_key(&key, text.as_deref(), ctrl, shift, alt, meta),
                    KeyClass::Text(_)
                );
                // Holding a character key repeats typed characters. Holding any
                // other key must not create another recorded step.
                if !produces_text {
                    return;
                }
            }
            if engine.lock().mode == EngineMode::Recording {
                crate::debuglog::write(format!(
                    "key press key={key} repeat={repeat} text={text:?} ctrl={ctrl} shift={shift} alt={alt} meta={meta}"
                ));
            }
            if note.matches(ctrl, shift, alt, meta, &normalized) {
                engine.lock().note_chord_held = true;
                crate::input::set_note_chord_held(true);
                return;
            }
            if record.matches(ctrl, shift, alt, meta, &normalized) {
                let mut inner = engine.lock();
                if inner.record_shortcut_held || shortcut_repeated(inner.record_shortcut_at) {
                    return;
                }
                inner.record_shortcut_held = true;
                inner.record_shortcut_at = Some(Instant::now());
                drop(inner);
                voice.stop();
                wait_for_enrich(engine, enrich_rx, &enrich.pending);
                let mut inner = engine.lock();
                toggle_record(&mut inner);
                return;
            }
            if annotate.matches(ctrl, shift, alt, meta, &normalized) {
                {
                    let mut inner = engine.lock();
                    if inner.annotate_shortcut_held
                        || inner.annotate_shortcut_busy
                        || shortcut_repeated(inner.annotate_shortcut_at)
                    {
                        return;
                    }
                    inner.annotate_shortcut_held = true;
                    inner.annotate_shortcut_busy = true;
                    inner.annotate_shortcut_at = Some(Instant::now());
                }
                let (hover, opening, cached) = {
                    let inner = engine.lock();
                    let hover = inner.hover;
                    (
                        hover,
                        inner.mode == EngineMode::Recording,
                        cached_target(&inner, hover),
                    )
                };
                let target = cached
                    .or_else(|| engine.lock().hover_target.clone())
                    .unwrap_or_else(|| a11y.element_at(hover));
                {
                    let mut inner = engine.lock();
                    if inner.mode == EngineMode::Recording || inner.mode == EngineMode::Annotating {
                        begin_or_finish_annotation_locked(&mut inner, target.clone(), hover, voice);
                    }
                    inner.annotate_shortcut_busy = false;
                    inner.annotate_shortcut_at = Some(Instant::now());
                }
                if opening {
                    engine.lock().enrich.spawn_annotation(target, hover);
                }
                return;
            }

            let mut inner = engine.lock();
            if inner
                .suppress_confirm_until
                .is_some_and(|until| Instant::now() < until)
                && is_annotation_confirm_key(&key)
            {
                return;
            }
            if inner.mode == EngineMode::Annotating {
                handle_annotation_key(&mut inner, &key, text.as_deref(), voice);
                return;
            }
            if inner.mode != EngineMode::Recording {
                return;
            }
            // Modifier presses are not typing. Looking up the focused element here
            // stalls Alt+R and Alt+E behind a slow accessibility query.
            if is_modifier_key(&key) || is_non_action_key(&key) {
                return;
            }
            drop(inner);
            let target = typing_target_unlocked(a11y, engine);
            let mut inner = engine.lock();
            if inner.mode != EngineMode::Recording {
                return;
            }
            if is_own_window(&target) {
                return;
            }
            match classify_key(&key, text.as_deref(), ctrl, shift, alt, meta) {
                KeyClass::Text(chars) => append_typing(&mut inner, target, chars),
                KeyClass::Named(name) if is_ime_process_key(&name) => {
                    // Windows IME reports VK_PROCESSKEY while composing. That is
                    // not a finished keystroke, and recording it splits one input.
                }
                KeyClass::Named(name) => {
                    if name.eq_ignore_ascii_case("BackSpace") {
                        if let Some(buf) = inner.typing.as_mut() {
                            buf.text.pop();
                            return;
                        }
                    }
                    flush_typing(&mut inner);
                    let pointer = inner.hover;
                    let step = Step::new(
                        Action::Key {
                            key: name,
                            modifiers: modifier_list(ctrl, shift, alt, meta),
                        },
                        target.clone(),
                        Some(pointer),
                    );
                    let step_id = step.id;
                    push_step(&mut inner, step);
                    inner.enrich.spawn_step(step_id, target, pointer);
                    if inner.note_chord_held {
                        open_note_for_step(&mut inner, step_id);
                    }
                }
                KeyClass::Shortcut(chord) => {
                    flush_typing(&mut inner);
                    let pointer = inner.hover;
                    let step = Step::new(Action::Shortcut { chord }, target.clone(), Some(pointer));
                    let step_id = step.id;
                    push_step(&mut inner, step);
                    inner.enrich.spawn_step(step_id, target, pointer);
                    if inner.note_chord_held {
                        open_note_for_step(&mut inner, step_id);
                    }
                }
            }
        }
    }
}

fn tick_voice(engine: &Arc<Mutex<EngineInner>>, voice: &mut dyn VoiceBackend) {
    let pause = {
        let inner = engine.lock();
        Duration::from_secs_f32(inner.config.speech_pause_secs.max(0.4))
    };
    if let Some(text) = voice.poll_transcript() {
        let mut inner = engine.lock();
        if let Some(annotation) = inner.annotation.as_mut() {
            if !annotation.saved {
                if annotation.draft.is_empty() {
                    annotation.draft = text;
                } else {
                    annotation.draft.push(' ');
                    annotation.draft.push_str(&text);
                }
                annotation.last_voice_change = Some(Instant::now());
                annotation.heard_voice = true;
            }
        }
    }
    let should_commit = {
        let inner = engine.lock();
        inner.annotation.as_ref().is_some_and(|annotation| {
            annotation.voice_active
                && !annotation.saved
                && !annotation.draft.trim().is_empty()
                && annotation
                    .last_voice_change
                    .is_some_and(|t| t.elapsed() >= pause)
        })
    };
    if should_commit {
        voice.stop();
        commit_annotation(&mut engine.lock(), true);
    }
    let listening = {
        let inner = engine.lock();
        inner.annotation.as_ref().is_some_and(|annotation| {
            annotation.voice_active && !annotation.saved
        })
    };
    if !listening {
        voice.stop();
    }
}

fn tick_pointer(engine: &Arc<Mutex<EngineInner>>, a11y: &mut dyn AccessibilityBackend) {
    let mode = engine.lock().mode;
    if !matches!(mode, EngineMode::Recording | EngineMode::Annotating) {
        return;
    }
    if let Some(point) = a11y.pointer_position() {
        engine.lock().hover = point;
    }
}

fn request_hover(engine: &Arc<Mutex<EngineInner>>, hover_req: &crossbeam_channel::Sender<Point>) {
    let sample = {
        let mut inner = engine.lock();
        if inner.mode != EngineMode::Recording {
            return;
        }
        let hover = inner.hover;
        let has_target = inner.hover_target.is_some();
        // Poll about every 33 ms when the pointer moves. Same-point
        // rechecks wait ~250 ms once a target is known, so hit-testing is not
        // hammered while the pointer rests.
        let stale = inner.last_hover_sample.is_none_or(|(when, point)| {
            if point != hover {
                when.elapsed() >= Duration::from_millis(33)
            } else if has_target {
                when.elapsed() >= Duration::from_millis(250)
            } else {
                when.elapsed() >= Duration::from_millis(33)
            }
        });
        if !stale {
            return;
        }
        // Mark the sample time now so a slow hit-test is not requested every frame.
        inner.last_hover_sample = Some((Instant::now(), hover));
        hover
    };
    let _ = hover_req.send(sample);
}

fn drain_hover(engine: &Arc<Mutex<EngineInner>>, hover_res: &crossbeam_channel::Receiver<(Point, Target)>) {
    // Apply every completed sample that still matches the current pointer, in
    // order. A late DOM enrichment must not overwrite a newer accessibility hit
    // after the pointer has moved, but while the pointer rests the newest
    // matching result (a11y, then DOM) should win.
    let mut results = Vec::new();
    while let Ok(result) = hover_res.try_recv() {
        results.push(result);
    }
    if results.is_empty() {
        return;
    }
    let mut inner = engine.lock();
    if inner.mode != EngineMode::Recording {
        return;
    }
    for (sample, target) in results {
        // Ignore a result for a point the pointer has already left.
        if (inner.hover.x - sample.x).abs() > 12 || (inner.hover.y - sample.y).abs() > 12 {
            continue;
        }
        inner.hover_target = if target.reliability == crate::model::Reliability::Low
            && target.bounds.is_none()
        {
            None
        } else {
            Some(target)
        };
        inner.last_hover_sample = Some((Instant::now(), sample));
    }
}

fn tick_annotation_hold(engine: &Arc<Mutex<EngineInner>>) {
    let mut inner = engine.lock();
    let due = inner.annotation.as_ref().is_some_and(|annotation| {
        annotation.saved
            && annotation
                .saved_at
                .is_some_and(|started| started.elapsed() >= ANNOTATION_CONFIRM_HOLD)
    });
    if due {
        finish_annotation_hold(&mut inner);
    }
}

fn toggle_record(inner: &mut EngineInner) {
    match inner.mode {
        EngineMode::Idle | EngineMode::Review => {
            inner.session = Some(RecordingSession::new(std::env::consts::OS));
            inner.typing = None;
            inner.annotation = None;
            inner.mode = EngineMode::Recording;
            crate::input::set_recording_active(true);
            inner.hover_target = None;
            inner.last_hover_sample = None;
            inner.status = "Recording. Operate normally. Annotation shortcut adds a note.".into();
            crate::input::set_annotation_capture(false);
        }
        EngineMode::Recording | EngineMode::Annotating => {
            flush_typing(inner);
            if inner.mode == EngineMode::Annotating {
                if inner.annotation.as_ref().is_some_and(|annotation| annotation.saved) {
                    finish_annotation_hold(inner);
                } else {
                    commit_annotation(inner, false);
                }
            }
            crate::input::set_annotation_capture(false);
            if let Some(session) = inner.session.as_mut() {
                session.steps = merge_consecutive_typing(std::mem::take(&mut session.steps));
                session.finish();
            }
            inner.mode = EngineMode::Review;
            crate::input::set_recording_active(false);
            crate::input::discard_deferred_click();
            inner.status = "Recording stopped. Review, edit, then export.".into();
        }
    }
}

fn begin_or_finish_annotation(
    inner: &mut EngineInner,
    resolved: Option<(Target, Point)>,
) {
    if inner.mode == EngineMode::Annotating {
        if inner.annotation.as_ref().is_some_and(|annotation| annotation.saved) {
            return;
        }
        commit_annotation(inner, true);
        return;
    }
    if inner.mode != EngineMode::Recording {
        return;
    }
    let (target, pointer) = resolved.unwrap_or_else(|| {
        (
            Target::unavailable("annotation requested before hover was resolved", Some(inner.hover)),
            inner.hover,
        )
    });
    flush_typing(inner);
    inner.annotation = Some(AnnotationState {
        target,
        pointer,
        draft: String::new(),
        last_voice_change: None,
        voice_active: false,
        heard_voice: false,
        saved: false,
        saved_marker: false,
        saved_at: None,
        step_id: None,
    });
    inner.mode = EngineMode::Annotating;
    inner.status = "Annotation: type a note and press Enter, or speak. Empty confirm stores a marker.".into();
    crate::input::set_annotation_capture(true);
}

fn begin_or_finish_annotation_locked(
    inner: &mut EngineInner,
    target: Target,
    pointer: Point,
    voice: &mut dyn VoiceBackend,
) {
    if inner.mode == EngineMode::Annotating {
        if inner.annotation.as_ref().is_some_and(|annotation| annotation.saved) {
            return;
        }
        voice.stop();
        commit_annotation(inner, true);
        return;
    }
    begin_or_finish_annotation(inner, Some((target, pointer)));
    crate::input::set_annotation_capture(inner.mode == EngineMode::Annotating);
    match voice.start() {
        VoiceStart::Listening => {
            if let Some(annotation) = inner.annotation.as_mut() {
                annotation.voice_active = true;
            }
        }
        VoiceStart::Unavailable { reason } => {
            inner.voice_limitation = Some(reason);
        }
    }
}

fn handle_annotation_key(
    inner: &mut EngineInner,
    key: &str,
    text: Option<&str>,
    voice: &mut dyn VoiceBackend,
) {
    let normalized = normalize_key(key);
    if inner.annotation.as_ref().is_some_and(|annotation| annotation.saved) {
        if normalized == "escape" {
            finish_annotation_hold(inner);
        }
        return;
    }
    if normalized == "escape" {
        voice.stop();
        cancel_annotation(inner);
        return;
    }
    if normalized == "return" || normalized == "kp_enter" {
        voice.stop();
        commit_annotation(inner, true);
        return;
    }
    if is_modifier_key(key) {
        return;
    }
    if normalized == "backspace" {
        if let Some(annotation) = inner.annotation.as_mut() {
            annotation.draft.pop();
        }
        return;
    }
    // The annotation popup can fail to take focus, so the global hook owns
    // typed note text. The UI displays that draft and does not insert again.
    if let Some(text) = text {
        if text.chars().all(|ch| !ch.is_control()) {
            if let Some(annotation) = inner.annotation.as_mut() {
                annotation.draft.push_str(text);
            }
        }
    }
}

fn is_annotation_confirm_key(key: &str) -> bool {
    matches!(
        normalize_key(key).as_str(),
        "return" | "kp_enter" | "escape"
    )
}

fn is_modifier_key(key: &str) -> bool {
    matches!(
        normalize_key(key).as_str(),
        "control_l"
            | "control_r"
            | "control"
            | "ctrl"
            | "shift_l"
            | "shift_r"
            | "shift"
            | "alt_l"
            | "alt_r"
            | "alt"
            | "meta_l"
            | "meta_r"
            | "super_l"
            | "super_r"
            | "super"
            | "iso_level3_shift"
    )
}



fn open_note_for_step(inner: &mut EngineInner, step_id: Uuid) {
    if inner.mode != EngineMode::Recording {
        return;
    }
    let Some(step) = inner
        .session
        .as_ref()
        .and_then(|session| session.steps.iter().find(|step| step.id == step_id))
    else {
        return;
    };
    let target = step.target.clone();
    let pointer = step.pointer.unwrap_or(inner.hover);
    inner.annotation = Some(AnnotationState {
        target,
        pointer,
        draft: String::new(),
        last_voice_change: None,
        voice_active: false,
        heard_voice: false,
        saved: false,
        saved_marker: false,
        saved_at: None,
        step_id: Some(step_id),
    });
    inner.mode = EngineMode::Annotating;
    inner.status = "Annotation: type a note and press Enter, or speak.".into();
    crate::input::set_annotation_capture(true);
}

fn commit_annotation(inner: &mut EngineInner, confirm: bool) {
    if inner.annotation.as_ref().is_some_and(|annotation| annotation.saved) {
        return;
    }
    let Some(annotation) = inner.annotation.as_mut() else {
        if inner.mode == EngineMode::Annotating {
            inner.mode = EngineMode::Recording;
        }
        return;
    };
    let note = annotation.draft.trim().to_string();
    let marker = note.is_empty();
    let target = annotation.target.clone();
    let pointer = annotation.pointer;
    let for_step = annotation.step_id;
    if let Some(step_id) = for_step {
        if let Some(step) = inner.session.as_mut().and_then(|session| {
            session.steps.iter_mut().find(|step| step.id == step_id)
        }) {
            if !note.is_empty() {
                step.note = Some(note);
            }
        }
        if confirm {
            annotation.saved = true;
            annotation.saved_marker = false;
            annotation.saved_at = Some(Instant::now());
            annotation.voice_active = false;
            inner.status = "Note saved.".into();
            return;
        }
        inner.annotation = None;
        inner.mode = EngineMode::Recording;
        inner.status = "Recording.".into();
        inner.suppress_confirm_until = Some(Instant::now() + Duration::from_millis(450));
        crate::input::set_annotation_capture(false);
        crate::input::release_deferred_click();
        return;
    }
    let mut step = Step::new(Action::Marker, target, Some(pointer));
    if marker {
        step.marker = true;
        step.note = Some("this matters".into());
    } else {
        step.marker = true;
        step.note = Some(note);
        step.action = Action::Marker;
    }
    if confirm {
        annotation.saved = true;
        annotation.saved_marker = marker;
        annotation.saved_at = Some(Instant::now());
        annotation.voice_active = false;
        push_step(inner, step);
        inner.status = if marker {
            "Marker saved.".into()
        } else {
            "Note saved.".into()
        };
        return;
    }
    inner.annotation = None;
    push_step(inner, step);
    inner.mode = EngineMode::Recording;
    inner.status = "Recording.".into();
    inner.suppress_confirm_until = Some(Instant::now() + Duration::from_millis(450));
    crate::input::set_annotation_capture(false);
}

fn finish_annotation_hold(inner: &mut EngineInner) {
    let release = inner
        .annotation
        .as_ref()
        .is_some_and(|annotation| annotation.step_id.is_some() && annotation.saved);
    inner.annotation = None;
    if release {
        crate::input::release_deferred_click();
    }
    if inner.mode == EngineMode::Annotating {
        inner.mode = EngineMode::Recording;
        inner.status = "Recording.".into();
        inner.suppress_confirm_until = Some(Instant::now() + Duration::from_millis(450));
    }
    crate::input::set_annotation_capture(false);
}

fn cancel_annotation(inner: &mut EngineInner) {
    if inner.annotation.as_ref().is_some_and(|annotation| annotation.saved) {
        finish_annotation_hold(inner);
        return;
    }
    if inner
        .annotation
        .as_ref()
        .is_some_and(|annotation| annotation.step_id.is_some())
    {
        crate::input::discard_deferred_click();
    }
    inner.annotation = None;
    if inner.mode == EngineMode::Annotating {
        inner.mode = EngineMode::Recording;
        inner.status = "Annotation cancelled.".into();
        inner.suppress_confirm_until = Some(Instant::now() + Duration::from_millis(450));
    }
    crate::input::set_annotation_capture(false);
}

fn typing_target_unlocked(
    a11y: &mut dyn AccessibilityBackend,
    engine: &Arc<Mutex<EngineInner>>,
) -> Target {
    let (hover, last) = {
        let inner = engine.lock();
        let last = inner.session.as_ref().and_then(|session| {
            session.steps.last().and_then(|step| {
                if step.target.reliability != crate::model::Reliability::Low
                    && !is_own_window(&step.target)
                {
                    Some(step.target.clone())
                } else {
                    None
                }
            })
        });
        (inner.hover, last)
    };
    if let Some(focused) = a11y.focused_element() {
        if focused.reliability != crate::model::Reliability::Low
            && focused.role.as_deref() != Some("window")
            && !is_own_window(&focused)
        {
            return focused;
        }
    }
    if let Some(last) = last {
        return last;
    }
    a11y.element_at(hover)
}

#[allow(dead_code)]
fn typing_target(a11y: &mut dyn AccessibilityBackend, inner: &EngineInner) -> Target {
    if let Some(focused) = a11y.focused_element() {
        if focused.reliability != crate::model::Reliability::Low
            && focused.role.as_deref() != Some("window")
        {
            return focused;
        }
    }
    if let Some(session) = inner.session.as_ref() {
        if let Some(last) = session.steps.last() {
            if last.target.reliability != crate::model::Reliability::Low {
                return last.target.clone();
            }
        }
    }
    a11y.element_at(inner.hover)
}

fn append_typing(inner: &mut EngineInner, target: Target, chars: String) {
    if inner.note_chord_held {
        inner.typing_wants_note = true;
    }
    let (text, redacted) = redact_typed_text(&target, &chars);
    if let Some(buf) = inner.typing.as_mut() {
        if buf.target.same_typing_field(&target) && buf.redacted == redacted {
            if !redacted {
                buf.text.push_str(&text);
            }
            return;
        }
        flush_typing(inner);
    }
    inner.typing = Some(TypingBuffer {
        target,
        text: if redacted { String::new() } else { text },
        redacted,
        pointer: Some(inner.hover),
    });
}

fn flush_typing(inner: &mut EngineInner) {
    let Some(buf) = inner.typing.take() else {
        return;
    };
    if buf.text.is_empty() && !buf.redacted {
        return;
    }
    let mut target = buf.target;
    if is_secure_target(&target) {
        target.secure = true;
        target.value = None;
    }
    let point = buf.pointer.unwrap_or(inner.hover);
    let step = Step::new(
        Action::Type {
            text: if buf.redacted {
                String::new()
            } else {
                buf.text
            },
            redacted: buf.redacted,
        },
        target.clone(),
        buf.pointer,
    );
    let step_id = step.id;
    push_step(inner, step);
    inner.enrich.spawn_step(step_id, target, point);
    if inner.typing_wants_note {
        inner.typing_wants_note = false;
        open_note_for_step(inner, step_id);
    }
}

fn push_step(inner: &mut EngineInner, mut step: Step) {
    if inner.config.capture_screenshots {
        crate::capture::attach_step_images(&mut step);
    }
    if let Some(session) = inner.session.as_mut() {
        session.steps.push(step);
    }
}

fn double_click_count(inner: &mut EngineInner, button: MouseButton, point: Point) -> u8 {
    let now = Instant::now();
    let count = if let Some((when, prev_button, prev_point)) = inner.last_click {
        if prev_button == button
            && now.duration_since(when) < Duration::from_millis(400)
            && (prev_point.x - point.x).abs() <= 4
            && (prev_point.y - point.y).abs() <= 4
        {
            2
        } else {
            1
        }
    } else {
        1
    };
    inner.last_click = Some((now, button, point));
    count
}

fn coarse_web_container(target: &Target) -> bool {
    let role = target.role.as_deref().unwrap_or("").to_ascii_lowercase();
    matches!(
        role.as_str(),
        "document"
            | "pane"
            | "window"
            | "client"
            | "group"
            | "custom"
            | "web area"
            | "rootwebarea"
            | "section"
            | "article"
            | "panel"
            | "filler"
            | "scroll pane"
            | "text frame"
            | "landing"
            | "webpage"
    ) || target.bounds.is_some_and(|bounds| bounds.area() > 200_000)
}

fn is_own_window(target: &Target) -> bool {
    target.process_id == Some(std::process::id())
        || target
            .process_name
            .as_deref()
            .map(|n| n.eq_ignore_ascii_case("uni-recorder") || n.eq_ignore_ascii_case("uni-recorder.exe"))
            .unwrap_or(false)
        || target
            .window_title
            .as_deref()
            .map(|title| title.starts_with("Uni-Recorder"))
            .unwrap_or(false)
}

fn normalize_key(key: &str) -> String {
    key.trim().to_ascii_lowercase().replace("control_l", "ctrl").replace("control_r", "ctrl")
}

fn modifier_list(ctrl: bool, shift: bool, alt: bool, meta: bool) -> Vec<String> {
    let mut out = Vec::new();
    if ctrl {
        out.push("Ctrl".into());
    }
    if shift {
        out.push("Shift".into());
    }
    if alt {
        out.push("Alt".into());
    }
    if meta {
        out.push("Meta".into());
    }
    out
}

/// Headless helper used by tests: apply merge and stamp end time.
pub fn finalize_steps(session: &mut RecordingSession) {
    session.steps = merge_consecutive_typing(std::mem::take(&mut session.steps));
    session.ended_at = Some(Utc::now());
}

fn is_ime_process_key(name: &str) -> bool {
    name.eq_ignore_ascii_case("vk_E5") || name.eq_ignore_ascii_case("Process")
}

/// Keys that change keyboard state but are not an operation on the page.
fn is_non_action_key(key: &str) -> bool {
    matches!(
        normalize_key(key).as_str(),
        "vk_14" | "vk_90" | "vk_91" | "vk_15" | "vk_19" | "vk_1c" | "vk_1d" | "vk_1f"
            | "capslock" | "numlock" | "scrolllock"
    )
}
