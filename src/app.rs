//! Root application state, shell layout and the player screen.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui::{
    self, Align, Align2, Color32, FontFamily, FontId, Layout, Pos2, Rect, RichText, Sense, Stroke,
    Vec2,
};
use eframe::glow;
use egui_phosphor::regular as icon;

use crate::player::{PlaybackPhase, Player, PlayerSnapshot, RenderContext, RenderState, render};
use crate::theme;

const MEDIA_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "webm", "mov", "avi", "m4v", "wmv", "flv", "mpg", "mpeg", "ts", "m2ts", "mts",
    "ogv", "3gp", "mp3", "flac", "wav", "m4a", "aac", "ogg", "opus", "wma", "mka", "m3u", "m3u8",
];

pub struct ElyApp {
    // Declared before `player`: the render context must be freed before mpv is destroyed.
    render: Arc<Mutex<RenderState>>,
    player: Option<Player>,
    engine_error: Option<String>,
    egui_ctx: egui::Context,
    section: Section,
    seek_preview: Option<f64>,
    fullscreen: bool,
    last_window_title: Option<String>,
    last_dir: Option<PathBuf>,
    notice: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Home,
    Playlists,
    Settings,
}

#[derive(Debug, Clone, Copy)]
enum PlayerAction {
    TogglePause,
    Replay,
    Stop,
    Seek(f64),
    SeekBy(f64),
    SetVolume(f64),
    SetSpeed(f64),
    ToggleMute,
    ToggleFullscreen,
    OpenDialog,
}

