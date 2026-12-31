//! Studio dashboard: source picker, cinematic hero capture controls, recording
//! console, quick capture setup, audio/camera toggles and recent captures.

use eframe::egui::{
    self, Align, Align2, Color32, Context, CornerRadius, CursorIcon, FontId, Layout, Rect, Sense, Stroke,
    StrokeKind, Ui, Vec2, pos2, vec2,
};

use crate::config::{Config, Container, Quality};
use crate::environment::{Environment, RecordingBackend};
use crate::geometry::Rect as ScreenRect;
use crate::record::{RecorderState, RecordingStatus};
use crate::util;

use super::library::{self, CaptureItem, LibraryState};
use super::theme::{self, *};
use super::widgets::{self, ButtonKind, Icon};

#[derive(Clone, Debug, PartialEq)]
pub enum StudioSource {
    Display(usize),
    Region(Option<ScreenRect>),
    Window(Option<ScreenRect>),
}

impl Default for StudioSource {
    fn default() -> Self {
        StudioSource::Display(0)
    }
}

#[derive(Default)]
pub struct StudioState {
    pub source: StudioSource,
}

pub enum StudioEvent {
    StartRecording,
    PauseRecording,
    ResumeRecording,
    StopRecording,
    TakeScreenshot,
    PickRegion,
    PickWindow,
    OpenSettings,
    OpenLibrary,
    OpenCapture(std::path::PathBuf),
}

pub struct StudioView<'a> {
    pub env: &'a Environment,
    pub config: &'a mut Config,
    pub library: &'a mut LibraryState,
    pub recording: Option<&'a RecordingStatus>,
    pub finishing: bool,
    pub picker_pending: bool,
    pub shot_pending: bool,
    pub busy: bool,
}

pub fn show_studio(
    ui: &mut Ui,
    ctx: &Context,
    state: &mut StudioState,
    mut view: StudioView<'_>,
) -> Vec<StudioEvent> {
    let mut events = Vec::new();
    egui::ScrollArea::vertical()
        .id_salt("reelix-studio-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(2.0);
            if let Some(status) = view.recording {
                live_recording_hero(ui, ctx, status, view.finishing, view.config, &mut events);
            } else if !matches!(view.env.recording_backend(), RecordingBackend::X11Ffmpeg) {
                unsupported_hero(ui, view.env, &mut events);
            } else {
                hero(ui, ctx, state, &view, &mut events);
            }
            ui.add_space(14.0);
            if view.recording.is_none() && !view.finishing {
                setup_row(ui, ctx, &mut view, &mut events);
                ui.add_space(14.0);
            }
            recent_row(ui, ctx, &mut view, &mut events);
            ui.add_space(10.0);
        });
    events
}

#[cfg(test)]
fn source_rect(state: &StudioState, env: &Environment) -> Option<ScreenRect> {
    match &state.source {
        StudioSource::Display(idx) => env
            .monitors
            .get(*idx)
            .map(|m| m.rect)
            .or_else(|| Some(env.virtual_bounds())),
        StudioSource::Region(rect) | StudioSource::Window(rect) => *rect,
    }
}

fn monitor_label(env: &Environment, idx: usize) -> String {
    env.monitors
        .get(idx)
        .map(|m| format!("{} · {}×{}", m.name, m.rect.width, m.rect.height))
        .unwrap_or_else(|| format!("Desktop · {}", env.virtual_bounds()))
}

