use crate::motion::{self, Spring, Timed, EASE_EMPHASIZED, EASE_STANDARD};
use crate::tokens::{self, InputState, LIGHT};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    Frame, Margin, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2, ViewportBuilder,
    ViewportCommand,
};
use uni_recorder::engine::{Engine, EngineCommand, EngineMode, EngineView};
use uni_recorder::model::{Action, Bounds, MouseButton, Point, Reliability, Step, Target};
use std::sync::Arc;

const BG: Color32 = LIGHT.color.bg_subtle;
const SURFACE: Color32 = LIGHT.color.bg_elevated;
const SURFACE_RAISED: Color32 = LIGHT.color.bg_sunken;
const FIELD: Color32 = LIGHT.color.bg;
const LINE: Color32 = LIGHT.color.border;
const LINE_STRONG: Color32 = LIGHT.color.border_strong;
const TEXT: Color32 = LIGHT.color.fg;
const MUTED: Color32 = LIGHT.color.fg_muted;
const ACCENT: Color32 = LIGHT.color.brand;
const ACCENT_INK: Color32 = LIGHT.color.on_brand;
const CORAL: Color32 = LIGHT.color.danger;
const OK: Color32 = LIGHT.color.success;
const XPATH: Color32 = LIGHT.color.fg_secondary;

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
    drag_from: Option<usize>,
    row_rects: Vec<Rect>,
    start_press: f32,
    restore_frames: u8,
    annotate_seen: bool,
    input_focus: f32,
    note_focus: Vec<f32>,
    note_hover: Vec<f32>,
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
            drag_from: None,
            row_rects: Vec::new(),
            start_press: 0.0,
            restore_frames: 0,
            annotate_seen: false,
            input_focus: 0.0,
            note_focus: Vec::new(),
            note_hover: Vec::new(),
        }
    }

    fn ensure_style(&mut self, ctx: &egui::Context) {
        if self.styled {
            return;
        }
        self.styled = true;
        let mut style = (*ctx.style()).clone();
        style.visuals.dark_mode = false;
        style.visuals.override_text_color = Some(TEXT);
        style.visuals.panel_fill = BG;
        style.visuals.window_fill = SURFACE;
        style.visuals.extreme_bg_color = FIELD;
        style.visuals.faint_bg_color = SURFACE_RAISED;
        style.visuals.widgets.noninteractive.bg_fill = SURFACE;
        style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
        style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE);
        style.visuals.widgets.inactive.bg_fill = SURFACE_RAISED;
        style.visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
        style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, LINE);
        style.visuals.widgets.inactive.corner_radius = CornerRadius::same(LIGHT.radius.md as u8);
        style.visuals.widgets.hovered.bg_fill = LIGHT.color.brand_subtle;
        style.visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
        style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, LINE_STRONG);
        style.visuals.widgets.hovered.corner_radius = CornerRadius::same(LIGHT.radius.md as u8);
        style.visuals.widgets.active.bg_fill = LIGHT.color.bg;
        style.visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT);
        style.visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
        style.visuals.widgets.active.corner_radius = CornerRadius::same(LIGHT.radius.md as u8);
        style.visuals.selection.bg_fill = LIGHT.color.brand_subtle;
        style.visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
        style.visuals.text_cursor.stroke = Stroke::new(1.4_f32, ACCENT);
        style.visuals.window_corner_radius = CornerRadius::same(LIGHT.radius.xl as u8);
        style.spacing.interact_size = Vec2::new(LIGHT.size.control_lg, LIGHT.size.control_sm);
        style.spacing.item_spacing = Vec2::new(LIGHT.space.sm, LIGHT.space.sm);
        style.spacing.button_padding = Vec2::new(LIGHT.space.md, LIGHT.space.sm);
        style.spacing.window_margin = Margin::same(0);
        ctx.set_style(style);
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
                let size = ctx
                    .input(|input| input.viewport().monitor_size)
                    .unwrap_or(Vec2::new(1920.0, 1200.0));
                ctx.send_viewport_cmd(ViewportCommand::Decorations(false));
                ctx.send_viewport_cmd(ViewportCommand::Resizable(false));
                ctx.send_viewport_cmd(ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(egui::pos2(0.0, 0.0)));
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(true));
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
                let [r, g, b, _] = BG.to_normalized_gamma_f32();
                [r, g, b, 1.0]
            }
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.ensure_style(ctx);
        let view = self.engine.snapshot();
        let animated = true;
        ctx.request_repaint_after(std::time::Duration::from_millis(if animated { 16 } else { 50 }));
        self.sync_window(ctx, view.mode);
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
        let dt = self.frame_dt(ctx);
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(BG).inner_margin(Margin::same(LIGHT.space.lg as i8)))
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(SURFACE)
                    .stroke(Stroke::new(1.0_f32, LINE))
                    .corner_radius(LIGHT.radius.xl)
                    .inner_margin(Margin::same(LIGHT.space.lg as i8))
                    .show(ui, |ui| {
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
                            ui.add_space(LIGHT.space.md);
                            ui.vertical(|ui| {
                                ui.add_space(LIGHT.space.sm);
                                ui.label(semibold("Uni-Recorder", LIGHT.font.xl, TEXT));
                                ui.label(
                                    RichText::new("指向元素，角色跟着指针。")
                                        .size(LIGHT.font.sm)
                                        .color(MUTED),
                                );
                            });
                        });
                        ui.add_space(LIGHT.space.lg);
                        shortcut_row(ui, &view.record_shortcut, "开始或停止录制");
                        ui.add_space(LIGHT.space.sm);
                        shortcut_row(ui, &view.annotate_shortcut, "标注指针下的元素");
                        ui.add_space(LIGHT.space.md);
                        ui.label(
                            RichText::new(display_a11y(&view.a11y_status))
                                .size(LIGHT.font.xs)
                                .color(TEXT),
                        );
                        ui.add_space(LIGHT.space.xs);
                        let voice = view
                            .voice_limitation
                            .as_deref()
                            .map(display_voice)
                            .unwrap_or_else(|| "可以使用语音备注。".into());
                        ui.label(RichText::new(voice).size(LIGHT.font.xs).color(MUTED));
                        ui.add_space(LIGHT.space.lg);
                        let start = paint_primary_button(ui, "开始录制", self.start_press);
                        let pressed = start.is_pointer_button_down_on();
                        let press_target = if pressed { 1.0 } else { 0.0 };
                        self.start_press = tokens::approach(self.start_press, press_target, dt);
                        if start.clicked() {
                            self.engine.command(EngineCommand::ToggleRecord);
                        }
                        ui.add_space(LIGHT.space.sm);
                        ui.label(
                            RichText::new(display_status(&view.status))
                                .size(LIGHT.font.xs)
                                .color(MUTED),
                        );
                        ui.add_space(LIGHT.space.xs);
                    });
            });
    }

    fn overlay(&mut self, ctx: &egui::Context, view: &EngineView) {
        let time = ctx.input(|input| input.time);
        let dt = self.frame_dt(ctx);
        let count = view.session.as_ref().map(|session| session.steps.len()).unwrap_or(0);
        if count != self.shown_count {
            self.count_from = self.shown_count;
            self.shown_count = count;
            self.count_anim = Some(Timed::start(time, 0.18, EASE_EMPHASIZED));
        }
        let pointer = screen_to_local(ctx, view.hover);
        let target = view
            .hover_target
            .as_ref()
            .or(view.annotation_target.as_ref());
        let target_rect = target
            .and_then(|item| item.bounds.map(|bounds| (item, bounds)))
            .and_then(|(item, bounds)| bounds_to_local(ctx, bounds).map(|rect| visual_bounds(rect, item)))
            .filter(|rect| rect.width() < 560.0 && rect.height() < 240.0);
        let screen = ctx
            .input(|input| input.viewport().inner_rect)
            .unwrap_or(Rect::from_min_size(Pos2::ZERO, Vec2::new(1920.0, 1200.0)));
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
            self.input_focus = tokens::approach(self.input_focus, focus_target, dt);
        } else {
            self.annotate_seen = false;
            self.input_focus = 0.0;
        }
        let appear = self
            .chip_appear
            .map(|anim| anim.progress(time))
            .unwrap_or(1.0);

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(Color32::TRANSPARENT))
            .show(ctx, |ui| {
                let painter = ui.painter();
                let screen = ui.max_rect();
                if let Some(rect) = self.highlight.filter(|rect| {
                    rect.width() < 560.0 && rect.height() < 240.0
                }) {
                    paint_highlight(painter, rect, time as f32, view.mode == EngineMode::Annotating);
                }

                let mood = if view.annotation_saved {
                    CompanionMood::Saved
                } else if view.annotation_voice_active {
                    CompanionMood::Listening
                } else {
                    CompanionMood::Idle
                };
                if view.mode == EngineMode::Annotating {
                    let companion = Rect::from_center_size(follow, Vec2::splat(COMPANION));
                    let mut field = annotation_field_beside(companion, annotation_chip_size(view), screen);
                    field = field.translate(Vec2::new(0.0, (1.0 - appear) * 6.0));
                    paint_companion(painter, companion, mood, time as f32, look);
                    paint_annotation_chip(
                        painter,
                        field,
                        view,
                        (appear, time as f32, self.input_focus),
                    );
                } else {
                    let cluster = paint_follower(
                        painter,
                        follow,
                        screen,
                        (
                            self.count_from,
                            count,
                            self.count_anim.map(|anim| anim.progress(time)).unwrap_or(1.0),
                        ),
                        time as f32,
                        look,
                    );
                    if let (Some(rect), Some(target)) = (
                        self.highlight.filter(|rect| {
                            rect.width() < 560.0 && rect.height() < 240.0
                        }),
                        target,
                    ) {
                        paint_label_chip(
                            painter,
                            rect,
                            screen,
                            target,
                            appear.max(0.15),
                            Some(cluster),
                        );
                    }
                }
            });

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
            self.note_focus = vec![0.0; steps.len()];
            self.note_hover = vec![0.0; steps.len()];
        }
        let dt = self.frame_dt(ctx);
        egui::TopBottomPanel::top("toolbar")
            .frame(Frame::NONE.fill(BG).inner_margin(Margin::symmetric(LIGHT.space.lg as i8, LIGHT.space.md as i8)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let time = ui.input(|input| input.time) as f32;
                    let (face, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
                    paint_companion(ui.painter(), face, CompanionMood::Idle, time, Vec2::ZERO);
                    ui.add_space(LIGHT.space.xs);
                    ui.vertical(|ui| {
                        ui.label(semibold("复核步骤", LIGHT.font.lg, TEXT));
                        ui.label(
                            RichText::new(format!(
                                "已记录 {} 步  ·  拖动调整顺序",
                                steps.len()
                            ))
                            .size(LIGHT.font.xs)
                            .color(MUTED),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        let export = ui.add(
                            egui::Button::new(semibold("导出", LIGHT.font.sm, ACCENT_INK))
                                .fill(ACCENT)
                                .corner_radius(LIGHT.radius.md)
                                .min_size(Vec2::new(96.0, LIGHT.size.control_md)),
                        );
                        if export.clicked() {
                            self.engine.command(EngineCommand::Export);
                        }
                        let restart = ui.add(
                            egui::Button::new(RichText::new("新录制").size(LIGHT.font.sm).color(TEXT))
                                .fill(SURFACE)
                                .stroke(Stroke::new(1.0_f32, LINE))
                                .corner_radius(LIGHT.radius.md)
                                .min_size(Vec2::new(96.0, LIGHT.size.control_md)),
                        );
                        if restart.clicked() {
                            self.review_notes.clear();
                            self.engine.command(EngineCommand::NewSession);
                        }
                    });
                });
                ui.add_space(LIGHT.space.sm);
                ui.label(RichText::new(display_status(&view.status)).size(LIGHT.font.xs).color(MUTED));
            });
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(BG).inner_margin(Margin::symmetric(LIGHT.space.lg as i8, LIGHT.space.sm as i8)))
            .show(ctx, |ui| {
                if steps.is_empty() || self.review_notes.len() != steps.len() {
                    ui.add_space(24.0);
                    ui.label(RichText::new("这次录制没有步骤。").size(LIGHT.font.sm).color(MUTED));
                    return;
                }
                self.row_rects.clear();
                let mut drop_to = None;
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for (index, step) in steps.iter().enumerate() {
                        if index >= self.review_notes.len() {
                            break;
                        }
                        let dragging = self.drag_from == Some(index);
                        let response = self.step_row(ui, index, step, steps.len(), dragging, dt);
                        self.row_rects.push(response.rect);
                        ui.add_space(LIGHT.space.sm);
                    }
                });
                if let Some(from) = self.drag_from {
                    if ui.input(|input| input.pointer.any_released()) {
                        let pointer = ui.input(|input| {
                            input
                                .pointer
                                .interact_pos()
                                .or(input.pointer.latest_pos())
                                .or(input.pointer.hover_pos())
                        });
                        if let Some(pointer) = pointer {
                            drop_to = self
                                .row_rects
                                .iter()
                                .position(|rect| pointer.y < rect.center().y)
                                .or(Some(self.row_rects.len().saturating_sub(1)));
                        }
                        if let Some(mut to) = drop_to {
                            if to > from {
                                to = to.saturating_sub(1);
                            }
                            if to != from && to < steps.len() {
                                self.engine.command(EngineCommand::MoveStep { from, to });
                                let note = self.review_notes.remove(from);
                                self.review_notes.insert(to, note);
                            }
                        }
                        self.drag_from = None;
                    } else if let Some(pointer) = ui.input(|input| input.pointer.hover_pos()) {
                        if let Some(rect) = self.row_rects.iter().find(|rect| {
                            pointer.y >= rect.top() && pointer.y <= rect.bottom()
                        }) {
                            ui.painter().hline(
                                rect.x_range(),
                                if pointer.y < rect.center().y {
                                    rect.top() - 3.0
                                } else {
                                    rect.bottom() + 3.0
                                },
                                Stroke::new(2.0_f32, ACCENT),
                            );
                        }
                    }
                }
            });
    }

    fn step_row(
        &mut self,
        ui: &mut egui::Ui,
        index: usize,
        step: &Step,
        len: usize,
        dragging: bool,
        dt: f32,
    ) -> egui::Response {
        let fill = if dragging {
            LIGHT.color.brand_subtle
        } else {
            SURFACE
        };
        Frame::NONE
            .fill(fill)
            .stroke(Stroke::new(1.0_f32, if dragging { ACCENT } else { LINE }))
            .corner_radius(LIGHT.radius.lg)
            .inner_margin(Margin::symmetric(LIGHT.space.md as i8, LIGHT.space.sm as i8))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (handle, handle_response) =
                        ui.allocate_exact_size(Vec2::new(28.0, LIGHT.size.control_md), Sense::drag());
                    paint_drag_handle(ui.painter(), handle, MUTED);
                    if handle_response.drag_started() {
                        self.drag_from = Some(index);
                    }
                    handle_response.on_hover_text("拖动调整顺序");
                    let (badge, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                    ui.painter()
                        .circle_filled(badge.center(), 14.0, SURFACE_RAISED);
                    ui.painter().text(
                        badge.center(),
                        Align2::CENTER_CENTER,
                        format!("{}", index + 1),
                        FontId::new(LIGHT.font.xs, FontFamily::Name("semibold".into())),
                        ACCENT,
                    );
                    ui.vertical(|ui| {
                        ui.label(semibold(&review_summary(step), LIGHT.font.sm, TEXT));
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
                        ui.label(RichText::new(meta).size(LIGHT.font.xs).color(MUTED));
                        if let Some(xpath) = step.target.dom.as_ref().and_then(|dom| dom.xpath.as_deref())
                        {
                            if !xpath.is_empty() {
                                ui.label(
                                    RichText::new(format!("XPath  {xpath}"))
                                        .size(LIGHT.font.xs)
                                        .color(XPATH),
                                );
                            }
                        }
                    });
                    if step.target.reliability == Reliability::Low {
                        ui.with_layout(egui::Layout::right_to_left(Align::TOP), |ui| {
                            ui.label(RichText::new("可靠性较低").size(LIGHT.font.xs).color(CORAL));
                        });
                    }
                });
                ui.add_space(LIGHT.space.sm);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("备注").size(LIGHT.font.xs).color(MUTED));
                    let width = (ui.available_width() - 230.0).max(160.0);
                    let note = paint_note_field(ui, self, index, width, dt);
                    if note.changed() {
                        let edited = self.review_notes.get(index).cloned().unwrap_or_default();
                        self.engine.command(EngineCommand::EditNote {
                            index,
                            note: edited,
                        });
                    }
                    if quiet_button(ui, "上移").clicked() && index > 0 {
                        self.engine.command(EngineCommand::MoveStep {
                            from: index,
                            to: index - 1,
                        });
                        self.review_notes.swap(index, index - 1);
                        self.note_focus.swap(index, index - 1);
                        self.note_hover.swap(index, index - 1);
                    }
                    if quiet_button(ui, "下移").clicked() && index + 1 < len {
                        self.engine.command(EngineCommand::MoveStep {
                            from: index,
                            to: index + 1,
                        });
                        self.review_notes.swap(index, index + 1);
                        self.note_focus.swap(index, index + 1);
                        self.note_hover.swap(index, index + 1);
                    }
                    if quiet_button(ui, "删除").clicked() {
                        self.engine.command(EngineCommand::DeleteStep(index));
                        if index < self.review_notes.len() {
                            self.review_notes.remove(index);
                        }
                        if index < self.note_focus.len() {
                            self.note_focus.remove(index);
                        }
                        if index < self.note_hover.len() {
                            self.note_hover.remove(index);
                        }
                    }
                });
            })
            .response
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

