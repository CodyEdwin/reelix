//! Settings page: a validated draft of the TOML configuration.

use eframe::egui::{
    self, Align, Color32, ComboBox, Context, CornerRadius, FontId, Layout, RichText, Stroke, Ui,
};

use crate::config::{
    ANNOTATION_WIDTH_MAX, ANNOTATION_WIDTH_MIN, Config, Container, Encoder, Quality, ScreenshotFormat,
    VideoCodec, WebcamPosition,
};
use crate::environment::Environment;
use crate::util;

use super::theme::*;
use super::widgets::{self, ButtonKind, Icon};

pub enum SettingsEvent {
    Saved(Config),
    Notice(ToastKind, String),
}

struct Draft {
    config: Config,
    output_dir: String,
    screenshot_dir: String,
    annotation_color: String,
    error: Option<String>,
}

impl Draft {
    fn from_config(config: &Config) -> Self {
        Self {
            config: config.clone(),
            output_dir: config.output_dir.to_string_lossy().into_owned(),
            screenshot_dir: config.screenshot_dir.to_string_lossy().into_owned(),
            annotation_color: config.annotation_color.clone(),
            error: None,
        }
    }

    fn dirty(&self, config: &Config) -> bool {
        let mut candidate = self.config.clone();
        candidate.output_dir = util::expand_tilde(self.output_dir.trim());
        candidate.screenshot_dir = util::expand_tilde(self.screenshot_dir.trim());
        candidate.annotation_color = self.annotation_color.trim().to_string();
        candidate.sanitize();
        if candidate.encoder == Encoder::Vaapi && candidate.quality == Quality::Lossless {
            candidate.encoder = Encoder::Auto;
        }
        candidate != *config
    }
}

#[derive(Default)]
pub struct SettingsState {
    draft: Option<Draft>,
}

impl SettingsState {
    /// Discard an old draft so the page reloads from the active configuration.
    pub fn sync(&mut self, _config: &Config) {
        self.draft = None;
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        config: &Config,
        env: &Environment,
        config_path_display: &str,
    ) -> Vec<SettingsEvent> {
        let mut events = Vec::new();
        if self.draft.is_none() {
            self.draft = Some(Draft::from_config(config));
        }
        let dirty = self.draft.as_ref().is_some_and(|draft| draft.dirty(config));

        // Top action bar.
        ui.horizontal(|ui| {
            widgets::divider(ui);
        });
        let mut save_clicked = false;
        let mut revert_clicked = false;
        let mut reset_clicked = false;
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(RichText::new("Configuration").size(17.0).color(TEXT));
                ui.label(
                    RichText::new(if dirty {
                        "You have unsaved changes"
                    } else {
                        "All changes saved"
                    })
                    .size(12.0)
                    .color(if dirty { WARNING } else { MUTED }),
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::button_icon(ui, "Save settings", ButtonKind::Primary, Icon::Save).clicked() {
                    save_clicked = true;
                }
                if widgets::button_enabled(ui, "Revert", ButtonKind::Secondary, dirty).clicked() {
                    revert_clicked = true;
                }
                if widgets::button(ui, "Reset to defaults", ButtonKind::Ghost).clicked() {
                    reset_clicked = true;
                }
            });
        });
        ui.add_space(10.0);

        if revert_clicked {
            self.draft = None;
            ctx.request_repaint();
            return events;
        }
        let draft = self.draft.as_mut().expect("draft initialized");
        if reset_clicked {
            *draft = Draft::from_config(&Config::default());
        }
        if save_clicked {
            match save_draft(draft) {
                Ok(saved) => events.push(SettingsEvent::Saved(saved)),
                Err(err) => {
                    draft.error = Some(err.clone());
                    events.push(SettingsEvent::Notice(ToastKind::Error, err));
                }
            }
        }
        if let Some(error) = &draft.error {
            egui::Frame::new()
                .fill(DANGER_SOFT)
                .stroke(Stroke::new(1.0_f32, rgb(104, 40, 46)))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        widgets::draw_icon(
                            ui.painter(),
                            egui::Rect::from_center_size(
                                ui.cursor().min + egui::vec2(8.0, 10.0),
                                egui::Vec2::splat(15.0),
                            ),
                            Icon::Alert,
                            DANGER,
                        );
                        ui.add_space(20.0);
                        ui.label(RichText::new(error).size(12.5).color(DANGER));
                    });
                });
            ui.add_space(10.0);
        }

        egui::ScrollArea::vertical()
            .id_salt("reelix-settings-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.columns(2, |cols| {
                    cols[0].spacing_mut().item_spacing.y = 12.0;
                    capture_video_card(&mut cols[0], draft);
                    screenshot_editor_card(&mut cols[0], draft);

                    cols[1].spacing_mut().item_spacing.y = 12.0;
                    audio_card(&mut cols[1], draft, env);
                    webcam_card(&mut cols[1], draft, env);
                });
                ui.add_space(12.0);
                egui::Frame::new()
                    .fill(PANEL)
                    .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
                    .corner_radius(CornerRadius::same(16))
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            widgets::draw_icon(
                                ui.painter(),
                                egui::Rect::from_center_size(
                                    ui.cursor().min + egui::vec2(8.0, 10.0),
                                    egui::Vec2::splat(16.0),
                                ),
                                Icon::Folder,
                                MUTED,
                            );
                            ui.add_space(20.0);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label(RichText::new("Config file").size(12.5).color(TEXT));
                                ui.label(RichText::new(config_path_display).size(11.5).color(FAINT));
                            });
                        });
                    });
                ui.add_space(6.0);
            });

        // Keep derived fields consistent after any edit this frame.
        if let Some(draft) = self.draft.as_mut() {
            draft.config.sanitize();
            if draft.config.encoder == Encoder::Vaapi && draft.config.quality == Quality::Lossless {
                draft.config.encoder = Encoder::Auto;
            }
        }
        events
    }
}