fn hero(
    ui: &mut Ui,
    _ctx: &Context,
    state: &mut StudioState,
    view: &StudioView<'_>,
    events: &mut Vec<StudioEvent>,
) {
    let width = ui.available_width();
    let height = 258.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(20), PANEL);
    painter.rect_stroke(
        rect,
        CornerRadius::same(20),
        Stroke::new(1.0_f32, BORDER_SOFT),
        StrokeKind::Inside,
    );

    // Decorative lens gradient and rings on the right (clipped to the hero card).
    let art_center = pos2(rect.right() - 206.0, rect.center().y + 4.0);
    theme::radial_glow(&painter, art_center, 238.0, PANEL, ACCENT, 0.20);
    for (radius, strength) in [(214.0, 0.34f32), (164.0, 0.42), (114.0, 0.52)] {
        painter.circle_stroke(
            art_center,
            radius,
            Stroke::new(1.2_f32, theme::mix(PANEL, ACCENT, strength)),
        );
    }
    theme::radial_glow(
        &painter,
        pos2(rect.left() + 190.0, rect.top() + 10.0),
        250.0,
        PANEL,
        Color32::from_rgb(42, 160, 154),
        0.10,
    );

    let inner = rect.shrink2(vec2(28.0, 22.0));
    let available_w = inner.width();
    let left_w = (available_w - 312.0).max(360.0);
    let right_w = available_w - left_w - 12.0;

    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::top_down(Align::LEFT)),
        |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.allocate_ui_with_layout(vec2(left_w, inner.height()), Layout::top_down(Align::LEFT), |ui| {
                    ui.set_width(left_w);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        widgets::draw_icon(ui.painter(), Rect::from_center_size(ui.cursor().min + vec2(7.0, 9.0), Vec2::splat(13.0)), Icon::Sparkle, ACCENT);
                        ui.add_space(16.0);
                        ui.label(egui::RichText::new("CAPTURE STUDIO").size(11.0).color(ACCENT));
                    });
                    ui.add_space(1.0);
                    ui.label(egui::RichText::new("Ready when you are.").size(31.0).color(TEXT));
                    ui.label(
                        egui::RichText::new("Record your screen with audio and webcam, or grab a pixel-perfect screenshot.")
                            .size(13.5)
                            .color(MUTED),
                    );
                    ui.add_space(8.0);

                    // Source tabs.
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let display_selected = matches!(state.source, StudioSource::Display(_));
                        if source_tab(ui, Icon::Display, "Display", display_selected) && !display_selected {
                            state.source = StudioSource::Display(0);
                        }
                        let region_selected = matches!(state.source, StudioSource::Region(_));
                        if source_tab(ui, Icon::Region, "Region", region_selected) && !region_selected {
                            state.source = StudioSource::Region(None);
                            events.push(StudioEvent::PickRegion);
                        }
                        let window_selected = matches!(state.source, StudioSource::Window(_));
                        if source_tab(ui, Icon::Window, "Window", window_selected) && !window_selected {
                            state.source = StudioSource::Window(None);
                            events.push(StudioEvent::PickWindow);
                        }
                        ui.add_space(4.0);
                        match &state.source {
                            StudioSource::Display(_) => {
                                if view.env.monitors.len() > 1 {
                                    let options: Vec<(usize, String)> = view
                                        .env
                                        .monitors
                                        .iter()
                                        .enumerate()
                                        .map(|(i, m)| (i, format!("{} · {}×{}", m.name, m.rect.width, m.rect.height)))
                                        .collect();
                                    let current = match state.source {
                                        StudioSource::Display(idx) => idx.min(options.len().saturating_sub(1)),
                                        _ => 0,
                                    };
                                    let selected_text = options
                                        .get(current)
                                        .map(|(_, label)| label.clone())
                                        .unwrap_or_else(|| "Desktop".to_string());
                                    monitor_combo(ui, &options, current, &selected_text, &mut state.source);
                                } else {
                                    ui.label(
                                        egui::RichText::new(monitor_label(view.env, 0))
                                            .size(12.0)
                                            .color(MUTED),
                                    );
                                }
                            }
                            StudioSource::Region(rect) => match rect {
                                Some(r) => {
                                    ui.label(
                                        egui::RichText::new(format!("{}×{} at {},{}", r.width, r.height, r.x, r.y))
                                            .size(12.0)
                                            .color(TEAL),
                                    );
                                    if widgets::button_small(ui, "Change", ButtonKind::Ghost, None, true).clicked() {
                                        events.push(StudioEvent::PickRegion);
                                    }
                                }
                                None => {
                                    ui.label(egui::RichText::new("No region selected").size(12.0).color(MUTED));
                                }
                            },
                            StudioSource::Window(rect) => match rect {
                                Some(r) => {
                                    ui.label(
                                        egui::RichText::new(format!("Window {}×{} at {},{}", r.width, r.height, r.x, r.y))
                                            .size(12.0)
                                            .color(TEAL),
                                    );
                                    if widgets::button_small(ui, "Change", ButtonKind::Ghost, None, true).clicked() {
                                        events.push(StudioEvent::PickWindow);
                                    }
                                }
                                None => {
                                    ui.label(egui::RichText::new("No window selected").size(12.0).color(MUTED));
                                }
                            },
                        }
                    });
                });

                // Right-hand primary actions.
                ui.allocate_ui_with_layout(vec2(right_w, inner.height()), Layout::top_down(Align::LEFT), |ui| {
                    ui.set_width(right_w);
                    ui.add_space(22.0);
                    let blocked = view.picker_pending || view.shot_pending || view.busy;
                    let (record_label, shot_label) = if view.picker_pending {
                        ("Selecting…".to_string(), "Take screenshot".to_string())
                    } else if view.shot_pending {
                        ("Start recording".to_string(), "Capturing…".to_string())
                    } else {
                        ("Start recording".to_string(), "Take screenshot".to_string())
                    };
                    let btn_w = right_w.min(272.0);
                    ui.horizontal(|ui| {
                        ui.add_space((right_w - btn_w) / 2.0);
                        if widgets::button_large(ui, &record_label, ButtonKind::Primary, Some(Icon::Record), !blocked, btn_w).clicked() {
                            events.push(StudioEvent::StartRecording);
                        }
                    });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.add_space((right_w - btn_w) / 2.0);
                        if widgets::button_large(ui, &shot_label, ButtonKind::Teal, Some(Icon::Camera), !blocked, btn_w).clicked() {
                            events.push(StudioEvent::TakeScreenshot);
                        }
                    });
                    ui.add_space(10.0);
                    let meta = format!(
                        "{} · {} · {} fps · {}{}",
                        recorded_codec_label(view.config),
                        view.config.quality.label(),
                        view.config.fps,
                        view.config.container.label(),
                        if view.config.record_system_audio { " · Desktop audio" } else { "" }
                    );
                    ui.vertical_centered(|ui| {
                        ui.label(egui::RichText::new(meta).size(11.5).color(MUTED));
                    });
                });
            });
        },
    );
}

