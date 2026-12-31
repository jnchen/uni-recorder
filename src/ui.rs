use crate::motion::{self, Spring, Timed, EASE_EMPHASIZED, EASE_STANDARD};
use egui_skin::style::{current_slots, paint_field, paint_rounded, FieldVisual};
use egui_skin::{Badge, Button, ButtonVariant, Card, ControlSize, Input, Intent, Kbd, Mode, Segmented, SortableList, SortableRow, Switch, Tag, ThemeId};
use eframe::egui::{
    self, Align, Align2, Color32, FontData, FontDefinitions, FontFamily, FontId,
    Frame, Margin, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2, ViewportBuilder,
    ViewportCommand,
};
use uni_recorder::engine::{Engine, EngineCommand, EngineMode, EngineView, SettingsChange};
use uni_recorder::model::{Action, Bounds, MouseButton, Point, Reliability, Step, Target};
use std::sync::Arc;

thread_local! {
    static SKIN: std::cell::Cell<Option<egui_skin::Tokens>> = const { std::cell::Cell::new(None) };
}

/// Cache the tokens egui-skin is painting with this frame so the custom
/// drawing helpers can read them without threading a context through.
fn remember_skin(ctx: &egui::Context) {
    let tokens = egui_skin::painted_tokens(ctx);
    SKIN.with(|skin| skin.set(Some(tokens)));
}

fn skin() -> egui_skin::Tokens {
    SKIN.with(|skin| skin.get()).unwrap_or_else(|| {
        egui_skin::all_themes()
            .into_iter()
            .find(|(id, mode, _)| *id == ThemeId::Shadcn && *mode == Mode::Light)
            .map(|(_, _, tokens)| tokens)
            .unwrap_or_else(egui_skin::Tokens::neutral_light)
    })
}

fn c_bg() -> Color32 { skin().color.bg_subtle }
fn c_surface() -> Color32 { skin().color.bg_elevated }
fn c_field() -> Color32 { skin().color.bg }
fn c_line() -> Color32 { skin().color.border }
fn c_text() -> Color32 { skin().color.fg }
fn c_muted() -> Color32 { skin().color.fg_muted }
fn c_accent() -> Color32 { skin().color.brand }
fn c_ok() -> Color32 { skin().color.success }
fn c_xpath() -> Color32 { skin().color.fg_secondary }

fn approach(current: f32, target: f32, dt: f32) -> f32 {
    let duration = skin().motion.fast_secs().max(0.001);
    let step = (dt / duration).clamp(0.0, 1.0);
    current + (target - current) * step
}

const IDLE_SIZE: Vec2 = Vec2::new(440.0, 468.0);
const REVIEW_SIZE: Vec2 = Vec2::new(860.0, 640.0);
const COMPANION: f32 = 54.0;
const PAPER: Color32 = Color32::from_rgb(246, 214, 168);
const PAPER_EDGE: Color32 = Color32::from_rgb(176, 122, 72);
const PAPER_FOLD: Color32 = Color32::from_rgb(255, 236, 210);
const INK: Color32 = Color32::from_rgb(42, 32, 28);
const PLACEHOLDER: &str = "输入备注，或说话";

#[derive(Clone, Copy, PartialEq, Eq)]
enum CompanionMood {
    Idle,
    Listening,
    Saved,
}

pub struct RecorderApp {
    engine: Arc<Engine>,
    review_notes: Vec<String>,
    last_mode: Option<EngineMode>,
    styled: bool,
    follow_x: Spring,
    follow_y: Spring,
    highlight: Option<Rect>,
    hover_key: String,
    pending_hover_key: String,
    pending_hover_at: f64,
    chip_appear: Option<Timed>,
    shown_count: usize,
    count_from: usize,
    count_anim: Option<Timed>,
    last_time: f64,
    restore_frames: u8,
    annotate_seen: bool,
    input_focus: f32,
    preview_path: Option<String>,
    /// Settings page is open. It is drawn over idle or review in the same window,
    /// and 返回 goes back to whichever of those is current, keeping the session.
    settings_open: bool,
    settings_dir: String,
    settings_pause: String,
    settings_timeout: String,
    settings_screenshots: bool,
    settings_exclude_from_capture: bool,
    last_applied_exclude_from_capture: Option<bool>,
    settings_language: String,
    settings_record: String,
    settings_annotate: String,
    settings_note: String,
    settings_input_error: Option<String>,
    shot_textures: std::collections::HashMap<String, egui::TextureHandle>,
}

impl RecorderApp {
    pub fn new(engine: Arc<Engine>) -> Self {
        Self {
            engine,
            review_notes: Vec::new(),
            last_mode: None,
            styled: false,
            follow_x: Spring::new(80.0),
            follow_y: Spring::new(80.0),
            highlight: None,
            hover_key: String::new(),
            pending_hover_key: String::new(),
            pending_hover_at: 0.0,
            chip_appear: None,
            shown_count: 0,
            count_from: 0,
            count_anim: None,
            last_time: 0.0,
            restore_frames: 0,
            annotate_seen: false,
            input_focus: 0.0,
            preview_path: None,
            settings_open: false,
            settings_dir: String::new(),
            settings_pause: String::new(),
            settings_timeout: String::new(),
            settings_screenshots: true,
            settings_exclude_from_capture: false,
            last_applied_exclude_from_capture: None,
            settings_language: "zh".into(),
            settings_record: "alt+r".into(),
            settings_annotate: "alt+e".into(),
            settings_note: "f8".into(),
            settings_input_error: None,
            shot_textures: std::collections::HashMap::new(),
        }
    }

    fn ensure_style(&mut self, ctx: &egui::Context) {
        // egui-skin owns the visuals: shadcn light keeps the light gray/white
        // surfaces, and its visuals already drop window and popup shadows.
        egui_skin::apply_theme(ctx, ThemeId::Shadcn, Mode::Light);
        remember_skin(ctx);
        if self.styled {
            return;
        }
        self.styled = true;
        // shadcn paints the default button as a filled dark button. Keep the
        // recorder's quieter secondary buttons: white fill, thin border.
        egui_skin::install_slot_override(
            ctx,
            egui_skin::SlotOverride::new().button_paint(|base, tokens, visual| {
                let mut paint = base.button_paint(tokens, visual);
                if visual.variant == ButtonVariant::Default {
                    paint.fill = if visual.enabled && (visual.hovered || visual.pressed) {
                        tokens.color.bg_sunken
                    } else {
                        tokens.color.bg_elevated
                    };
                    paint.border = tokens.color.border;
                    paint.border_width = 1.0;
                    paint.text = if visual.enabled {
                        tokens.color.fg
                    } else {
                        tokens.color.fg_muted
                    };
                }
                paint
            }),
        );
        ctx.style_mut(|style| {
            style.spacing.window_margin = Margin::same(0);
        });
    }

    fn sync_window(&mut self, ctx: &egui::Context, mode: EngineMode) {
        if self.last_mode == Some(mode) {
            if self.restore_frames > 0
                && matches!(mode, EngineMode::Idle | EngineMode::Review)
            {
                self.restore_frames -= 1;
                self.restore_window(ctx, mode);
            }
            return;
        }
        let previous = self.last_mode;
        self.last_mode = Some(mode);
        let leaving_overlay = matches!(
            previous,
            Some(EngineMode::Recording | EngineMode::Annotating)
        );
        match mode {
            EngineMode::Idle | EngineMode::Review => {
                if leaving_overlay {
                    self.restore_frames = 12;
                }
                self.restore_window(ctx, mode);
            }
            EngineMode::Recording | EngineMode::Annotating => {
                self.restore_frames = 0;
                // Keep the recording indicator in a small window that follows the
                // pointer. A transparent window covering the whole desktop flashes
                // on Windows, and if it stops responding it blocks every app under it.
                ctx.send_viewport_cmd(ViewportCommand::Decorations(false));
                ctx.send_viewport_cmd(ViewportCommand::Resizable(false));
                ctx.send_viewport_cmd(ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                ctx.send_viewport_cmd(ViewportCommand::MousePassthrough(true));
                ctx.send_viewport_cmd(ViewportCommand::Title(
                    if mode == EngineMode::Annotating {
                        "Uni-Recorder — 标注".into()
                    } else {
                        "Uni-Recorder — 录制中".into()
                    },
                ));
            }
        }
    }

    fn restore_window(&self, ctx: &egui::Context, mode: EngineMode) {
        let size = if mode == EngineMode::Review {
            REVIEW_SIZE
        } else {
            IDLE_SIZE
        };
        let title = if mode == EngineMode::Review {
            "Uni-Recorder — 复核"
        } else {
            "Uni-Recorder"
        };
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
        ctx.send_viewport_cmd(ViewportCommand::MousePassthrough(false));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(egui::WindowLevel::Normal));
        ctx.send_viewport_cmd(ViewportCommand::Decorations(true));
        ctx.send_viewport_cmd(ViewportCommand::Resizable(true));
        ctx.send_viewport_cmd(ViewportCommand::Title(title.into()));
    }
}

impl eframe::App for RecorderApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        match self.last_mode {
            Some(EngineMode::Recording | EngineMode::Annotating) => [0.0, 0.0, 0.0, 0.0],
            _ => {
                let [r, g, b, _] = c_bg().to_normalized_gamma_f32();
                [r, g, b, 1.0]
            }
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input(|input| input.viewport().close_requested()) {
            std::process::exit(0);
        }
        self.ensure_style(ctx);
        let view = self.engine.snapshot();
        let animated = true;
        ctx.request_repaint_after(std::time::Duration::from_millis(if animated { 16 } else { 50 }));
        self.sync_window(ctx, view.mode);
        let recording_or_annotating =
            matches!(view.mode, EngineMode::Recording | EngineMode::Annotating);
        if self.last_applied_exclude_from_capture != Some(view.exclude_from_capture)
            || (view.exclude_from_capture && recording_or_annotating)
        {
            apply_capture_exclusion(view.exclude_from_capture);
            self.last_applied_exclude_from_capture = Some(view.exclude_from_capture);
        }
        if !matches!(view.mode, EngineMode::Recording | EngineMode::Annotating) {
            uni_recorder::highlight::hide_border();
        }
        if matches!(view.mode, EngineMode::Recording | EngineMode::Annotating) {
            self.settings_open = false;
        }
        if self.settings_open && matches!(view.mode, EngineMode::Idle | EngineMode::Review) {
            self.settings(ctx, &view);
            return;
        }
        match view.mode {
            EngineMode::Idle => self.idle(ctx, &view),
            EngineMode::Recording | EngineMode::Annotating => self.overlay(ctx, &view),
            EngineMode::Review => self.review(ctx, &view),
        }
    }
}