impl ElyApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);
        if let Some(resolver) = cc.get_proc_address.clone() {
            render::install_proc_resolver(resolver);
        }

        let mut app = Self {
            render: Arc::new(Mutex::new(RenderState::new())),
            player: None,
            engine_error: None,
            egui_ctx: cc.egui_ctx.clone(),
            section: Section::Home,
            seek_preview: None,
            fullscreen: false,
            last_window_title: None,
            last_dir: None,
            notice: None,
        };
        app.initialize_engine(cc.gl.as_deref());
        if let Some(path) = startup_media_path() {
            app.open_path(path);
        }
        app
    }

    /// Frees any previous engine and creates a new mpv handle plus GL render context.
    fn initialize_engine(&mut self, gl: Option<&glow::Context>) {
        if let Some(gl) = gl
            && let Ok(mut state) = self.render.lock()
        {
            state.free_gl(gl);
        }
        self.player = None;
        self.seek_preview = None;

        let player = match Player::new(self.egui_ctx.clone()) {
            Ok(player) => player,
            Err(error) => {
                self.engine_error = Some(error);
                return;
            }
        };

        // SAFETY: called from eframe's UI thread with the GL context current; the
        // player handle is initialized and outlives the render context.
        match unsafe {
            RenderContext::create(
                player.api().clone(),
                player.raw_handle(),
                self.egui_ctx.clone(),
            )
        } {
            Ok(context) => {
                if let Ok(mut state) = self.render.lock() {
                    state.context = Some(context);
                    state.last_error = None;
                }
                self.player = Some(player);
                self.engine_error = None;
            }
            Err(error) => {
                drop(player);
                self.engine_error = Some(error);
            }
        }
    }

    fn open_path(&mut self, path: PathBuf) {
        if path.is_dir() {
            self.notice = Some(
                "Folder playlists are coming in the next milestone. Open a media file for now."
                    .to_owned(),
            );
            return;
        }
        if let Some(parent) = path.parent() {
            self.last_dir = Some(parent.to_path_buf());
        }
        let Some(player) = self.player.as_mut() else {
            self.notice =
                Some("The playback engine is unavailable. Retry it from Settings.".to_owned());
            return;
        };
        self.seek_preview = None;
        match player.open(&path) {
            Ok(()) => {
                self.section = Section::Home;
                self.notice = None;
            }
            Err(error) => {
                self.notice = Some(format!(
                    "Could not open {}: {error}",
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.display().to_string())
                ));
            }
        }
    }

    fn choose_file(&mut self) {
        if self.player.is_none() {
            self.notice =
                Some("The playback engine is unavailable. Retry it from Settings.".to_owned());
            return;
        }
        let mut dialog = rfd::FileDialog::new()
            .set_title("Open media")
            .add_filter("Media files", MEDIA_EXTENSIONS)
            .add_filter("All files", &["*"]);
        if let Some(dir) = &self.last_dir {
            dialog = dialog.set_directory(dir);
        }
        if let Some(path) = dialog.pick_file() {
            self.open_path(path);
        }
    }

    fn apply_player_action(
        &mut self,
        action: PlayerAction,
        ctx: &egui::Context,
        gl: Option<&glow::Context>,
    ) {
        match action {
            PlayerAction::TogglePause => {
                if let Some(player) = self.player.as_mut() {
                    player.toggle_pause();
                }
            }
            PlayerAction::Replay => {
                self.seek_preview = None;
                if let Some(player) = self.player.as_mut() {
                    let _ = player.replay();
                }
            }
            PlayerAction::Stop => {
                self.seek_preview = None;
                if let Some(player) = self.player.as_mut() {
                    player.stop();
                }
            }
            PlayerAction::Seek(seconds) => {
                self.seek_preview = None;
                if let Some(player) = self.player.as_mut() {
                    player.seek_absolute(seconds);
                }
            }
            PlayerAction::SeekBy(delta) => {
                if let Some(player) = self.player.as_mut() {
                    player.seek_by(delta);
                }
            }
            PlayerAction::SetVolume(volume) => {
                if let Some(player) = self.player.as_mut() {
                    player.set_volume(volume);
                }
            }
            PlayerAction::SetSpeed(speed) => {
                if let Some(player) = self.player.as_mut() {
                    player.set_speed(speed);
                }
            }
            PlayerAction::ToggleMute => {
                if let Some(player) = self.player.as_mut() {
                    player.toggle_mute();
                }
            }
            PlayerAction::ToggleFullscreen => self.toggle_fullscreen(ctx),
            PlayerAction::OpenDialog => self.choose_file(),
        }
        let _ = gl;
    }

    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        self.fullscreen = !self.fullscreen;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
    }

    fn set_fullscreen(&mut self, ctx: &egui::Context, fullscreen: bool) {
        if self.fullscreen != fullscreen {
            self.fullscreen = fullscreen;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(fullscreen));
        }
    }

    fn handle_input(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() {
            let count = dropped.len();
            let first = dropped.into_iter().next();
            if let Some(path) = first {
                self.open_path(path);
                if count > 1 {
                    self.notice = Some(format!(
                        "Opened the first of {count} dropped files. Folder and multi-file queues are next."
                    ));
                }
            }
        }

        let open_shortcut = ctx.input(|input| {
            input.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Key {
                        key: egui::Key::O,
                        pressed: true,
                        modifiers,
                        ..
                    } if modifiers.command || modifiers.ctrl
                )
            })
        });
        if open_shortcut {
            self.choose_file();
            return;
        }

        if ctx.egui_wants_keyboard_input() || self.player.is_none() {
            return;
        }

        let keys: Vec<(egui::Key, egui::Modifiers, bool)> = ctx.input(|input| {
            input
                .events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        repeat,
                        ..
                    } => Some((*key, *modifiers, *repeat)),
                    _ => None,
                })
                .collect()
        });

        for (key, modifiers, repeat) in keys {
            if modifiers.ctrl || modifiers.command || modifiers.alt {
                continue;
            }
            match key {
                egui::Key::Escape => {
                    if self.fullscreen {
                        self.set_fullscreen(ctx, false);
                    }
                }
                egui::Key::F11 => {
                    if !repeat {
                        self.toggle_fullscreen(ctx);
                    }
                }
                egui::Key::Space | egui::Key::K => {
                    if !repeat && let Some(player) = self.player.as_mut() {
                        player.toggle_pause();
                    }
                }
                egui::Key::ArrowLeft => {
                    if let Some(player) = self.player.as_mut() {
                        player.seek_by(if modifiers.shift { -1.0 } else { -5.0 });
                    }
                }
                egui::Key::ArrowRight => {
                    if let Some(player) = self.player.as_mut() {
                        player.seek_by(if modifiers.shift { 1.0 } else { 5.0 });
                    }
                }
                egui::Key::ArrowUp => {
                    if let Some(player) = self.player.as_mut() {
                        player.adjust_volume(5.0);
                    }
                }
                egui::Key::ArrowDown => {
                    if let Some(player) = self.player.as_mut() {
                        player.adjust_volume(-5.0);
                    }
                }
                egui::Key::M => {
                    if !repeat && let Some(player) = self.player.as_mut() {
                        player.toggle_mute();
                    }
                }
                egui::Key::F => {
                    if !repeat {
                        self.toggle_fullscreen(ctx);
                    }
                }
                egui::Key::OpenBracket => {
                    if let Some(player) = self.player.as_mut() {
                        player.adjust_speed(-0.1);
                    }
                }
                egui::Key::CloseBracket => {
                    if let Some(player) = self.player.as_mut() {
                        player.adjust_speed(0.1);
                    }
                }
                egui::Key::Home => {
                    if let Some(player) = self.player.as_mut() {
                        player.seek_absolute(0.0);
                    }
                }
                egui::Key::End => {
                    if let Some(player) = self.player.as_mut() {
                        let duration = player.snapshot().duration.unwrap_or(0.0);
                        if duration > 0.0 {
                            player.seek_absolute((duration - 0.25).max(0.0));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn sync_window_title(&mut self, ctx: &egui::Context) {
        let title = if self.engine_error.is_some() && self.player.is_none() {
            "Engine unavailable — ELY Video Player".to_owned()
        } else if let Some(player) = &self.player {
            let snapshot = player.snapshot();
            if let Some(name) = snapshot.media_title.as_deref() {
                let suffix = match snapshot.phase() {
                    PlaybackPhase::Paused => " (Paused)",
                    PlaybackPhase::Ended => " (Finished)",
                    _ => "",
                };
                format!("{name}{suffix} — ELY Video Player")
            } else {
                "ELY Video Player".to_owned()
            }
        } else {
            "ELY Video Player".to_owned()
        };

        if self.last_window_title.as_deref() != Some(title.as_str()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.last_window_title = Some(title);
        }
    }

    fn show_drop_overlay(&self, ctx: &egui::Context) {
        let hovering = ctx.input(|input| !input.raw.hovered_files.is_empty());
        if !hovering {
            return;
        }
        let rect = ctx.content_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("ely-drop-overlay"),
        ));
        painter.rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(7, 9, 12, 232));
        painter.rect_stroke(
            rect.shrink(22.0),
            16.0,
            Stroke::new(2.0, theme::ACCENT),
            egui::StrokeKind::Inside,
        );
        painter.text(
            rect.center() - egui::vec2(0.0, 18.0),
            Align2::CENTER_CENTER,
            icon::FILM_STRIP,
            FontId::new(54.0, FontFamily::Proportional),
            theme::ACCENT,
        );
        painter.text(
            rect.center() + egui::vec2(0.0, 40.0),
            Align2::CENTER_CENTER,
            "Drop to play",
            FontId::new(26.0, FontFamily::Proportional),
            theme::TEXT,
        );
        painter.text(
            rect.center() + egui::vec2(0.0, 74.0),
            Align2::CENTER_CENTER,
            "Video or audio · folder queues are coming next",
            FontId::new(13.5, FontFamily::Proportional),
            theme::TEXT_MUTED,
        );
        ctx.request_repaint();
    }

    fn notice_banner(&mut self, ui: &mut egui::Ui) {
        let Some(text) = self.notice.clone() else {
            return;
        };
        let mut dismiss = false;
        egui::Frame::new()
            .fill(Color32::from_rgb(43, 25, 30))
            .stroke(Stroke::new(1.0, Color32::from_rgb(94, 48, 57)))
            .corner_radius(10)
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(icon::WARNING_CIRCLE)
                            .size(17.0)
                            .color(theme::DANGER),
                    );
                    ui.add(
                        egui::Label::new(RichText::new(&text).size(13.0).color(theme::TEXT)).wrap(),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon_button(ui, icon::X, 24.0, "Dismiss", true, None) {
                            dismiss = true;
                        }
                    });
                });
            });
        if dismiss {
            self.notice = None;
        }
        ui.add_space(12.0);
    }
}