fn monitor_combo(
    ui: &mut Ui,
    options: &[(usize, String)],
    current: usize,
    selected_text: &str,
    source: &mut StudioSource,
) {
    egui::ComboBox::from_id_salt("reelix-studio-monitor")
        .selected_text(egui::RichText::new(selected_text).size(12.0).color(TEXT))
        .width(210.0)
        .show_ui(ui, |ui| {
            for (idx, label) in options {
                if ui.selectable_label(*idx == current, label).clicked() {
                    *source = StudioSource::Display(*idx);
                }
            }
        });
}

fn source_tab(ui: &mut Ui, icon: Icon, label: &str, selected: bool) -> bool {
    let font = FontId::proportional(12.5);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, TEXT);
    let width = galley.size().x + 47.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, 34.0), Sense::click());
    let hovered = response.hovered();
    let painter = ui.painter();
    let fill = if selected {
        ACCENT_SOFT
    } else if hovered {
        PANEL_HOVER
    } else {
        PANEL_ALT
    };
    painter.rect_filled(rect, CornerRadius::same(10), fill);
    let border = if selected {
        rgb(122, 58, 48)
    } else if hovered {
        rgb(58, 70, 94)
    } else {
        BORDER
    };
    painter.rect_stroke(
        rect,
        CornerRadius::same(10),
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );
    let fg = if selected {
        ACCENT
    } else if hovered {
        TEXT
    } else {
        MUTED
    };
    let ir = Rect::from_center_size(pos2(rect.left() + 18.0, rect.center().y), Vec2::splat(15.0));
    widgets::draw_icon(painter, ir, icon, fg);
    painter.galley(
        pos2(rect.left() + 33.0, rect.center().y - galley.size().y / 2.0),
        galley,
        fg,
    );
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

fn recorded_codec_label(config: &Config) -> &'static str {
    use crate::config::VideoCodec;
    match (config.video_codec, config.container) {
        (VideoCodec::Auto, Container::Webm) | (VideoCodec::Vp9, Container::Webm) => "VP9",
        (VideoCodec::Auto, _) | (VideoCodec::H264, _) => "H.264",
        (VideoCodec::Hevc, _) => "HEVC",
        (VideoCodec::Vp9, _) => "VP9",
    }
}