impl RecorderApp {
    fn idle(&mut self, ctx: &egui::Context, view: &EngineView) {
        let time = ctx.input(|input| input.time) as f32;
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(c_bg()).inner_margin(Margin::same(skin().space.lg as i8)))
            .show(ctx, |ui| {
                Card::show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(64.0), Sense::hover());
                            paint_companion(
                                ui.painter(),
                                rect,
                                CompanionMood::Idle,
                                time,
                                Vec2::ZERO,
                            );
                            ui.add_space(skin().space.md);
                            ui.vertical(|ui| {
                                ui.add_space(skin().space.sm);
                                ui.label(semibold("Uni-Recorder", skin().font.xl, c_text()));
                                ui.label(
                                    RichText::new("指向元素，角色跟着指针。")
                                        .size(skin().font.sm)
                                        .color(c_muted()),
                                );
                            });
                        });
                        ui.add_space(skin().space.lg);
                        shortcut_row(ui, &view.record_shortcut, "开始或停止录制");
                        ui.add_space(skin().space.sm);
                        shortcut_row(ui, &view.annotate_shortcut, "标注指针下的元素");
                        ui.add_space(skin().space.sm);
                        shortcut_row(ui, &view.note_shortcut, "按住并操作，给这次操作加备注");
                        ui.add_space(skin().space.md);
                        ui.label(
                            RichText::new(display_a11y(&view.a11y_status))
                                .size(skin().font.xs)
                                .color(c_text()),
                        );
                        ui.add_space(skin().space.xs);
                        let voice = view
                            .voice_limitation
                            .as_deref()
                            .map(display_voice)
                            .unwrap_or_else(|| "可以使用语音备注。".into());
                        ui.label(RichText::new(voice).size(skin().font.xs).color(c_muted()));
                        ui.add_space(skin().space.lg);
                        let width = ui.available_width();
                        let start = ui.add(
                            Button::primary("开始录制")
                                .size(ControlSize::Lg)
                                .min_width(width),
                        );
                        if start.clicked() {
                            self.engine.command(EngineCommand::ToggleRecord);
                        }
                        ui.add_space(skin().space.sm);
                        let settings = ui.add(Button::new("设置").min_width(width));
                        if settings.clicked() {
                            self.open_settings(view);
                        }
                        ui.add_space(skin().space.sm);
                        ui.label(
                            RichText::new(display_status(&view.status))
                                .size(skin().font.xs)
                                .color(c_muted()),
                        );
                        ui.add_space(skin().space.xs);
                    });
            });
    }

    fn open_settings(&mut self, view: &EngineView) {
        self.settings_open = true;
        self.settings_language = view.export_language.clone();
        self.settings_dir = view.export_dir.clone().unwrap_or_default();
        self.settings_pause = format_number(view.speech_pause_secs);
        self.settings_timeout = view.dom_timeout_ms.to_string();
        self.settings_screenshots = view.capture_screenshots;
        self.settings_exclude_from_capture = view.exclude_from_capture;
        self.settings_record = view.record_shortcut.clone();
        self.settings_annotate = view.annotate_shortcut.clone();
        self.settings_note = view.note_shortcut.clone();
        self.settings_input_error = None;
    }

    fn settings(&mut self, ctx: &egui::Context, view: &EngineView) {
        // Values changed elsewhere (for example by editing the file) show up
        // unless the matching field is being edited.
        self.settings_language = view.export_language.clone();
        self.settings_screenshots = view.capture_screenshots;
        self.settings_exclude_from_capture = view.exclude_from_capture;
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(c_bg()).inner_margin(Margin::same(skin().space.lg as i8)))
            .show(ctx, |ui| {
                ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                egui::ScrollArea::vertical()
                    .id_salt("settings")
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(
                        egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
                    )
                    .show(ui, |ui| {
                        Card::show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(semibold("设置", skin().font.xl, c_text()));
                                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                    if ui.add(Button::new("返回").min_width(72.0)).clicked() {
                                        self.commit_settings_fields(view);
                                        self.settings_open = false;
                                    }
                                });
                            });
                            ui.add_space(skin().space.md);

                            settings_label(ui, "导出语言", "导出的提示词和步骤说明使用的语言。");
                            let mut language = self.settings_language.clone();
                            ui.add(Segmented::new(
                                &mut language,
                                [("zh".to_string(), "中文"), ("en".to_string(), "English")],
                            ));
                            if language != self.settings_language {
                                self.settings_language = language.clone();
                                self.engine.command(EngineCommand::UpdateSettings(
                                    SettingsChange::ExportLanguage(language),
                                ));
                            }
                            ui.label(
                                RichText::new(if self.settings_language == "en" {
                                    "当前：English"
                                } else {
                                    "当前：中文"
                                })
                                .size(skin().font.xs)
                                .color(c_muted()),
                            );
                            ui.add_space(skin().space.md);

                            settings_label(
                                ui,
                                "网页插件等待时间",
                                "记录点击或标注时，等待浏览器插件返回网页元素选择器的毫秒数。默认 5000。悬停拾取的等待时间不受影响。",
                            );
                            let timeout = ui.add(
                                Input::new(&mut self.settings_timeout)
                                    .suffix("毫秒")
                                    .desired_width(160.0),
                            );
                            if timeout.lost_focus() {
                                self.commit_timeout(view);
                            }
                            ui.add_space(skin().space.md);

                            settings_label(
                                ui,
                                "记录截图",
                                "关闭后，新记录的步骤不再截取桌面和组件截图，导出里也不列出截图。默认开启。",
                            );
                            let mut shots = self.settings_screenshots;
                            let label = if shots { "开启" } else { "关闭" };
                            if ui.add(Switch::new(&mut shots, label)).changed() {
                                self.settings_screenshots = shots;
                                self.engine.command(EngineCommand::UpdateSettings(
                                    SettingsChange::CaptureScreenshots(shots),
                                ));
                            }
                            ui.add_space(skin().space.md);

                            settings_label(
                                ui,
                                "截图/录屏时隐藏本程序窗口",
                                "开启后，系统截图、录屏（如 Win+Shift+R）以及自动截图不会拍到本程序的悬浮条、高亮框和复核窗口。切换后立即生效，默认关闭。",
                            );
                            let mut exclude = self.settings_exclude_from_capture;
                            let exclude_label = if exclude { "开启" } else { "关闭" };
                            if ui.add(Switch::new(&mut exclude, exclude_label)).changed() {
                                self.settings_exclude_from_capture = exclude;
                                apply_capture_exclusion(exclude);
                                self.last_applied_exclude_from_capture = Some(exclude);
                                self.engine.command(EngineCommand::UpdateSettings(
                                    SettingsChange::ExcludeFromCapture(exclude),
                                ));
                            }
                            ui.add_space(skin().space.md);

                            settings_label(
                                ui,
                                "语音停顿",
                                "说话停止多少秒后保存语音备注。范围 0.4 到 10 秒。",
                            );
                            let pause = ui.add(
                                Input::new(&mut self.settings_pause)
                                    .suffix("秒")
                                    .desired_width(160.0),
                            );
                            if pause.lost_focus() {
                                self.commit_pause(view);
                            }
                            ui.add_space(skin().space.md);

                            settings_label(
                                ui,
                                "导出文件夹",
                                "留空使用默认文件夹。复核时点“导出”仍会先让你选择文件夹。",
                            );
                            ui.horizontal(|ui| {
                                let browse_w = 72.0;
                                let width = (ui.available_width() - browse_w - skin().space.sm).max(120.0);
                                let dir = ui.add(
                                    Input::new(&mut self.settings_dir)
                                        .placeholder(view.export_directory.clone())
                                        .desired_width(width),
                                );
                                if dir.lost_focus() {
                                    self.commit_dir(view);
                                }
                                if ui.add(Button::new("浏览").min_width(browse_w)).clicked() {
                                    if let Some(folder) = rfd::FileDialog::new()
                                        .set_title("选择导出文件夹")
                                        .pick_folder()
                                    {
                                        self.settings_dir = folder.display().to_string();
                                        self.commit_dir(view);
                                    }
                                }
                            });
                            ui.label(
                                RichText::new(format!("当前导出到：{}", view.export_directory))
                                    .size(skin().font.xs)
                                    .color(c_muted()),
                            );
                            ui.add_space(skin().space.md);

                            settings_label(
                                ui,
                                "快捷键",
                                "修改后立即生效，无需重启。格式如 alt+r、ctrl+alt+n、f8。修饰键用 + 连接。",
                            );
                            ui.label(
                                RichText::new("开始或停止录制")
                                    .size(skin().font.sm)
                                    .color(c_text()),
                            );
                            let record = ui.add(
                                Input::new(&mut self.settings_record).desired_width(220.0),
                            );
                            if record.lost_focus() {
                                self.commit_shortcut(
                                    "record",
                                    view.record_shortcut.clone(),
                                );
                            }
                            ui.add_space(skin().space.sm);
                            ui.label(
                                RichText::new("标注指针下的元素")
                                    .size(skin().font.sm)
                                    .color(c_text()),
                            );
                            let annotate = ui.add(
                                Input::new(&mut self.settings_annotate).desired_width(220.0),
                            );
                            if annotate.lost_focus() {
                                self.commit_shortcut(
                                    "annotate",
                                    view.annotate_shortcut.clone(),
                                );
                            }
                            ui.add_space(skin().space.sm);
                            ui.label(
                                RichText::new("按住并操作，给这次操作加备注")
                                    .size(skin().font.sm)
                                    .color(c_text()),
                            );
                            let note = ui.add(
                                Input::new(&mut self.settings_note).desired_width(220.0),
                            );
                            if note.lost_focus() {
                                self.commit_shortcut("note", view.note_shortcut.clone());
                            }
                            ui.label(
                                RichText::new(format!(
                                    "当前：录制 {} · 标注 {} · 备注 {}",
                                    shortcut_label(&view.record_shortcut),
                                    shortcut_label(&view.annotate_shortcut),
                                    shortcut_label(&view.note_shortcut),
                                ))
                                .size(skin().font.xs)
                                .color(c_muted()),
                            );
                            ui.add_space(skin().space.md);

                            if let Some(err) = &self.settings_input_error {
                                ui.label(RichText::new(err).size(skin().font.xs).color(skin().color.danger));
                            }
                            if let Some(err) = &view.settings_error {
                                ui.label(
                                    RichText::new(format!("保存配置失败：{err}"))
                                        .size(skin().font.xs)
                                        .color(skin().color.danger),
                                );
                            }
                            ui.label(
                                RichText::new("修改会立即保存，下一次记录或导出就使用新设置。")
                                    .size(skin().font.xs)
                                    .color(c_muted()),
                            );
                            ui.label(
                                RichText::new(format!("配置文件：{}", view.config_path))
                                    .size(skin().font.xs)
                                    .color(c_muted()),
                            );
                        });
                    });
            });
    }

    fn commit_settings_fields(&mut self, view: &EngineView) {
        self.commit_timeout(view);
        self.commit_pause(view);
        self.commit_dir(view);
        self.commit_shortcut("record", view.record_shortcut.clone());
        self.commit_shortcut("annotate", view.annotate_shortcut.clone());
        self.commit_shortcut("note", view.note_shortcut.clone());
    }

    fn commit_shortcut(&mut self, which: &str, current: String) {
        let edited = match which {
            "record" => self.settings_record.trim().to_string(),
            "annotate" => self.settings_annotate.trim().to_string(),
            _ => self.settings_note.trim().to_string(),
        };
        if !uni_recorder::config::Shortcut::is_valid_spec(&edited) {
            self.settings_input_error =
                Some("快捷键需要包含主键，例如 f8、alt+e、ctrl+alt+n。".into());
            match which {
                "record" => self.settings_record = current,
                "annotate" => self.settings_annotate = current,
                _ => self.settings_note = current,
            }
            return;
        }
        self.settings_input_error = None;
        let normalized = edited.to_ascii_lowercase();
        match which {
            "record" => self.settings_record = normalized.clone(),
            "annotate" => self.settings_annotate = normalized.clone(),
            _ => self.settings_note = normalized.clone(),
        }
        if normalized != current.to_ascii_lowercase() {
            let change = match which {
                "record" => SettingsChange::RecordShortcut(normalized),
                "annotate" => SettingsChange::AnnotateShortcut(normalized),
                _ => SettingsChange::NoteShortcut(normalized),
            };
            self.engine
                .command(EngineCommand::UpdateSettings(change));
        }
    }

    fn commit_timeout(&mut self, view: &EngineView) {
        let text = self.settings_timeout.trim().to_string();
        match text.parse::<u64>() {
            Ok(ms) if (uni_recorder::config::DOM_TIMEOUT_MIN_MS
                ..=uni_recorder::config::DOM_TIMEOUT_MAX_MS)
                .contains(&ms) =>
            {
                self.settings_input_error = None;
                if ms != view.dom_timeout_ms {
                    self.engine
                        .command(EngineCommand::UpdateSettings(SettingsChange::DomTimeoutMs(ms)));
                }
                self.settings_timeout = ms.to_string();
            }
            _ => {
                self.settings_input_error = Some(format!(
                    "网页插件等待时间请填写 {} 到 {} 之间的毫秒数。",
                    uni_recorder::config::DOM_TIMEOUT_MIN_MS,
                    uni_recorder::config::DOM_TIMEOUT_MAX_MS
                ));
                self.settings_timeout = view.dom_timeout_ms.to_string();
            }
        }
    }

    fn commit_pause(&mut self, view: &EngineView) {
        let text = self.settings_pause.trim().to_string();
        match text.parse::<f32>() {
            Ok(secs) if secs.is_finite() && (0.4..=10.0).contains(&secs) => {
                self.settings_input_error = None;
                if (secs - view.speech_pause_secs).abs() > f32::EPSILON {
                    self.engine
                        .command(EngineCommand::UpdateSettings(SettingsChange::SpeechPause(secs)));
                }
                self.settings_pause = format_number(secs);
            }
            _ => {
                self.settings_input_error = Some("语音停顿请填写 0.4 到 10 之间的秒数。".into());
                self.settings_pause = format_number(view.speech_pause_secs);
            }
        }
    }

    fn commit_dir(&mut self, view: &EngineView) {
        let text = self.settings_dir.trim().to_string();
        let current = view.export_dir.clone().unwrap_or_default();
        if text != current {
            self.engine.command(EngineCommand::UpdateSettings(SettingsChange::ExportDir(
                if text.is_empty() { None } else { Some(text.clone()) },
            )));
        }
        self.settings_dir = text;
    }
}

