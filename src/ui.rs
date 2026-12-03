use std::mem;

use eframe::egui::{self, Align2, Color32, CornerRadius, Margin, RichText, Stroke, Vec2};

use crate::control::{
    has_boot_default_conf, zeroize_string, ApplyOutcome, AudioConfig, BitDepth, SampleRate,
    SecretPassword,
};
use crate::hardware::{HardwareState, Sn6140Device};
use crate::worker::{BackgroundHandle, WorkerCommand, WorkerEvent};

const BG_PRIMARY: Color32 = Color32::from_rgb(0x1e, 0x1e, 0x1e);
const BG_SURFACE: Color32 = Color32::from_rgb(0x2a, 0x2d, 0x2e);
const BG_HOVER: Color32 = Color32::from_rgb(0x35, 0x39, 0x3b);
const BORDER_SUBTLE: Color32 = Color32::from_rgb(0x3c, 0x40, 0x43);
const ACCENT: Color32 = Color32::from_rgb(0x3d, 0xae, 0xe9);
const ACCENT_FILL: Color32 = Color32::from_rgb(0x23, 0x4d, 0x63);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xef, 0xf0, 0xf1);
const TEXT_MUTED: Color32 = Color32::from_rgb(0xa1, 0xa9, 0xb1);
const STATUS_GREEN: Color32 = Color32::from_rgb(0x27, 0xae, 0x60);
const STATUS_IDLE: Color32 = Color32::from_rgb(0x7f, 0x8c, 0x8d);
const WARN_AMBER: Color32 = Color32::from_rgb(0xf6, 0x74, 0x00);
const ERROR_BG: Color32 = Color32::from_rgb(0x3b, 0x1d, 0x20);
const ERROR_BORDER: Color32 = Color32::from_rgb(0xda, 0x44, 0x53);
const ERROR_TEXT: Color32 = Color32::from_rgb(0xf5, 0xa3, 0xab);

#[derive(Debug, Clone)]
enum DeviceStatus {
    Scanning,
    Ready(Sn6140Device),
    NotFound(String),
}

#[derive(Debug, Clone)]
enum FooterStatus {
    Ready(String),
    Busy(String),
    Error(String),
}

struct AuthModalState {
    open: bool,
    password: String,
    error_msg: Option<String>,
    needs_focus: bool,
}

impl AuthModalState {
    fn new() -> Self {
        Self {
            open: false,
            password: String::new(),
            error_msg: None,
            needs_focus: false,
        }
    }

    fn open_modal(&mut self) {
        zeroize_string(&mut self.password);
        self.error_msg = None;
        self.open = true;
        self.needs_focus = true;
    }

    fn close_modal(&mut self) {
        zeroize_string(&mut self.password);
        self.error_msg = None;
        self.open = false;
        self.needs_focus = false;
    }

    fn take_password(&mut self) -> SecretPassword {
        let raw = mem::take(&mut self.password);
        SecretPassword::new(raw)
    }
}

impl Drop for AuthModalState {
    fn drop(&mut self) {
        zeroize_string(&mut self.password);
    }
}

pub struct Sn6140App {
    worker: BackgroundHandle,
    device: DeviceStatus,
    hw_state: HardwareState,
    applied: AudioConfig,
    staged: AudioConfig,
    boot_default_saved: bool,
    busy: bool,
    footer: FooterStatus,
    auth_modal: AuthModalState,
}