fn recording_codec_name(config: &Config) -> String {
    let codec = recorded_codec_label(config);
    if config.encoder == crate::config::Encoder::Vaapi {
        format!("{codec} VAAPI")
    } else {
        codec.to_string()
    }
}

fn unsupported_hero(ui: &mut Ui, env: &Environment, events: &mut Vec<StudioEvent>) {
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
        .corner_radius(CornerRadius::same(20))
        .inner_margin(egui::Margin::same(24))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new("SCREEN CAPTURE").size(11.0).color(ACCENT));
            ui.label(egui::RichText::new("Studio recording needs X11").size(26.0).color(TEXT));
            ui.label(
                egui::RichText::new(format!(
                    "Detected backend: {}. The Studio records on X11 with FFmpeg. On wlroots Wayland use `reelix record` (wf-recorder helper); screenshots still work with the available helper.",
                    env.recording_backend().label()
                ))
                .size(13.5)
                .color(MUTED),
            );
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if widgets::button_icon(ui, "Take screenshot", ButtonKind::Teal, Icon::Camera).clicked() {
                    events.push(StudioEvent::TakeScreenshot);
                }
                if widgets::button_icon(ui, "Open Doctor", ButtonKind::Secondary, Icon::Doctor).clicked() {
                    events.push(StudioEvent::OpenSettings);
                }
            });
        });
}