fn settings_label(ui: &mut egui::Ui, title: &str, hint: &str) {
    ui.label(semibold(title, skin().font.sm, c_text()));
    ui.label(RichText::new(hint).size(skin().font.xs).color(c_muted()));
    ui.add_space(skin().space.xs);
}

fn format_number(value: f32) -> String {
    let text = format!("{value:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

impl RecorderApp {

    fn overlay(&mut self, ctx: &egui::Context, view: &EngineView) {
        let time = ctx.input(|input| input.time);
        let dt = self.frame_dt(ctx);
        let count = view.session.as_ref().map(|session| session.steps.len()).unwrap_or(0);
        if count != self.shown_count {
            self.count_from = self.shown_count;
            self.shown_count = count;
            self.count_anim = Some(Timed::start(time, 0.18, EASE_EMPHASIZED));
        }
        let pointer = screen_pos(ctx, view.hover);
        let target = view
            .hover_target
            .as_ref()
            .or(view.annotation_target.as_ref());
        let target_rect = target
            .and_then(|item| item.bounds.map(|bounds| (item, bounds)))
            .and_then(|(item, bounds)| {
                bounds_to_screen(ctx, bounds)
                    .map(|rect| visual_bounds(clip_to_visible_window(rect, item, ctx), item))
            })
            .filter(|rect| rect.width() >= 4.0 && rect.height() >= 4.0);
        let screen = Rect::from_min_size(
            Pos2::ZERO,
            ctx.input(|input| input.viewport().monitor_size)
                .unwrap_or(Vec2::new(1920.0, 1200.0)),
        );
        let follow_target = if view.mode == EngineMode::Annotating {
            let cluster = annotation_cluster_rect(target_rect, pointer, screen, view);
            annotation_parts(cluster, annotation_chip_size(view)).0.center()
        } else {
            let cluster = recording_cluster_size(count);
            let placed = place_follower(pointer, target_rect, None, screen, cluster);
            placed + Vec2::new(COMPANION * 0.5, COMPANION * 0.5)
        };
        self.follow_x.step(follow_target.x, dt, 260.0, 28.0);
        self.follow_y.step(follow_target.y, dt, 260.0, 28.0);
        let follow = Pos2::new(self.follow_x.value, self.follow_y.value);
        let toward = target_rect
            .map(|rect| rect.center() - follow)
            .unwrap_or(pointer - follow);
        let look = Vec2::new(
            (toward.x * 0.018 + self.follow_x.velocity * 0.008).clamp(-2.4, 2.4),
            (toward.y * 0.014 + self.follow_y.velocity * 0.008).clamp(-1.8, 1.8),
        );

        if let Some(rect) = target_rect {
            self.highlight = Some(match self.highlight {
                Some(current)
                    if (current.center() - rect.center()).length() < 48.0
                        && (current.width() - rect.width()).abs() < 36.0 =>
                {
                    lerp_rect(current, rect, 1.0 - (-dt * 16.0).exp())
                }
                _ => rect,
            });
        } else {
            self.highlight = None;
        }
        let key = target
            .map(|item| {
                format!(
                    "{}:{}",
                    item.role.as_deref().unwrap_or(""),
                    item.name.as_deref().unwrap_or("")
                )
            })
            .unwrap_or_default();
        if key != self.pending_hover_key {
            self.pending_hover_key = key.clone();
            self.pending_hover_at = time;
        }
        if key != self.hover_key && time - self.pending_hover_at >= 0.05 {
            self.hover_key = key;
            self.chip_appear = Some(Timed::start(time, 0.16, EASE_STANDARD));
        }
        if view.mode == EngineMode::Annotating {
            if !self.annotate_seen {
                self.annotate_seen = true;
                self.chip_appear = Some(Timed::start(time, 0.18, EASE_EMPHASIZED));
                self.input_focus = 0.0;
            }
            let focus_target = if view.annotation_saved { 0.0 } else { 1.0 };
            self.input_focus = approach(self.input_focus, focus_target, dt);
        } else {
            self.annotate_seen = false;
            self.input_focus = 0.0;
        }
        let appear = self
            .chip_appear
            .map(|anim| anim.progress(time))
            .unwrap_or(1.0);

        let pad = 10.0;
        let cluster_size = if view.mode == EngineMode::Annotating {
            annotation_cluster_size(view)
        } else {
            recording_cluster_size(count)
        };
        let cluster_origin = if view.mode == EngineMode::Annotating {
            Pos2::new(
                follow.x - COMPANION * 0.5,
                follow.y - cluster_size.y * 0.5,
            )
        } else {
            Pos2::new(follow.x - COMPANION * 0.5, follow.y - COMPANION * 0.5)
        };
        let window_origin = cluster_origin - Vec2::splat(pad);
        let window_size = cluster_size + Vec2::splat(pad * 2.0);
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(window_origin));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(window_size));
        let local_follow = follow - window_origin.to_vec2();
        let local_screen = Rect::from_min_size(Pos2::ZERO, window_size);

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(Color32::TRANSPARENT))
            .show(ctx, |ui| {
                let painter = ui.painter();
                let mood = if view.annotation_saved {
                    CompanionMood::Saved
                } else if view.annotation_voice_active {
                    CompanionMood::Listening
                } else {
                    CompanionMood::Idle
                };
                if view.mode == EngineMode::Annotating {
                    let companion = Rect::from_center_size(local_follow, Vec2::splat(COMPANION));
                    let mut field = annotation_field_beside(
                        companion,
                        annotation_chip_size(view),
                        local_screen,
                    );
                    field = field.translate(Vec2::new(0.0, (1.0 - appear) * 6.0));
                    paint_companion(painter, companion, mood, time as f32, look);
                    paint_annotation_chip(
                        painter,
                        field,
                        view,
                        (appear, time as f32, self.input_focus),
                    );
                } else {
                    paint_follower(
                        painter,
                        local_follow,
                        local_screen,
                        (
                            self.count_from,
                            count,
                            self.count_anim.map(|anim| anim.progress(time)).unwrap_or(1.0),
                        ),
                        time as f32,
                        look,
                    );
                }
            });

        #[cfg(windows)]
        {
            let scale = ctx.pixels_per_point().max(0.1);
            if let Some(bounds) = target.and_then(|item| item.bounds) {
                uni_recorder::highlight::show_border(bounds.x, bounds.y, bounds.width, bounds.height);
            } else {
                uni_recorder::highlight::hide_border();
            }
            let _ = scale;
        }
        #[cfg(not(windows))]
        if let (Some(rect), Some(target)) = (
            self.highlight.filter(|rect| {
                rect.width() >= 4.0 && rect.height() >= 4.0
            }),
            target,
        ) {
            show_highlight_viewport(
                ctx,
                rect,
                screen,
                target,
                cluster_origin,
                cluster_size,
                time as f32,
                appear,
                view.mode == EngineMode::Annotating,
            );
        }

        if view.mode == EngineMode::Annotating {
            if !view.annotation_saved && ctx.input(|input| input.key_pressed(egui::Key::Enter)) {
                self.engine.command(EngineCommand::AnnotationCommit);
            }
            if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
                self.engine.command(EngineCommand::AnnotationCancel);
            }
        }
    }

    fn review(&mut self, ctx: &egui::Context, view: &EngineView) {
        let steps = view
            .session
            .as_ref()
            .map(|session| session.steps.clone())
            .unwrap_or_default();
        if self.review_notes.len() != steps.len() {
            self.review_notes = steps
                .iter()
                .map(|step| step.note.clone().unwrap_or_default())
                .collect();
        }
        egui::TopBottomPanel::top("toolbar")
            .frame(Frame::NONE.fill(c_bg()).inner_margin(Margin::symmetric(skin().space.lg as i8, skin().space.md as i8)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let time = ui.input(|input| input.time) as f32;
                    let (face, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
                    paint_companion(ui.painter(), face, CompanionMood::Idle, time, Vec2::ZERO);
                    ui.add_space(skin().space.xs);
                    ui.vertical(|ui| {
                        ui.label(semibold("复核步骤", skin().font.lg, c_text()));
                        ui.label(
                            RichText::new(format!(
                                "已记录 {} 步  ·  拖动调整顺序",
                                steps.len()
                            ))
                            .size(skin().font.xs)
                            .color(c_muted()),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        let export = ui.add(Button::primary("导出").min_width(96.0));
                        if export.clicked() {
                            if let Some(dir) = rfd::FileDialog::new()
                                .set_title("选择导出文件夹")
                                .pick_folder()
                            {
                                self.engine.command(EngineCommand::ExportTo(dir));
                            }
                        }
                        let restart = ui.add(Button::new("新录制").min_width(96.0));
                        if restart.clicked() {
                            self.review_notes.clear();
                            self.engine.command(EngineCommand::NewSession);
                        }
                        let settings = ui.add(Button::new("设置").min_width(72.0));
                        if settings.clicked() {
                            self.open_settings(view);
                        }
                    });
                });
                ui.add_space(skin().space.sm);
                ui.label(RichText::new(display_status(&view.status)).size(skin().font.xs).color(c_muted()));
            });
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(c_bg()).inner_margin(Margin::symmetric(skin().space.lg as i8, skin().space.sm as i8)))
            .show(ctx, |ui| {
                if steps.is_empty() || self.review_notes.len() != steps.len() {
                    ui.add_space(24.0);
                    ui.label(RichText::new("这次录制没有步骤。").size(skin().font.sm).color(c_muted()));
                    return;
                }
                // Solid always-visible bar: egui's default floating bars are invisible
                // while dormant, which reads as "no scrollbar". SortableList springs are
                // snapped on large jumps in egui-skin so wheel scrolling stays snappy.
                ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                egui::ScrollArea::vertical()
                    .id_salt("review-steps")
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(
                        egui::containers::scroll_area::ScrollBarVisibility::AlwaysVisible,
                    )
                    .wheel_scroll_multiplier(Vec2::new(1.0, 3.0))
                    .show(ui, |ui| {
                        self.review_list(ui, &steps);
                    });
            });
        if let Some(path) = self.preview_path.clone() {
            let mut open = true;
            egui::Window::new("截图预览")
                .open(&mut open)
                .collapsible(false)
                .default_size([760.0, 520.0])
                .show(ctx, |ui| {
                    let id = egui::Id::new(("shot-texture", path.as_str()));
                    if let Some(texture) = ui.ctx().data(|data| data.get_temp::<egui::TextureHandle>(id)) {
                        let size = texture.size_vec2();
                        let avail = ui.available_size();
                        let scale = (avail.x / size.x).min(avail.y / size.y).min(1.0);
                        ui.image((texture.id(), size * scale));
                    } else if let Some(image) = load_png(&path) {
                        let texture = ui.ctx().load_texture(
                            format!("shot-{path}"),
                            image,
                            egui::TextureOptions::LINEAR,
                        );
                        ui.ctx().data_mut(|data| data.insert_temp(id, texture.clone()));
                        let size = texture.size_vec2();
                        let avail = ui.available_size();
                        let scale = (avail.x / size.x).min(avail.y / size.y).min(1.0);
                        ui.image((texture.id(), size * scale));
                    } else {
                        ui.label("截图无法读取");
                    }
                });
            if !open {
                self.preview_path = None;
            }
        }
    }

    /// Review list on egui-skin's sortable list. Rows keep the recorder's own
    /// content: summary, app/window, selector, XPath, note field, and the
    /// 上移 / 下移 / 删除 buttons. Dragging the handle reorders.
    fn review_list(&mut self, ui: &mut egui::Ui, steps: &[Step]) {
        let mut rows: Vec<ReviewRow> = steps
            .iter()
            .enumerate()
            .map(|(index, step)| ReviewRow {
                id: step.id,
                step: step.clone(),
                note: self.review_notes.get(index).cloned().unwrap_or_default(),
            })
            .collect();
        let before: Vec<uuid::Uuid> = rows.iter().map(|row| row.id).collect();
        let len = rows.len();
        let mut actions: Vec<RowAction> = Vec::new();
        ui.add(SortableList::new(&mut rows, |ui, row: SortableRow, item| {
            review_row(ui, row, item, len, &mut actions);
        }));

        // Apply explicit button actions first; they address the pre-drag order.
        let mut structural = false;
        for action in actions {
            match action {
                RowAction::Preview(path) => {
                    self.preview_path = Some(path);
                }
                RowAction::EditNote { index, note } => {
                    if let Some(slot) = self.review_notes.get_mut(index) {
                        *slot = note.clone();
                    }
                    self.engine.command(EngineCommand::EditNote { index, note });
                }
                RowAction::Move { from, to } => {
                    self.engine.command(EngineCommand::MoveStep { from, to });
                    self.review_notes.swap(from, to);
                    structural = true;
                }
                RowAction::Delete(index) => {
                    self.engine.command(EngineCommand::DeleteStep(index));
                    if index < self.review_notes.len() {
                        self.review_notes.remove(index);
                    }
                    structural = true;
                }
            }
        }
        if structural {
            return;
        }

        let after: Vec<uuid::Uuid> = rows.iter().map(|row| row.id).collect();
        if before != after {
            if let Some((from, to)) = single_move(&before, &after) {
                self.engine.command(EngineCommand::MoveStep { from, to });
            }
        }
        self.review_notes = rows.into_iter().map(|row| row.note).collect();
    }

    fn frame_dt(&mut self, ctx: &egui::Context) -> f32 {
        let now = ctx.input(|input| input.time);
        let dt = if self.last_time == 0.0 {
            1.0 / 60.0
        } else {
            ((now - self.last_time) as f32).clamp(0.001, 0.05)
        };
        self.last_time = now;
        dt
    }
}