impl eframe::App for ElyApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let gl = frame.gl().cloned();

        if let Some(player) = self.player.as_mut() {
            player.pump();
        }
        self.handle_input(&ctx);
        self.sync_window_title(&ctx);

        let active = self
            .player
            .as_ref()
            .is_some_and(|player| player.snapshot().current_file.is_some());

        if !self.fullscreen {
            egui::Panel::left("sidebar")
                .exact_size(212.0)
                .frame(
                    egui::Frame::new()
                        .fill(theme::PANEL)
                        .inner_margin(egui::Margin::symmetric(14, 18)),
                )
                .show(ui, |ui| self.sidebar(ui));
        }

        let margin = if self.fullscreen {
            10
        } else if active {
            26
        } else {
            36
        };
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::BG)
                    .inner_margin(egui::Margin::same(margin)),
            )
            .show(ui, |ui| match self.section {
                Section::Home => self.home(ui, gl.as_deref()),
                Section::Playlists => self.playlists(ui),
                Section::Settings => self.settings(ui, gl.as_deref()),
            });

        self.show_drop_overlay(&ctx);
    }

    fn on_exit(&mut self, gl: Option<&glow::Context>) {
        if let Some(gl) = gl
            && let Ok(mut state) = self.render.lock()
        {
            state.free_gl(gl);
        }
        self.player = None;
    }
}