fn live_recording_hero(
    ui: &mut Ui,
    ctx: &Context,
    status: &RecordingStatus,
    finishing: bool,
    config: &Config,
    events: &mut Vec<StudioEvent>,
) {
    let width = ui.available_width();
    let height = 258.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let paused = status.state == RecorderState::Paused;
    let finishing_state = finishing || status.state == RecorderState::Finalizing;
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(20), PANEL);
    painter.rect_stroke(
        rect,
        CornerRadius::same(20),
        Stroke::new(1.0_f32, BORDER_SOFT),
        StrokeKind::Inside,
    );

    let accent = if paused { WARNING } else { RECORD };
    let art_center = pos2(rect.right() - 118.0, rect.center().y + 4.0);
    let time = ctx.input(|i| i.time) as f32;
    let pulse = if paused || finishing_state {
        0.0
    } else {
        (time * 2.4).sin() * 0.5 + 0.5
    };
    theme::radial_glow(&painter, art_center, 225.0, PANEL, accent, 0.16 + 0.06 * pulse);
    for (radius, strength) in [(196.0, 0.30f32), (148.0, 0.38), (102.0, 0.46)] {
        painter.circle_stroke(
            art_center,
            radius,
            Stroke::new(1.2_f32, theme::mix(PANEL, accent, strength + 0.08 * pulse)),
        );
    }

    let inner = rect.shrink2(vec2(28.0, 22.0));
    let left_w = (inner.width() - 330.0).max(360.0);
    let right_w = inner.width() - left_w - 10.0;
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::top_down(Align::LEFT)),
        |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.allocate_ui_with_layout(
                    vec2(left_w, inner.height()),
                    Layout::top_down(Align::LEFT),
                    |ui| {
                        ui.set_width(left_w);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 7.0;
                            let (dot_rect, _) = ui.allocate_exact_size(vec2(14.0, 16.0), Sense::hover());
                            let dot_color = if finishing_state { MUTED } else { accent };
                            let radius = 5.0 + pulse * 1.5;
                            ui.painter().circle_filled(
                                dot_rect.center(),
                                radius + 3.0 * pulse,
                                Color32::from_rgba_unmultiplied(
                                    dot_color.r(),
                                    dot_color.g(),
                                    dot_color.b(),
                                    (60.0 * pulse) as u8,
                                ),
                            );
                            ui.painter()
                                .circle_filled(dot_rect.center(), radius - 1.0, dot_color);
                            let label = if finishing_state {
                                "FINISHING RECORDING"
                            } else if paused {
                                "RECORDING PAUSED"
                            } else {
                                "LIVE RECORDING"
                            };
                            ui.label(egui::RichText::new(label).size(11.0).color(accent));
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} · {} fps · {} · {}",
                                    recording_codec_name(config),
                                    config.fps,
                                    config.quality.label(),
                                    config.container.label()
                                ))
                                .size(11.5)
                                .color(FAINT),
                            );
                        });
                        ui.add_space(2.0);
                        ui.label(
                            egui::RichText::new(util::human_clock(status.elapsed.as_secs_f64()))
                                .font(FontId::monospace(54.0))
                                .color(TEXT),
                        );
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            widgets::pill(ui, &format!("{} segments", status.segments), MUTED, PANEL_ALT);
                            widgets::pill(ui, &util::human_bytes(status.file_size), MUTED, PANEL_ALT);
                            widgets::pill(
                                ui,
                                if finishing_state {
                                    "Finalizing file"
                                } else if paused {
                                    "Paused"
                                } else {
                                    "Recording"
                                },
                                if paused {
                                    WARNING
                                } else if finishing_state {
                                    MUTED
                                } else {
                                    RECORD
                                },
                                if paused {
                                    WARNING_SOFT
                                } else if finishing_state {
                                    PANEL_ALT
                                } else {
                                    DANGER_SOFT
                                },
                            );
                        });
                    },
                );

                ui.allocate_ui_with_layout(
                    vec2(right_w, inner.height()),
                    Layout::top_down(Align::LEFT),
                    |ui| {
                        ui.set_width(right_w);
                        ui.add_space(26.0);
                        let btn_w = right_w.min(236.0);
                        ui.horizontal(|ui| {
                            ui.add_space((right_w - btn_w) / 2.0);
                            if paused {
                                if widgets::button_large(
                                    ui,
                                    "Resume",
                                    ButtonKind::Teal,
                                    Some(Icon::Play),
                                    !finishing_state,
                                    btn_w,
                                )
                                .clicked()
                                {
                                    events.push(StudioEvent::ResumeRecording);
                                }
                            } else if widgets::button_large(
                                ui,
                                "Pause",
                                ButtonKind::Secondary,
                                Some(Icon::Pause),
                                !finishing_state,
                                btn_w,
                            )
                            .clicked()
                            {
                                events.push(StudioEvent::PauseRecording);
                            }
                        });
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.add_space((right_w - btn_w) / 2.0);
                            if widgets::button_large(
                                ui,
                                if finishing_state {
                                    "Finishing…"
                                } else {
                                    "Stop recording"
                                },
                                ButtonKind::Danger,
                                Some(Icon::Stop),
                                !finishing_state,
                                btn_w,
                            )
                            .clicked()
                            {
                                events.push(StudioEvent::StopRecording);
                            }
                        });
                        ui.add_space(10.0);
                        ui.vertical_centered(|ui| {
                            let name = status
                                .output
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| status.output.to_string_lossy().into_owned());
                            ui.label(
                                egui::RichText::new(util::truncate_chars(&name, 30))
                                    .size(12.0)
                                    .color(MUTED),
                            );
                            ui.label(
                                egui::RichText::new(if finishing_state {
                                    "Writing the final file — almost there"
                                } else if paused {
                                    "Recording is paused. Resume or stop to save."
                                } else {
                                    "Pause and resume are seamless; stop finalizes the file."
                                })
                                .size(11.0)
                                .color(FAINT),
                            );
                        });
                    },
                );
            });
        },
    );
}

fn setup_row(ui: &mut Ui, ctx: &Context, view: &mut StudioView<'_>, events: &mut Vec<StudioEvent>) {
    let total = ui.available_width();
    let gap = 14.0;
    let left_w = ((total - gap) * 0.57).floor();
    let right_w = total - gap - left_w;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.allocate_ui_with_layout(vec2(left_w, 244.0), Layout::top_down(Align::LEFT), |ui| {
            ui.set_width(left_w);
            setup_card(ui, ctx, view, events);
        });
        ui.allocate_ui_with_layout(vec2(right_w, 244.0), Layout::top_down(Align::LEFT), |ui| {
            ui.set_width(right_w);
            audio_card(ui, ctx, view, events);
        });
    });
}