struct ReviewRow {
    id: uuid::Uuid,
    step: Step,
    note: String,
}

enum RowAction {
    EditNote { index: usize, note: String },
    Move { from: usize, to: usize },
    Delete(usize),
    Preview(String),
}

/// Find the single remove-and-insert that turns the previous order into the new one.
fn single_move(before: &[uuid::Uuid], after: &[uuid::Uuid]) -> Option<(usize, usize)> {
    for from in 0..before.len() {
        for to in 0..before.len() {
            if from == to {
                continue;
            }
            let mut trial = before.to_vec();
            let item = trial.remove(from);
            trial.insert(to, item);
            if trial == after {
                return Some((from, to));
            }
        }
    }
    None
}

fn review_row(
    ui: &mut egui::Ui,
    row: SortableRow,
    item: &mut ReviewRow,
    len: usize,
    actions: &mut Vec<RowAction>,
) {
    let index = row.index;
    let step = &item.step;
    ui.add_space(skin().space.xs);
    ui.horizontal(|ui| {
        ui.add(Badge::new(format!("{}", index + 1)).intent(Intent::Info));
        ui.vertical(|ui| {
            ui.label(semibold(&review_summary(step), skin().font.sm, c_text()));
            let mut meta = format!(
                "{}   {}",
                step.target.application.as_deref().unwrap_or("未知应用"),
                step.target.window_title.as_deref().unwrap_or("")
            );
            if let Some(selector) = step
                .target
                .dom
                .as_ref()
                .and_then(|dom| dom.selector.as_deref())
            {
                meta.push_str("   ");
                meta.push_str(selector);
            }
            ui.label(RichText::new(meta).size(skin().font.xs).color(c_muted()));
            if let Some(xpath) = step.target.dom.as_ref().and_then(|dom| dom.xpath.as_deref()) {
                if !xpath.is_empty() {
                    ui.label(
                        RichText::new(format!("XPath  {xpath}"))
                            .size(skin().font.xs)
                            .color(c_xpath()),
                    );
                }
            }
        });
        if step.target.reliability == Reliability::Low {
            ui.with_layout(egui::Layout::right_to_left(Align::TOP), |ui| {
                ui.add(Tag::new("可靠性较低").intent(Intent::Danger));
            });
        }
    });
    ui.add_space(skin().space.sm);
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
        ui.label(RichText::new("备注").size(skin().font.sm).color(c_muted()));
        let width = (ui.available_width() - 230.0).max(160.0);
        let note = ui
            .push_id(("review-note", item.id), |ui| {
                ui.add(
                    Input::new(&mut item.note)
                        .placeholder("添加备注")
                        .size(ControlSize::Sm)
                        .desired_width(width),
                )
            })
            .inner;
        if note.changed() {
            actions.push(RowAction::EditNote {
                index,
                note: item.note.clone(),
            });
        }
        if ui
            .add(Button::new("上移").size(ControlSize::Sm).enabled(index > 0))
            .clicked()
            && index > 0
        {
            actions.push(RowAction::Move {
                from: index,
                to: index - 1,
            });
        }
        if ui
            .add(
                Button::new("下移")
                    .size(ControlSize::Sm)
                    .enabled(index + 1 < len),
            )
            .clicked()
            && index + 1 < len
        {
            actions.push(RowAction::Move {
                from: index,
                to: index + 1,
            });
        }
        if ui
            .add(Button::new("删除").size(ControlSize::Sm))
            .clicked()
        {
            actions.push(RowAction::Delete(index));
        }
        });
    });
    if step.element_image.is_some() || step.screenshot.is_some() {
        ui.add_space(skin().space.xs);
        ui.horizontal(|ui| {
            if let Some(path) = step.element_image.as_deref() {
                if show_shot(ui, path, "组件") {
                    actions.push(RowAction::Preview(path.to_string()));
                }
            }
            if let Some(path) = step.screenshot.as_deref() {
                if show_shot(ui, path, "桌面") {
                    actions.push(RowAction::Preview(path.to_string()));
                }
            }
        });
    }
    ui.add_space(skin().space.xs);
}

fn shortcut_row(ui: &mut egui::Ui, shortcut: &str, label: &str) {
    ui.horizontal(|ui| {
        ui.add(Kbd::new(shortcut_label(shortcut)));
        ui.label(RichText::new(label).size(skin().font.sm).color(c_text()));
    });
}

fn shortcut_label(shortcut: &str) -> String {
    shortcut
        .split('+')
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// Field chrome for custom-drawn inputs, resolved by egui-skin's slots.
/// The focus treatment fades in with the annotation animation.
fn paint_input_chrome(painter: &egui::Painter, rect: Rect, focus_t: f32, hover_t: f32) {
    let tokens = skin();
    let slots = current_slots(painter.ctx());
    let focused = focus_t > 0.5;
    let mut paint = slots.field_paint(
        &tokens,
        FieldVisual {
            hovered: hover_t > 0.5,
            focused,
            enabled: true,
            error: false,
        },
    );
    // The overlay window is transparent, so a transparent theme fill would
    // show the desktop through the field. Fall back to the surface color.
    if paint.fill == Color32::TRANSPARENT {
        paint.fill = c_field();
    }
    if !focused {
        paint.halo = None;
    } else if let Some((halo, width, offset)) = paint.halo {
        paint.halo = Some((fade(halo, focus_t), width, offset));
    }
    paint_field(painter, rect, tokens.radius.md, &paint);
}


fn show_shot(ui: &mut egui::Ui, path: &str, label: &str) -> bool {
    let id = egui::Id::new(("shot-texture", path));
    let cached = ui.ctx().data(|data| data.get_temp::<egui::TextureHandle>(id));
    let texture = if let Some(texture) = cached {
        texture
    } else if let Some(image) = load_png(path) {
        let texture = ui.ctx().load_texture(
            format!("shot-{path}"),
            image,
            egui::TextureOptions::LINEAR,
        );
        ui.ctx().data_mut(|data| data.insert_temp(id, texture.clone()));
        texture
    } else {
        ui.label(RichText::new(format!("{label}截图无法读取")).size(skin().font.xs).color(c_muted()));
        return false;
    };
    let mut clicked = false;
    ui.vertical(|ui| {
        ui.label(RichText::new(label).size(skin().font.xs).color(c_muted()));
        let size = texture.size_vec2();
        let scale = (280.0 / size.x).min(160.0 / size.y).min(1.0);
        let response = ui.add(
            egui::Image::new((texture.id(), size * scale)).sense(Sense::click()),
        );
        if response.clicked() {
            clicked = true;
        }
        response.on_hover_text("点击查看大图");
    });
    clicked
}

fn load_png(path: &str) -> Option<egui::ColorImage> {
    let file = std::fs::File::open(path).ok()?;
    let decoder = png::Decoder::new(std::io::BufReader::new(file));
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba {
        return None;
    }
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [info.width as usize, info.height as usize],
        &buf[..info.buffer_size()],
    ))
}