fn save_draft(draft: &mut Draft) -> Result<Config, String> {
    let mut cfg = draft.config.clone();
    let output_dir = draft.output_dir.trim();
    let screenshot_dir = draft.screenshot_dir.trim();
    if output_dir.is_empty() {
        return Err("Recording folder cannot be empty".to_string());
    }
    if screenshot_dir.is_empty() {
        return Err("Screenshot folder cannot be empty".to_string());
    }
    let color = draft.annotation_color.trim();
    let Some(rgb) = util::parse_hex_rgb(color) else {
        return Err("Annotation color must look like #FF6B57".to_string());
    };
    cfg.output_dir = util::expand_tilde(output_dir);
    cfg.screenshot_dir = util::expand_tilde(screenshot_dir);
    cfg.annotation_color = util::hex_rgb(rgb);
    cfg.sanitize();
    if cfg.encoder == Encoder::Vaapi && cfg.quality == Quality::Lossless {
        cfg.encoder = Encoder::Auto;
    }
    cfg.save().map_err(|e| format!("Could not save settings: {e}"))?;
    Ok(cfg)
}

fn card(ui: &mut Ui, title: &str, subtitle: &str, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 7.0;
            ui.label(RichText::new(title).size(15.0).color(TEXT));
            ui.label(RichText::new(subtitle).size(11.5).color(FAINT));
            ui.add_space(2.0);
            add(ui);
        });
}

fn field_label(ui: &mut Ui, text: &str) {
    ui.add_space(3.0);
    ui.label(RichText::new(text).size(11.0).color(MUTED));
}

fn text_field(ui: &mut Ui, value: &mut String, hint: &str) -> egui::Response {
    ui.add(
        egui::TextEdit::singleline(value)
            .hint_text(RichText::new(hint).color(FAINT))
            .desired_width(f32::INFINITY)
            .font(FontId::proportional(13.0))
            .margin(egui::Margin::symmetric(10, 8)),
    )
}

fn toggle_setting(ui: &mut Ui, title: &str, subtitle: &str, value: &mut bool) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(RichText::new(title).size(13.5).color(TEXT));
            ui.label(RichText::new(subtitle).size(11.0).color(FAINT));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            widgets::toggle(ui, value);
        });
    });
}