fn setup_card(ui: &mut Ui, ctx: &Context, view: &mut StudioView<'_>, events: &mut Vec<StudioEvent>) {
    let _ = ctx;
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(212.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Recording setup").size(15.0).color(TEXT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::button_small(
                        ui,
                        "All settings",
                        ButtonKind::Ghost,
                        Some(Icon::Settings),
                        true,
                    )
                    .clicked()
                    {
                        events.push(StudioEvent::OpenSettings);
                    }
                });
            });
            ui.add_space(2.0);

            ui.label(egui::RichText::new("QUALITY").size(10.5).color(FAINT));
            let options: Vec<(Quality, &str)> = Quality::ALL.iter().map(|q| (*q, q.label())).collect();
            if let Some(q) = widgets::chips(ui, &options, view.config.quality) {
                view.config.quality = q;
            }
            ui.add_space(4.0);

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("FRAME RATE").size(10.5).color(FAINT));
                    let mut fps_options: Vec<(u32, String)> = [24u32, 30, 60, 120]
                        .into_iter()
                        .map(|f| (f, format!("{f} fps")))
                        .collect();
                    if !fps_options.iter().any(|(f, _)| *f == view.config.fps) {
                        fps_options.push((view.config.fps, format!("{} fps", view.config.fps)));
                        fps_options.sort_by_key(|(f, _)| *f);
                    }
                    let opts: Vec<(u32, &str)> = fps_options.iter().map(|(f, s)| (*f, s.as_str())).collect();
                    if let Some(fps) = widgets::chips(ui, &opts, view.config.fps) {
                        view.config.fps = fps;
                    }
                });
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("FORMAT").size(10.5).color(FAINT));
                    let opts: Vec<(Container, &str)> =
                        Container::ALL.iter().map(|c| (*c, c.label())).collect();
                    if let Some(container) = widgets::chips(ui, &opts, view.config.container) {
                        view.config.container = container;
                        view.config.sanitize();
                    }
                });
            });
            ui.add_space(4.0);
            let codec_line = format!(
                "{} · {}",
                recorded_codec_label(view.config),
                view.config.encoder.label()
            );
            ui.label(
                egui::RichText::new(format!(
                    "{codec_line} · codec & GPU encoding are configurable in Settings"
                ))
                .size(11.0)
                .color(FAINT),
            );
            if view.config.encoder == crate::config::Encoder::Vaapi
                && view.config.quality == Quality::Lossless
            {
                ui.label(
                    egui::RichText::new("Lossless needs software encoding — switch encoder in Settings.")
                        .size(11.0)
                        .color(WARNING),
                );
            }
        });
}

fn audio_card(ui: &mut Ui, ctx: &Context, view: &mut StudioView<'_>, events: &mut Vec<StudioEvent>) {
    let _ = ctx;
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(212.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Audio & camera").size(15.0).color(TEXT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::button_small(ui, "Devices", ButtonKind::Ghost, Some(Icon::Settings), true)
                        .clicked()
                    {
                        events.push(StudioEvent::OpenSettings);
                    }
                });
            });
            ui.add_space(2.0);
            let monitor_text = view
                .env
                .audio
                .select_monitor(view.config.system_audio_source.as_deref())
                .map(|s| s.friendly_name())
                .unwrap_or_else(|| "No desktop-audio source found".to_string());
            let mic_text = view
                .env
                .audio
                .select_microphone(view.config.microphone_source.as_deref())
                .map(|s| s.friendly_name())
                .unwrap_or_else(|| "No microphone detected".to_string());
            let webcam_text = view
                .env
                .webcams
                .iter()
                .find(|w| view.config.webcam_device.as_deref() == Some(w.device.as_str()))
                .or_else(|| view.env.webcams.first())
                .map(|w| {
                    format!(
                        "{} · {}",
                        w.name,
                        view.config.webcam_position.label().to_ascii_lowercase()
                    )
                })
                .unwrap_or_else(|| "No camera detected".to_string());
            ui.spacing_mut().item_spacing.y = 5.0;
            widgets::option_row(
                ui,
                Icon::DesktopAudio,
                "Desktop audio",
                &monitor_text,
                &mut view.config.record_system_audio,
            );
            widgets::option_row(
                ui,
                Icon::Mic,
                "Microphone",
                &mic_text,
                &mut view.config.record_microphone,
            );
            widgets::option_row(
                ui,
                Icon::Webcam,
                "Webcam overlay",
                &webcam_text,
                &mut view.config.webcam_enabled,
            );
        });
}