impl ElyApp {
    fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
            ui.painter().rect_filled(rect, 10.0, theme::ACCENT);
            let c = rect.center();
            let tri = vec![
                c + egui::vec2(-4.5, -7.5),
                c + egui::vec2(7.5, 0.0),
                c + egui::vec2(-4.5, 7.5),
            ];
            ui.painter().add(egui::Shape::convex_polygon(
                tri,
                Color32::WHITE,
                Stroke::NONE,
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
            let (label, color) = if self.player.is_some() {
                ("mpv engine ready", theme::SUCCESS)
            } else {
                ("mpv engine unavailable", theme::DANGER)
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new("●").size(9.0).color(color));
                ui.label(RichText::new(label).size(11.0).color(theme::TEXT_FAINT));
            });
            ui.add_space(4.0);
            ui.label(RichText::new("v0.1.0").size(11.5).color(theme::TEXT_FAINT));
        });
    }

    fn home(&mut self, ui: &mut egui::Ui, gl: Option<&glow::Context>) {
        if self.player.is_none() {
            let error = self
                .engine_error
                .clone()
                .unwrap_or_else(|| "The playback engine could not be started.".to_owned());
            self.engine_error_view(ui, &error, gl);
            return;
        }

        let snapshot = self
            .player
            .as_ref()
            .map(|player| player.snapshot().clone())
            .unwrap_or_default();
        if snapshot.phase() == PlaybackPhase::Idle {
            self.idle_home(ui);
        } else {
            self.player_view(ui, &snapshot, gl);
        }
    }

    fn idle_home(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Home").size(30.0).strong());
        ui.add_space(6.0);
        ui.label(
            RichText::new("A lightweight native player powered by mpv.")
                .size(15.0)
                .color(theme::TEXT_MUTED),
        );
        ui.add_space(20.0);
        self.notice_banner(ui);

        let mut open = false;
        egui::Frame::new()
            .fill(theme::SURFACE)
            .stroke(Stroke::new(1.0, theme::BORDER))
            .corner_radius(16)
            .inner_margin(egui::Margin::symmetric(36, 28))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(70.0), Sense::hover());
                    ui.painter().circle_filled(rect.center(), 35.0, theme::ACCENT_SOFT);
                    ui.painter().text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        icon::FILM_STRIP,
                        FontId::new(34.0, FontFamily::Proportional),
                        theme::ACCENT,
                    );
                    ui.add_space(14.0);
                    ui.label(
                        RichText::new("Your screen is hungry")
                            .size(26.0)
                            .strong(),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(
                            "Open a video or audio file to start watching. mpv handles the hard formats.",
                        )
                        .size(14.5)
                        .color(theme::TEXT_MUTED),
                    );
                    ui.add_space(20.0);
                    if accent_button(ui, "Open file", icon::FOLDER_OPEN).clicked() {
                        open = true;
                    }
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new(
                            "Space  Play / pause    ← →  Seek    ↑ ↓  Volume    F  Fullscreen",
                        )
                        .size(11.5)
                        .color(theme::TEXT_FAINT),
                    );
                });
            });

        ui.add_space(20.0);
        ui.columns(3, |columns| {
            feature_card(
                &mut columns[0],
                icon::FOLDER_OPEN,
                "Folder playlists",
                "Queue a whole folder, then pick up where you left off.",
            );
            feature_card(
                &mut columns[1],
                icon::EQUALIZER,
                "Multitrack audio",
                "Mix multiple audio tracks together with per-track toggles.",
            );
            feature_card(
                &mut columns[2],
                icon::CLOCK_COUNTER_CLOCKWISE,
                "Watched tracking",
                "Resume in-progress files and keep a clean Continue Watching row.",
            );
        });

        if open {
            self.choose_file();
        }
    }

    fn player_view(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &PlayerSnapshot,
        gl: Option<&glow::Context>,
    ) {
        let mut actions: Vec<PlayerAction> = Vec::new();
        let title = snapshot
            .media_title
            .clone()
            .or_else(|| {
                snapshot
                    .current_file
                    .as_ref()
                    .and_then(|path| path.file_name())
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "Now playing".to_owned());
        let type_icon = if snapshot.has_video() {
            icon::FILM_STRIP
        } else {
            icon::MUSIC_NOTES
        };

        let reserve = 255.0;
        ui.horizontal(|ui| {
            let title_width = (ui.available_width() - reserve).max(120.0);
            ui.add_sized(
                [title_width, 32.0],
                egui::Label::new(
                    RichText::new(format!("{type_icon}  {title}"))
                        .size(18.0)
                        .strong(),
                )
                .truncate(),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if surface_button(ui, "Stop", icon::STOP).clicked() {
                    actions.push(PlayerAction::Stop);
                }
                if surface_button(ui, "Open file", icon::FOLDER_OPEN).clicked() {
                    actions.push(PlayerAction::OpenDialog);
                }
            });
        });
        ui.add_space(10.0);
        self.notice_banner(ui);

        let controls_reserve = 128.0;
        let stage_height = (ui.available_height() - controls_reserve).max(150.0);
        let stage_size = Vec2::new(ui.available_width(), stage_height);
        let (stage_rect, stage_response) = ui.allocate_exact_size(stage_size, Sense::click());

        if stage_response.double_clicked() {
            actions.push(PlayerAction::ToggleFullscreen);
        } else if stage_response.clicked()
            && matches!(
                snapshot.phase(),
                PlaybackPhase::Playing | PlaybackPhase::Paused | PlaybackPhase::Loading
            )
        {
            actions.push(PlayerAction::TogglePause);
        }
        if stage_response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        ui.painter()
            .rect_filled(stage_rect, 0.0, Color32::from_rgb(3, 4, 7));

        if snapshot.has_video() {
            render::add_video_callback(ui, stage_rect, self.render.clone());
        } else {
            self.audio_stage(ui, stage_rect, snapshot);
        }

        ui.painter().rect_stroke(
            stage_rect,
            0.0,
            Stroke::new(1.0, theme::BORDER),
            egui::StrokeKind::Inside,
        );

        if snapshot.phase() == PlaybackPhase::Paused {
            status_pill(ui, stage_rect, "PAUSED", theme::TEXT_MUTED);
        }
        if snapshot.paused_for_cache {
            status_pill(ui, stage_rect, "BUFFERING", theme::CYAN);
            ui.ctx().request_repaint_after(Duration::from_millis(60));
        }

        match snapshot.phase() {
            PlaybackPhase::Loading => {
                loading_overlay(ui, stage_rect, &title);
            }
            PlaybackPhase::Ended => {
                ended_overlay(ui, stage_rect, snapshot, &mut actions);
            }
            PlaybackPhase::Error => {
                error_overlay(ui, stage_rect, snapshot, &mut actions);
            }
            _ => {}
        }

        ui.add_space(12.0);
        let mut seek_preview = self.seek_preview;
        egui::Frame::new()
            .fill(theme::PANEL)
            .stroke(Stroke::new(1.0, theme::BORDER))
            .corner_radius(14)
            .inner_margin(egui::Margin::symmetric(18, 14))
            .show(ui, |ui| {
                self.transport_controls(ui, snapshot, &mut seek_preview, &mut actions);
            });
        self.seek_preview = seek_preview;

        for action in actions {
            self.apply_player_action(action, ui.ctx(), gl);
        }
    }

    fn audio_stage(&self, ui: &mut egui::Ui, rect: Rect, snapshot: &PlayerSnapshot) {
        let painter = ui.painter();
        let center = rect.center();
        painter.circle_filled(center - egui::vec2(0.0, 62.0), 42.0, theme::ACCENT_SOFT);
        painter.text(
            center - egui::vec2(0.0, 62.0),
            Align2::CENTER_CENTER,
            icon::MUSIC_NOTES,
            FontId::new(38.0, FontFamily::Proportional),
            theme::ACCENT,
        );
        painter.text(
            center + egui::vec2(0.0, 10.0),
            Align2::CENTER_CENTER,
            "Audio playback",
            FontId::new(19.0, FontFamily::Proportional),
            theme::TEXT,
        );

        let selected = snapshot
            .tracks
            .iter()
            .find(|track| track.kind == "audio" && track.selected);
        let detail = selected
            .map(|track| {
                let mut parts = Vec::new();
                if let Some(codec) = &track.codec {
                    parts.push(codec.to_uppercase());
                }
                if let Some(channels) = track.audio_channels {
                    parts.push(match channels {
                        1 => "mono".to_owned(),
                        2 => "stereo".to_owned(),
                        6 => "5.1".to_owned(),
                        8 => "7.1".to_owned(),
                        n => format!("{n} channels"),
                    });
                }
                if let Some(language) = &track.language {
                    parts.push(language.to_uppercase());
                }
                parts.join("  ·  ")
            })
            .unwrap_or_else(|| "Playing through mpv".to_owned());
        painter.text(
            center + egui::vec2(0.0, 38.0),
            Align2::CENTER_CENTER,
            detail,
            FontId::new(13.0, FontFamily::Proportional),
            theme::TEXT_MUTED,
        );
    }

    fn transport_controls(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &PlayerSnapshot,
        seek_preview: &mut Option<f64>,
        actions: &mut Vec<PlayerAction>,
    ) {
        let duration = snapshot.duration.unwrap_or(0.0);
        let position = seek_preview
            .unwrap_or_else(|| snapshot.time_pos.unwrap_or(0.0))
            .clamp(0.0, duration.max(0.0));
        let fraction = if duration > 0.0 {
            position / duration
        } else {
            0.0
        };
        let seek_enabled =
            snapshot.seekable && duration > 0.0 && snapshot.phase() != PlaybackPhase::Error;

        ui.horizontal(|ui| {
            ui.add_sized(
                [54.0, 18.0],
                egui::Label::new(
                    RichText::new(format_time(position))
                        .monospace()
                        .size(12.0)
                        .color(theme::TEXT_MUTED),
                ),
            );
            let bar_width = (ui.available_width() - 58.0).max(80.0);
            if let Some(fraction) =
                seek_bar(ui, bar_width, fraction as f32, seek_enabled, seek_preview)
            {
                actions.push(PlayerAction::Seek(f64::from(fraction) * duration));
            }
            ui.add_sized(
                [54.0, 18.0],
                egui::Label::new(
                    RichText::new(if duration > 0.0 {
                        format_time(duration)
                    } else {
                        "--:--".to_owned()
                    })
                    .monospace()
                    .size(12.0)
                    .color(theme::TEXT_MUTED),
                ),
            );
        });

        ui.add_space(5.0);
        ui.horizontal(|ui| {
            let play_icon =
                if snapshot.paused || snapshot.ended || snapshot.phase() == PlaybackPhase::Error {
                    icon::PLAY
                } else {
                    icon::PAUSE
                };
            let play_tooltip = if snapshot.ended || snapshot.phase() == PlaybackPhase::Error {
                "Replay (Space)"
            } else if snapshot.paused {
                "Play (Space)"
            } else {
                "Pause (Space)"
            };
            if primary_button(ui, play_icon, 46.0, play_tooltip) {
                actions.push(PlayerAction::TogglePause);
            }
            ui.add_space(2.0);
            if icon_button(ui, icon::SKIP_BACK, 34.0, "Back 5 seconds (←)", true, None) {
                actions.push(PlayerAction::SeekBy(-5.0));
            }
            if icon_button(
                ui,
                icon::SKIP_FORWARD,
                34.0,
                "Forward 5 seconds (→)",
                true,
                None,
            ) {
                actions.push(PlayerAction::SeekBy(5.0));
            }
            if icon_button(ui, icon::STOP, 34.0, "Stop", true, None) {
                actions.push(PlayerAction::Stop);
            }

            ui.add_space(12.0);
            let mute_icon = if snapshot.mute || snapshot.volume <= 0.0 {
                icon::SPEAKER_SLASH
            } else if snapshot.volume < 50.0 {
                icon::SPEAKER_LOW
            } else {
                icon::SPEAKER_HIGH
            };
            if icon_button(
                ui,
                mute_icon,
                32.0,
                if snapshot.mute {
                    "Unmute (M)"
                } else {
                    "Mute (M)"
                },
                true,
                Some(if snapshot.mute {
                    theme::DANGER
                } else {
                    theme::TEXT_MUTED
                }),
            ) {
                actions.push(PlayerAction::ToggleMute);
            }
            let mut volume = snapshot.volume as f32;
            let volume_response = ui.add_sized(
                [112.0, 20.0],
                egui::Slider::new(&mut volume, 0.0..=130.0)
                    .show_value(false)
                    .trailing_fill(true),
            );
            if volume_response.changed() {
                actions.push(PlayerAction::SetVolume(f64::from(volume)));
            }
            ui.add_sized(
                [42.0, 18.0],
                egui::Label::new(
                    RichText::new(format!("{:.0}%", snapshot.volume))
                        .size(11.5)
                        .color(theme::TEXT_MUTED),
                ),
            );

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icon_button(
                    ui,
                    if self.fullscreen {
                        icon::ARROWS_IN
                    } else {
                        icon::ARROWS_OUT
                    },
                    34.0,
                    if self.fullscreen {
                        "Exit fullscreen (Esc)"
                    } else {
                        "Fullscreen (F)"
                    },
                    true,
                    None,
                ) {
                    actions.push(PlayerAction::ToggleFullscreen);
                }
                ui.add_space(6.0);

                let mut chosen_speed = None;
                egui::ComboBox::from_id_salt("ely-speed")
                    .selected_text(
                        RichText::new(format!("{}×", format_speed(snapshot.speed))).size(12.5),
                    )
                    .width(72.0)
                    .show_ui(ui, |ui| {
                        for speed in [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 3.0] {
                            let selected = (snapshot.speed - speed).abs() < 0.005;
                            if ui
                                .selectable_label(selected, format!("{}×", format_speed(speed)))
                                .clicked()
                            {
                                chosen_speed = Some(speed);
                            }
                        }
                    });
                if let Some(speed) = chosen_speed {
                    actions.push(PlayerAction::SetSpeed(speed));
                }
                ui.label(
                    RichText::new(icon::SPEEDOMETER)
                        .size(16.0)
                        .color(theme::TEXT_FAINT),
                )
                .on_hover_text("Playback speed  [ / ]");
            });
        });
    }

    fn engine_error_view(&mut self, ui: &mut egui::Ui, error: &str, gl: Option<&glow::Context>) {
        ui.label(RichText::new("Home").size(30.0).strong());
        ui.add_space(6.0);
        ui.label(
            RichText::new("Playback needs the bundled mpv engine.")
                .size(15.0)
                .color(theme::TEXT_MUTED),
        );
        ui.add_space(24.0);

        let mut retry = false;
        egui::Frame::new()
            .fill(theme::SURFACE)
            .stroke(Stroke::new(1.0, Color32::from_rgb(94, 48, 57)))
            .corner_radius(16)
            .inner_margin(egui::Margin::same(28))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(icon::WARNING_CIRCLE)
                            .size(34.0)
                            .color(theme::DANGER),
                    );
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Engine unavailable").size(22.0).strong());
                        ui.label(
                            RichText::new(error)
                                .size(13.0)
                                .color(theme::TEXT_MUTED),
                        );
                    });
                });
                ui.add_space(16.0);
                ui.label(
                    RichText::new(
                        "Make sure libmpv-2.dll sits next to ely-video-player.exe, or run scripts\\fetch-libmpv.ps1 in a source checkout.",
                    )
                    .size(12.5)
                    .color(theme::TEXT_FAINT),
                );
                ui.add_space(16.0);
                if accent_button(ui, "Retry engine", icon::ARROW_CLOCKWISE).clicked() {
                    retry = true;
                }
            });

        if retry {
            self.initialize_engine(gl);
        }
    }

    fn playlists(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Playlists").size(30.0).strong());
        ui.add_space(6.0);
        ui.label(
            RichText::new("Folders become playlists in the next milestone.")
                .size(15.0)
                .color(theme::TEXT_MUTED),
        );
        ui.add_space(26.0);
        egui::Frame::new()
            .fill(theme::SURFACE)
            .stroke(Stroke::new(1.0, theme::BORDER))
            .corner_radius(16)
            .inner_margin(egui::Margin::same(28))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(icon::PLAYLIST)
                            .size(30.0)
                            .color(theme::ACCENT),
                    );
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Folder queues are on the way").size(19.0).strong());
                        ui.label(
                            RichText::new(
                                "Open a folder, play its files in order, and keep watched state per item. The current build plays one file at a time.",
                            )
                            .size(13.5)
                            .color(theme::TEXT_MUTED),
                        );
                    });
                });
            });
    }

    fn settings(&mut self, ui: &mut egui::Ui, gl: Option<&glow::Context>) {
        ui.label(RichText::new("Settings").size(30.0).strong());
        ui.add_space(6.0);
        ui.label(
            RichText::new("Engine details and playback shortcuts.")
                .size(15.0)
                .color(theme::TEXT_MUTED),
        );
        ui.add_space(22.0);

        let mut retry = false;
        egui::Frame::new()
            .fill(theme::SURFACE)
            .stroke(Stroke::new(1.0, theme::BORDER))
            .corner_radius(14)
            .inner_margin(egui::Margin::same(22))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Playback engine").size(18.0).strong());
                ui.add_space(12.0);
                if let Some(player) = &self.player {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("●").size(10.0).color(theme::SUCCESS));
                        ui.label(
                            RichText::new("libmpv is loaded and ready")
                                .size(13.0)
                                .color(theme::TEXT),
                        );
                    });
                    ui.add_space(10.0);
                    let (major, minor) = player.client_api_version();
                    settings_row(
                        ui,
                        "libmpv path",
                        &player.api().library_path.display().to_string(),
                    );
                    settings_row(ui, "Client API", &format!("{major}.{minor}"));
                    settings_row(ui, "Video output", "OpenGL (egui glow callback)");
                    settings_row(ui, "Audio engine", "mpv (shared audio mixer)");
                } else {
                    ui.label(
                        RichText::new(
                            self.engine_error
                                .as_deref()
                                .unwrap_or("The engine could not be started."),
                        )
                        .size(13.0)
                        .color(theme::DANGER),
                    );
                    ui.add_space(12.0);
                    if accent_button(ui, "Retry engine", icon::ARROW_CLOCKWISE).clicked() {
                        retry = true;
                    }
                }
            });

        ui.add_space(16.0);
        egui::Frame::new()
            .fill(theme::SURFACE)
            .stroke(Stroke::new(1.0, theme::BORDER))
            .corner_radius(14)
            .inner_margin(egui::Margin::same(22))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(icon::KEYBOARD)
                            .size(18.0)
                            .color(theme::ACCENT),
                    );
                    ui.label(RichText::new("Keyboard shortcuts").size(18.0).strong());
                });
                ui.add_space(10.0);
                egui::Grid::new("ely-shortcuts")
                    .num_columns(2)
                    .spacing([32.0, 7.0])
                    .show(ui, |ui| {
                        shortcut_row(ui, "Space / K", "Play or pause");
                        shortcut_row(ui, "← / →", "Seek 5 seconds");
                        shortcut_row(ui, "Shift + ← / →", "Seek 1 second");
                        shortcut_row(ui, "↑ / ↓", "Volume up / down");
                        shortcut_row(ui, "M", "Mute");
                        shortcut_row(ui, "F / F11", "Fullscreen");
                        shortcut_row(ui, "Esc", "Exit fullscreen");
                        shortcut_row(ui, "[ / ]", "Playback speed");
                        shortcut_row(ui, "Ctrl + O", "Open a file");
                    });
            });

        if let Some(player) = &self.player {
            let mut all_logs: Vec<String> = player.recent_logs().map(str::to_owned).collect();
            all_logs.reverse();
            let logs: Vec<String> = all_logs.into_iter().take(10).collect();
            ui.add_space(16.0);
            egui::CollapsingHeader::new(RichText::new("Recent mpv messages").size(14.0).strong())
                .id_salt("ely-mpv-logs")
                .show(ui, |ui| {
                    if logs.is_empty() {
                        ui.label(
                            RichText::new("No warnings or errors.")
                                .size(12.0)
                                .color(theme::TEXT_FAINT),
                        );
                    } else {
                        for line in logs {
                            ui.label(
                                RichText::new(line)
                                    .monospace()
                                    .size(11.0)
                                    .color(theme::TEXT_MUTED),
                            );
                        }
                    }
                });
        }

        if retry {
            self.initialize_engine(gl);
        }
    }
}