fn shortcut_row(ui: &mut egui::Ui, shortcut: &str, label: &str) {
    ui.horizontal(|ui| {
        let text = shortcut_label(shortcut);
        let galley = ui.painter().layout_no_wrap(
            text.clone(),
            FontId::new(LIGHT.font.xs, FontFamily::Name("semibold".into())),
            TEXT,
        );
        let width = galley.size().x + LIGHT.space.md * 2.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, LIGHT.size.control_sm), Sense::hover());
        ui.painter().rect(
            rect,
            LIGHT.radius.md,
            SURFACE_RAISED,
            Stroke::new(1.0_f32, LINE),
            StrokeKind::Inside,
        );
        ui.painter().galley(
            Pos2::new(
                rect.center().x - galley.size().x * 0.5,
                rect.center().y - galley.size().y * 0.5,
            ),
            galley,
            TEXT,
        );
        ui.label(RichText::new(label).size(LIGHT.font.sm).color(TEXT));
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

fn quiet_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(LIGHT.font.xs).color(TEXT))
            .fill(SURFACE)
            .stroke(Stroke::new(1.0_f32, LINE))
            .corner_radius(LIGHT.radius.md)
            .min_size(Vec2::new(58.0, LIGHT.size.control_sm)),
    )
}

fn paint_primary_button(ui: &mut egui::Ui, label: &str, press: f32) -> egui::Response {
    let width = ui.available_width();
    let height = LIGHT.size.control_lg - press * 1.5;
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, LIGHT.size.control_lg), Sense::click());
    let draw = Rect::from_center_size(rect.center(), Vec2::new(width - press * 2.0, height));
    let fill = if response.is_pointer_button_down_on() {
        LIGHT.color.brand_active
    } else if response.hovered() {
        LIGHT.color.brand_hover
    } else {
        ACCENT
    };
    ui.painter()
        .rect(draw, LIGHT.radius.md, fill, Stroke::NONE, StrokeKind::Inside);
    if response.has_focus() {
        paint_focus_ring(ui.painter(), draw, LIGHT.radius.md);
    }
    ui.painter().text(
        draw.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::new(LIGHT.font.sm, FontFamily::Name("semibold".into())),
        ACCENT_INK,
    );
    response
}