fn screen_pos(ctx: &egui::Context, point: Point) -> Pos2 {
    let scale = ctx.pixels_per_point().max(0.1);
    Pos2::new(point.x as f32 / scale, point.y as f32 / scale)
}

fn bounds_to_screen(ctx: &egui::Context, bounds: Bounds) -> Option<Rect> {
    if bounds.width <= 1 || bounds.height <= 1 {
        return None;
    }
    let min = screen_pos(
        ctx,
        Point {
            x: bounds.x,
            y: bounds.y,
        },
    );
    let max = screen_pos(
        ctx,
        Point {
            x: bounds.x + bounds.width,
            y: bounds.y + bounds.height,
        },
    );
    Some(Rect::from_min_max(min, max))
}

fn show_highlight_viewport(
    ctx: &egui::Context,
    rect: Rect,
    screen: Rect,
    target: &Target,
    cluster_origin: Pos2,
    cluster_size: Vec2,
    time: f32,
    appear: f32,
    locked: bool,
) {
    let caption = chip_caption(target);
    let label_size = Vec2::new(
        (caption.chars().count() as f32 * 8.0 + 30.0).clamp(72.0, 280.0),
        skin().size.control_sm,
    );
    let cluster = Rect::from_min_size(cluster_origin, cluster_size);
    let label = label_chip_rect(rect, screen, label_size, Some(cluster));
    let union = rect.union(label).expand(8.0);
    let origin = union.min;
    let size = union.size();
    let target = target.clone();
    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of("uni-recorder-highlight"),
        ViewportBuilder::default()
            .with_title("Uni-Recorder")
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_mouse_passthrough(true)
            .with_taskbar(false)
            .with_resizable(false)
            .with_active(false)
            .with_position(origin)
            .with_inner_size(size),
        move |ctx, _class| {
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(origin));
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
            egui::CentralPanel::default()
                .frame(Frame::NONE.fill(Color32::TRANSPARENT))
                .show(ctx, |ui| {
                    let painter = ui.painter();
                    let shift = origin.to_vec2();
                    paint_highlight(painter, rect.translate(-shift), time, locked);
                    if !locked {
                        paint_label_chip(
                            painter,
                            rect.translate(-shift),
                            Rect::from_min_size(Pos2::ZERO, size).translate(screen.min.to_vec2()),
                            &target,
                            appear.max(0.15),
                            Some(cluster.translate(-shift)),
                        );
                    }
                });
        },
    );
}

fn screen_to_local(ctx: &egui::Context, point: Point) -> Pos2 {
    let scale = ctx.pixels_per_point().max(0.1);
    let origin = ctx
        .input(|input| input.viewport().outer_rect.or(input.viewport().inner_rect))
        .map(|rect| rect.min)
        .unwrap_or(Pos2::ZERO);
    Pos2::new(point.x as f32 / scale - origin.x, point.y as f32 / scale - origin.y)
}

fn bounds_to_local(ctx: &egui::Context, bounds: Bounds) -> Option<Rect> {
    if bounds.width <= 1 || bounds.height <= 1 {
        return None;
    }
    let min = screen_to_local(
        ctx,
        Point {
            x: bounds.x,
            y: bounds.y,
        },
    );
    let max = screen_to_local(
        ctx,
        Point {
            x: bounds.x + bounds.width,
            y: bounds.y + bounds.height,
        },
    );
    Some(Rect::from_min_max(min, max))
}

fn lerp_rect(from: Rect, to: Rect, t: f32) -> Rect {
    Rect::from_min_max(
        Pos2::new(motion::lerp(from.min.x, to.min.x, t), motion::lerp(from.min.y, to.min.y, t)),
        Pos2::new(motion::lerp(from.max.x, to.max.x, t), motion::lerp(from.max.y, to.max.y, t)),
    )
}

fn chip_name(target: &Target) -> String {
    target
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .or_else(|| target.automation_id.clone())
        .unwrap_or_else(|| target.short_label())
}

fn chip_caption(target: &Target) -> String {
    let name = chip_name(target);
    match target
        .application
        .as_deref()
        .map(str::trim)
        .filter(|app| !app.is_empty())
    {
        Some(app) if name.chars().count() <= 22 => format!("{app} · {name}"),
        _ => name,
    }
}

fn fade(color: Color32, appear: f32) -> Color32 {
    let appear = appear.clamp(0.0, 1.0);
    Color32::from_rgba_unmultiplied(
        color.r(),
        color.g(),
        color.b(),
        ((color.a() as f32) * appear) as u8,
    )
}

fn recording_chip_width(count: usize) -> f32 {
    if count >= 10 {
        152.0
    } else {
        140.0
    }
}

fn recording_cluster_size(count: usize) -> Vec2 {
    Vec2::new(COMPANION + 8.0 + recording_chip_width(count), COMPANION)
}

/// Keep the hover highlight inside the window that owns the element.
///
/// A container such as a web form reports its full layout box, including the
/// part scrolled below the window. Drawing that box paints the border over
/// whatever is behind the window. Clip only the edges that leave the window,
/// and leave container hits on empty space highlighted.
fn clip_to_visible_window(rect: Rect, target: &Target, ctx: &egui::Context) -> Rect {
    let Some(window) = target.window_bounds else {
        return rect;
    };
    let Some(window) = bounds_to_screen(ctx, window) else {
        return rect;
    };
    // The border is stroked outside the rect and grows with the pulse.
    let window = window.shrink(4.0);
    let clipped = rect.intersect(window);
    if clipped.width() >= 4.0 && clipped.height() >= 4.0 {
        clipped
    } else {
        rect
    }
}

fn visual_bounds(rect: Rect, target: &Target) -> Rect {
    let role = target.role.as_deref().unwrap_or("");
    let textish = matches!(
        role,
        "static" | "label" | "text" | "paragraph" | "static text" | "heading" | "caption"
    );
    if textish && rect.height() <= 24.0 && rect.width() <= 340.0 {
        rect.expand2(Vec2::new(12.0, 8.0))
    } else {
        rect
    }
}

fn place_follower(
    pointer: Pos2,
    avoid: Option<Rect>,
    reserved: Option<Rect>,
    screen: Rect,
    size: Vec2,
) -> Pos2 {
    let mut candidates = Vec::new();
    if let Some(area) = avoid {
        let aligned = (pointer.y - size.y * 0.42)
            .clamp(screen.top() + 8.0, screen.bottom() - size.y - 8.0);
        // Stay beside the hovered control. Dropping below a short button covers
        // the next field, which is worse than sitting a little off the pointer.
        if let Some(chip) = reserved {
            candidates.push(Pos2::new(chip.right() + 10.0, aligned));
        }
        candidates.push(Pos2::new(area.right() + 12.0, aligned));
        candidates.push(Pos2::new(area.left() - size.x - 12.0, aligned));
        candidates.push(Pos2::new(area.left(), area.top() - size.y - 10.0));
        candidates.push(Pos2::new(area.right() + 12.0, area.bottom() + 10.0));
    } else {
        candidates.extend([
            pointer + Vec2::new(22.0, 18.0),
            Pos2::new(pointer.x + 22.0, pointer.y - size.y - 10.0),
            Pos2::new(pointer.x - size.x - 16.0, pointer.y + 18.0),
            Pos2::new(pointer.x - size.x - 16.0, pointer.y - size.y - 10.0),
        ]);
    }
    let mut fallback = clamp_origin(candidates[0], size, screen);
    for candidate in candidates {
        let placed = clamp_origin(candidate, size, screen);
        fallback = placed;
        let rect = Rect::from_min_size(placed, size);
        let blocked = avoid.is_some_and(|area| rect.intersects(area.expand(6.0)))
            || reserved.is_some_and(|chip| rect.intersects(chip.expand(4.0)));
        if !blocked {
            return placed;
        }
    }
    fallback
}

fn clamp_origin(origin: Pos2, size: Vec2, screen: Rect) -> Pos2 {
    Pos2::new(
        origin
            .x
            .clamp(screen.left() + 8.0, (screen.right() - size.x - 8.0).max(screen.left() + 8.0)),
        origin
            .y
            .clamp(screen.top() + 8.0, (screen.bottom() - size.y - 8.0).max(screen.top() + 8.0)),
    )
}

fn annotation_chip_size(view: &EngineView) -> Vec2 {
    let draft = view.annotation_draft.clone().unwrap_or_default();
    let chars = draft.chars().count().max(if view.annotation_saved { 4 } else { 12 });
    let width = (196.0_f32 + chars as f32 * 8.0).clamp(340.0, 520.0);
    Vec2::new(width, skin().size.control_md)
}

fn annotation_cluster_size(view: &EngineView) -> Vec2 {
    let chip = annotation_chip_size(view);
    Vec2::new(
        COMPANION + skin().space.md + chip.x,
        COMPANION.max(chip.y + skin().size.focus_ring * 2.0 + skin().size.focus_offset),
    )
}

fn annotation_cluster_rect(
    element: Option<Rect>,
    pointer: Pos2,
    screen: Rect,
    view: &EngineView,
) -> Rect {
    let size = annotation_cluster_size(view);
    let anchor = element.unwrap_or(Rect::from_center_size(pointer, Vec2::splat(8.0)));
    let candidates = [
        Pos2::new(anchor.right() + 16.0, anchor.center().y - size.y * 0.5),
        Pos2::new(anchor.left(), anchor.bottom() + 10.0),
        Pos2::new(anchor.left(), anchor.top() - size.y - 10.0),
        Pos2::new(anchor.left() - size.x - 12.0, anchor.center().y - size.y * 0.5),
    ];
    for candidate in candidates {
        let placed = clamp_origin(candidate, size, screen);
        let rect = Rect::from_min_size(placed, size);
        if element.is_none_or(|area| !rect.intersects(area.expand(6.0))) {
            return rect;
        }
    }
    Rect::from_min_size(clamp_origin(candidates[1], size, screen), size)
}

fn annotation_parts(cluster: Rect, chip_size: Vec2) -> (Rect, Rect) {
    let companion = Rect::from_center_size(
        Pos2::new(cluster.left() + COMPANION * 0.5, cluster.center().y),
        Vec2::splat(COMPANION),
    );
    let field = Rect::from_min_size(
        Pos2::new(
            companion.right() + skin().space.md,
            cluster.center().y - chip_size.y * 0.5,
        ),
        chip_size,
    );
    (companion, field)
}

fn annotation_field_beside(companion: Rect, chip_size: Vec2, screen: Rect) -> Rect {
    let origin = clamp_origin(
        Pos2::new(
            companion.right() + skin().space.md,
            companion.center().y - chip_size.y * 0.5,
        ),
        chip_size,
        screen,
    );
    Rect::from_min_size(origin, chip_size)
}

fn paint_highlight(painter: &egui::Painter, rect: Rect, time: f32, locked: bool) {
    let pulse = 0.5 + 0.5 * (time * 2.6).sin();
    let alpha = if locked { 230 } else { (168.0 + 62.0 * pulse) as u8 };
    let grow = if locked { 3.0 } else { 2.0 + pulse * 1.6 };
    let rect = rect.expand(grow);
    let ink = c_text();
    let tint = |a: u8| Color32::from_rgba_unmultiplied(ink.r(), ink.g(), ink.b(), a);
    painter.rect(
        rect,
        skin().radius.md,
        tint(if locked { 18 } else { (8.0 + 8.0 * pulse) as u8 }),
        Stroke::new(1.6_f32, tint(alpha)),
        StrokeKind::Outside,
    );
}