fn startup_media_path() -> Option<PathBuf> {
    std::env::args_os().skip(1).find_map(|arg| {
        let text = arg.to_string_lossy();
        if text.starts_with('-') {
            return None;
        }
        let path = PathBuf::from(arg);
        path.is_file().then_some(path)
    })
}

fn nav_item(ui: &mut egui::Ui, current: &mut Section, section: Section, glyph: &str, label: &str) {
    let selected = *current == section;
    let (fill, text_color) = if selected {
        (theme::ACCENT_SOFT, theme::TEXT)
    } else {
        (Color32::TRANSPARENT, theme::TEXT_MUTED)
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
        .interact(Sense::click());
    if response.hovered() && !selected {
        ui.painter().rect_filled(response.rect, 9.0, theme::SURFACE);
    }
    if response.clicked() {
        *current = section;
    }
    ui.add_space(4.0);
}

fn accent_button(ui: &mut egui::Ui, label: &str, glyph: &str) -> egui::Response {
    ui.add(
        egui::Button::new(
            RichText::new(format!("{glyph}  {label}"))
                .size(14.5)
                .strong()
                .color(Color32::WHITE),
        )
        .fill(theme::ACCENT)
        .stroke(Stroke::NONE)
        .corner_radius(10)
        .min_size(Vec2::new(0.0, 40.0)),
    )
}

fn surface_button(ui: &mut egui::Ui, label: &str, glyph: &str) -> egui::Response {
    ui.add(
        egui::Button::new(
            RichText::new(format!("{glyph}  {label}"))
                .size(13.0)
                .color(theme::TEXT),
        )
        .fill(theme::SURFACE)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(9)
        .min_size(Vec2::new(0.0, 32.0)),
    )
}

fn icon_button(
    ui: &mut egui::Ui,
    glyph: &str,
    size: f32,
    tooltip: &str,
    enabled: bool,
    tint: Option<Color32>,
) -> bool {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), sense);
    let hovered = enabled && response.hovered();
    if hovered {
        ui.painter().rect_filled(rect, 9.0, theme::SURFACE_HOVER);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let color = if enabled {
        tint.unwrap_or(theme::TEXT)
    } else {
        theme::TEXT_FAINT
    };
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        glyph,
        FontId::new(size * 0.45, FontFamily::Proportional),
        color,
    );
    let clicked = response.clicked();
    response.on_hover_text(tooltip);
    clicked && enabled
}