fn source_combo(
    ui: &mut Ui,
    id: &str,
    label: &str,
    selected: &mut Option<String>,
    options: &[(String, String)],
) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(12.0).color(MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let selected_text = selected
                .as_ref()
                .map(|name| {
                    options
                        .iter()
                        .find(|(raw, _)| raw == name)
                        .map(|(_, friendly)| friendly.clone())
                        .unwrap_or_else(|| util::truncate_chars(name, 30))
                })
                .unwrap_or_else(|| "Auto".to_string());
            ComboBox::from_id_salt(id)
                .selected_text(RichText::new(selected_text).size(12.0).color(TEXT))
                .width(300.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(selected, None, "Auto (recommended)");
                    for (raw, friendly) in options {
                        ui.selectable_value(selected, Some(raw.clone()), friendly);
                    }
                });
        });
    });
}

fn capture_video_card(ui: &mut Ui, draft: &mut Draft) {
    card(ui, "Capture & video", "Defaults for screen recordings.", |ui| {
        field_label(ui, "RECORDING FOLDER");
        text_field(ui, &mut draft.output_dir, "~/Videos/Reelix");

        field_label(ui, "FORMAT");
        let containers: Vec<(Container, &str)> = Container::ALL.iter().map(|c| (*c, c.label())).collect();
        if let Some(c) = widgets::chips(ui, &containers, draft.config.container) {
            draft.config.container = c;
            draft.config.sanitize();
            if draft.config.encoder == Encoder::Vaapi && draft.config.container == Container::Webm {
                draft.config.encoder = Encoder::Auto;
            }
        }
        ui.label(
            RichText::new(draft.config.container.detail())
                .size(11.0)
                .color(FAINT),
        );

        field_label(ui, "QUALITY");
        let qualities: Vec<(Quality, &str)> = Quality::ALL.iter().map(|q| (*q, q.label())).collect();
        if let Some(q) = widgets::chips(ui, &qualities, draft.config.quality) {
            draft.config.quality = q;
            if q == Quality::Lossless && draft.config.encoder == Encoder::Vaapi {
                draft.config.encoder = Encoder::Auto;
            }
        }
        ui.label(
            RichText::new(draft.config.quality.detail())
                .size(11.0)
                .color(FAINT),
        );

        field_label(ui, "VIDEO CODEC");
        let codec_opts: Vec<(VideoCodec, &str)> = if draft.config.container == Container::Webm {
            vec![(VideoCodec::Auto, "Auto (VP9)"), (VideoCodec::Vp9, "VP9")]
        } else {
            vec![
                (VideoCodec::Auto, "Auto (H.264)"),
                (VideoCodec::H264, "H.264"),
                (VideoCodec::Hevc, "HEVC (H.265)"),
            ]
        };
        let effective_codec =
            if draft.config.container == Container::Webm && draft.config.video_codec == VideoCodec::Hevc {
                VideoCodec::Auto
            } else {
                draft.config.video_codec
            };
        if let Some(codec) = widgets::chips(ui, &codec_opts, effective_codec) {
            draft.config.video_codec = codec;
        }

        field_label(ui, "ENCODER");
        let encoder_opts: Vec<(Encoder, &str)> = if draft.config.container == Container::Webm {
            vec![
                (Encoder::Auto, "Auto (software)"),
                (Encoder::Software, "Software"),
            ]
        } else {
            vec![
                (Encoder::Auto, "Auto"),
                (Encoder::Software, "Software"),
                (Encoder::Vaapi, "Hardware · VAAPI"),
            ]
        };
        let effective_encoder = if draft.config.container == Container::Webm {
            Encoder::Software
        } else {
            draft.config.encoder
        };
        if let Some(enc) = widgets::chips(ui, &encoder_opts, effective_encoder) {
            draft.config.encoder = enc;
        }
        let enc_detail = match draft.config.encoder {
            Encoder::Auto => "Auto uses reliable CPU encoding (libx264 / libx265 / VP9).",
            Encoder::Software => "CPU encoding with libx264, libx265 or libvpx-vp9.",
            Encoder::Vaapi => "GPU encoding via VA-API (H.264/HEVC, MP4/MKV, up to Studio quality).",
        };
        ui.label(RichText::new(enc_detail).size(11.0).color(FAINT));

        field_label(ui, "FRAME RATE");
        let fps_options: Vec<(u32, String)> = [24u32, 30, 60, 120]
            .into_iter()
            .map(|f| (f, format!("{f} fps")))
            .collect();
        let opts: Vec<(u32, &str)> = fps_options.iter().map(|(f, s)| (*f, s.as_str())).collect();
        if let Some(fps) = widgets::chips(ui, &opts, draft.config.fps) {
            draft.config.fps = fps;
        }

        ui.add_space(4.0);
        toggle_setting(
            ui,
            "Capture mouse cursor",
            "Draw the pointer into recordings (X11).",
            &mut draft.config.capture_cursor,
        );

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Countdown before recording").size(13.0).color(TEXT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().slider_width = 150.0;
                ui.add(egui::Slider::new(&mut draft.config.countdown_secs, 0..=10).suffix(" s"));
            });
        });
    });
}