impl Sn6140App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        apply_breeze_dark_style(&cc.egui_ctx);
        let worker = BackgroundHandle::spawn(cc.egui_ctx.clone());
        let initial_cfg = AudioConfig::default();

        Self {
            worker,
            device: DeviceStatus::Scanning,
            hw_state: HardwareState::Idle,
            applied: initial_cfg.clone(),
            staged: initial_cfg,
            boot_default_saved: has_boot_default_conf(),
            busy: false,
            footer: FooterStatus::Busy("Scanning ALSA codecs & PipeWire sinks...".to_string()),
            auth_modal: AuthModalState::new(),
        }
    }

    fn has_unapplied_changes(&self) -> bool {
        self.staged != self.applied
    }

    fn drain_events(&mut self) {
        while let Some(event) = self.worker.try_recv() {
            match event {
                WorkerEvent::DiscoveryFinished(Ok(dev)) => {
                    if let Some(rate) = dev.initial_rate {
                        self.applied.rate = rate;
                        self.staged.rate = rate;
                    }
                    if let Some(depth) = dev.initial_bit_depth {
                        self.applied.depth = depth;
                        self.staged.depth = depth;
                    }
                    self.footer = FooterStatus::Ready(format!(
                        "Detected {} (card {})",
                        dev.codec_name, dev.card_index
                    ));
                    self.device = DeviceStatus::Ready(dev);
                }
                WorkerEvent::DiscoveryFinished(Err(err)) => {
                    self.footer = FooterStatus::Error("SN6140 hardware not available".to_string());
                    self.device = DeviceStatus::NotFound(err);
                }
                WorkerEvent::TelemetryUpdate { hw_state, graph } => {
                    self.hw_state = hw_state;
                    if !self.busy && !self.has_unapplied_changes() {
                        if let Some(g) = graph {
                            if let Some(rate) = g.active_rate {
                                self.applied.rate = rate;
                                self.staged.rate = rate;
                            }
                        }
                    }
                }
                WorkerEvent::ApplyFinished {
                    outcome,
                    applied_config,
                    boot_default_saved,
                } => {
                    self.busy = false;
                    self.boot_default_saved = boot_default_saved;
                    match outcome {
                        ApplyOutcome::Success(msg) => {
                            self.applied = applied_config;
                            self.auth_modal.close_modal();
                            self.footer = FooterStatus::Ready(msg);
                        }
                        ApplyOutcome::AuthFailed => {
                            zeroize_string(&mut self.auth_modal.password);
                            self.auth_modal.error_msg =
                                Some("Incorrect password. Please try again.".to_string());
                            self.auth_modal.needs_focus = true;
                            self.footer = FooterStatus::Error("Authentication failed".to_string());
                        }
                        ApplyOutcome::Failed(err) => {
                            self.auth_modal.close_modal();
                            self.footer = FooterStatus::Error(err);
                        }
                    }
                }
            }
        }
    }

    fn submit_authenticated_apply(&mut self) {
        if self.busy || self.auth_modal.password.is_empty() {
            return;
        }
        let DeviceStatus::Ready(dev) = &self.device else {
            return;
        };

        let password = self.auth_modal.take_password();
        self.auth_modal.error_msg = None;
        self.busy = true;
        self.footer =
            FooterStatus::Busy("Authenticating & applying SN6140 settings...".to_string());

        self.worker.send(WorkerCommand::ApplyConfig {
            node_name: dev.node_name.clone(),
            config: self.staged.clone(),
            password,
        });
    }

    fn render_auth_modal(&mut self, ctx: &egui::Context) {
        if !self.auth_modal.open {
            return;
        }

        // Dimmed backdrop covering the main window so background controls cannot be clicked.
        let screen_rect = ctx.screen_rect();
        egui::Area::new(egui::Id::new("auth_modal_backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(screen_rect.min)
            .show(ctx, |ui| {
                let (_resp, painter) =
                    ui.allocate_painter(screen_rect.size(), egui::Sense::click());
                painter.rect_filled(
                    screen_rect,
                    CornerRadius::ZERO,
                    Color32::from_rgba_unmultiplied(0, 0, 0, 155),
                );
            });

        let mut trigger_submit = false;
        let mut trigger_cancel = false;

        if !self.busy && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            trigger_cancel = true;
        }

        egui::Window::new("Authentication Required")
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .collapsible(false)
            .resizable(false)
            .default_width(350.0)
            .max_width(350.0)
            .order(egui::Order::Foreground)
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(BG_PRIMARY)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::same(16)),
            )
            .show(ctx, |ui| {
                ui.set_width(318.0);
                ui.label(
                    RichText::new("Enter your password to apply SN6140 audio settings:")
                        .size(12.5)
                        .color(TEXT_PRIMARY),
                );
                ui.add_space(10.0);

                ui.add_enabled_ui(!self.busy, |ui| {
                    let input = egui::TextEdit::singleline(&mut self.auth_modal.password)
                        .password(true)
                        .hint_text("User password")
                        .desired_width(f32::INFINITY);

                    let resp = ui.add(input);
                    if self.auth_modal.needs_focus {
                        resp.request_focus();
                        self.auth_modal.needs_focus = false;
                    }
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        trigger_submit = true;
                    }
                });

                if let Some(err) = &self.auth_modal.error_msg {
                    ui.add_space(6.0);
                    ui.label(RichText::new(err).size(11.5).color(ERROR_TEXT));
                }

                if self.busy {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(13.0).color(ACCENT));
                        ui.label(
                            RichText::new("Authenticating & applying settings...")
                                .size(11.5)
                                .color(TEXT_MUTED),
                        );
                    });
                }

                ui.add_space(14.0);

                ui.horizontal(|ui| {
                    let avail = ui.available_width();
                    let spacing = 8.0;
                    let btn_w = (avail - spacing) / 2.0;

                    let cancel_btn = egui::Button::new(
                        RichText::new("Cancel").size(12.0).color(TEXT_PRIMARY),
                    )
                    .min_size(Vec2::new(btn_w, 28.0))
                    .fill(BG_SURFACE)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .corner_radius(CornerRadius::same(4));

                    if ui.add_enabled(!self.busy, cancel_btn).clicked() {
                        trigger_cancel = true;
                    }

                    ui.add_space(spacing);

                    let can_confirm = !self.busy && !self.auth_modal.password.is_empty();
                    let confirm_btn = egui::Button::new(
                        RichText::new("Confirm & Apply")
                            .size(12.0)
                            .strong()
                            .color(TEXT_PRIMARY),
                    )
                    .min_size(Vec2::new(btn_w, 28.0))
                    .fill(if can_confirm { ACCENT_FILL } else { BG_SURFACE })
                    .stroke(Stroke::new(
                        1.2_f32,
                        if can_confirm { ACCENT } else { BORDER_SUBTLE },
                    ))
                    .corner_radius(CornerRadius::same(4));

                    if ui.add_enabled(can_confirm, confirm_btn).clicked() {
                        trigger_submit = true;
                    }
                });
            });

        if trigger_cancel {
            self.auth_modal.close_modal();
        } else if trigger_submit {
            self.submit_authenticated_apply();
        }
    }
}