fn primary_button(ui: &mut egui::Ui, glyph: &str, size: f32, tooltip: &str) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let hovered = response.hovered();
    let fill = if hovered {
        theme::ACCENT_HOVER
    } else {
        theme::ACCENT
    };
    ui.painter().circle_filled(rect.center(), size * 0.5, fill);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        glyph,
        FontId::new(size * 0.46, FontFamily::Proportional),
        Color32::WHITE,
    );
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let clicked = response.clicked();
    response.on_hover_text(tooltip);
    clicked
}

fn feature_card(ui: &mut egui::Ui, glyph: &str, title: &str, body: &str) {
    egui::Frame::new()
        .fill(theme::PANEL)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(13)
        .inner_margin(egui::Margin::same(18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(104.0);
            ui.label(RichText::new(glyph).size(22.0).color(theme::ACCENT));
            ui.add_space(5.0);
            ui.label(RichText::new(title).size(14.5).strong());
            ui.add_space(3.0);
            ui.label(RichText::new(body).size(12.0).color(theme::TEXT_MUTED));
        });
}

fn status_pill(ui: &egui::Ui, stage: Rect, text: &str, color: Color32) {
    let painter = ui.painter();
    let pos = stage.left_top() + egui::vec2(14.0, 14.0);
    let galley = painter.layout_no_wrap(
        text.to_owned(),
        FontId::new(10.5, FontFamily::Proportional),
        color,
    );
    let rect = Rect::from_min_size(
        pos,
        egui::vec2(galley.size().x + 18.0, galley.size().y + 10.0),
    );
    painter.rect_filled(rect, 7.0, Color32::from_rgba_unmultiplied(7, 9, 12, 210));
    painter.galley(rect.center() - galley.size() * 0.5, galley, color);
}