fn screenshot_editor_card(ui: &mut Ui, draft: &mut Draft) {
    card(
        ui,
        "Screenshots & editor",
        "Defaults for captures and annotations.",
        |ui| {
            field_label(ui, "SCREENSHOT FOLDER");
            text_field(ui, &mut draft.screenshot_dir, "~/Pictures/Reelix");

            field_label(ui, "DEFAULT FORMAT");
            let formats: Vec<(ScreenshotFormat, &str)> =
                ScreenshotFormat::ALL.iter().map(|f| (*f, f.label())).collect();
            if let Some(f) = widgets::chips(ui, &formats, draft.config.screenshot_format) {
                draft.config.screenshot_format = f;
            }

            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("JPEG quality").size(13.0).color(TEXT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().slider_width = 150.0;
                    ui.add(egui::Slider::new(&mut draft.config.jpeg_quality, 40..=100));
                });
            });

            ui.add_space(4.0);
            toggle_setting(
                ui,
                "Copy screenshots to clipboard",
                "Put every new capture on the clipboard automatically.",
                &mut draft.config.copy_screenshot_to_clipboard,
            );
            toggle_setting(
                ui,
                "Open editor after capture",
                "Jump straight into annotation after taking a screenshot.",
                &mut draft.config.auto_open_editor,
            );

            field_label(ui, "DEFAULT ANNOTATION COLOR");
            let swatches: [[u8; 4]; 6] = [
                crate::editor::COLOR_CORAL,
                crate::editor::COLOR_WHITE,
                crate::editor::COLOR_YELLOW,
                crate::editor::COLOR_CYAN,
                crate::editor::COLOR_GREEN,
                [255, 107, 200, 255],
            ];
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                let current = util::parse_hex_rgb(&draft.annotation_color);
                for swatch in swatches {
                    let rgb = [swatch[0], swatch[1], swatch[2]];
                    let selected = current == Some(rgb);
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::click());
                    let painter = ui.painter();
                    let color = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                    painter.circle_filled(rect.center(), 11.0, color);
                    painter.circle_stroke(
                        rect.center(),
                        11.0,
                        Stroke::new(1.0_f32, Color32::from_white_alpha(30)),
                    );
                    if selected {
                        painter.circle_stroke(rect.center(), 13.0, Stroke::new(2.0_f32, ACCENT));
                    }
                    if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        draft.annotation_color = util::hex_rgb(rgb);
                    }
                }
                ui.add_space(4.0);
                ui.add(
                    egui::TextEdit::singleline(&mut draft.annotation_color)
                        .desired_width(92.0)
                        .font(FontId::monospace(12.5)),
                );
            });

            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Annotation stroke width").size(13.0).color(TEXT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().slider_width = 150.0;
                    ui.add(
                        egui::Slider::new(
                            &mut draft.config.annotation_width,
                            ANNOTATION_WIDTH_MIN..=ANNOTATION_WIDTH_MAX,
                        )
                        .fixed_decimals(1)
                        .suffix(" px"),
                    );
                });
            });
        },
    );
}