impl eframe::App for Sn6140App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events();

        let controls_enabled =
            matches!(self.device, DeviceStatus::Ready(_)) && !self.busy && !self.auth_modal.open;
        let has_changes = self.has_unapplied_changes();

        // Compact status footer
        egui::TopBottomPanel::bottom("status_footer")
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(0x18, 0x19, 0x1a))
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .inner_margin(Margin::symmetric(12, 6)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| match &self.footer {
                    FooterStatus::Busy(msg) => {
                        ui.add(egui::Spinner::new().size(12.0).color(ACCENT));
                        ui.label(RichText::new(msg).size(11.5).color(TEXT_MUTED));
                    }
                    FooterStatus::Ready(msg) => {
                        ui.label(RichText::new(msg).size(11.5).color(TEXT_MUTED));
                    }
                    FooterStatus::Error(err) => {
                        ui.label(RichText::new(err).size(11.5).color(ERROR_TEXT));
                    }
                });
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG_PRIMARY)
                    .inner_margin(Margin::same(14)),
            )
            .show(ctx, |ui| {
                // Header
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("SN6140 Audio Controller")
                            .size(16.0)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.boot_default_saved {
                            ui.label(
                                RichText::new("Boot Config Active")
                                    .size(10.5)
                                    .color(ACCENT),
                            );
                        }
                    });
                });

                let subtitle = match &self.device {
                    DeviceStatus::Scanning => "Detecting SN6140 codec...".to_string(),
                    DeviceStatus::Ready(dev) => dev.node_name.clone(),
                    DeviceStatus::NotFound(_) => "No SN6140 sink resolved".to_string(),
                };
                ui.label(
                    RichText::new(subtitle)
                        .size(11.5)
                        .monospace()
                        .color(TEXT_MUTED),
                );

                ui.add_space(10.0);

                // Error banner when SN6140 is missing
                if let DeviceStatus::NotFound(reason) = &self.device {
                    egui::Frame::new()
                        .fill(ERROR_BG)
                        .stroke(Stroke::new(1.0_f32, ERROR_BORDER))
                        .corner_radius(CornerRadius::same(4))
                        .inner_margin(Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new("SN6140 Codec Not Detected")
                                    .size(12.5)
                                    .strong()
                                    .color(ERROR_TEXT),
                            );
                            ui.label(RichText::new(reason).size(11.5).color(ERROR_TEXT));
                        });
                    ui.add_space(10.0);
                }

                // Live hardware status badge
                egui::Frame::new()
                    .fill(BG_SURFACE)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::symmetric(10, 7))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let dot_color = if !matches!(self.device, DeviceStatus::Ready(_)) {
                                ERROR_BORDER
                            } else if self.hw_state.is_active() {
                                STATUS_GREEN
                            } else {
                                STATUS_IDLE
                            };
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(8.0), egui::Sense::hover());
                            ui.painter().circle_filled(rect.center(), 4.0, dot_color);
                            ui.add_space(2.0);
                            ui.label(
                                RichText::new(self.hw_state.display_text())
                                    .size(12.0)
                                    .monospace()
                                    .color(TEXT_PRIMARY),
                            );
                        });
                    });

                ui.add_space(12.0);

                // Staged controls
                ui.add_enabled_ui(controls_enabled, |ui| {
                    // Sample Rate segmented selector (stages change only)
                    ui.label(
                        RichText::new("Sample Rate")
                            .size(12.0)
                            .strong()
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(4.0);
                    segmented_row(
                        ui,
                        &SampleRate::ALL,
                        self.staged.rate,
                        |r| r.label(),
                        |r| self.staged.rate = r,
                    );

                    ui.add_space(10.0);

                    // Bit Depth segmented selector (stages change only)
                    ui.label(
                        RichText::new("Bit Depth")
                            .size(12.0)
                            .strong()
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(4.0);
                    segmented_row(
                        ui,
                        &BitDepth::ALL,
                        self.staged.depth,
                        |d| d.label(),
                        |d| self.staged.depth = d,
                    );

                    ui.add_space(14.0);

                    // Bottom action bar: Reset Defaults + Unapplied badge + Prominent Apply button
                    ui.horizontal(|ui| {
                        let reset_btn = egui::Button::new(
                            RichText::new("Reset 48kHz / 24-bit")
                                .size(12.0)
                                .color(TEXT_PRIMARY),
                        )
                        .min_size(Vec2::new(142.0, 30.0))
                        .fill(BG_SURFACE)
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                        .corner_radius(CornerRadius::same(4));

                        if ui.add(reset_btn).clicked() {
                            self.staged = AudioConfig::reset_default();
                        }

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let apply_btn = egui::Button::new(
                                RichText::new("Apply")
                                    .size(12.5)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            )
                            .min_size(Vec2::new(92.0, 30.0))
                            .fill(if has_changes { ACCENT_FILL } else { BG_SURFACE })
                            .stroke(Stroke::new(
                                if has_changes { 1.4_f32 } else { 1.0_f32 },
                                if has_changes { ACCENT } else { BORDER_SUBTLE },
                            ))
                            .corner_radius(CornerRadius::same(4));

                            if ui.add(apply_btn).clicked() {
                                self.auth_modal.open_modal();
                            }

                            if has_changes {
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new("Unapplied changes")
                                        .size(11.5)
                                        .color(WARN_AMBER),
                                );
                                let (dot_rect, _) = ui
                                    .allocate_exact_size(Vec2::splat(7.0), egui::Sense::hover());
                                ui.painter()
                                    .circle_filled(dot_rect.center(), 3.5, WARN_AMBER);
                            }
                        });
                    });
                });
            });

        self.render_auth_modal(ctx);
    }
}