fn paint_focus_ring(painter: &egui::Painter, rect: Rect, radius: f32) {
    let ring = rect.expand(LIGHT.size.focus_offset + LIGHT.size.focus_ring * 0.5);
    painter.rect(
        ring,
        radius + LIGHT.size.focus_offset,
        Color32::TRANSPARENT,
        Stroke::new(LIGHT.size.focus_ring, LIGHT.color.focus),
        StrokeKind::Outside,
    );
}

fn paint_input_chrome(painter: &egui::Painter, rect: Rect, focus_t: f32, hover_t: f32) {
    let state = InputState::resolve(false, focus_t > 0.5, hover_t > 0.5);
    let target = tokens::input_chrome(state);
    let idle = tokens::input_chrome(InputState::Normal);
    let fill = tokens::mix(idle.fill, target.fill, focus_t.max(hover_t * 0.35));
    let border = tokens::mix(idle.border, target.border, focus_t.max(hover_t));
    painter.rect(
        rect,
        LIGHT.radius.md,
        fill,
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );
    if target.ring && focus_t > 0.05 {
        let ring = rect.expand(LIGHT.size.focus_offset + LIGHT.size.focus_ring * 0.5);
        painter.rect(
            ring,
            LIGHT.radius.md + LIGHT.size.focus_offset,
            Color32::TRANSPARENT,
            Stroke::new(
                LIGHT.size.focus_ring,
                Color32::from_rgba_unmultiplied(
                    LIGHT.color.focus.r(),
                    LIGHT.color.focus.g(),
                    LIGHT.color.focus.b(),
                    (focus_t.clamp(0.0, 1.0) * 255.0) as u8,
                ),
            ),
            StrokeKind::Outside,
        );
    }
}