fn paint_chip_shell(painter: &egui::Painter, rect: Rect, radius: f32, appear: f32) {
    paint_rounded(
        painter,
        rect,
        radius,
        fade(c_surface(), appear),
        fade(c_line(), appear),
        1.0,
    );
}

fn label_chip_rect(element: Rect, screen: Rect, size: Vec2, after: Option<Rect>) -> Rect {
    let gap = 8.0;
    let mut candidates = Vec::new();
    if let Some(cluster) = after {
        candidates.push(Pos2::new(
            cluster.right() + gap,
            cluster.center().y - size.y * 0.5,
        ));
        candidates.push(Pos2::new(cluster.left(), cluster.bottom() + gap));
        candidates.push(Pos2::new(
            cluster.left() - size.x - gap,
            cluster.center().y - size.y * 0.5,
        ));
    }
    candidates.extend([
        Pos2::new(element.right() + gap, element.top() - 2.0),
        Pos2::new(element.left(), element.bottom() + gap),
        Pos2::new(element.left() - size.x - gap, element.top() - 2.0),
        Pos2::new(element.left(), element.top() - size.y - gap),
    ]);
    for candidate in &candidates {
        let placed = Pos2::new(
            candidate
                .x
                .clamp(screen.left() + 8.0, (screen.right() - size.x - 8.0).max(screen.left() + 8.0)),
            candidate.y.clamp(
                screen.top() + 8.0,
                (screen.bottom() - size.y - 8.0).max(screen.top() + 8.0),
            ),
        );
        let rect = Rect::from_min_size(placed, size);
        let clear_of_element = !rect.intersects(element.expand(3.0));
        let clear_of_cluster = after.is_none_or(|cluster| !rect.intersects(cluster.expand(4.0)));
        if clear_of_element && clear_of_cluster {
            return rect;
        }
    }
    Rect::from_min_size(
        clamp_origin(candidates[0], size, screen),
        size,
    )
}

fn paint_label_chip(
    painter: &egui::Painter,
    element: Rect,
    screen: Rect,
    target: &Target,
    appear: f32,
    after: Option<Rect>,
) {
    let text = chip_caption(target);
    let galley = painter.layout_no_wrap(
        text,
        FontId::new(skin().font.xs, FontFamily::Name("semibold".into())),
        fade(c_text(), appear),
    );
    let size = Vec2::new(
        (galley.size().x + 30.0).min(screen.width() - 16.0),
        skin().size.control_sm,
    );
    let mut rect = label_chip_rect(element, screen, size, after);
    rect = rect.translate(Vec2::new(0.0, (1.0 - appear) * 5.0));
    paint_chip_shell(painter, rect, skin().radius.md, appear);
    painter.circle_filled(
        Pos2::new(rect.left() + 11.0, rect.center().y),
        3.0,
        fade(c_accent(), appear),
    );
    painter.galley(
        Pos2::new(rect.left() + 18.0, rect.center().y - galley.size().y * 0.5),
        galley,
        fade(c_text(), appear),
    );
}

fn paint_follower(
    painter: &egui::Painter,
    follow: Pos2,
    screen: Rect,
    count: (usize, usize, f32),
    time: f32,
    look: Vec2,
) -> Rect {
    let (count_from, count, count_t) = count;
    let companion = Rect::from_center_size(follow, Vec2::splat(COMPANION));
    paint_companion(painter, companion, CompanionMood::Idle, time, look);

    let label = "录制中";
    let galley = painter.layout_no_wrap(
        label.to_string(),
        FontId::new(skin().font.sm, FontFamily::Name("semibold".into())),
        c_text(),
    );
    let chip_w = recording_chip_width(count);
    let mut min = Pos2::new(follow.x + COMPANION * 0.46, follow.y - skin().size.control_sm * 0.5);
    min.x = min.x.clamp(screen.left() + 8.0, screen.right() - chip_w - 8.0);
    min.y = min.y.clamp(screen.top() + 8.0, screen.bottom() - skin().size.control_md);
    let chip = Rect::from_min_size(min, Vec2::new(chip_w, skin().size.control_sm));
    paint_chip_shell(painter, chip, skin().radius.md, 1.0);
    let pulse = 0.55 + 0.45 * ((time * 3.2).sin() * 0.5 + 0.5);
    painter.circle_filled(
        Pos2::new(chip.left() + 16.0, chip.center().y),
        4.4,
        Color32::from_rgba_unmultiplied(239, 68, 68, (170.0 + 70.0 * pulse) as u8),
    );
    painter.galley(
        Pos2::new(chip.left() + 27.0, chip.center().y - galley.size().y * 0.5),
        galley,
        c_text(),
    );
    paint_flow_count(
        painter,
        Pos2::new(chip.right() - 32.0, chip.center().y),
        count_from,
        count,
        count_t,
    );
    companion.union(chip)
}

fn paint_flow_count(painter: &egui::Painter, center: Pos2, from: usize, to: usize, t: f32) {
    let font = FontId::new(skin().font.xs, FontFamily::Proportional);
    if (t - 1.0).abs() < f32::EPSILON || from == to {
        painter.text(
            center,
            Align2::CENTER_CENTER,
            format!("{to} 步"),
            font,
            c_muted(),
        );
        return;
    }
    let rise = 10.0 * t;
    painter.text(
        center + Vec2::new(0.0, -rise),
        Align2::CENTER_CENTER,
        format!("{from} 步"),
        font.clone(),
        Color32::from_rgba_unmultiplied(c_muted().r(), c_muted().g(), c_muted().b(), ((1.0 - t) * 255.0) as u8),
    );
    painter.text(
        center + Vec2::new(0.0, 10.0 - rise),
        Align2::CENTER_CENTER,
        format!("{to} 步"),
        font,
        Color32::from_rgba_unmultiplied(c_muted().r(), c_muted().g(), c_muted().b(), (t * 255.0) as u8),
    );
}

fn fit_label(painter: &egui::Painter, text: &str, font: FontId, max_width: f32) -> String {
    if painter.layout_no_wrap(text.to_string(), font.clone(), c_text()).size().x <= max_width {
        return text.to_string();
    }
    let mut out = String::new();
    for ch in text.chars() {
        let mut next = out.clone();
        next.push(ch);
        next.push('…');
        if painter.layout_no_wrap(next.clone(), font.clone(), c_text()).size().x > max_width {
            break;
        }
        out.push(ch);
    }
    if out.is_empty() {
        "…".into()
    } else {
        out.push('…');
        out
    }
}

fn paint_annotation_chip(
    painter: &egui::Painter,
    field: Rect,
    view: &EngineView,
    motion: (f32, f32, f32),
) {
    let (appear, time, focus_t) = motion;

    let name = view
        .annotation_target
        .as_ref()
        .map(chip_name)
        .unwrap_or_else(|| "元素".into());
    let caption = if view.annotation_saved {
        if view.annotation_saved_marker {
            "已标记".to_string()
        } else {
            "已保存".to_string()
        }
    } else if view.annotation_voice_active {
        "正在听".to_string()
    } else {
        name
    };
    let caption_color = if view.annotation_saved { c_ok() } else { c_text() };
    let caption_font = FontId::new(skin().font.xs, FontFamily::Name("semibold".into()));
    let caption = fit_label(painter, &caption, caption_font.clone(), 88.0);
    let caption_galley = painter.layout_no_wrap(caption, caption_font, fade(caption_color, appear));

    // The chip is the input. Idle fill is sunken; focus brightens it and draws
    // the theme border plus a focus ring. No drop shadow.
    if view.annotation_saved {
        paint_chip_shell(painter, field, skin().radius.md, appear);
    } else {
        paint_input_chrome(painter, field, focus_t * appear, 0.0);
    }

    painter.galley(
        Pos2::new(
            field.left() + skin().space.sm,
            field.center().y - caption_galley.size().y * 0.5,
        ),
        caption_galley.clone(),
        fade(caption_color, appear),
    );

    let split = field.left() + skin().space.md + caption_galley.size().x;
    painter.line_segment(
        [
            Pos2::new(split, field.top() + skin().space.sm),
            Pos2::new(split, field.bottom() - skin().space.sm),
        ],
        Stroke::new(1.0_f32, fade(c_line(), appear)),
    );

    if view.annotation_saved {
        let check = Pos2::new(field.right() - 16.0, field.center().y);
        painter.circle_filled(check, 8.0, fade(c_ok(), appear));
        painter.line_segment(
            [
                check + Vec2::new(-3.2, 0.2),
                check + Vec2::new(-0.6, 2.6),
            ],
            Stroke::new(1.6_f32, fade(Color32::WHITE, appear)),
        );
        painter.line_segment(
            [
                check + Vec2::new(-0.6, 2.6),
                check + Vec2::new(3.4, -2.4),
            ],
            Stroke::new(1.6_f32, fade(Color32::WHITE, appear)),
        );
    }

    let draft = view.annotation_draft.clone().unwrap_or_default();
    let shown = if draft.is_empty() && !view.annotation_saved {
        PLACEHOLDER.to_string()
    } else if draft.is_empty() {
        "这个元素".to_string()
    } else {
        draft.clone()
    };
    let text_color = if draft.is_empty() && !view.annotation_saved {
        c_muted()
    } else {
        c_text()
    };
    let text_font = FontId::new(skin().font.sm, FontFamily::Proportional);
    let text_left = split + skin().space.sm;
    let shown = fit_label(
        painter,
        &shown,
        text_font.clone(),
        (field.right() - if view.annotation_saved { 32.0 } else { 12.0 } - text_left).max(24.0),
    );
    let text_galley = painter.layout_no_wrap(shown, text_font.clone(), fade(text_color, appear));
    let clipped = painter.with_clip_rect(field.shrink2(Vec2::new(skin().space.sm, skin().space.xs)));
    clipped.galley(
        Pos2::new(text_left, field.center().y - text_galley.size().y * 0.5),
        text_galley,
        fade(text_color, appear),
    );
    if !view.annotation_saved && ((time * 2.0) as i32) % 2 == 0 {
        let typed = if draft.is_empty() {
            0.0
        } else {
            painter
                .layout_no_wrap(draft, text_font, c_text())
                .size()
                .x
        };
        let caret_x = (text_left + typed + 1.0).min(field.right() - 10.0);
        painter.line_segment(
            [
                Pos2::new(caret_x, field.top() + 8.0),
                Pos2::new(caret_x, field.bottom() - 8.0),
            ],
            Stroke::new(1.4_f32, fade(c_accent(), appear)),
        );
    }
}