fn segmented_row<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    items: &[T],
    selected: T,
    label_fn: impl Fn(T) -> &'static str,
    mut on_click: impl FnMut(T),
) {
    let count = items.len() as f32;
    let spacing = 6.0;
    let total_w = ui.available_width();
    let item_w = ((total_w - spacing * (count - 1.0)) / count).max(64.0);
    let item_h = 30.0;

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = spacing;
        for &item in items {
            let is_selected = item == selected;
            let fill = if is_selected { ACCENT_FILL } else { BG_SURFACE };
            let stroke = if is_selected {
                Stroke::new(1.2_f32, ACCENT)
            } else {
                Stroke::new(1.0_f32, BORDER_SUBTLE)
            };
            let text_color = if is_selected {
                TEXT_PRIMARY
            } else {
                TEXT_MUTED
            };

            let btn = egui::Button::new(
                RichText::new(label_fn(item))
                    .size(12.5)
                    .strong()
                    .color(text_color),
            )
            .min_size(Vec2::new(item_w, item_h))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(4));

            if ui.add(btn).clicked() {
                on_click(item);
            }
        }
    });
}

fn apply_breeze_dark_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = BG_PRIMARY;
    visuals.panel_fill = BG_PRIMARY;
    visuals.faint_bg_color = BG_SURFACE;
    visuals.extreme_bg_color = Color32::from_rgb(0x16, 0x17, 0x18);
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.selection.bg_fill = ACCENT_FILL;
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);

    visuals.widgets.inactive.bg_fill = BG_SURFACE;
    visuals.widgets.inactive.weak_bg_fill = BG_SURFACE;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(4);

    visuals.widgets.hovered.bg_fill = BG_HOVER;
    visuals.widgets.hovered.weak_bg_fill = BG_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(4);

    visuals.widgets.active.bg_fill = ACCENT_FILL;
    visuals.widgets.active.weak_bg_fill = ACCENT_FILL;
    visuals.widgets.active.bg_stroke = Stroke::new(1.2_f32, ACCENT);
    visuals.widgets.active.corner_radius = CornerRadius::same(4);

    ctx.set_visuals(visuals);
}