fn paint_note_field(
    ui: &mut egui::Ui,
    app: &mut RecorderApp,
    index: usize,
    width: f32,
    dt: f32,
) -> egui::Response {
    if app.note_focus.len() <= index {
        app.note_focus.resize(index + 1, 0.0);
        app.note_hover.resize(index + 1, 0.0);
    }
    let height = LIGHT.size.control_sm;
    let (rect, hover) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let id = ui.id().with(("review-note", index));
    let focused = ui.memory(|memory| memory.has_focus(id));
    app.note_focus[index] = tokens::approach(app.note_focus[index], if focused { 1.0 } else { 0.0 }, dt);
    app.note_hover[index] = tokens::approach(
        app.note_hover[index],
        if hover.hovered() { 1.0 } else { 0.0 },
        dt,
    );
    paint_input_chrome(
        ui.painter(),
        rect,
        app.note_focus[index],
        app.note_hover[index],
    );
    let Some(note_text) = app.review_notes.get_mut(index) else {
        return hover;
    };
    let inner = rect.shrink2(Vec2::new(LIGHT.space.sm, LIGHT.space.xs));
    ui.put(
        inner,
        egui::TextEdit::singleline(note_text)
            .id(id)
            .frame(false)
            .desired_width(inner.width())
            .hint_text("添加备注")
            .text_color(TEXT)
            .font(FontId::new(LIGHT.font.sm, FontFamily::Proportional)),
    )
}

