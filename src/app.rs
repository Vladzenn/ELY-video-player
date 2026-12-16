//! Root application state and shell layout.

use eframe::egui::{self, Align, Layout, RichText, Vec2};
use egui_phosphor::regular as icon;

use crate::theme;

pub struct ElyApp {
    section: Section,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Home,
    Playlists,
    Settings,
}

impl ElyApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);
        Self {
            section: Section::Home,
        }
    }
}

impl eframe::App for ElyApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::left("sidebar")
            .exact_size(212.0)
            .frame(
                egui::Frame::new()
                    .fill(theme::PANEL)
                    .inner_margin(egui::Margin::symmetric(14, 18)),
            )
            .show(ui, |ui| self.sidebar(ui));

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::BG)
                    .inner_margin(egui::Margin::same(36)),
            )
            .show(ui, |ui| match self.section {
                Section::Home => self.home(ui),
                Section::Playlists => self.placeholder(
                    ui,
                    "Playlists",
                    "Folder playlists land in the next milestone.",
                ),
                Section::Settings => self.settings(ui),
            });
    }
}

impl ElyApp {
    fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(34.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, 10.0, theme::ACCENT);
            let c = rect.center();
            let tri = vec![
                c + egui::vec2(-4.5, -7.5),
                c + egui::vec2(7.5, 0.0),
                c + egui::vec2(-4.5, 7.5),
            ];
            ui.painter().add(egui::Shape::convex_polygon(
                tri,
                egui::Color32::WHITE,
                egui::Stroke::NONE,
            ));
            ui.add_space(4.0);
            ui.vertical(|ui| {
                ui.label(RichText::new("ELY").size(20.0).strong().color(theme::TEXT));
                ui.label(
                    RichText::new("VIDEO PLAYER")
                        .size(9.0)
                        .color(theme::TEXT_MUTED),
                );
            });
        });

        ui.add_space(28.0);
        nav_item(ui, &mut self.section, Section::Home, icon::HOUSE, "Home");
        nav_item(
            ui,
            &mut self.section,
            Section::Playlists,
            icon::PLAYLIST,
            "Playlists",
        );
        nav_item(
            ui,
            &mut self.section,
            Section::Settings,
            icon::GEAR_SIX,
            "Settings",
        );

        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.label(
                RichText::new("Engine: mpv · Rust native")
                    .size(11.5)
                    .color(theme::TEXT_FAINT),
            );
            ui.add_space(4.0);
            ui.label(RichText::new("v0.1.0").size(11.5).color(theme::TEXT_FAINT));
        });
    }

    fn home(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Home").size(30.0).strong());
        ui.add_space(6.0);
        ui.label(
            RichText::new("A lightweight native player powered by mpv.")
                .size(15.0)
                .color(theme::TEXT_MUTED),
        );

        ui.add_space(46.0);
        egui::Frame::new()
            .fill(theme::SURFACE)
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(16)
            .inner_margin(egui::Margin::same(32))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(icon::FILM_STRIP).size(46.0).color(theme::ACCENT));
                    ui.add_space(10.0);
                    ui.label(RichText::new("Your media, played your way").size(24.0).strong());
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(
                            "Playback, multitrack OBS audio mixing, folder playlists and watched tracking are on the way.",
                        )
                        .size(14.5)
                        .color(theme::TEXT_MUTED),
                    );
                });
            });
    }

    fn placeholder(&mut self, ui: &mut egui::Ui, title: &str, subtitle: &str) {
        ui.label(RichText::new(title).size(30.0).strong());
        ui.add_space(6.0);
        ui.label(RichText::new(subtitle).size(15.0).color(theme::TEXT_MUTED));
    }

    fn settings(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Settings").size(30.0).strong());
        ui.add_space(18.0);
        ui.label(
            RichText::new("More playback and library settings will appear here.")
                .color(theme::TEXT_MUTED),
        );
    }
}

fn nav_item(ui: &mut egui::Ui, current: &mut Section, section: Section, glyph: &str, label: &str) {
    let selected = *current == section;
    let (fill, text_color) = if selected {
        (theme::ACCENT_SOFT, theme::TEXT)
    } else {
        (egui::Color32::TRANSPARENT, theme::TEXT_MUTED)
    };
    let response = egui::Frame::new()
        .fill(fill)
        .corner_radius(9)
        .inner_margin(egui::Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(glyph).size(18.0).color(if selected {
                    theme::ACCENT
                } else {
                    text_color
                }));
                ui.add_space(5.0);
                ui.label(RichText::new(label).size(15.0).color(text_color));
            });
        })
        .response
        .interact(egui::Sense::click());
    if response.hovered() && !selected {
        ui.painter().rect_filled(response.rect, 9.0, theme::SURFACE);
    }
    if response.clicked() {
        *current = section;
    }
    ui.add_space(4.0);
}