fn loading_overlay(ui: &mut egui::Ui, stage: Rect, title: &str) {
    let card = Rect::from_center_size(stage.center(), egui::vec2(360.0, 108.0));
    ui.painter()
        .rect_filled(card, 14.0, Color32::from_rgba_unmultiplied(14, 17, 23, 245));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(card)
            .layout(Layout::top_down(Align::Center)),
    );
    child.add_space(18.0);
    child.add(egui::Spinner::new().size(28.0).color(theme::ACCENT));
    child.add_space(8.0);
    child.label(
        RichText::new(format!("Opening {title}…"))
            .size(12.5)
            .color(theme::TEXT_MUTED),
    );
    ui.ctx().request_repaint_after(Duration::from_millis(60));
}

fn ended_overlay(
    ui: &mut egui::Ui,
    stage: Rect,
    snapshot: &PlayerSnapshot,
    actions: &mut Vec<PlayerAction>,
) {
    let card = Rect::from_center_size(stage.center(), egui::vec2(380.0, 172.0));
    ui.painter()
        .rect_filled(card, 16.0, Color32::from_rgba_unmultiplied(14, 17, 23, 246));
    ui.painter().rect_stroke(
        card,
        16.0,
        Stroke::new(1.0, theme::BORDER),
        egui::StrokeKind::Inside,
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(card)
            .layout(Layout::top_down(Align::Center)),
    );
    child.add_space(22.0);
    child.label(
        RichText::new(icon::CHECK_CIRCLE)
            .size(28.0)
            .color(theme::SUCCESS),
    );
    child.add_space(4.0);
    child.label(RichText::new("Playback finished").size(18.0).strong());
    child.add_space(4.0);
    child.label(
        RichText::new(if snapshot.has_video() {
            "Watch it again from the beginning?"
        } else {
            "Listen again from the beginning?"
        })
        .size(12.0)
        .color(theme::TEXT_MUTED),
    );
    child.add_space(10.0);
    if accent_button(&mut child, "Replay", icon::PLAY).clicked() {
        actions.push(PlayerAction::Replay);
    }
}

