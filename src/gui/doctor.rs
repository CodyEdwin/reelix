//! Doctor page: a visual, actionable view of the capture environment.

use eframe::egui::{self, Align, Color32, CornerRadius, Layout, RichText, Stroke, Ui};

use crate::config::Config;
use crate::doctor::{CheckStatus, Report, build_report};
use crate::environment::Environment;
use crate::util;

use super::theme::*;
use super::widgets::{self, ButtonKind, Icon};

pub enum DoctorEvent {
    Refresh,
    OpenSettings,
}

#[derive(Default)]
pub struct DoctorState {
    pub report: Option<Report>,
    pub checked_at: Option<String>,
    needs_refresh: bool,
}

impl DoctorState {
    /// Mark the report stale (configuration saved, environment changed).
    pub fn invalidate(&mut self) {
        self.needs_refresh = true;
    }

    pub fn refresh(&mut self, env: &Environment, config: &Config) {
        self.report = Some(build_report(env, config));
        let now = util::LocalTime::now();
        self.checked_at = Some(format!("{} {}", now.date(), now.clock()));
        self.needs_refresh = false;
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        ctx: &egui::Context,
        env: &Environment,
        config: &Config,
    ) -> Vec<DoctorEvent> {
        let mut events = Vec::new();
        if self.report.is_none() || self.needs_refresh {
            self.refresh(env, config);
        }
        let report = self.report.as_ref().expect("report refreshed");
        let ok = report.ok();
        let (accent, soft, headline) = if ok {
            (SUCCESS, SUCCESS_SOFT, "Ready to record and capture")
        } else {
            (DANGER, DANGER_SOFT, "Some things need attention")
        };

        // Summary banner.
        let frame = egui::Frame::new()
            .fill(PANEL)
            .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
            .corner_radius(CornerRadius::same(18))
            .inner_margin(egui::Margin::same(20));
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (icon_rect, _) = ui.allocate_exact_size(egui::vec2(54.0, 54.0), egui::Sense::hover());
                ui.painter().rect_filled(icon_rect, CornerRadius::same(16), soft);
                widgets::draw_icon(
                    ui.painter(),
                    egui::Rect::from_center_size(icon_rect.center(), egui::Vec2::splat(26.0)),
                    if ok { Icon::Check } else { Icon::Alert },
                    accent,
                );
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new(headline).size(20.0).color(TEXT));
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        widgets::pill(
                            ui,
                            &format!("{} passed", report.count(CheckStatus::Pass)),
                            SUCCESS,
                            SUCCESS_SOFT,
                        );
                        if report.count(CheckStatus::Info) > 0 {
                            widgets::pill(
                                ui,
                                &format!("{} info", report.count(CheckStatus::Info)),
                                INFO,
                                INFO_SOFT,
                            );
                        }
                        if report.warnings() > 0 {
                            widgets::pill(
                                ui,
                                &format!("{} warning(s)", report.warnings()),
                                WARNING,
                                WARNING_SOFT,
                            );
                        }
                        if report.failures() > 0 {
                            widgets::pill(ui, &format!("{} failed", report.failures()), DANGER, DANGER_SOFT);
                        }
                    });
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::button_icon(ui, "Run diagnostics again", ButtonKind::Primary, Icon::Refresh)
                        .clicked()
                    {
                        events.push(DoctorEvent::Refresh);
                    }
                    if widgets::button_icon(ui, "Open settings", ButtonKind::Secondary, Icon::Settings)
                        .clicked()
                    {
                        events.push(DoctorEvent::OpenSettings);
                    }
                });
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "Reelix {} · last checked {}{}",
                        crate::VERSION,
                        self.checked_at.as_deref().unwrap_or("just now"),
                        if report.ok() {
                            ""
                        } else {
                            " · fix failed checks below"
                        }
                    ))
                    .size(12.0)
                    .color(MUTED),
                );
            });
        });
        ui.add_space(12.0);

        // Checks list.
        egui::ScrollArea::vertical()
            .id_salt("reelix-doctor-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for check in &report.checks {
                    let (fg, bg, icon) = match check.status {
                        CheckStatus::Pass => (SUCCESS, SUCCESS_SOFT, Icon::Check),
                        CheckStatus::Info => (INFO, INFO_SOFT, Icon::Sparkle),
                        CheckStatus::Warn => (WARNING, WARNING_SOFT, Icon::Alert),
                        CheckStatus::Fail => (DANGER, DANGER_SOFT, Icon::Alert),
                    };
                    egui::Frame::new()
                        .fill(PANEL)
                        .stroke(Stroke::new(
                            1.0_f32,
                            if check.status == CheckStatus::Fail {
                                rgb(104, 40, 46)
                            } else {
                                BORDER_SOFT
                            },
                        ))
                        .corner_radius(CornerRadius::same(13))
                        .inner_margin(egui::Margin::symmetric(14, 11))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let (ic, _) =
                                    ui.allocate_exact_size(egui::vec2(34.0, 34.0), egui::Sense::hover());
                                ui.painter().rect_filled(ic, CornerRadius::same(10), bg);
                                widgets::draw_icon(
                                    ui.painter(),
                                    egui::Rect::from_center_size(ic.center(), egui::Vec2::splat(17.0)),
                                    icon,
                                    fg,
                                );
                                ui.add_space(2.0);
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(&check.name).size(13.5).color(TEXT));
                                        widgets::pill(ui, check.status.tag(), fg, bg);
                                    });
                                    ui.label(RichText::new(&check.detail).size(12.5).color(MUTED));
                                    if let Some(hint) = &check.hint {
                                        ui.label(RichText::new(format!("↳ {hint}")).size(11.5).color(
                                            if check.status == CheckStatus::Fail {
                                                Color32::from_rgb(255, 168, 168)
                                            } else {
                                                FAINT
                                            },
                                        ));
                                    }
                                });
                            });
                        });
                    ui.add_space(7.0);
                }
                ui.add_space(8.0);
            });

        if ctx.input(|i| i.key_pressed(egui::Key::F5)) {
            events.push(DoctorEvent::Refresh);
        }
        events
    }
}