fn recent_row(ui: &mut Ui, ctx: &Context, view: &mut StudioView<'_>, events: &mut Vec<StudioEvent>) {
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Recent captures").size(15.0).color(TEXT));
                ui.label(
                    egui::RichText::new(format!("· {} in library", view.library.items.len()))
                        .size(12.0)
                        .color(FAINT),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::button_small(ui, "Open library", ButtonKind::Ghost, Some(Icon::Library), true)
                        .clicked()
                    {
                        events.push(StudioEvent::OpenLibrary);
                    }
                });
            });
            ui.add_space(2.0);
            let recent: Vec<CaptureItem> = view.library.recent(3).to_vec();
            if recent.is_empty() {
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 96.0), Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(rect, CornerRadius::same(12), PANEL_DEEP);
                painter.rect_stroke(
                    rect,
                    CornerRadius::same(12),
                    Stroke::new(1.0_f32, BORDER_SOFT),
                    StrokeKind::Inside,
                );
                let icon_rect =
                    Rect::from_center_size(pos2(rect.left() + 46.0, rect.center().y), Vec2::splat(28.0));
                widgets::draw_icon(painter, icon_rect, Icon::Sparkle, ACCENT);
                painter.text(
                    pos2(rect.left() + 74.0, rect.center().y - 9.0),
                    Align2::LEFT_CENTER,
                    "Your captures will appear here",
                    FontId::proportional(13.5),
                    TEXT,
                );
                painter.text(
                    pos2(rect.left() + 74.0, rect.center().y + 10.0),
                    Align2::LEFT_CENTER,
                    "Recordings are saved to Videos/Reelix and screenshots to Pictures/Reelix.",
                    FontId::proportional(11.5),
                    MUTED,
                );
            } else {
                let gap = 10.0;
                let count = recent.len() as f32;
                let card_w = ((ui.available_width() - gap * (count - 1.0)) / 3.0)
                    .floor()
                    .max(180.0);
                let mut clicks: Vec<std::path::PathBuf> = Vec::new();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    let lib = &mut *view.library;
                    for item in &recent {
                        ui.allocate_ui_with_layout(
                            vec2(card_w, 164.0),
                            Layout::top_down(Align::LEFT),
                            |ui| {
                                ui.set_width(card_w);
                                if library::recent_card(ui, ctx, lib, item, card_w) {
                                    clicks.push(item.path.clone());
                                }
                            },
                        );
                    }
                });
                for path in clicks {
                    events.push(StudioEvent::OpenCapture(path));
                }
            }
        });
}

/// Resolve the effective capture rectangle for the current Studio source (test helper).
#[cfg(test)]
pub fn effective_region(state: &StudioState, env: &Environment) -> Option<ScreenRect> {
    source_rect(state, env)
}

/// True when the source is Region/Window and still needs an interactive pick (test helper).
#[cfg(test)]
pub fn needs_picker(state: &StudioState) -> Option<super::library::CaptureKind> {
    match &state.source {
        StudioSource::Region(None) => Some(super::library::CaptureKind::Screenshot),
        StudioSource::Window(None) => Some(super::library::CaptureKind::Screenshot),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_resolution_prefers_selected_monitor() {
        let env = Environment::detect();
        let state = StudioState {
            source: StudioSource::Display(0),
        };
        let region = effective_region(&state, &env).unwrap();
        if let Some(monitor) = env.primary_monitor() {
            assert_eq!(region, monitor.rect);
        } else {
            assert_eq!(region, env.virtual_bounds());
        }
        let state = StudioState {
            source: StudioSource::Region(Some(ScreenRect::new(1, 2, 30, 40))),
        };
        assert_eq!(
            effective_region(&state, &env),
            Some(ScreenRect::new(1, 2, 30, 40))
        );
        let state = StudioState {
            source: StudioSource::Region(None),
        };
        assert!(needs_picker(&state).is_some());
        assert_eq!(effective_region(&state, &env), None);
    }
}