fn error_overlay(
    ui: &mut egui::Ui,
    stage: Rect,
    snapshot: &PlayerSnapshot,
    actions: &mut Vec<PlayerAction>,
) {
    let card = Rect::from_center_size(stage.center(), egui::vec2(520.0, 210.0));
    ui.painter()
        .rect_filled(card, 16.0, Color32::from_rgba_unmultiplied(23, 14, 17, 246));
    ui.painter().rect_stroke(
        card,
        16.0,
        Stroke::new(1.0, Color32::from_rgb(94, 48, 57)),
        egui::StrokeKind::Inside,
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(card)
            .layout(Layout::top_down(Align::Center)),
    );
    child.add_space(22.0);
    child.label(
        RichText::new(icon::WARNING_CIRCLE)
            .size(28.0)
            .color(theme::DANGER),
    );
    child.add_space(4.0);
    child.label(RichText::new("Couldn't play this file").size(18.0).strong());
    child.add_space(5.0);
    child.add_sized(
        [460.0, 40.0],
        egui::Label::new(
            RichText::new(
                snapshot
                    .error
                    .as_deref()
                    .unwrap_or("mpv reported an unknown playback error."),
            )
            .size(12.0)
            .color(theme::TEXT_MUTED),
        )
        .wrap(),
    );
    child.add_space(12.0);
    child.horizontal(|ui| {
        if accent_button(ui, "Try again", icon::ARROW_CLOCKWISE).clicked() {
            actions.push(PlayerAction::Replay);
        }
        if surface_button(ui, "Open another file", icon::FOLDER_OPEN).clicked() {
            actions.push(PlayerAction::OpenDialog);
        }
    });
}

fn seek_bar(
    ui: &mut egui::Ui,
    width: f32,
    value: f32,
    enabled: bool,
    preview: &mut Option<f64>,
) -> Option<f32> {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(width, 24.0),
        if enabled {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        },
    );
    let fraction_at = |pos: Pos2| ((pos.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);

    let mut released = None;
    if enabled {
        if response.dragged()
            && let Some(pos) = response.interact_pointer_pos()
        {
            *preview = Some(f64::from(fraction_at(pos)));
        }
        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            *preview = None;
            released = Some(fraction_at(pos));
        }
        if response.drag_stopped() {
            released = preview.take().map(|value| value as f32);
        }
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }

    let shown = preview.unwrap_or(f64::from(value)).clamp(0.0, 1.0) as f32;
    let hover_fraction = if enabled && preview.is_none() {
        response.hover_pos().map(fraction_at)
    } else {
        None
    };

    let painter = ui.painter();
    let center_y = rect.center().y;
    let active = enabled && (response.hovered() || preview.is_some());
    let track_height = if active { 5.0 } else { 4.0 };
    let track = Rect::from_center_size(rect.center(), Vec2::new(rect.width(), track_height));
    painter.rect_filled(track, 3.0, theme::SURFACE_ACTIVE);
    if let Some(hover) = hover_fraction {
        let hover_rect = Rect::from_min_size(
            Pos2::new(rect.left(), track.top()),
            Vec2::new(rect.width() * hover, track.height()),
        );
        painter.rect_filled(hover_rect, 3.0, theme::SURFACE_HOVER);
    }
    let fill_width = rect.width() * shown;
    if fill_width > 0.5 {
        let fill = Rect::from_min_size(
            Pos2::new(rect.left(), track.top()),
            Vec2::new(fill_width, track.height()),
        );
        painter.rect_filled(
            fill,
            3.0,
            if enabled {
                theme::ACCENT
            } else {
                theme::TEXT_FAINT
            },
        );
    }
    if enabled {
        let handle_radius = if active { 6.5 } else { 4.5 };
        let handle_center = Pos2::new(rect.left() + fill_width, center_y);
        painter.circle_filled(handle_center, handle_radius, theme::ACCENT);
        painter.circle_filled(handle_center, handle_radius * 0.38, Color32::WHITE);
    }

    released
}

fn format_time(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "--:--".to_owned();
    }
    let total = seconds.floor() as u64;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let secs = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{secs:02}")
    } else {
        format!("{minutes:02}:{secs:02}")
    }
}

fn format_speed(speed: f64) -> String {
    let mut text = format!("{speed:.2}");
    while text.ends_with('0') {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    text
}

fn settings_row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.add_sized(
            [130.0, 18.0],
            egui::Label::new(RichText::new(label).size(12.0).color(theme::TEXT_FAINT)),
        );
        ui.add(
            egui::Label::new(
                RichText::new(value)
                    .monospace()
                    .size(11.5)
                    .color(theme::TEXT_MUTED),
            )
            .wrap(),
        );
    });
}

fn shortcut_row(ui: &mut egui::Ui, keys: &str, action: &str) {
    ui.label(
        RichText::new(keys)
            .monospace()
            .size(12.0)
            .color(theme::TEXT_MUTED),
    );
    ui.label(RichText::new(action).size(12.5).color(theme::TEXT));
    ui.end_row();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_short_and_long_times() {
        assert_eq!(format_time(0.0), "00:00");
        assert_eq!(format_time(65.9), "01:05");
        assert_eq!(format_time(3600.0), "1:00:00");
        assert_eq!(format_time(3661.2), "1:01:01");
        assert_eq!(format_time(-1.0), "--:--");
        assert_eq!(format_time(f64::NAN), "--:--");
    }

    #[test]
    fn trims_speed_decimals() {
        assert_eq!(format_speed(1.0), "1");
        assert_eq!(format_speed(0.25), "0.25");
        assert_eq!(format_speed(1.5), "1.5");
    }
}