fn paint_drag_handle(painter: &egui::Painter, rect: Rect, color: Color32) {
    for row in 0..3 {
        for col in 0..2 {
            let center = Pos2::new(
                rect.left() + 5.0 + col as f32 * 6.0,
                rect.top() + 7.0 + row as f32 * 6.0,
            );
            painter.circle_filled(center, 1.5, color);
        }
    }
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
    Vec2::new(width, LIGHT.size.control_md)
}

fn annotation_cluster_size(view: &EngineView) -> Vec2 {
    let chip = annotation_chip_size(view);
    Vec2::new(
        COMPANION + LIGHT.space.md + chip.x,
        COMPANION.max(chip.y + LIGHT.size.focus_ring * 2.0 + LIGHT.size.focus_offset),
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
            companion.right() + LIGHT.space.md,
            cluster.center().y - chip_size.y * 0.5,
        ),
        chip_size,
    );
    (companion, field)
}

fn annotation_field_beside(companion: Rect, chip_size: Vec2, screen: Rect) -> Rect {
    let origin = clamp_origin(
        Pos2::new(
            companion.right() + LIGHT.space.md,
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
    painter.rect(
        rect,
        LIGHT.radius.md,
        Color32::from_rgba_unmultiplied(24, 24, 27, if locked { 18 } else { (8.0 + 8.0 * pulse) as u8 }),
        Stroke::new(1.6_f32, Color32::from_rgba_unmultiplied(24, 24, 27, alpha)),
        StrokeKind::Outside,
    );
}

fn paint_chip_shell(painter: &egui::Painter, rect: Rect, radius: f32, appear: f32) {
    painter.rect(
        rect,
        radius,
        fade(SURFACE, appear),
        Stroke::new(1.0_f32, fade(LINE, appear)),
        StrokeKind::Inside,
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
        FontId::new(LIGHT.font.xs, FontFamily::Name("semibold".into())),
        fade(TEXT, appear),
    );
    let size = Vec2::new(
        (galley.size().x + 30.0).min(screen.width() - 16.0),
        LIGHT.size.control_sm,
    );
    let mut rect = label_chip_rect(element, screen, size, after);
    rect = rect.translate(Vec2::new(0.0, (1.0 - appear) * 5.0));
    paint_chip_shell(painter, rect, LIGHT.radius.md, appear);
    painter.circle_filled(
        Pos2::new(rect.left() + 11.0, rect.center().y),
        3.0,
        fade(ACCENT, appear),
    );
    painter.galley(
        Pos2::new(rect.left() + 18.0, rect.center().y - galley.size().y * 0.5),
        galley,
        fade(TEXT, appear),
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
        FontId::new(LIGHT.font.sm, FontFamily::Name("semibold".into())),
        TEXT,
    );
    let chip_w = recording_chip_width(count);
    let mut min = Pos2::new(follow.x + COMPANION * 0.46, follow.y - LIGHT.size.control_sm * 0.5);
    min.x = min.x.clamp(screen.left() + 8.0, screen.right() - chip_w - 8.0);
    min.y = min.y.clamp(screen.top() + 8.0, screen.bottom() - LIGHT.size.control_md);
    let chip = Rect::from_min_size(min, Vec2::new(chip_w, LIGHT.size.control_sm));
    paint_chip_shell(painter, chip, LIGHT.radius.md, 1.0);
    let pulse = 0.55 + 0.45 * ((time * 3.2).sin() * 0.5 + 0.5);
    painter.circle_filled(
        Pos2::new(chip.left() + 16.0, chip.center().y),
        4.4,
        Color32::from_rgba_unmultiplied(239, 68, 68, (170.0 + 70.0 * pulse) as u8),
    );
    painter.galley(
        Pos2::new(chip.left() + 27.0, chip.center().y - galley.size().y * 0.5),
        galley,
        TEXT,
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
    let font = FontId::new(LIGHT.font.xs, FontFamily::Proportional);
    if (t - 1.0).abs() < f32::EPSILON || from == to {
        painter.text(
            center,
            Align2::CENTER_CENTER,
            format!("{to} 步"),
            font,
            MUTED,
        );
        return;
    }
    let rise = 10.0 * t;
    painter.text(
        center + Vec2::new(0.0, -rise),
        Align2::CENTER_CENTER,
        format!("{from} 步"),
        font.clone(),
        Color32::from_rgba_unmultiplied(MUTED.r(), MUTED.g(), MUTED.b(), ((1.0 - t) * 255.0) as u8),
    );
    painter.text(
        center + Vec2::new(0.0, 10.0 - rise),
        Align2::CENTER_CENTER,
        format!("{to} 步"),
        font,
        Color32::from_rgba_unmultiplied(MUTED.r(), MUTED.g(), MUTED.b(), (t * 255.0) as u8),
    );
}

fn fit_label(painter: &egui::Painter, text: &str, font: FontId, max_width: f32) -> String {
    if painter.layout_no_wrap(text.to_string(), font.clone(), TEXT).size().x <= max_width {
        return text.to_string();
    }
    let mut out = String::new();
    for ch in text.chars() {
        let mut next = out.clone();
        next.push(ch);
        next.push('…');
        if painter.layout_no_wrap(next.clone(), font.clone(), TEXT).size().x > max_width {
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
    let caption_color = if view.annotation_saved { OK } else { TEXT };
    let caption_font = FontId::new(LIGHT.font.xs, FontFamily::Name("semibold".into()));
    let caption = fit_label(painter, &caption, caption_font.clone(), 88.0);
    let caption_galley = painter.layout_no_wrap(caption, caption_font, fade(caption_color, appear));

    // The chip is the input. Idle fill is sunken; focus brightens it and draws
    // the theme border plus a focus ring. No drop shadow.
    if view.annotation_saved {
        paint_chip_shell(painter, field, LIGHT.radius.md, appear);
    } else {
        paint_input_chrome(painter, field, focus_t * appear, 0.0);
    }

    painter.galley(
        Pos2::new(
            field.left() + LIGHT.space.sm,
            field.center().y - caption_galley.size().y * 0.5,
        ),
        caption_galley.clone(),
        fade(caption_color, appear),
    );

    let split = field.left() + LIGHT.space.md + caption_galley.size().x;
    painter.line_segment(
        [
            Pos2::new(split, field.top() + LIGHT.space.sm),
            Pos2::new(split, field.bottom() - LIGHT.space.sm),
        ],
        Stroke::new(1.0_f32, fade(LINE, appear)),
    );

    if view.annotation_saved {
        let check = Pos2::new(field.right() - 16.0, field.center().y);
        painter.circle_filled(check, 8.0, fade(OK, appear));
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
        MUTED
    } else {
        TEXT
    };
    let text_font = FontId::new(LIGHT.font.sm, FontFamily::Proportional);
    let text_left = split + LIGHT.space.sm;
    let shown = fit_label(
        painter,
        &shown,
        text_font.clone(),
        (field.right() - if view.annotation_saved { 32.0 } else { 12.0 } - text_left).max(24.0),
    );
    let text_galley = painter.layout_no_wrap(shown, text_font.clone(), fade(text_color, appear));
    let clipped = painter.with_clip_rect(field.shrink2(Vec2::new(LIGHT.space.sm, LIGHT.space.xs)));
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
                .layout_no_wrap(draft, text_font, TEXT)
                .size()
                .x
        };
        let caret_x = (text_left + typed + 1.0).min(field.right() - 10.0);
        painter.line_segment(
            [
                Pos2::new(caret_x, field.top() + 8.0),
                Pos2::new(caret_x, field.bottom() - 8.0),
            ],
            Stroke::new(1.4_f32, fade(ACCENT, appear)),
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
        painter.circle_filled(check, 6.2 * scale, OK);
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
    let label = step.target.short_label();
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
            if modifiers.is_empty() {
                format!("在 {label} 上按下 {key}")
            } else {
                format!("在 {label} 上按下 {}+{key}", modifiers.join("+"))
            }
        }
        Action::Shortcut { chord } => format!("在 {label} 中使用快捷键 {chord}"),
        Action::Scroll { delta_x, delta_y } => {
            format!("在 {label} 上滚动 ({delta_x}, {delta_y})")
        }
        Action::Marker => format!("标记 {label}"),
    }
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

pub fn run(engine: Arc<Engine>) -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_inner_size([IDLE_SIZE.x, IDLE_SIZE.y])
            .with_title("Uni-Recorder")
            .with_transparent(true),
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