fn paint_companion(
    painter: &egui::Painter,
    rect: Rect,
    mood: CompanionMood,
    time: f32,
    look_bias: Vec2,
) {
    let bob = match mood {
        CompanionMood::Idle => (time * 2.3).sin() * 2.2,
        CompanionMood::Listening => (time * 5.4).sin() * 1.6,
        CompanionMood::Saved => -((time * 7.0).sin().abs()) * 3.0,
    };
    let sway = match mood {
        CompanionMood::Listening => (time * 3.1).sin() * 1.4,
        _ => (time * 1.3).sin() * 0.7,
    };
    let center = rect.center() + Vec2::new(sway, bob);
    let scale = (rect.width().min(rect.height()) / 56.0).clamp(0.62, 1.35);
    let stretch = (look_bias.x.abs() + look_bias.y.abs()).clamp(0.0, 2.4) * 0.035;
    let body = Rect::from_center_size(
        center,
        Vec2::new(36.0 * scale * (1.0 + stretch), 32.0 * scale * (1.0 - stretch * 0.6)),
    );

    if mood == CompanionMood::Listening {
        for ring in 0..2 {
            let phase = (time * 2.2 + ring as f32 * 0.45).fract();
            let radius = 8.0 * scale + phase * 10.0 * scale;
            let alpha = ((1.0 - phase) * 120.0) as u8;
            painter.circle_stroke(
                Pos2::new(body.right() - 2.0 * scale, body.top() + 8.0 * scale),
                radius,
                Stroke::new(1.2_f32, Color32::from_rgba_unmultiplied(24, 24, 27, alpha)),
            );
        }
    }

    painter.rect(
        body,
        11.0 * scale,
        PAPER,
        Stroke::new(1.0_f32, PAPER_EDGE),
        StrokeKind::Inside,
    );
    let fold = [
        Pos2::new(body.right() - 11.0 * scale, body.top()),
        Pos2::new(body.right(), body.top()),
        Pos2::new(body.right(), body.top() + 11.0 * scale),
    ];
    painter.add(egui::Shape::convex_polygon(
        fold.to_vec(),
        PAPER_FOLD,
        Stroke::new(1.0_f32, PAPER_EDGE),
    ));
    painter.line_segment(
        [
            Pos2::new(body.right() - 11.0 * scale, body.top() + 1.0),
            Pos2::new(body.right() - 1.0, body.top() + 11.0 * scale),
        ],
        Stroke::new(1.0_f32, PAPER_EDGE),
    );

    let blink = mood != CompanionMood::Saved && (time * 0.85).sin() > 0.965;
    let eye_y = center.y - 1.5 * scale;
    let look = match mood {
        CompanionMood::Listening => Vec2::new(1.4 * scale, 0.2 * scale) + look_bias,
        CompanionMood::Saved => Vec2::ZERO,
        CompanionMood::Idle => {
            Vec2::new((time * 0.7).sin() * 1.0 * scale, (time * 0.45).cos() * 0.4 * scale) + look_bias
        }
    };
    for side in [-1.0, 1.0] {
        let eye = Pos2::new(center.x + side * 6.4 * scale, eye_y) + look;
        if mood == CompanionMood::Saved {
            painter.line_segment(
                [
                    eye + Vec2::new(-3.0 * scale, 0.5 * scale),
                    eye + Vec2::new(0.0, -2.0 * scale),
                ],
                Stroke::new(1.7 * scale, INK),
            );
            painter.line_segment(
                [
                    eye + Vec2::new(0.0, -2.0 * scale),
                    eye + Vec2::new(3.0 * scale, 0.5 * scale),
                ],
                Stroke::new(1.7 * scale, INK),
            );
        } else if blink {
            painter.line_segment(
                [
                    eye + Vec2::new(-2.8 * scale, 0.0),
                    eye + Vec2::new(2.8 * scale, 0.0),
                ],
                Stroke::new(1.6 * scale, INK),
            );
        } else {
            let eye_h = if mood == CompanionMood::Listening { 3.8 } else { 3.2 } * scale;
            painter.circle_filled(eye, eye_h, INK);
            painter.circle_filled(
                eye + Vec2::new(1.0 * scale, -1.0 * scale),
                1.05 * scale,
                Color32::from_rgb(255, 248, 236),
            );
        }
    }

    painter.circle_filled(
        center + Vec2::new(-10.0 * scale, 5.0 * scale),
        2.1 * scale,
        Color32::from_rgba_unmultiplied(232, 120, 104, 140),
    );
    painter.circle_filled(
        center + Vec2::new(10.0 * scale, 5.0 * scale),
        2.1 * scale,
        Color32::from_rgba_unmultiplied(232, 120, 104, 140),
    );

    let mouth = center + Vec2::new(0.0, 8.0 * scale);
    match mood {
        CompanionMood::Listening => {
            let open = 2.0 * scale + ((time * 8.0).sin() * 0.5 + 0.5) * 2.0 * scale;
            painter.circle_filled(mouth, open, Color32::from_rgb(92, 48, 42));
        }
        CompanionMood::Saved => {
            painter.line_segment(
                [mouth + Vec2::new(-4.4 * scale, -0.2 * scale), mouth + Vec2::new(0.0, 2.6 * scale)],
                Stroke::new(1.6 * scale, INK),
            );
            painter.line_segment(
                [mouth + Vec2::new(0.0, 2.6 * scale), mouth + Vec2::new(4.4 * scale, -0.2 * scale)],
                Stroke::new(1.6 * scale, INK),
            );
        }
        CompanionMood::Idle => {
            painter.line_segment(
                [mouth + Vec2::new(-3.8 * scale, 0.0), mouth + Vec2::new(0.0, 1.8 * scale)],
                Stroke::new(1.5 * scale, INK),
            );
            painter.line_segment(
                [mouth + Vec2::new(0.0, 1.8 * scale), mouth + Vec2::new(3.8 * scale, 0.0)],
                Stroke::new(1.5 * scale, INK),
            );
        }
    }

    if mood == CompanionMood::Saved {
        let check = Pos2::new(body.right() - 2.0 * scale, body.bottom() - 2.0 * scale);
        painter.circle_filled(check, 6.2 * scale, c_ok());
        painter.line_segment(
            [
                check + Vec2::new(-2.6 * scale, 0.2 * scale),
                check + Vec2::new(-0.5 * scale, 2.2 * scale),
            ],
            Stroke::new(1.5 * scale, Color32::WHITE),
        );
        painter.line_segment(
            [
                check + Vec2::new(-0.5 * scale, 2.2 * scale),
                check + Vec2::new(2.8 * scale, -2.0 * scale),
            ],
            Stroke::new(1.5 * scale, Color32::WHITE),
        );
    }
}

fn review_summary(step: &Step) -> String {
    let label = review_label(&step.target);
    match &step.action {
        Action::Click { button, count } => {
            let verb = if *count >= 2 { "双击" } else { "单击" };
            format!("在 {label} 上{verb}{}", button_label(*button))
        }
        Action::Type { text, redacted } => {
            if *redacted {
                format!("在 {label} 中输入 [已隐藏]")
            } else {
                format!("在 {label} 中输入 {text:?}")
            }
        }
        Action::Key { key, modifiers } => {
            let key = key_zh(key);
            if modifiers.is_empty() {
                format!("在 {label} 上按下 {key}")
            } else {
                let mods = modifiers.iter().map(|item| key_zh(item)).collect::<Vec<_>>().join("+");
                format!("在 {label} 上按下 {mods}+{key}")
            }
        }
        Action::Shortcut { chord } => format!("在 {label} 中使用快捷键 {}", chord_zh(chord)),
        Action::Scroll { delta_x, delta_y } => {
            format!("在 {label} 上滚动 ({delta_x}, {delta_y})")
        }
        Action::Marker => format!("标记 {label}"),
    }
}


fn review_label(target: &Target) -> String {
    let role = role_zh(target.role.as_deref().unwrap_or("element"));
    let name = target
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .or_else(|| {
            target
                .automation_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
        });
    match name {
        Some(name) => format!("{role} \"{name}\""),
        None => role.to_string(),
    }
}

fn role_zh(role: &str) -> &'static str {
    match role {
        "edit" | "entry" | "text" | "password text" => "输入框",
        "document" | "document web" | "document frame" | "web area" | "rootwebarea" => "网页",
        "button" | "push button" | "split button" => "按钮",
        "window" => "窗口",
        "pane" | "client" => "窗格",
        "hyperlink" | "link" => "链接",
        "check box" | "check button" => "复选框",
        "radio button" => "单选按钮",
        "combo box" | "drop down" => "下拉框",
        "list" => "列表",
        "list item" => "列表项",
        "menu" | "menu popup" => "菜单",
        "menu bar" => "菜单栏",
        "menu item" => "菜单项",
        "tab" | "page tab" => "标签页",
        "tab item" => "标签",
        "image" | "graphic" => "图片",
        "tree" => "树",
        "tree item" => "树节点",
        "table" | "data grid" => "表格",
        "cell" | "data item" => "单元格",
        "slider" => "滑块",
        "scroll bar" => "滚动条",
        "spinner" | "spin button" => "微调框",
        "tool bar" => "工具栏",
        "status bar" => "状态栏",
        "title bar" => "标题栏",
        "dialog" => "对话框",
        "group" | "grouping" => "分组",
        "separator" => "分隔线",
        "tool tip" => "提示",
        "header" => "表头",
        "header item" => "表头项",
        "static" | "static text" | "label" | "paragraph" | "heading" | "caption" => "文本",
        "custom" | "element" | "unknown" => "组件",
        _ => "组件",
    }
}


fn key_zh(key: &str) -> String {
    match key {
        "Return" | "Enter" | "KP_Enter" => "回车".into(),
        "BackSpace" | "Backspace" => "退格".into(),
        "Escape" | "Esc" => "Esc".into(),
        "space" | "Space" => "空格".into(),
        "Delete" => "删除".into(),
        "Tab" => "Tab".into(),
        "Left" => "左方向键".into(),
        "Right" => "右方向键".into(),
        "Up" => "上方向键".into(),
        "Down" => "下方向键".into(),
        other => other.to_string(),
    }
}

fn chord_zh(chord: &str) -> String {
    chord
        .split('+')
        .map(key_zh)
        .collect::<Vec<_>>()
        .join("+")
}

fn button_label(button: MouseButton) -> &'static str {
    match button {
        MouseButton::Left => "左键",
        MouseButton::Right => "右键",
        MouseButton::Middle => "中键",
        MouseButton::Other(_) => "其他键",
    }
}

fn display_status(status: &str) -> String {
    if let Some(shortcut) = status
        .strip_prefix("Ready. Press ")
        .and_then(|rest| rest.strip_suffix(" to record."))
    {
        return format!("就绪。按 {} 开始录制。", shortcut_label(shortcut));
    }
    if let Some(rest) = status.strip_prefix("Exported ") {
        return format!("已导出 {rest}");
    }
    if let Some(rest) = status.strip_prefix("Export failed: ") {
        return format!("导出失败：{rest}");
    }
    match status {
        "Recording. Operate normally. Annotation shortcut adds a note." => {
            "正在录制。照常操作。标注快捷键可添加备注。".into()
        }
        "Recording stopped. Review, edit, then export." => {
            "录制已停止。请复核、编辑后再导出。".into()
        }
        "Annotation: type a note and press Enter, or speak. Empty confirm stores a marker." => {
            "标注：输入备注并按 Enter，或直接说话。空内容确认会保存为标记。".into()
        }
        "Marker saved." => "标记已保存。".into(),
        "Note saved." => "备注已保存。".into(),
        "Recording." => "正在录制。".into(),
        "Annotation cancelled." => "已取消标注。".into(),
        other => other.to_string(),
    }
}