fn audio_card(ui: &mut Ui, draft: &mut Draft, env: &Environment) {
    card(
        ui,
        "Audio",
        "Desktop sound and microphone sources via PulseAudio/PipeWire.",
        |ui| {
            ui.label(
                RichText::new(
                    env.audio
                        .server_name
                        .clone()
                        .unwrap_or_else(|| "No PulseAudio/PipeWire server detected".to_string()),
                )
                .size(11.5)
                .color(if env.audio.sources.is_empty() {
                    WARNING
                } else {
                    FAINT
                }),
            );
            toggle_setting(
                ui,
                "Record desktop audio",
                "Mix the monitor of your default output sink into recordings.",
                &mut draft.config.record_system_audio,
            );
            let monitors: Vec<(String, String)> = env
                .audio
                .monitors()
                .into_iter()
                .map(|s| (s.name.clone(), s.friendly_name()))
                .collect();
            source_combo(
                ui,
                "settings-system-audio",
                "Desktop source",
                &mut draft.config.system_audio_source,
                &monitors,
            );
            if env.audio.monitors().is_empty() {
                ui.label(
                    RichText::new(
                        "No monitor sources found — start PipeWire or PulseAudio and refresh the Doctor.",
                    )
                    .size(11.0)
                    .color(FAINT),
                );
            }
            ui.add_space(4.0);
            widgets::divider(ui);
            ui.add_space(4.0);
            toggle_setting(
                ui,
                "Record microphone",
                "Mix a microphone input into recordings.",
                &mut draft.config.record_microphone,
            );
            let mics: Vec<(String, String)> = env
                .audio
                .microphones()
                .into_iter()
                .map(|s| (s.name.clone(), s.friendly_name()))
                .collect();
            source_combo(
                ui,
                "settings-microphone",
                "Microphone source",
                &mut draft.config.microphone_source,
                &mics,
            );
            if env.audio.microphones().is_empty() {
                ui.label(
                    RichText::new("No microphone inputs detected.")
                        .size(11.0)
                        .color(FAINT),
                );
            }
        },
    );
}

fn webcam_card(ui: &mut Ui, draft: &mut Draft, env: &Environment) {
    card(
        ui,
        "Webcam overlay",
        "Picture-in-picture camera feed for recordings.",
        |ui| {
            toggle_setting(
                ui,
                "Enable webcam overlay",
                "Requires the V4L2 FFmpeg input and a /dev/video* capture device.",
                &mut draft.config.webcam_enabled,
            );
            let devices: Vec<(String, String)> = env
                .webcams
                .iter()
                .map(|w| (w.device.clone(), w.label()))
                .collect();
            if env.webcams.is_empty() {
                ui.label(
                    RichText::new("No camera detected — connect a webcam and refresh the Doctor.")
                        .size(11.5)
                        .color(WARNING),
                );
            }
            source_combo(
                ui,
                "settings-webcam-device",
                "Camera",
                &mut draft.config.webcam_device,
                &devices,
            );

            field_label(ui, "POSITION");
            let positions: Vec<(WebcamPosition, &str)> =
                WebcamPosition::ALL.iter().map(|p| (*p, p.label())).collect();
            if let Some(pos) = widgets::chips(ui, &positions, draft.config.webcam_position) {
                draft.config.webcam_position = pos;
            }

            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Overlay width").size(13.0).color(TEXT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().slider_width = 150.0;
                    ui.add(
                        egui::Slider::new(&mut draft.config.webcam_width, 160..=960)
                            .step_by(20.0)
                            .suffix(" px"),
                    );
                });
            });
            ui.label(
                RichText::new("Overlay scales the camera to this width and places it 24 px from the corner.")
                    .size(11.0)
                    .color(FAINT),
            );
        },
    );
}