fn display_a11y(status: &str) -> String {
    if let Some(rest) = status.strip_prefix("AT-SPI connected") {
        return format!("已连接 AT-SPI{rest}");
    }
    if let Some(rest) = status.strip_prefix("AT-SPI unavailable: ") {
        return format!("AT-SPI 不可用：{rest}");
    }
    if let Some(rest) = status.strip_prefix("UI Automation unavailable: ") {
        return format!("UI Automation 不可用：{rest}");
    }
    match status {
        "UI Automation ready (MSAA fallback enabled)"
        | "UI Automation ready (MSAA supplement enabled)" => {
            "UI Automation 已就绪（已启用 MSAA 补充）".into()
        }
        "macOS Accessibility API ready" => "macOS 辅助功能接口已就绪".into(),
        "macOS Accessibility permission missing" => "缺少 macOS 辅助功能权限".into(),
        other => other.to_string(),
    }
}

fn display_voice(status: &str) -> String {
    if let Some(path) = status.strip_prefix("using local Whisper at ") {
        return format!("正在使用本地 Whisper：{path}");
    }
    if let Some(path) = status.strip_prefix("using local Vosk at ") {
        return format!("正在使用本地 Vosk：{path}");
    }
    match status {
        "Linux has no built-in offline speech recognizer. Typed notes work. Install whisper.cpp (`whisper` or `whisper-cli`) or `vosk-transcriber` to enable spoken notes." => {
            "Linux 没有内置离线语音识别。仍可输入文字。\n安装 whisper.cpp（whisper 或 whisper-cli）或 vosk-transcriber 后可使用语音备注。".into()
        }
        "neither pw-record nor arecord is installed, so audio cannot be captured" => {
            "未安装 pw-record 或 arecord，无法采集音频。".into()
        }
        "macOS Speech helper found. Microphone and Speech Recognition permission are required." => {
            "已找到 macOS 语音助手。需要麦克风和语音识别权限。".into()
        }
        "Spoken notes on macOS need the Speech helper. From the repo: `swiftc -O macos/SpeechNote.swift -o speech-note`. Grant Microphone and Speech Recognition permission. Until then, type the note." => {
            "macOS 语音备注需要语音助手。在仓库中执行 `swiftc -O macos/SpeechNote.swift -o speech-note`，并授予麦克风和语音识别权限。在此之前请输入文字。".into()
        }
        other => other.to_string(),
    }
}

fn semibold(text: &str, size: f32, color: Color32) -> RichText {
    RichText::new(text)
        .font(FontId::new(size, FontFamily::Name("semibold".into())))
        .color(color)
}

fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let regular = load_font(&[
        "/usr/share/fonts/truetype/macos/Inter-Regular.ttf",
        "/usr/share/fonts/truetype/inter/Inter-Regular.ttf",
        "C:\\Windows\\Fonts\\segoeui.ttf",
        "/System/Library/Fonts/Supplemental/Arial.ttf",
        "/Library/Fonts/Arial.ttf",
    ]);
    let semibold = load_font(&[
        "/usr/share/fonts/truetype/macos/Inter-SemiBold.ttf",
        "/usr/share/fonts/truetype/inter/Inter-SemiBold.ttf",
        "C:\\Windows\\Fonts\\seguisb.ttf",
        "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
    ]);
    if let Some(bytes) = regular {
        fonts.font_data.insert(
            "ui-regular".into(),
            Arc::new(FontData::from_owned(bytes)),
        );
        if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
            family.insert(0, "ui-regular".into());
        }
    }
    let semibold_name = if let Some(bytes) = semibold {
        fonts.font_data.insert(
            "ui-semibold".into(),
            Arc::new(FontData::from_owned(bytes)),
        );
        "ui-semibold"
    } else if fonts.font_data.contains_key("ui-regular") {
        "ui-regular"
    } else {
        fonts
            .families
            .get(&FontFamily::Proportional)
            .and_then(|family| family.first())
            .map(String::as_str)
            .unwrap_or("Ubuntu-Light")
    };
    fonts.families.insert(
        FontFamily::Name("semibold".into()),
        vec![semibold_name.to_string()],
    );
    if let Some((bytes, index)) = load_cjk_font() {
        let mut data = FontData::from_owned(bytes);
        data.index = index;
        fonts
            .font_data
            .insert("ui-cjk".into(), Arc::new(data));
        for family_name in [FontFamily::Proportional, FontFamily::Name("semibold".into())] {
            if let Some(family) = fonts.families.get_mut(&family_name) {
                if !family.iter().any(|name| name == "ui-cjk") {
                    family.push("ui-cjk".into());
                }
            }
        }
    }
    if let Some(family) = fonts.families.get(&FontFamily::Proportional).cloned() {
        if let Some(semibold_family) = fonts.families.get_mut(&FontFamily::Name("semibold".into())) {
            for fallback in family {
                if !semibold_family.contains(&fallback) {
                    semibold_family.push(fallback);
                }
            }
        }
    }
    ctx.set_fonts(fonts);
}

fn load_font(paths: &[&str]) -> Option<Vec<u8>> {
    paths.iter().find_map(|path| std::fs::read(path).ok())
}

fn load_cjk_font() -> Option<(Vec<u8>, u32)> {
    const CANDIDATES: &[(&str, u32)] = &[
        ("/usr/share/fonts/truetype/wqy/wqy-microhei.ttc", 0),
        ("/usr/share/fonts/opentype/noto/NotoSansCJKsc-Regular.otf", 0),
        ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 2),
        ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 2),
        ("/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf", 0),
        ("C:\\Windows\\Fonts\\msyh.ttc", 0),
        ("C:\\Windows\\Fonts\\msyh.ttf", 0),
        ("C:\\Windows\\Fonts\\simhei.ttf", 0),
        ("C:\\Windows\\Fonts\\simsun.ttc", 0),
        ("C:\\Windows\\Fonts\\Deng.ttf", 0),
        ("/System/Library/Fonts/Hiragino Sans GB.ttc", 0),
        ("/System/Library/Fonts/STHeiti Light.ttc", 0),
        ("/System/Library/Fonts/Supplemental/Songti.ttc", 0),
        ("/System/Library/Fonts/PingFang.ttc", 0),
        ("/Library/Fonts/Arial Unicode.ttf", 0),
        ("/System/Library/Fonts/Supplemental/Arial Unicode.ttf", 0),
    ];
    CANDIDATES.iter().find_map(|(path, index)| {
        std::fs::read(path).ok().map(|bytes| (bytes, *index))
    })
}

fn app_icon() -> egui::IconData {
    egui::IconData {
        rgba: include_bytes!("../assets/uni-recorder.rgba").to_vec(),
        width: 256,
        height: 256,
    }
}

pub fn run(engine: Arc<Engine>) -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_inner_size([IDLE_SIZE.x, IDLE_SIZE.y])
            .with_title("Uni-Recorder")
            .with_transparent(true)
            .with_icon(app_icon()),
        ..Default::default()
    };
    eframe::run_native(
        "Uni-Recorder",
        options,
        Box::new(|cc| {
            install_fonts(&cc.egui_ctx);
            Ok(Box::new(RecorderApp::new(engine)))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follower_trails_the_pointer_in_open_space() {
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 700.0));
        let pointer = Pos2::new(420.0, 280.0);
        let size = recording_cluster_size(0);
        let placed = place_follower(pointer, None, None, screen, size);
        assert!((placed.x - (pointer.x + 22.0)).abs() < 0.5);
        assert!((placed.y - (pointer.y + 18.0)).abs() < 0.5);
    }

    #[test]
    fn follower_steps_aside_from_a_compact_control() {
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 700.0));
        let button = Rect::from_min_size(Pos2::new(48.0, 80.0), Vec2::new(88.0, 34.0));
        let pointer = button.center();
        let size = recording_cluster_size(0);
        let placed = place_follower(pointer, Some(button), None, screen, size);
        let cluster = Rect::from_min_size(placed, size);
        assert!(
            !cluster.intersects(button.expand(6.0)),
            "follower cluster {cluster:?} covered the hovered control {button:?}"
        );
        assert!(
            cluster.left() >= button.right(),
            "follower should sit beside the hovered control, got {cluster:?}"
        );
    }

    #[test]
    fn label_chip_stays_off_the_hovered_control() {
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 700.0));
        let button = Rect::from_min_size(Pos2::new(48.0, 80.0), Vec2::new(88.0, 34.0));
        let chip = label_chip_rect(button, screen, Vec2::new(120.0, 28.0), None);
        assert!(!chip.intersects(button.expand(2.0)));
    }

    #[test]
    fn recording_label_sits_to_the_right_of_the_character() {
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 700.0));
        let button = Rect::from_min_size(Pos2::new(48.0, 80.0), Vec2::new(88.0, 34.0));
        let cluster = Rect::from_min_size(Pos2::new(160.0, 70.0), recording_cluster_size(0));
        let chip = label_chip_rect(button, screen, Vec2::new(120.0, 28.0), Some(cluster));
        assert!(!chip.intersects(button.expand(2.0)));
        assert!(!chip.intersects(cluster.expand(2.0)));
        assert!(
            chip.left() >= cluster.right(),
            "label {chip:?} should sit to the right of the character cluster {cluster:?}"
        );
    }

    #[test]
    fn annotation_chip_stays_off_the_locked_control() {
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 700.0));
        let button = Rect::from_min_size(Pos2::new(48.0, 80.0), Vec2::new(88.0, 34.0));
        let view = EngineView {
            mode: EngineMode::Annotating,
            status: String::new(),
            a11y_status: String::new(),
            voice_limitation: None,
            session: None,
            annotation_draft: Some("Confirm the card before paying".into()),
            annotation_target: None,
            annotation_pointer: None,
            annotation_voice_active: false,
            annotation_heard_voice: false,
            annotation_saved: false,
            annotation_saved_marker: false,
            hover: Point { x: 0, y: 0 },
            hover_target: None,
            last_export: None,
            record_shortcut: "alt+r".into(),
            annotate_shortcut: "alt+e".into(),
            note_shortcut: "f8".into(),
            export_language: "zh".into(),
            export_dir: None,
            export_directory: String::new(),
            speech_pause_secs: 1.4,
            config_path: String::new(),
            settings_error: None,
            dom_timeout_ms: 5000,
            capture_screenshots: true,
            exclude_from_capture: false,
        };
        let cluster = annotation_cluster_rect(Some(button), button.center(), screen, &view);
        let (companion, field) = annotation_parts(cluster, annotation_chip_size(&view));
        assert!(!cluster.intersects(button.expand(4.0)));
        assert!(
            field.left() >= companion.right(),
            "input {field:?} should sit to the right of the character {companion:?}"
        );
        assert!(
            companion.left() >= button.right() || companion.top() >= button.bottom(),
            "character {companion:?} should stay beside the locked control {button:?}"
        );
    }
}

fn apply_capture_exclusion(exclude: bool) {
    #[cfg(windows)]
    unsafe {
        use windows::core::BOOL;
        use windows::Win32::Foundation::{HWND, LPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetWindowThreadProcessId, SetWindowDisplayAffinity,
            WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
        };

        unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == std::process::id() {
                let affinity = if lparam.0 != 0 {
                    WDA_EXCLUDEFROMCAPTURE
                } else {
                    WDA_NONE
                };
                let _ = SetWindowDisplayAffinity(hwnd, affinity);
            }
            BOOL(1)
        }
        let _ = EnumWindows(Some(visit), LPARAM(if exclude { 1 } else { 0 }));
    }
    #[cfg(not(windows))]
    let _ = exclude;
}
