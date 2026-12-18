//! Root application state, library screens, and the player screen.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, FontFamily, FontId, Layout, Pos2, Rect, RichText, Sense, Stroke,
    Vec2, pos2, vec2,
};
use eframe::glow;
use egui_phosphor::regular as icon;

use crate::library::{
    ContinueItem, Library, MediaItem, PlaylistSummary, is_audio_path, is_finished, title_for_path,
};
use crate::player::{
    AudioMix, MAX_GAIN, PlaybackPhase, Player, PlayerSnapshot, RenderContext, RenderState,
    TrackInfo, default_mix, render,
};
use crate::theme;

const AUTO_ADVANCE_DELAY: Duration = Duration::from_millis(1600);
const PROGRESS_SAVE_INTERVAL: Duration = Duration::from_millis(2000);
const SETTINGS_SAVE_INTERVAL: Duration = Duration::from_millis(800);
const MAX_CONTINUE_ITEMS: u32 = 12;
/// How long the on-screen controls stay up after the last pointer movement.
const CONTROLS_IDLE: Duration = Duration::from_millis(2400);

const MEDIA_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "webm", "mov", "avi", "m4v", "wmv", "flv", "mpg", "mpeg", "ts", "m2ts", "mts",
    "ogv", "3gp", "vob", "divx", "rmvb", "asf", "mp3", "flac", "wav", "m4a", "aac", "ogg", "opus",
    "wma", "mka", "ac3", "dts", "alac", "aiff", "ape", "wv",
];

#[derive(Debug, Clone)]
struct QueueEntry {
    media_id: Option<i64>,
    path: PathBuf,
    title: String,
}

pub struct ElyApp {
    // Declared before `player`: the render context must be freed before mpv is destroyed.
    render: Arc<Mutex<RenderState>>,
    player: Option<Player>,
    engine_error: Option<String>,
    egui_ctx: egui::Context,

    library: Option<Library>,
    library_error: Option<String>,
    library_dirty: bool,
    playlists: Vec<PlaylistSummary>,
    continue_items: Vec<ContinueItem>,
    playlist_items: Vec<MediaItem>,
    selected_playlist: Option<i64>,
    loaded_playlist: Option<i64>,
    confirm_remove: Option<i64>,

    section: Section,
    seek_preview: Option<f64>,
    fullscreen: bool,
    last_window_title: Option<String>,
    last_dir: Option<PathBuf>,
    notice: Option<String>,

    queue: Vec<QueueEntry>,
    queue_index: Option<usize>,
    queue_source: Option<(i64, String)>,
    last_phase: PlaybackPhase,
    last_saved_position: f64,
    last_saved_at: Instant,
    pending_advance: Option<Instant>,

    saved_volume: f64,
    saved_speed: f64,
    saved_mute: bool,
    last_settings_save: Instant,

    mixer_open: bool,
    /// File whose saved/default mix was last applied to the engine.
    mix_seeded_for: Option<PathBuf>,
    /// Last selected subtitle track id, so `C` can turn captions back on.
    last_subtitle_id: Option<i64>,

    /// Left rail visibility. Collapses automatically while a video plays.
    sidebar_open: bool,
    /// Right panel showing engine info and shortcuts over the video.
    settings_open: bool,
    /// Last instant the pointer moved; drives the auto-hiding control bar.
    controls_touched_at: Instant,
    /// Bottom bar rect from the previous frame, so hovering it keeps it visible.
    controls_rect: Option<Rect>,
    /// Video stage rect from the last frame; overlays are anchored to it.
    stage_rect: Option<Rect>,
    /// File whose rail we already auto-collapsed once.
    rail_closed_for: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Home,
    Playlists,
    Settings,
}

#[derive(Debug, Clone, Copy)]
enum Action {
    TogglePause,
    Replay {
        from_start: bool,
    },
    Stop,
    Seek(f64),
    SetVolume(f64),
    SetSpeed(f64),
    ToggleMute,
    ToggleFullscreen,
    OpenFileDialog,
    AddFolderDialog,
    RetryLibrary,
    Next,
    Previous,
    PlayQueueIndex(usize),
    OpenPlaylist(i64),
    ClosePlaylist,
    RescanPlaylist(i64),
    AskRemovePlaylist(i64),
    CancelRemovePlaylist,
    RemovePlaylist(i64),
    PlayItem {
        playlist_id: i64,
        media_id: i64,
        from_start: bool,
    },
    PlayContinue {
        playlist_id: i64,
        media_id: i64,
    },
    PlayAll(i64),
    ToggleWatched {
        media_id: i64,
        watched: bool,
    },
    ToggleMixer,
    SetSubtitleTrack(Option<i64>),
    LoadSubtitleFile,
    ToggleMixTrack(i64),
    SetMixGain {
        id: i64,
        gain: f32,
    },
    MuteAllMixTracks(bool),
    ResetMixTracks,
    ToggleSidebar,
    ToggleSettings,
    RegisterDefaultPlayer,
}

impl ElyApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);
        if let Some(resolver) = cc.get_proc_address.clone() {
            render::install_proc_resolver(resolver);
        }

        let now = Instant::now();
        let mut app = Self {
            render: Arc::new(Mutex::new(RenderState::new())),
            player: None,
            engine_error: None,
            egui_ctx: cc.egui_ctx.clone(),
            library: None,
            library_error: None,
            library_dirty: true,
            playlists: Vec::new(),
            continue_items: Vec::new(),
            playlist_items: Vec::new(),
            selected_playlist: None,
            loaded_playlist: None,
            confirm_remove: None,
            section: Section::Home,
            seek_preview: None,
            fullscreen: false,
            last_window_title: None,
            last_dir: None,
            notice: None,
            queue: Vec::new(),
            queue_index: None,
            queue_source: None,
            last_phase: PlaybackPhase::Idle,
            last_saved_position: 0.0,
            last_saved_at: now,
            pending_advance: None,
            saved_volume: 100.0,
            saved_speed: 1.0,
            saved_mute: false,
            last_settings_save: now,
            mixer_open: false,
            mix_seeded_for: None,
            last_subtitle_id: None,
            sidebar_open: true,
            settings_open: false,
            controls_touched_at: now,
            controls_rect: None,
            stage_rect: None,
            rail_closed_for: None,
        };
        // The library is opened first so persisted volume/speed can be applied to mpv.
        app.initialize_library();
        app.initialize_engine(cc.gl.as_deref());
        app.sync_library();
        if let Some(path) = startup_path() {
            app.open_path(path);
            app.sync_library();
        }
        app
    }

    fn initialize_library(&mut self) {
        match Library::open_default() {
            Ok(library) => {
                self.library = Some(library);
                self.library_error = None;
            }
            Err(error) => {
                self.library = None;
                self.library_error = Some(error);
            }
        }
        self.library_dirty = true;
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
        self.last_phase = PlaybackPhase::Idle;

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
                self.apply_saved_settings();
            }
            Err(error) => {
                drop(player);
                self.engine_error = Some(error);
            }
        }
    }

    fn apply_saved_settings(&mut self) {
        let mut volume = None;
        let mut speed = None;
        let mut mute = None;
        if let Some(library) = &self.library {
            volume = library
                .get_setting("volume")
                .and_then(|value| value.parse::<f64>().ok());
            speed = library
                .get_setting("speed")
                .and_then(|value| value.parse::<f64>().ok());
            mute = library
                .get_setting("mute")
                .map(|value| value == "true" || value == "1");
        }
        if let Some(player) = self.player.as_mut() {
            if let Some(volume) = volume {
                player.set_volume(volume);
            }
            if let Some(speed) = speed {
                player.set_speed(speed);
            }
            if let Some(mute) = mute
                && player.snapshot().mute != mute
            {
                player.toggle_mute();
            }
        }
        if let Some(player) = &self.player {
            let snapshot = player.snapshot();
            self.saved_volume = snapshot.volume;
            self.saved_speed = snapshot.speed;
            self.saved_mute = snapshot.mute;
        }
    }

    fn persist_settings_if_changed(&mut self, force: bool) {
        let Some(snapshot) = self.player.as_ref().map(|player| player.snapshot().clone()) else {
            return;
        };
        let changed = (snapshot.volume - self.saved_volume).abs() > 1e-6
            || (snapshot.speed - self.saved_speed).abs() > 1e-6
            || snapshot.mute != self.saved_mute;
        if !changed || (!force && self.last_settings_save.elapsed() < SETTINGS_SAVE_INTERVAL) {
            return;
        }
        if let Some(library) = &self.library {
            let _ = library.set_setting("volume", &format!("{:.2}", snapshot.volume));
            let _ = library.set_setting("speed", &format!("{:.3}", snapshot.speed));
            let _ = library.set_setting("mute", if snapshot.mute { "true" } else { "false" });
        }
        self.saved_volume = snapshot.volume;
        self.saved_speed = snapshot.speed;
        self.saved_mute = snapshot.mute;
        self.last_settings_save = Instant::now();
    }

    /// Reloads cached playlists, Continue Watching rows and the open playlist.
    fn sync_library(&mut self) {
        let selection_changed = self.selected_playlist != self.loaded_playlist;
        if !self.library_dirty && !selection_changed {
            return;
        }
        self.library_dirty = false;

        let Some(library) = &self.library else {
            self.playlists.clear();
            self.continue_items.clear();
            self.playlist_items.clear();
            self.loaded_playlist = None;
            return;
        };

        if let Ok(playlists) = library.playlists() {
            self.playlists = playlists;
        }
        if let Ok(items) = library.continue_watching(MAX_CONTINUE_ITEMS) {
            self.continue_items = items;
        }

        match self.selected_playlist {
            Some(selected)
                if self
                    .playlists
                    .iter()
                    .any(|playlist| playlist.id == selected) =>
            {
                if let Ok(items) = library.playlist_items(selected) {
                    self.playlist_items = items;
                    self.loaded_playlist = Some(selected);
                }
            }
            Some(_) => {
                self.selected_playlist = None;
                self.playlist_items.clear();
                self.loaded_playlist = None;
            }
            None => {
                self.playlist_items.clear();
                self.loaded_playlist = None;
            }
        }
    }

    fn open_path(&mut self, path: PathBuf) {
        if path.is_dir() {
            self.add_folder(path);
        } else {
            self.play_single_file(path);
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
            self.play_single_file(path);
        }
    }

    fn choose_folder(&mut self) {
        if self.library.is_none() {
            self.notice =
                Some("The library is unavailable. Retry it from Home or Settings.".to_owned());
            return;
        }
        let mut dialog = rfd::FileDialog::new().set_title("Add folder as playlist");
        if let Some(dir) = &self.last_dir {
            dialog = dialog.set_directory(dir);
        }
        if let Some(folder) = dialog.pick_folder() {
            self.add_folder(folder);
        }
    }

    fn choose_subtitle_file(&mut self) {
        if self.player.is_none() {
            self.notice =
                Some("The playback engine is unavailable. Retry it from Settings.".to_owned());
            return;
        }
        let mut dialog = rfd::FileDialog::new()
            .set_title("Load subtitle file")
            .add_filter(
                "Subtitle files",
                &["srt", "ass", "ssa", "vtt", "sub", "idx", "sup"],
            )
            .add_filter("All files", &["*"]);
        if let Some(dir) = &self.last_dir {
            dialog = dialog.set_directory(dir);
        }
        let Some(path) = dialog.pick_file() else {
            return;
        };
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "subtitle".to_owned());
        let result = self.player.as_mut().map(|player| {
            (
                player.add_subtitle_file(&path),
                player.snapshot().selected_subtitle().map(|track| track.id),
            )
        });
        match result {
            Some((Ok(()), selected)) => {
                if let Some(id) = selected {
                    self.last_subtitle_id = Some(id);
                }
                self.notice = Some(format!("Loaded subtitles: {name}"));
            }
            Some((Err(error), _)) => {
                self.notice = Some(format!("Could not load subtitles from {name}: {error}"));
            }
            None => {}
        }
    }

    fn toggle_captions(&mut self) {
        let Some(player) = self.player.as_mut() else {
            return;
        };
        let snapshot = player.snapshot().clone();
        if let Some(current) = snapshot.selected_subtitle() {
            let id = current.id;
            self.last_subtitle_id = Some(id);
            if let Err(error) = player.set_subtitle_track(None) {
                self.notice = Some(format!("Could not turn captions off: {error}"));
            }
            return;
        }
        let subs = snapshot.subtitle_tracks();
        if subs.is_empty() {
            self.notice = Some(
                "No subtitle tracks in this file. Use the CC menu to load a subtitle file."
                    .to_owned(),
            );
            return;
        }
        let target = self
            .last_subtitle_id
            .filter(|id| subs.iter().any(|track| track.id == *id))
            .or_else(|| subs.first().map(|track| track.id));
        if let Some(id) = target {
            match player.set_subtitle_track(Some(id)) {
                Ok(()) => self.last_subtitle_id = Some(id),
                Err(error) => self.notice = Some(format!("Could not turn captions on: {error}")),
            }
        }
    }

    fn add_folder(&mut self, folder: PathBuf) {
        if let Some(parent) = folder.parent() {
            self.last_dir = Some(parent.to_path_buf());
        }
        let Some(library) = &self.library else {
            self.notice =
                Some("The library is unavailable. Retry it from Home or Settings.".to_owned());
            return;
        };
        let folder_name = folder
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| folder.display().to_string());
        match library.add_folder(&folder) {
            Ok(summary) => {
                self.selected_playlist = Some(summary.playlist_id);
                self.loaded_playlist = None;
                self.confirm_remove = None;
                self.section = Section::Playlists;
                self.notice = if summary.total == 0 {
                    Some(format!(
                        "No supported video or audio files were found in {folder_name}."
                    ))
                } else {
                    None
                };
                self.library_dirty = true;
                self.sync_library();
            }
            Err(error) => {
                self.notice = Some(format!("Could not add folder: {error}"));
            }
        }
    }

    fn playlist_name(&self, playlist_id: i64) -> String {
        self.playlists
            .iter()
            .find(|playlist| playlist.id == playlist_id)
            .map(|playlist| playlist.name.clone())
            .unwrap_or_else(|| "playlist".to_owned())
    }

    fn rescan_playlist(&mut self, playlist_id: i64) {
        let Some(library) = &self.library else {
            return;
        };
        match library.rescan_playlist(playlist_id) {
            Ok(summary) => {
                self.library_dirty = true;
                self.sync_library();
                let name = self.playlist_name(playlist_id);
                self.notice = Some(format!(
                    "Rescanned {name}: {} items ({} new, {} removed).",
                    summary.total, summary.added, summary.removed
                ));
            }
            Err(error) => self.notice = Some(error),
        }
    }

    fn remove_playlist(&mut self, playlist_id: i64) {
        let Some(library) = &self.library else {
            return;
        };
        match library.remove_playlist(playlist_id) {
            Ok(()) => {
                if self.selected_playlist == Some(playlist_id) {
                    self.selected_playlist = None;
                }
                self.confirm_remove = None;
                self.library_dirty = true;
                self.sync_library();
            }
            Err(error) => self.notice = Some(error),
        }
    }

    fn toggle_watched(&mut self, media_id: i64, watched: bool) {
        let Some(library) = &self.library else {
            return;
        };
        match library.set_watched(media_id, watched) {
            Ok(()) => {
                self.library_dirty = true;
                self.sync_library();
            }
            Err(error) => self.notice = Some(error),
        }
    }

    // ----- Multitrack audio mixing -----------------------------------------

    /// Applies `change` to the current mix and pushes it to the engine.
    fn update_mix(&mut self, change: impl FnOnce(&mut AudioMix)) {
        let Some(player) = self.player.as_mut() else {
            return;
        };
        let mut mix = player.audio_mix().clone();
        change(&mut mix);
        let applied = player.set_audio_mix(mix);
        let path = player.snapshot().current_file.clone();
        if let Some(path) = path {
            self.store_mix(&path, &applied);
        }
    }

    /// Chooses the mix for a newly loaded file: the stored one if the user set
    /// it before, otherwise the default (mix OBS-style tracks, first language
    /// track for multi-language files).
    fn seed_audio_mix(&mut self, force_default: bool) {
        let Some(snapshot) = self.player.as_ref().map(|player| player.snapshot().clone()) else {
            return;
        };
        let Some(path) = snapshot.current_file.clone() else {
            return;
        };
        let has_audio = snapshot.tracks.iter().any(|track| track.kind == "audio");
        if !has_audio {
            self.mix_seeded_for = Some(path);
            return;
        }

        let stored = if force_default {
            None
        } else {
            self.current_media_id()
                .and_then(|id| {
                    self.library
                        .as_ref()
                        .and_then(|library| library.audio_mix(id).ok().flatten())
                })
                .and_then(|spec| AudioMix::parse(&spec))
        };

        let mix = stored.unwrap_or_else(|| default_mix(&snapshot.tracks));
        let Some(applied) = self.player.as_mut().map(|player| player.set_audio_mix(mix)) else {
            return;
        };
        self.mix_seeded_for = Some(path.clone());
        self.store_mix(&path, &applied);
    }

    /// Writes the mix for `path` to the library, keyed like playback progress.
    fn store_mix(&self, path: &std::path::Path, mix: &AudioMix) {
        let Some(library) = &self.library else {
            return;
        };
        // Resolve the row by path so single-file opens persist their mix too.
        let Ok(state) = library.upsert_media(path) else {
            return;
        };
        let spec = if mix.tracks.is_empty() {
            None
        } else {
            Some(mix.serialize())
        };
        let _ = library.set_audio_mix(state.id, spec.as_deref());
    }

    fn open_playlist(&mut self, playlist_id: i64) {
        self.selected_playlist = Some(playlist_id);
        self.confirm_remove = None;
        self.section = Section::Playlists;
        self.sync_library();
    }

    // ----- Playback queue --------------------------------------------------

    fn current_media_id(&self) -> Option<i64> {
        self.queue_index
            .and_then(|index| self.queue.get(index))
            .and_then(|entry| entry.media_id)
    }

    fn next_queue_index(&self) -> Option<usize> {
        let index = self.queue_index?;
        (index + 1 < self.queue.len()).then_some(index + 1)
    }

    fn previous_queue_index(&self) -> Option<usize> {
        self.queue_index?.checked_sub(1)
    }

    fn play_single_file(&mut self, path: PathBuf) {
        let mut media_id = None;
        if let Some(library) = &self.library {
            match library.upsert_media(&path) {
                Ok(state) => media_id = Some(state.id),
                Err(error) => {
                    self.notice = Some(format!("Could not save file to the library: {error}"));
                }
            }
        }
        let title = title_for_path(&path);
        self.queue = vec![QueueEntry {
            media_id,
            path,
            title,
        }];
        self.queue_source = None;
        self.play_queue_index(0, false);
    }

    fn build_playlist_queue(&mut self, playlist_id: i64) -> Option<Vec<MediaItem>> {
        let Some(library) = &self.library else {
            self.notice = Some("The library is unavailable.".to_owned());
            return None;
        };
        let items = match library.playlist_items(playlist_id) {
            Ok(items) => items,
            Err(error) => {
                self.notice = Some(error);
                return None;
            }
        };
        let name = library
            .playlist(playlist_id)
            .ok()
            .flatten()
            .map(|playlist| playlist.name);
        self.queue = items
            .iter()
            .map(|item| QueueEntry {
                media_id: Some(item.id),
                path: item.path.clone(),
                title: item.title.clone(),
            })
            .collect();
        self.queue_source = name.map(|name| (playlist_id, name));
        Some(items)
    }

    fn play_from_playlist(&mut self, playlist_id: i64, media_id: i64, from_start: bool) {
        let Some(items) = self.build_playlist_queue(playlist_id) else {
            return;
        };
        let Some(index) = items.iter().position(|item| item.id == media_id) else {
            self.notice = Some("That item is no longer in this playlist.".to_owned());
            self.library_dirty = true;
            self.sync_library();
            return;
        };
        self.play_queue_index(index, from_start);
    }

    fn play_continue(&mut self, playlist_id: i64, media_id: i64) {
        let exists = self
            .library
            .as_ref()
            .and_then(|library| library.playlist(playlist_id).ok().flatten())
            .is_some();
        if !exists {
            self.notice = Some("That folder playlist is no longer available.".to_owned());
            self.library_dirty = true;
            self.sync_library();
            return;
        }
        self.play_from_playlist(playlist_id, media_id, false);
    }

    fn play_all(&mut self, playlist_id: i64) {
        let Some(items) = self.build_playlist_queue(playlist_id) else {
            return;
        };
        if items.is_empty() {
            self.notice = Some("This playlist has no playable items yet.".to_owned());
            return;
        }
        let index = items.iter().position(|item| !item.watched).unwrap_or(0);
        self.play_queue_index(index, false);
    }

    fn play_queue_index(&mut self, index: usize, from_start: bool) {
        if index >= self.queue.len() {
            return;
        }
        self.persist_current(true);
        self.pending_advance = None;
        self.seek_preview = None;

        let entry = self.queue[index].clone();
        let mut start = None;
        if !from_start
            && let (Some(library), Some(media_id)) = (&self.library, entry.media_id)
            && let Ok(Some(state)) = library.playback_state(media_id)
        {
            start = library.resume_position(&state);
        }

        let Some(player) = self.player.as_mut() else {
            self.notice =
                Some("The playback engine is unavailable. Retry it from Settings.".to_owned());
            return;
        };
        if let Err(error) = player.open_at(&entry.path, start) {
            self.notice = Some(format!("Could not open {}: {error}", entry.title));
            self.queue_index = Some(index);
            self.section = Section::Home;
            return;
        }

        self.queue_index = Some(index);
        self.last_subtitle_id = None;
        self.last_phase = PlaybackPhase::Loading;
        self.last_saved_position = start.unwrap_or(0.0);
        self.last_saved_at = Instant::now();
        if let Some(parent) = entry.path.parent() {
            self.last_dir = Some(parent.to_path_buf());
        }
        if let (Some(library), Some(media_id)) = (&self.library, entry.media_id) {
            let _ = library.begin_playback(media_id, start.unwrap_or(0.0));
            self.library_dirty = true;
        }
        self.section = Section::Home;
        self.notice = None;
    }

    fn toggle_play_pause(&mut self) {
        let Some(phase) = self.player.as_ref().map(|player| player.snapshot().phase()) else {
            return;
        };
        match phase {
            PlaybackPhase::Ended => self.replay_current(true),
            PlaybackPhase::Error => self.replay_current(false),
            _ => {
                if let Some(player) = self.player.as_mut() {
                    player.toggle_pause();
                }
            }
        }
    }

    fn replay_current(&mut self, from_start: bool) {
        self.pending_advance = None;
        if let Some(index) = self.queue_index {
            self.play_queue_index(index, from_start);
        }
    }

    fn go_next(&mut self) {
        if let Some(index) = self.next_queue_index() {
            self.play_queue_index(index, false);
        }
    }

    fn go_previous(&mut self) {
        let position = self
            .player
            .as_ref()
            .and_then(|player| player.snapshot().time_pos)
            .unwrap_or(0.0);
        if position > 3.0 || self.previous_queue_index().is_none() {
            if let Some(player) = self.player.as_mut() {
                player.seek_absolute(0.0);
            }
        } else if let Some(index) = self.previous_queue_index() {
            self.play_queue_index(index, false);
        }
    }

    fn stop_playback(&mut self) {
        self.persist_current(true);
        if let Some(player) = self.player.as_mut() {
            player.stop();
        }
        self.queue.clear();
        self.queue_index = None;
        self.queue_source = None;
        self.pending_advance = None;
        self.seek_preview = None;
        self.last_subtitle_id = None;
        self.last_phase = PlaybackPhase::Idle;
        self.library_dirty = true;
        self.sync_library();
    }

    /// Writes the current position (or finished state) to the library.
    fn persist_current(&mut self, force: bool) {
        let Some(index) = self.queue_index else {
            return;
        };
        let Some(media_id) = self.queue.get(index).and_then(|entry| entry.media_id) else {
            return;
        };
        let Some(snapshot) = self.player.as_ref().map(|player| player.snapshot().clone()) else {
            return;
        };
        if snapshot.current_file.is_none()
            || snapshot.error.is_some()
            || snapshot.phase() == PlaybackPhase::Idle
        {
            return;
        }

        let position = snapshot.time_pos.unwrap_or(0.0).max(0.0);
        let duration = snapshot.duration;
        let ended = snapshot.ended || snapshot.phase() == PlaybackPhase::Ended;
        let finished = ended || duration.is_some_and(|value| is_finished(position, value));
        let delta = (position - self.last_saved_position).abs();
        if !force && !finished && delta < 0.9 {
            return;
        }

        let Some(library) = &self.library else {
            return;
        };
        let result = if finished {
            library.mark_finished(media_id, duration)
        } else {
            library.save_position(media_id, position, duration)
        };
        match result {
            Ok(()) => {
                self.last_saved_position = position;
                self.last_saved_at = Instant::now();
                self.library_dirty = true;
            }
            Err(error) => {
                self.notice = Some(format!("Could not save playback progress: {error}"));
            }
        }
    }

    /// Records pointer movement so the control bar stays up for a moment.
    fn track_controls_visibility(&mut self, ctx: &egui::Context) {
        let pointer_moved = ctx.input(|input| input.pointer.is_moving());
        if pointer_moved || ctx.input(|input| input.pointer.any_pressed()) {
            self.controls_touched_at = Instant::now();
        }
        if self.controls_touched_at.elapsed() < CONTROLS_IDLE + Duration::from_millis(250)
            && self
                .player
                .as_ref()
                .is_some_and(|player| player.snapshot().current_file.is_some())
        {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
    }

    /// Collapses the navigation rail the first time a file loads, so opening a
    /// video from the shell lands directly on the picture.
    fn auto_collapse_rail(&mut self, snapshot: &PlayerSnapshot) {
        let Some(path) = snapshot.current_file.clone() else {
            return;
        };
        if self.rail_closed_for.as_ref() == Some(&path) {
            return;
        }
        self.rail_closed_for = Some(path);
        if !self.fullscreen {
            self.sidebar_open = false;
        }
        self.section = Section::Home;
    }

    /// Keeps the floating panels honest: the mixer needs audio tracks, and the
    /// settings panel closes itself in fullscreen.
    fn sync_panels(&mut self, ctx: &egui::Context) {
        let _ = ctx;
        if self.fullscreen {
            self.settings_open = false;
        }
    }

    fn track_playback(&mut self, ctx: &egui::Context) {
        let Some(snapshot) = self.player.as_ref().map(|player| player.snapshot().clone()) else {
            return;
        };
        let phase = snapshot.phase();
        let previous = self.last_phase;

        // Pick the mix for a newly loaded file once its tracks are known.
        if matches!(phase, PlaybackPhase::Playing | PlaybackPhase::Paused)
            && self.mix_seeded_for.as_deref() != snapshot.current_file.as_deref()
        {
            self.seed_audio_mix(false);
        }

        if phase != previous {
            match (previous, phase) {
                (PlaybackPhase::Loading, PlaybackPhase::Playing | PlaybackPhase::Paused) => {
                    // Duration is known now; store it together with the starting position.
                    self.persist_current(true);
                }
                (PlaybackPhase::Playing, PlaybackPhase::Paused) => {
                    self.persist_current(true);
                }
                (_, PlaybackPhase::Ended) => {
                    self.persist_current(true);
                    if self.next_queue_index().is_some() {
                        self.pending_advance = Some(Instant::now() + AUTO_ADVANCE_DELAY);
                    }
                }
                (
                    PlaybackPhase::Ended,
                    PlaybackPhase::Loading | PlaybackPhase::Playing | PlaybackPhase::Paused,
                ) => {
                    // Seeking back from the finished state counts as rewatching.
                    if let (Some(library), Some(media_id)) =
                        (&self.library, self.current_media_id())
                    {
                        let _ = library
                            .begin_playback(media_id, snapshot.time_pos.unwrap_or(0.0).max(0.0));
                        self.library_dirty = true;
                    }
                }
                _ => {}
            }
            self.last_phase = phase;
        }

        if matches!(
            phase,
            PlaybackPhase::Playing | PlaybackPhase::Paused | PlaybackPhase::Loading
        ) && self.last_saved_at.elapsed() >= PROGRESS_SAVE_INTERVAL
        {
            self.persist_current(false);
        }

        if let Some(deadline) = self.pending_advance {
            if Instant::now() >= deadline {
                self.pending_advance = None;
                if let Some(next) = self.next_queue_index() {
                    self.play_queue_index(next, false);
                }
            } else {
                ctx.request_repaint_after(
                    deadline
                        .saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(100)),
                );
            }
        }
    }

    // ----- Actions ---------------------------------------------------------

    fn apply_action(&mut self, action: Action, ctx: &egui::Context) {
        match action {
            Action::TogglePause => self.toggle_play_pause(),
            Action::Replay { from_start } => self.replay_current(from_start),
            Action::Stop => self.stop_playback(),
            Action::Seek(seconds) => {
                self.seek_preview = None;
                if let Some(player) = self.player.as_mut() {
                    player.seek_absolute(seconds);
                }
            }
            Action::SetVolume(volume) => {
                if let Some(player) = self.player.as_mut() {
                    player.set_volume(volume);
                }
            }
            Action::SetSpeed(speed) => {
                if let Some(player) = self.player.as_mut() {
                    player.set_speed(speed);
                }
            }
            Action::ToggleMute => {
                if let Some(player) = self.player.as_mut() {
                    player.toggle_mute();
                }
            }
            Action::ToggleFullscreen => self.toggle_fullscreen(ctx),
            Action::OpenFileDialog => self.choose_file(),
            Action::AddFolderDialog => self.choose_folder(),
            Action::RetryLibrary => {
                self.initialize_library();
                self.apply_saved_settings();
                self.sync_library();
            }
            Action::Next => self.go_next(),
            Action::Previous => self.go_previous(),
            Action::PlayQueueIndex(index) => self.play_queue_index(index, false),
            Action::OpenPlaylist(playlist_id) => self.open_playlist(playlist_id),
            Action::ClosePlaylist => {
                self.selected_playlist = None;
                self.confirm_remove = None;
                self.sync_library();
            }
            Action::RescanPlaylist(playlist_id) => self.rescan_playlist(playlist_id),
            Action::AskRemovePlaylist(playlist_id) => self.confirm_remove = Some(playlist_id),
            Action::CancelRemovePlaylist => self.confirm_remove = None,
            Action::RemovePlaylist(playlist_id) => self.remove_playlist(playlist_id),
            Action::PlayItem {
                playlist_id,
                media_id,
                from_start,
            } => self.play_from_playlist(playlist_id, media_id, from_start),
            Action::PlayContinue {
                playlist_id,
                media_id,
            } => self.play_continue(playlist_id, media_id),
            Action::PlayAll(playlist_id) => self.play_all(playlist_id),
            Action::ToggleWatched { media_id, watched } => self.toggle_watched(media_id, watched),
            Action::ToggleMixer => self.mixer_open = !self.mixer_open,
            Action::SetSubtitleTrack(id) => {
                let Some(player) = self.player.as_mut() else {
                    return;
                };
                match player.set_subtitle_track(id) {
                    Ok(()) => {
                        if let Some(id) = id {
                            self.last_subtitle_id = Some(id);
                        }
                    }
                    Err(error) => {
                        self.notice = Some(format!("Could not change subtitles: {error}"));
                    }
                }
            }
            Action::LoadSubtitleFile => self.choose_subtitle_file(),
            Action::ToggleMixTrack(id) => self.update_mix(|mix| mix.toggle(id)),
            Action::SetMixGain { id, gain } => self.update_mix(|mix| mix.set_gain(id, gain)),
            Action::MuteAllMixTracks(muted) => {
                self.update_mix(|mix| mix.set_all_enabled(!muted));
            }
            Action::ResetMixTracks => {
                self.mix_seeded_for = None;
                self.seed_audio_mix(true);
            }
            Action::ToggleSidebar => self.sidebar_open = !self.sidebar_open,
            Action::ToggleSettings => self.settings_open = !self.settings_open,
            Action::RegisterDefaultPlayer => {
                let current_file = self
                    .player
                    .as_ref()
                    .and_then(|p| p.snapshot().current_file.clone());
                match crate::platform::register_file_associations(current_file.as_deref()) {
                    Ok(()) => {
                        self.notice = Some(
                            "Registered file types and opened Windows 'Open With' dialog."
                                .to_owned(),
                        );
                    }
                    Err(e) => {
                        self.notice = Some(format!("Could not set default player: {e}"));
                    }
                }
            }
        }
    }

    fn run_actions(&mut self, actions: Vec<Action>, ctx: &egui::Context) {
        if actions.is_empty() {
            return;
        }
        for action in actions {
            self.apply_action(action, ctx);
        }
        self.sync_library();
        ctx.request_repaint();
    }

    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        self.set_fullscreen(ctx, !self.fullscreen);
    }

    fn set_fullscreen(&mut self, ctx: &egui::Context, fullscreen: bool) {
        if self.fullscreen != fullscreen {
            self.fullscreen = fullscreen;
            if fullscreen {
                self.section = Section::Home;
            }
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
                        "Opened the first of {count} dropped items. Drop one folder at a time to build its playlist."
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

        if ctx.egui_wants_keyboard_input() {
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

        for &(key, modifiers, repeat) in &keys {
            if modifiers.ctrl || modifiers.command || modifiers.alt {
                continue;
            }
            match key {
                egui::Key::Escape => {
                    if self.fullscreen {
                        self.set_fullscreen(ctx, false);
                    }
                }
                egui::Key::F11 | egui::Key::F if !repeat => {
                    self.toggle_fullscreen(ctx);
                }
                _ => {}
            }
        }

        if self.player.is_none() {
            return;
        }

        for &(key, modifiers, repeat) in &keys {
            if modifiers.ctrl || modifiers.command || modifiers.alt {
                continue;
            }
            match key {
                egui::Key::Space | egui::Key::K => {
                    if !repeat {
                        self.toggle_play_pause();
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
                egui::Key::C => {
                    if !repeat {
                        self.toggle_captions();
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
                egui::Key::P => {
                    if !repeat {
                        self.go_previous();
                    }
                }
                egui::Key::N => {
                    if !repeat {
                        self.go_next();
                    }
                }
                egui::Key::A => {
                    if !repeat {
                        let has_audio = self.player.as_ref().is_some_and(|player| {
                            player
                                .snapshot()
                                .tracks
                                .iter()
                                .any(|track| track.kind == "audio")
                        });
                        if has_audio {
                            self.mixer_open = !self.mixer_open;
                        }
                    }
                }
                egui::Key::S => {
                    if !repeat && !self.fullscreen {
                        self.settings_open = !self.settings_open;
                    }
                }
                egui::Key::Tab => {
                    if !repeat && !self.fullscreen {
                        self.sidebar_open = !self.sidebar_open;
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
            rect.center() - vec2(0.0, 18.0),
            Align2::CENTER_CENTER,
            icon::FILM_STRIP,
            FontId::new(54.0, FontFamily::Proportional),
            theme::ACCENT,
        );
        painter.text(
            rect.center() + vec2(0.0, 40.0),
            Align2::CENTER_CENTER,
            "Drop to play",
            FontId::new(26.0, FontFamily::Proportional),
            theme::TEXT,
        );
        painter.text(
            rect.center() + vec2(0.0, 74.0),
            Align2::CENTER_CENTER,
            "A media file plays now · a folder becomes a playlist",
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
        self.track_playback(&ctx);
        self.persist_settings_if_changed(false);
        self.handle_input(&ctx);
        self.sync_window_title(&ctx);
        self.sync_library();
        self.track_controls_visibility(&ctx);

        let snapshot = self
            .player
            .as_ref()
            .map(|player| player.snapshot().clone())
            .unwrap_or_default();
        // Home is the video stage while a file is loaded; Playlists and
        // Settings are library screens, reachable from the rail.
        let playing = snapshot.current_file.is_some() && self.section == Section::Home;

        self.auto_collapse_rail(&snapshot);
        self.sync_panels(&ctx);

        if self.player.is_none() && self.section == Section::Home {
            let error = self
                .engine_error
                .clone()
                .unwrap_or_else(|| "The playback engine could not be started.".to_owned());
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(theme::BG)
                        .inner_margin(egui::Margin::same(36)),
                )
                .show(ui, |ui| self.engine_error_view(ui, &error, gl.as_deref()));
            self.show_drop_overlay(&ctx);
            return;
        }

        // Detect maximized state (distinct from fullscreen) so video fills the window.
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));

        // With a file loaded and the rail hidden, the video owns the whole
        // window: no margins, controls float over the picture.
        let theatre = playing && !self.sidebar_open && !self.fullscreen;
        let stage = playing && (theatre || self.fullscreen);
        let rail_visible = !self.fullscreen && !stage && self.sidebar_open;

        if rail_visible {
            egui::Panel::left("sidebar")
                .exact_size(218.0)
                .frame(
                    egui::Frame::new()
                        .fill(theme::PANEL)
                        .inner_margin(egui::Margin::symmetric(14, 18)),
                )
                .show(ui, |ui| self.sidebar(ui));
        }

        let margin = if self.fullscreen || maximized {
            0
        } else if stage {
            10
        } else if playing {
            // Inset the player when the rail or the library screens are visible.
            22
        } else {
            36
        };
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(if self.fullscreen {
                        Color32::from_rgb(3, 4, 7)
                    } else {
                        theme::BG
                    })
                    .inner_margin(egui::Margin::same(margin)),
            )
            .show(ui, |ui| {
                if playing {
                    self.player_view(ui, &snapshot);
                } else {
                    match self.section {
                        Section::Home => self.idle_home(ui),
                        Section::Playlists => self.playlists(ui),
                        Section::Settings => self.settings(ui, gl.as_deref()),
                    }
                }
            });

        if playing {
            self.paint_player_overlays(&ctx, &snapshot);
        }

        self.show_drop_overlay(&ctx);
    }

    fn on_exit(&mut self, gl: Option<&glow::Context>) {
        self.persist_current(true);
        self.persist_settings_if_changed(true);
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
                c + vec2(-4.5, -7.5),
                c + vec2(7.5, 0.0),
                c + vec2(-4.5, 7.5),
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

        ui.add_space(26.0);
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

        if !self.playlists.is_empty() {
            ui.add_space(16.0);
            ui.label(RichText::new("FOLDERS").size(9.5).color(theme::TEXT_FAINT));
            ui.add_space(2.0);
            let playlists: Vec<(i64, String)> = self
                .playlists
                .iter()
                .take(6)
                .map(|playlist| (playlist.id, playlist.name.clone()))
                .collect();
            let mut open = None;
            for (id, name) in playlists {
                let selected =
                    self.section == Section::Playlists && self.selected_playlist == Some(id);
                let text = format!("{}  {}", icon::FOLDER, truncate_chars(&name, 19));
                let response = ui.add(
                    egui::Button::new(RichText::new(text).size(12.5).color(if selected {
                        theme::TEXT
                    } else {
                        theme::TEXT_MUTED
                    }))
                    .fill(if selected {
                        theme::ACCENT_SOFT
                    } else {
                        Color32::TRANSPARENT
                    })
                    .stroke(Stroke::NONE)
                    .corner_radius(8)
                    .min_size(Vec2::new(ui.available_width(), 28.0)),
                );
                if response.clicked() {
                    open = Some(id);
                }
            }
            if let Some(id) = open {
                self.open_playlist(id);
            }
        }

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

    fn idle_home(&mut self, ui: &mut egui::Ui) {
        let mut actions: Vec<Action> = Vec::new();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(RichText::new("Home").size(30.0).strong());
                ui.add_space(4.0);
                ui.label(
                    RichText::new("A lightweight native player powered by mpv.")
                        .size(15.0)
                        .color(theme::TEXT_MUTED),
                );
                ui.add_space(18.0);
                self.notice_banner(ui);

                if let Some(error) = self.library_error.clone() {
                    library_error_card(ui, &error, &mut actions);
                    ui.add_space(16.0);
                }

                egui::Frame::new()
                    .fill(theme::SURFACE)
                    .stroke(Stroke::new(1.0, theme::BORDER))
                    .corner_radius(16)
                    .inner_margin(egui::Margin::symmetric(32, 26))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.vertical_centered(|ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(64.0), Sense::hover());
                            ui.painter().circle_filled(rect.center(), 32.0, theme::ACCENT_SOFT);
                            ui.painter().text(
                                rect.center(),
                                Align2::CENTER_CENTER,
                                icon::FILM_STRIP,
                                FontId::new(31.0, FontFamily::Proportional),
                                theme::ACCENT,
                            );
                            ui.add_space(10.0);
                            ui.label(RichText::new("Your screen is hungry").size(25.0).strong());
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(
                                    "Open a file, or add a folder to turn it into a playlist with resume and watched tracking.",
                                )
                                .size(14.0)
                                .color(theme::TEXT_MUTED),
                            );
                            ui.add_space(16.0);
                            ui.horizontal(|ui| {
                                let total = 302.0;
                                ui.add_space(((ui.available_width() - total) * 0.5).max(0.0));
                                if primary_action_button(ui, "Open file", icon::FOLDER_OPEN)
                                    .clicked()
                                {
                                    actions.push(Action::OpenFileDialog);
                                }
                                if secondary_action_button(ui, "Add folder", icon::FOLDER_PLUS)
                                    .clicked()
                                {
                                    actions.push(Action::AddFolderDialog);
                                }
                            });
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

                if !self.continue_items.is_empty() {
                    ui.add_space(22.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Continue watching").size(19.0).strong());
                        ui.label(
                            RichText::new("Pick up where you left off")
                                .size(12.5)
                                .color(theme::TEXT_MUTED),
                        );
                    });
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        for item in &self.continue_items {
                            if continue_card(ui, item).clicked() {
                                actions.push(Action::PlayContinue {
                                    playlist_id: item.playlist_id,
                                    media_id: item.media_id,
                                });
                            }
                        }
                    });
                }

                if !self.playlists.is_empty() {
                    ui.add_space(20.0);
                    ui.label(RichText::new("Folders").size(15.0).strong());
                    ui.add_space(2.0);
                    ui.horizontal_wrapped(|ui| {
                        for playlist in &self.playlists {
                            let label = format!(
                                "{}  {}  ·  {}",
                                icon::FOLDER,
                                playlist.name,
                                playlist.item_count
                            );
                            let response = ui.add(
                                egui::Button::new(
                                    RichText::new(label)
                                        .size(12.5)
                                        .color(theme::TEXT_MUTED),
                                )
                                .fill(theme::PANEL)
                                .stroke(Stroke::new(1.0, theme::BORDER))
                                .corner_radius(18)
                                .min_size(Vec2::new(0.0, 32.0)),
                            );
                            if response.clicked() {
                                actions.push(Action::OpenPlaylist(playlist.id));
                            }
                        }
                    });
                }
            });
        self.run_actions(actions, ui.ctx());
    }

    /// The video stage. It fills the window; title bar, controls, mixer and
    /// settings are drawn on top by `paint_player_overlays`, mpv style.
    fn player_view(&mut self, ui: &mut egui::Ui, snapshot: &PlayerSnapshot) {
        let mut actions: Vec<Action> = Vec::new();
        let title = self.media_title(snapshot);
        let next_index = self.next_queue_index();

        let stage_rect = ui.max_rect();
        self.stage_rect = Some(stage_rect);
        let stage_response = ui.interact(stage_rect, ui.scope_id().with("stage"), Sense::click());

        if stage_response.double_clicked() {
            actions.push(Action::ToggleFullscreen);
        } else if stage_response.clicked()
            && matches!(
                snapshot.phase(),
                PlaybackPhase::Playing | PlaybackPhase::Paused | PlaybackPhase::Loading
            )
        {
            actions.push(Action::TogglePause);
        }

        ui.painter()
            .rect_filled(stage_rect, 0.0, Color32::from_rgb(3, 4, 7));

        if snapshot.has_video() {
            render::add_video_callback(ui, stage_rect, self.render.clone());
        } else {
            self.audio_stage(ui, stage_rect, snapshot);
        }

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
                let next = next_index
                    .and_then(|index| self.queue.get(index))
                    .map(|entry| entry.title.as_str());
                ended_overlay(ui, stage_rect, snapshot, next, next_index, &mut actions);
            }
            PlaybackPhase::Error => {
                error_overlay(ui, stage_rect, snapshot, &mut actions);
            }
            _ => {}
        }

        self.run_actions(actions, ui.ctx());
    }

    /// Title and queue description for the current file.
    fn media_title(&self, snapshot: &PlayerSnapshot) -> String {
        snapshot
            .media_title
            .clone()
            .or_else(|| {
                snapshot
                    .current_file
                    .as_ref()
                    .and_then(|path| path.file_name())
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "Now playing".to_owned())
    }

    fn queue_info(&self) -> String {
        match (&self.queue_source, self.queue_index) {
            (Some((_, name)), Some(index)) if !self.queue.is_empty() => {
                format!("{name}  ·  {} of {}", index + 1, self.queue.len())
            }
            _ => "Single file".to_owned(),
        }
    }

    /// True when the on-screen controls should be visible: while the pointer
    /// moves or presses, while paused/buffering/finished, while a panel or menu
    /// is open, while hovering the transport bar, and for a few seconds after
    /// the last pointer activity. A resting pointer over the picture lets the
    /// controls hide while the video keeps playing.
    fn controls_visible(&self, snapshot: &PlayerSnapshot, ctx: &egui::Context) -> bool {
        if ctx.input(|i| i.pointer.is_moving() || i.pointer.any_down()) {
            return true;
        }
        if self.settings_open || self.mixer_open || snapshot.paused_for_cache {
            return true;
        }
        if ctx.any_popup_open() {
            return true;
        }
        if !matches!(
            snapshot.phase(),
            PlaybackPhase::Playing | PlaybackPhase::Loading
        ) {
            return true;
        }
        if let Some(rect) = self.controls_rect
            && ctx
                .input(|i| i.pointer.hover_pos())
                .is_some_and(|pos| rect.contains(pos))
        {
            return true;
        }
        self.controls_touched_at.elapsed() < CONTROLS_IDLE
    }

    /// Draws everything that floats over the video: top bar, transport, mixer,
    /// settings panel and the collapsed-rail toggle.
    fn paint_player_overlays(&mut self, ctx: &egui::Context, snapshot: &PlayerSnapshot) {
        let mut actions: Vec<Action> = Vec::new();
        let visible = self.controls_visible(snapshot, ctx);
        let bounds = self.stage_rect.unwrap_or_else(|| ctx.content_rect());
        let pad = if self.fullscreen { 14.0 } else { 18.0 };

        // Hide the cursor when controls are hidden and video is playing.
        if !visible
            && matches!(
                snapshot.phase(),
                PlaybackPhase::Playing | PlaybackPhase::Loading
            )
        {
            ctx.set_cursor_icon(egui::CursorIcon::Default);
        }

        // A left-edge handle reopens the rail; otherwise nothing identifies the
        // app while a video plays.
        if !self.fullscreen && !self.sidebar_open && !visible {
            let handle = Rect::from_min_size(bounds.left_top() + vec2(pad, pad), vec2(34.0, 34.0));
            let response = egui::Area::new(egui::Id::unique("ely-rail-handle"))
                .order(egui::Order::Foreground)
                .fixed_pos(handle.min)
                .show(ctx, |ui| {
                    ui.set_min_size(handle.size());
                    let response = ui.allocate_rect(handle, Sense::click());
                    let hovered = response.hovered();
                    let fill = if hovered {
                        theme::SURFACE_ACTIVE
                    } else {
                        Color32::from_rgba_unmultiplied(10, 12, 18, 200)
                    };
                    ui.painter().rect_filled(handle, 10.0, fill);
                    ui.painter().text(
                        handle.center(),
                        Align2::CENTER_CENTER,
                        icon::SIDEBAR_SIMPLE,
                        FontId::new(17.0, FontFamily::Proportional),
                        theme::TEXT_MUTED,
                    );
                    response
                })
                .inner;
            if response.clicked() {
                actions.push(Action::ToggleSidebar);
            }
        }

        let top_alpha = if visible { 255 } else { 0 };
        let top_rect = Rect::from_min_size(bounds.min + vec2(0.0, 0.0), vec2(bounds.width(), 92.0));
        if top_alpha > 0 || self.notice.is_some() {
            ui_at(ctx, "player-top", top_rect, |ui| {
                let painter = ui.painter();
                let fade = Color32::from_rgba_unmultiplied(6, 7, 10, top_alpha);
                painter.rect_filled(top_rect, 0.0, fade);
                // Second, softer band so the title does not sit on a hard edge.
                painter.rect_filled(
                    Rect::from_min_size(
                        top_rect.left_top() + vec2(0.0, 62.0),
                        vec2(top_rect.width(), 30.0),
                    ),
                    0.0,
                    Color32::from_rgba_unmultiplied(6, 7, 10, top_alpha / 3),
                );
            });
            if visible {
                let settings_room = if self.settings_open { 320.0 } else { 0.0 };
                let content = Rect::from_min_size(
                    top_rect.left_top() + vec2(pad, 0.0),
                    vec2(
                        (top_rect.width() - pad * 2.0 - settings_room).max(1.0),
                        56.0,
                    ),
                );
                let mut seek_preview = self.seek_preview;
                ui_at(ctx, "player-top-controls", content, |ui| {
                    ui.set_opacity(1.0);
                    ui.horizontal(|ui| {
                        if !self.fullscreen
                            && icon_button(
                                ui,
                                icon::SIDEBAR_SIMPLE,
                                30.0,
                                "Panels (Tab)",
                                true,
                                None,
                            )
                        {
                            actions.push(Action::ToggleSidebar);
                        }
                        let title = self.media_title(snapshot);
                        let icon = if snapshot.has_video() {
                            icon::FILM_STRIP
                        } else {
                            icon::MUSIC_NOTES
                        };
                        let width = (ui.available_width() - 190.0).max(120.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(width, 40.0),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("{icon}  {title}"))
                                            .size(15.0)
                                            .strong(),
                                    )
                                    .truncate(),
                                );
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(self.queue_info())
                                            .size(11.0)
                                            .color(theme::TEXT_FAINT),
                                    )
                                    .truncate(),
                                );
                            },
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_button(
                                ui,
                                icon::GEAR_SIX,
                                30.0,
                                "Settings (S)",
                                true,
                                Some(if self.settings_open {
                                    theme::ACCENT
                                } else {
                                    theme::TEXT_MUTED
                                }),
                            ) {
                                actions.push(Action::ToggleSettings);
                            }
                            if icon_button(
                                ui,
                                if self.fullscreen {
                                    icon::ARROWS_IN
                                } else {
                                    icon::ARROWS_OUT
                                },
                                30.0,
                                "Fullscreen (F)",
                                true,
                                None,
                            ) {
                                actions.push(Action::ToggleFullscreen);
                            }
                            if icon_button(
                                ui,
                                icon::FOLDER_OPEN,
                                30.0,
                                "Open file (Ctrl+O)",
                                true,
                                None,
                            ) {
                                actions.push(Action::OpenFileDialog);
                            }
                        });
                        let _ = &mut seek_preview;
                    });
                });
            }
        }

        if self.notice.is_some() {
            let notice_rect = Rect::from_min_size(
                bounds.left_top() + vec2(pad, 66.0),
                vec2(
                    (bounds.width() - pad * 2.0 - if self.settings_open { 320.0 } else { 0.0 })
                        .clamp(200.0, 720.0),
                    44.0,
                ),
            );
            ui_at(ctx, "player-notice", notice_rect, |ui| {
                self.notice_banner(ui);
            });
        }

        // Transport bar: bottom-centre card, always available while paused.
        let mixer_shown =
            self.mixer_open && snapshot.tracks.iter().any(|track| track.kind == "audio");
        let settings_room = if self.settings_open { 340.0 } else { 0.0 };
        let bar_width = (bounds.width() - settings_room - pad * 2.0).clamp(300.0, 1180.0);
        let bar_height = 128.0;
        let bar_bottom_pad = if self.fullscreen { 8.0 } else { 12.0 };
        let bar_rect = Rect::from_min_size(
            pos2(bounds.center().x - bar_width / 2.0, bounds.bottom() - bar_height - bar_bottom_pad),
            vec2(bar_width, bar_height),
        );
        self.controls_rect = visible.then_some(bar_rect);
        if visible {
            let mut seek_preview = self.seek_preview;
            ui_at(ctx, "player-transport", bar_rect, |ui| {
                egui::Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(14, 17, 23, 236))
                    .stroke(Stroke::new(1.0, theme::BORDER))
                    .corner_radius(14)
                    .inner_margin(egui::Margin::symmetric(18, 12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        self.transport_controls(
                            ui,
                            snapshot,
                            &mut seek_preview,
                            self.previous_queue_index(),
                            self.next_queue_index(),
                            &mut actions,
                        );
                    });
            });
            self.seek_preview = seek_preview;
        }

        if mixer_shown {
            let mixer_height = 252.0;
            let mixer_rect = Rect::from_min_size(
                pos2(
                    bounds.right() - 352.0 - pad - settings_room,
                    (bar_rect.top() - mixer_height - 10.0).max(bounds.top() + pad + 60.0),
                ),
                vec2(352.0, mixer_height),
            );
            ui_at(ctx, "player-mixer", mixer_rect, |ui| {
                egui::Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(14, 17, 23, 244))
                    .stroke(Stroke::new(1.0, theme::BORDER))
                    .corner_radius(14)
                    .inner_margin(egui::Margin::symmetric(16, 12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_height(ui.available_height());
                        self.mixer_panel(ui, snapshot, &mut actions);
                    });
            });
        }

        if self.settings_open {
            let panel_rect = Rect::from_min_size(
                pos2(bounds.right() - 310.0 - pad, pad),
                vec2(310.0, bounds.height() - pad * 2.0),
            );
            ui_at(ctx, "player-settings", panel_rect, |ui| {
                egui::Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(14, 17, 23, 248))
                    .stroke(Stroke::new(1.0, theme::BORDER))
                    .corner_radius(14)
                    .inner_margin(egui::Margin::symmetric(18, 16))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_height(ui.available_height());
                        self.settings_overlay(ui, &mut actions);
                    });
            });
        }

        self.run_actions(actions, ctx);
    }

    /// Compact settings for the floating panel: engine status, library location
    /// and the shortcut cheatsheet.
    fn settings_overlay(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let captions_status = self
            .player
            .as_ref()
            .map(|player| {
                let snapshot = player.snapshot();
                match snapshot.selected_subtitle() {
                    Some(track) => track.display_label(),
                    None if snapshot.subtitle_tracks().is_empty() => "none in this file".to_owned(),
                    None => "off".to_owned(),
                }
            })
            .unwrap_or_else(|| "—".to_owned());
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(icon::GEAR_SIX)
                    .size(16.0)
                    .color(theme::ACCENT),
            );
            ui.label(RichText::new("Settings").size(15.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icon_button(ui, icon::X, 26.0, "Close (S)", true, None) {
                    actions.push(Action::ToggleSettings);
                }
            });
        });
        ui.add_space(8.0);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(RichText::new("PLAYBACK").size(9.5).color(theme::TEXT_FAINT));
                hyper_ui_row(
                    ui,
                    "Engine",
                    if self.player.is_some() {
                        "libmpv ready"
                    } else {
                        "unavailable"
                    },
                );
                if let Some(player) = &self.player {
                    hyper_ui_row(ui, "Client API", &{
                        let (major, minor) = player.client_api_version();
                        format!("{major}.{minor}")
                    });
                    hyper_ui_row(
                        ui,
                        "Video",
                        if self.fullscreen {
                            "fullscreen"
                        } else {
                            "windowed"
                        },
                    );
                }
                hyper_ui_row(ui, "Captions", &captions_status);
                ui.add_space(10.0);
                ui.label(RichText::new("LIBRARY").size(9.5).color(theme::TEXT_FAINT));
                if let Some(library) = &self.library {
                    hyper_ui_row(
                        ui,
                        "Folders",
                        &format!("{} playlists", self.playlists.len()),
                    );
                    hyper_ui_row(
                        ui,
                        "In progress",
                        &format!("{} items", self.continue_items.len()),
                    );
                    let db = library.path().display().to_string();
                    ui.add(
                        egui::Label::new(RichText::new(db).size(10.5).color(theme::TEXT_FAINT))
                            .truncate(),
                    );
                }
                ui.add_space(10.0);
                ui.label(RichText::new("SYSTEM").size(9.5).color(theme::TEXT_FAINT));
                let is_default = crate::platform::is_file_association_registered();
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(if is_default {
                                "✓ Default video player"
                            } else {
                                "Set as default video player"
                            })
                            .size(12.0)
                            .color(if is_default {
                                theme::ACCENT
                            } else {
                                theme::TEXT
                            }),
                        )
                        .fill(if is_default {
                            theme::ACCENT_SOFT
                        } else {
                            theme::SURFACE
                        })
                        .stroke(Stroke::new(
                            1.0,
                            if is_default {
                                theme::ACCENT
                            } else {
                                theme::BORDER
                            },
                        ))
                        .corner_radius(8)
                        .min_size(Vec2::new(ui.available_width(), 32.0)),
                    )
                    .clicked()
                {
                    actions.push(Action::RegisterDefaultPlayer);
                }
                ui.add_space(10.0);
                ui.label(
                    RichText::new("SHORTCUTS")
                        .size(9.5)
                        .color(theme::TEXT_FAINT),
                );
                egui::Grid::new("ely-overlay-shortcuts")
                    .num_columns(2)
                    .spacing([14.0, 5.0])
                    .show(ui, |ui| {
                        for (key, what) in [
                            ("Space / K", "Play or pause"),
                            ("← / →", "Seek 5 s"),
                            ("Shift + ← / →", "Seek 1 s"),
                            ("↑ / ↓", "Volume"),
                            ("M", "Mute"),
                            ("C", "Captions"),
                            ("A", "Audio mixer"),
                            ("Tab", "Panels"),
                            ("S", "This panel"),
                            ("P / N", "Previous / next"),
                            ("F / F11", "Fullscreen"),
                            ("[ / ]", "Speed"),
                            ("Ctrl + O", "Open file"),
                        ] {
                            ui.label(
                                RichText::new(key)
                                    .size(11.0)
                                    .monospace()
                                    .color(theme::TEXT_MUTED),
                            );
                            ui.label(RichText::new(what).size(11.0).color(theme::TEXT_FAINT));
                            ui.end_row();
                        }
                    });
            });
    }

    /// Per-track mixer: every audio track at once, each with mute and gain.
    fn mixer_panel(&self, ui: &mut egui::Ui, snapshot: &PlayerSnapshot, actions: &mut Vec<Action>) {
        let mix = &snapshot.audio_mix;
        let audio: Vec<&TrackInfo> = snapshot
            .tracks
            .iter()
            .filter(|track| track.kind == "audio")
            .collect();
        let audible = mix.audible_count();
        let mixing = audible > 1;

        ui.horizontal(|ui| {
            ui.label(
                RichText::new(icon::SLIDERS_HORIZONTAL)
                    .size(16.0)
                    .color(theme::ACCENT),
            );
            ui.label(RichText::new("Audio mixer").size(14.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("Close").size(11.5).color(theme::TEXT_MUTED),
                        )
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::new(1.0, theme::BORDER))
                        .corner_radius(7),
                    )
                    .on_hover_text("Close the mixer (A)")
                    .clicked()
                {
                    actions.push(Action::ToggleMixer);
                }
            });
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(
                RichText::new(if mixing {
                    format!("{audible} of {} tracks playing at once", audio.len())
                } else if audible == 1 {
                    "1 track playing".to_owned()
                } else {
                    "All tracks muted".to_owned()
                })
                .size(11.5)
                .color(theme::TEXT_MUTED),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if small_text_button(
                    ui,
                    if audible == 0 {
                        "Unmute all"
                    } else {
                        "Mute all"
                    },
                )
                .clicked()
                {
                    actions.push(Action::MuteAllMixTracks(audible > 0));
                }
                if small_text_button(ui, "Reset")
                    .on_hover_text("Restore the default track mix for this file")
                    .clicked()
                {
                    actions.push(Action::ResetMixTracks);
                }
            });
        });

        if !mixing && audio.len() > 1 {
            ui.add_space(2.0);
            ui.label(
                RichText::new(
                    "Turn on more tracks to play them together — handy for OBS multitrack recordings or extra commentary.",
                )
                .size(11.5)
                .color(theme::TEXT_FAINT),
            );
        }

        if let Some(error) = &snapshot.mix_error {
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "{}  Mixer unavailable: {error}",
                    icon::WARNING_CIRCLE
                ))
                .size(11.5)
                .color(theme::DANGER),
            );
        }

        ui.add_space(6.0);
        egui::ScrollArea::vertical()
            .max_height(160.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for track in &audio {
                    let entry = mix.tracks.iter().find(|entry| entry.id == track.id);
                    let enabled = entry.map(|entry| entry.enabled).unwrap_or(false);
                    let gain = entry.map(|entry| entry.gain).unwrap_or(1.0);

                    ui.horizontal(|ui| {
                        let toggle = ui.add(
                            egui::Button::new(
                                RichText::new(if enabled {
                                    icon::SPEAKER_HIGH
                                } else {
                                    icon::SPEAKER_SLASH
                                })
                                .size(13.0)
                                .color(if enabled {
                                    theme::TEXT
                                } else {
                                    theme::TEXT_FAINT
                                }),
                            )
                            .fill(if enabled {
                                theme::ACCENT_SOFT
                            } else {
                                Color32::TRANSPARENT
                            })
                            .stroke(Stroke::new(
                                1.0,
                                if enabled {
                                    theme::ACCENT
                                } else {
                                    theme::BORDER
                                },
                            ))
                            .corner_radius(8)
                            .min_size(Vec2::new(30.0, 26.0)),
                        );
                        if toggle.clicked() {
                            actions.push(Action::ToggleMixTrack(track.id));
                        }

                        let label = track.display_label();
                        let label_width = (ui.available_width() - 132.0).max(48.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(label_width, 18.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.add(
                                    egui::Label::new(RichText::new(&label).size(12.0).color(
                                        if enabled {
                                            theme::TEXT
                                        } else {
                                            theme::TEXT_MUTED
                                        },
                                    ))
                                    .truncate(),
                                )
                                .on_hover_text(
                                    match (&track.codec, track.audio_channels) {
                                        (Some(codec), Some(channels)) => {
                                            format!("{} · {}ch", codec.to_uppercase(), channels)
                                        }
                                        (Some(codec), None) => codec.to_uppercase(),
                                        _ => label.clone(),
                                    },
                                );
                            },
                        );

                        let mut value = gain;
                        let slider = ui.add_sized(
                            [80.0, 18.0],
                            egui::Slider::new(&mut value, 0.0..=MAX_GAIN)
                                .show_value(false)
                                .trailing_fill(true),
                        );
                        if slider.changed() {
                            actions.push(Action::SetMixGain {
                                id: track.id,
                                gain: value,
                            });
                        }
                        ui.add_sized(
                            [44.0, 16.0],
                            egui::Label::new(
                                RichText::new(gain_label(gain))
                                    .size(10.5)
                                    .monospace()
                                    .color(theme::TEXT_MUTED),
                            ),
                        );
                    });
                    ui.add_space(2.0);
                }
            });
    }

    fn audio_stage(&self, ui: &mut egui::Ui, rect: Rect, snapshot: &PlayerSnapshot) {
        let painter = ui.painter();
        let center = rect.center();
        painter.circle_filled(center - vec2(0.0, 62.0), 42.0, theme::ACCENT_SOFT);
        painter.text(
            center - vec2(0.0, 62.0),
            Align2::CENTER_CENTER,
            icon::MUSIC_NOTES,
            FontId::new(38.0, FontFamily::Proportional),
            theme::ACCENT,
        );
        painter.text(
            center + vec2(0.0, 10.0),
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
            center + vec2(0.0, 38.0),
            Align2::CENTER_CENTER,
            detail,
            FontId::new(13.0, FontFamily::Proportional),
            theme::TEXT_MUTED,
        );
    }

    fn transport_controls(
        &self,
        ui: &mut egui::Ui,
        snapshot: &PlayerSnapshot,
        seek_preview: &mut Option<f64>,
        prev_index: Option<usize>,
        next_index: Option<usize>,
        actions: &mut Vec<Action>,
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
                [50.0, 18.0],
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
                actions.push(Action::Seek(f64::from(fraction) * duration));
            }
            ui.add_sized(
                [50.0, 18.0],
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
            ui.spacing_mut().item_spacing.x = 6.0;
            let ended = snapshot.ended || snapshot.phase() == PlaybackPhase::Ended;
            let error = snapshot.phase() == PlaybackPhase::Error;
            let play_icon = if snapshot.paused || ended || error {
                icon::PLAY
            } else {
                icon::PAUSE
            };
            let play_tooltip = if ended || error {
                "Replay (Space)"
            } else if snapshot.paused {
                "Play (Space)"
            } else {
                "Pause (Space)"
            };
            if primary_button(ui, play_icon, 44.0, play_tooltip) {
                actions.push(Action::TogglePause);
            }
            let can_previous =
                prev_index.is_some() || snapshot.time_pos.unwrap_or(0.0) > 3.0 || ended;
            if icon_button(
                ui,
                icon::SKIP_BACK,
                32.0,
                "Previous / restart (P)",
                can_previous,
                None,
            ) {
                actions.push(Action::Previous);
            }
            if icon_button(
                ui,
                icon::SKIP_FORWARD,
                32.0,
                "Next (N)",
                next_index.is_some(),
                None,
            ) {
                actions.push(Action::Next);
            }
            if icon_button(ui, icon::STOP, 32.0, "Stop", true, None) {
                actions.push(Action::Stop);
            }

            ui.add_space(8.0);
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
                30.0,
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
                actions.push(Action::ToggleMute);
            }
            let mut volume = snapshot.volume as f32;
            let volume_response = ui.add_sized(
                [96.0, 20.0],
                egui::Slider::new(&mut volume, 0.0..=130.0)
                    .show_value(false)
                    .trailing_fill(true),
            );
            if volume_response.changed() {
                actions.push(Action::SetVolume(f64::from(volume)));
            }
            ui.add_sized(
                [40.0, 18.0],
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
                    32.0,
                    if self.fullscreen {
                        "Exit fullscreen (Esc)"
                    } else {
                        "Fullscreen (F)"
                    },
                    true,
                    None,
                ) {
                    actions.push(Action::ToggleFullscreen);
                }
                ui.add_space(2.0);

                if icon_button(
                    ui,
                    icon::SLIDERS_HORIZONTAL,
                    32.0,
                    "Audio mixer (A)",
                    snapshot.tracks.iter().any(|track| track.kind == "audio"),
                    Some(if self.mixer_open {
                        theme::ACCENT
                    } else {
                        theme::TEXT_MUTED
                    }),
                ) {
                    actions.push(Action::ToggleMixer);
                }
                ui.add_space(2.0);

                let mut chosen_speed = None;
                egui::ComboBox::from_id_salt("ely-speed")
                    .selected_text(
                        RichText::new(format!("{}×", format_speed(snapshot.speed))).size(12.5),
                    )
                    .width(62.0)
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
                    actions.push(Action::SetSpeed(speed));
                }
                ui.label(
                    RichText::new(icon::SPEEDOMETER)
                        .size(16.0)
                        .color(theme::TEXT_FAINT),
                )
                .on_hover_text("Playback speed  [ / ]");
                ui.add_space(2.0);

                let subtitle_tracks = snapshot.subtitle_tracks();
                let selected_subtitle = snapshot.selected_subtitle();
                let selected_subtitle_id = selected_subtitle.map(|track| track.id);
                let caption_tooltip = match selected_subtitle {
                    Some(track) => format!("Captions: {} (C)", track.display_label()),
                    None => "Captions / subtitles (C)".to_owned(),
                };
                let captions_response = icon_button_response(
                    ui,
                    icon::CLOSED_CAPTIONING,
                    32.0,
                    &caption_tooltip,
                    true,
                    Some(if selected_subtitle_id.is_some() {
                        theme::ACCENT
                    } else {
                        theme::TEXT_MUTED
                    }),
                );
                egui::Popup::menu(&captions_response)
                    .align(egui::RectAlign::TOP_END)
                    .gap(6.0)
                    .show(|ui| {
                        ui.set_min_width(230.0);
                        ui.label(RichText::new("CAPTIONS").size(9.5).color(theme::TEXT_FAINT));
                        if ui
                            .selectable_label(
                                selected_subtitle_id.is_none(),
                                RichText::new("Off").size(13.0),
                            )
                            .clicked()
                        {
                            actions.push(Action::SetSubtitleTrack(None));
                            ui.close();
                        }
                        for track in &subtitle_tracks {
                            let mut label = track.display_label();
                            if track.external {
                                label.push_str("  ·  external");
                            }
                            let selected = selected_subtitle_id == Some(track.id);
                            if ui
                                .selectable_label(selected, RichText::new(label).size(13.0))
                                .clicked()
                            {
                                actions.push(Action::SetSubtitleTrack(Some(track.id)));
                                ui.close();
                            }
                        }
                        if subtitle_tracks.is_empty() {
                            ui.label(
                                RichText::new("No subtitle tracks in this file")
                                    .size(11.5)
                                    .color(theme::TEXT_FAINT),
                            );
                        }
                        ui.separator();
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(format!(
                                        "{}  Load subtitle file…",
                                        icon::UPLOAD_SIMPLE
                                    ))
                                    .size(13.0),
                                )
                                .frame(false),
                            )
                            .clicked()
                        {
                            actions.push(Action::LoadSubtitleFile);
                            ui.close();
                        }
                    });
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
}

impl ElyApp {
    fn playlists(&mut self, ui: &mut egui::Ui) {
        let mut actions: Vec<Action> = Vec::new();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let selected = self
                    .selected_playlist
                    .filter(|id| self.playlists.iter().any(|playlist| playlist.id == *id));
                if let Some(id) = selected {
                    self.playlist_detail(ui, id, &mut actions);
                } else {
                    self.playlists_overview(ui, &mut actions);
                }
            });
        self.run_actions(actions, ui.ctx());
    }

    fn playlists_overview(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            let title_width = (ui.available_width() - 170.0).max(160.0);
            ui.allocate_ui_with_layout(
                Vec2::new(title_width, 56.0),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new("Playlists").size(30.0).strong());
                    ui.add(
                        egui::Label::new(
                            RichText::new(
                                "Each folder becomes an ordered playlist. Nested folders are included.",
                            )
                            .size(13.5)
                            .color(theme::TEXT_MUTED),
                        )
                        .truncate(),
                    );
                },
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if accent_button(ui, "Add folder", icon::FOLDER_PLUS).clicked() {
                    actions.push(Action::AddFolderDialog);
                }
            });
        });
        ui.add_space(12.0);
        self.notice_banner(ui);

        if let Some(error) = self.library_error.clone() {
            library_error_card(ui, &error, actions);
            return;
        }
        if self.library.is_none() {
            return;
        }

        if self.playlists.is_empty() {
            egui::Frame::new()
                .fill(theme::SURFACE)
                .stroke(Stroke::new(1.0, theme::BORDER))
                .corner_radius(16)
                .inner_margin(egui::Margin::symmetric(36, 34))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.vertical_centered(|ui| {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(64.0), Sense::hover());
                        ui.painter()
                            .circle_filled(rect.center(), 32.0, theme::ACCENT_SOFT);
                        ui.painter().text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            icon::FOLDER_PLUS,
                            FontId::new(30.0, FontFamily::Proportional),
                            theme::ACCENT,
                        );
                        ui.add_space(12.0);
                        ui.label(RichText::new("No folders yet").size(22.0).strong());
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(
                                "Add a folder and ELY turns every video and audio file inside into a playlist. Nested folders are scanned too.",
                            )
                            .size(13.5)
                            .color(theme::TEXT_MUTED),
                        );
                        ui.add_space(16.0);
                        if accent_button(ui, "Add folder", icon::FOLDER_PLUS).clicked() {
                            actions.push(Action::AddFolderDialog);
                        }
                    });
                });
            return;
        }

        let playlists = self.playlists.clone();
        let confirm_remove = self.confirm_remove;
        for playlist in &playlists {
            folder_card(ui, playlist, confirm_remove == Some(playlist.id), actions);
        }
    }

    fn playlist_detail(&mut self, ui: &mut egui::Ui, playlist_id: i64, actions: &mut Vec<Action>) {
        let Some(summary) = self
            .playlists
            .iter()
            .find(|playlist| playlist.id == playlist_id)
            .cloned()
        else {
            return;
        };

        ui.horizontal(|ui| {
            if surface_button(ui, "All playlists", icon::ARROW_LEFT).clicked() {
                actions.push(Action::ClosePlaylist);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if accent_button(ui, "Play all", icon::PLAY).clicked() {
                    actions.push(Action::PlayAll(playlist_id));
                }
                if icon_button(ui, icon::TRASH, 34.0, "Remove playlist", true, None) {
                    actions.push(Action::AskRemovePlaylist(playlist_id));
                }
                if icon_button(ui, icon::ARROW_CLOCKWISE, 34.0, "Rescan folder", true, None) {
                    actions.push(Action::RescanPlaylist(playlist_id));
                }
            });
        });
        ui.add_space(14.0);

        ui.add(egui::Label::new(RichText::new(&summary.name).size(27.0).strong()).wrap());
        ui.add_space(2.0);
        ui.add(
            egui::Label::new(
                RichText::new(summary.path.display().to_string())
                    .size(12.0)
                    .color(theme::TEXT_FAINT),
            )
            .truncate(),
        );
        ui.add_space(8.0);

        let watched_fraction = if summary.item_count > 0 {
            summary.watched_count as f32 / summary.item_count as f32
        } else {
            0.0
        };
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "{} {}  ·  {} watched",
                    summary.item_count,
                    if summary.item_count == 1 {
                        "item"
                    } else {
                        "items"
                    },
                    summary.watched_count
                ))
                .size(12.5)
                .color(theme::TEXT_MUTED),
            );
            let bar_width = (ui.available_width() - 48.0).clamp(60.0, 240.0);
            progress_bar_ui(ui, bar_width, watched_fraction, theme::SUCCESS);
            ui.label(
                RichText::new(format!("{:.0}%", watched_fraction * 100.0))
                    .size(11.5)
                    .color(theme::TEXT_FAINT),
            );
        });
        ui.add_space(12.0);
        self.notice_banner(ui);

        if self.confirm_remove == Some(playlist_id) {
            let mut remove = false;
            let mut keep = false;
            egui::Frame::new()
                .fill(Color32::from_rgb(43, 25, 30))
                .stroke(Stroke::new(1.0, Color32::from_rgb(94, 48, 57)))
                .corner_radius(12)
                .inner_margin(egui::Margin::symmetric(16, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(icon::WARNING_CIRCLE)
                                .size(20.0)
                                .color(theme::DANGER),
                        );
                        let text_width = (ui.available_width() - 170.0).max(140.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(text_width, 40.0),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label(
                                    RichText::new("Remove this playlist from ELY?")
                                        .size(14.0)
                                        .strong(),
                                );
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(
                                            "Your files stay on disk. Progress is kept if you add the folder again.",
                                        )
                                        .size(11.5)
                                        .color(theme::TEXT_MUTED),
                                    )
                                    .truncate(),
                                );
                            },
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if danger_button(ui, "Remove").clicked() {
                                remove = true;
                            }
                            if surface_button(ui, "Keep", icon::X).clicked() {
                                keep = true;
                            }
                        });
                    });
                });
            if remove {
                actions.push(Action::RemovePlaylist(playlist_id));
            }
            if keep {
                actions.push(Action::CancelRemovePlaylist);
            }
            ui.add_space(12.0);
        }

        if self.playlist_items.is_empty() {
            egui::Frame::new()
                .fill(theme::SURFACE)
                .stroke(Stroke::new(1.0, theme::BORDER))
                .corner_radius(14)
                .inner_margin(egui::Margin::symmetric(24, 30))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new(icon::FOLDER_OPEN)
                                .size(30.0)
                                .color(theme::TEXT_FAINT),
                        );
                        ui.label(
                            RichText::new("No playable files in this folder")
                                .size(17.0)
                                .strong(),
                        );
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new(
                                "Add video or audio files to the folder on disk, then rescan.",
                            )
                            .size(12.5)
                            .color(theme::TEXT_MUTED),
                        );
                    });
                });
            return;
        }

        let current_media = self.current_media_id();
        egui::Frame::new()
            .fill(theme::SURFACE)
            .stroke(Stroke::new(1.0, theme::BORDER))
            .corner_radius(14)
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (index, item) in self.playlist_items.iter().enumerate() {
                        playlist_row(
                            ui,
                            index,
                            item,
                            playlist_id,
                            current_media == Some(item.id),
                            actions,
                        );
                    }
                });
            });
    }

    fn settings(&mut self, ui: &mut egui::Ui, gl: Option<&glow::Context>) {
        let mut retry_engine = false;
        let mut retry_library = false;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(RichText::new("Settings").size(30.0).strong());
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Engine details, library storage and playback shortcuts.")
                        .size(15.0)
                        .color(theme::TEXT_MUTED),
                );
                ui.add_space(20.0);
                self.notice_banner(ui);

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
                                retry_engine = true;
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
                        ui.label(RichText::new("Library").size(18.0).strong());
                        ui.add_space(12.0);
                        if let Some(library) = &self.library {
                            settings_row(ui, "Database", &library.path().display().to_string());
                            settings_row(
                                ui,
                                "Folders",
                                &format!("{} playlists", self.playlists.len()),
                            );
                            settings_row(
                                ui,
                                "In progress",
                                &format!("{} items", self.continue_items.len()),
                            );
                        } else {
                            ui.label(
                                RichText::new(
                                    self.library_error
                                        .as_deref()
                                        .unwrap_or("The library could not be opened."),
                                )
                                .size(13.0)
                                .color(theme::DANGER),
                            );
                            ui.add_space(12.0);
                            if accent_button(ui, "Retry library", icon::ARROW_CLOCKWISE).clicked() {
                                retry_library = true;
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
                                shortcut_row(ui, "C", "Captions on / off");
                                shortcut_row(ui, "A", "Audio mixer");
                                shortcut_row(ui, "P / N", "Previous / next in playlist");
                                shortcut_row(ui, "F / F11", "Fullscreen");
                                shortcut_row(ui, "Esc", "Exit fullscreen");
                                shortcut_row(ui, "[ / ]", "Playback speed");
                                shortcut_row(ui, "Ctrl + O", "Open a file");
                            });
                    });

                if let Some(player) = &self.player {
                    let mut all_logs: Vec<String> =
                        player.recent_logs().map(str::to_owned).collect();
                    all_logs.reverse();
                    let logs: Vec<String> = all_logs.into_iter().take(10).collect();
                    if !logs.is_empty() {
                        ui.add_space(16.0);
                        egui::CollapsingHeader::new(
                            RichText::new("Recent mpv messages").size(14.0).strong(),
                        )
                        .id_salt("ely-mpv-logs")
                        .show(ui, |ui| {
                            for line in logs {
                                ui.label(
                                    RichText::new(line)
                                        .monospace()
                                        .size(11.0)
                                        .color(theme::TEXT_MUTED),
                                );
                            }
                        });
                    }
                }
            });

        if retry_engine {
            self.initialize_engine(gl);
        }
        if retry_library {
            self.initialize_library();
            self.apply_saved_settings();
            self.sync_library();
        }
    }
}

/// Runs `content` in a fixed screen rect on a foreground layer, so overlays
/// float above the video without disturbing the layout.
fn ui_at(ctx: &egui::Context, id: &str, rect: Rect, content: impl FnOnce(&mut egui::Ui)) {
    egui::Area::new(egui::Id::unique(id))
        .order(egui::Order::Foreground)
        .fixed_pos(rect.min)
        .interactable(true)
        .show(ctx, |ui| {
            ui.set_min_size(rect.size());
            ui.set_max_size(rect.size());
            content(ui);
        });
}

/// Label/value pair used by the floating settings panel.
fn hyper_ui_row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.add_sized(
            [92.0, 18.0],
            egui::Label::new(RichText::new(label).size(11.5).color(theme::TEXT_FAINT)),
        );
        ui.add(
            egui::Label::new(RichText::new(value).size(11.5).color(theme::TEXT_MUTED)).truncate(),
        );
    });
}

fn startup_path() -> Option<PathBuf> {
    std::env::args_os().skip(1).find_map(|arg| {
        let text = arg.to_string_lossy();
        if text.starts_with('-') {
            return None;
        }
        let path = PathBuf::from(arg);
        (path.is_file() || path.is_dir()).then_some(path)
    })
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut truncated: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    truncated.push('…');
    truncated
}

fn nav_item(ui: &mut egui::Ui, current: &mut Section, section: Section, glyph: &str, label: &str) {
    let selected = *current == section;
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::click());
    let hovered = response.hovered();
    let fill = if selected {
        theme::ACCENT_SOFT
    } else if hovered {
        theme::SURFACE
    } else {
        Color32::TRANSPARENT
    };
    let text_color = if selected || hovered {
        theme::TEXT
    } else {
        theme::TEXT_MUTED
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 9.0, fill);
    painter.text(
        pos2(rect.left() + 22.0, rect.center().y),
        Align2::CENTER_CENTER,
        glyph,
        FontId::new(18.0, FontFamily::Proportional),
        if selected { theme::ACCENT } else { text_color },
    );
    painter.text(
        pos2(rect.left() + 44.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::new(15.0, FontFamily::Proportional),
        text_color,
    );
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if response.clicked() {
        *current = section;
    }
    ui.add_space(4.0);
}

fn primary_action_button(ui: &mut egui::Ui, label: &str, glyph: &str) -> egui::Response {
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
        .min_size(Vec2::new(142.0, 40.0)),
    )
}

fn secondary_action_button(ui: &mut egui::Ui, label: &str, glyph: &str) -> egui::Response {
    ui.add(
        egui::Button::new(
            RichText::new(format!("{glyph}  {label}"))
                .size(14.5)
                .color(theme::TEXT),
        )
        .fill(theme::SURFACE_HOVER)
        .stroke(Stroke::new(1.0, Color32::from_rgb(58, 68, 88)))
        .corner_radius(10)
        .min_size(Vec2::new(150.0, 40.0)),
    )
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
        .min_size(Vec2::new(0.0, 34.0)),
    )
}

fn small_text_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(11.0).color(theme::TEXT_MUTED))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.0, theme::BORDER))
            .corner_radius(7),
    )
}

fn danger_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(
            RichText::new(label)
                .size(13.0)
                .strong()
                .color(Color32::WHITE),
        )
        .fill(Color32::from_rgb(196, 62, 70))
        .stroke(Stroke::NONE)
        .corner_radius(9)
        .min_size(Vec2::new(0.0, 34.0)),
    )
}

fn icon_button_response(
    ui: &mut egui::Ui,
    glyph: &str,
    size: f32,
    tooltip: &str,
    enabled: bool,
    tint: Option<Color32>,
) -> egui::Response {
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
    response.on_hover_text(tooltip)
}

fn icon_button(
    ui: &mut egui::Ui,
    glyph: &str,
    size: f32,
    tooltip: &str,
    enabled: bool,
    tint: Option<Color32>,
) -> bool {
    icon_button_response(ui, glyph, size, tooltip, enabled, tint).clicked() && enabled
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

/// Paints a single-line, ellipsis-truncated piece of text with its top-left at `pos`.
fn paint_truncated(
    painter: &egui::Painter,
    pos: Pos2,
    max_width: f32,
    text: &str,
    font: FontId,
    color: Color32,
) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap.max_width = max_width.max(1.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = painter.layout_job(job);
    painter.galley(pos, galley, color);
}

fn continue_card(ui: &mut egui::Ui, item: &ContinueItem) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(286.0, 118.0), Sense::click());
    let hovered = response.hovered();
    let painter = ui.painter().clone();

    let background = if hovered {
        theme::SURFACE_HOVER
    } else {
        theme::SURFACE
    };
    let border = if hovered {
        theme::ACCENT
    } else {
        theme::BORDER
    };
    painter.rect_filled(rect, 14.0, background);
    painter.rect_stroke(
        rect,
        14.0,
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );

    let badge = Rect::from_min_size(rect.left_top() + vec2(14.0, 14.0), Vec2::splat(30.0));
    painter.circle_filled(badge.center(), 15.0, theme::ACCENT_SOFT);
    painter.text(
        badge.center(),
        Align2::CENTER_CENTER,
        icon::PLAY,
        FontId::new(13.0, FontFamily::Proportional),
        Color32::WHITE,
    );

    let text_left = rect.left() + 54.0;
    let text_width = rect.width() - 54.0 - 14.0;
    paint_truncated(
        &painter,
        pos2(text_left, rect.top() + 13.0),
        text_width,
        &item.title,
        FontId::new(14.5, FontFamily::Proportional),
        theme::TEXT,
    );
    let subtitle = if item.collection.is_empty() {
        format!("{} left", format_time(item.remaining()))
    } else {
        format!(
            "{}  ·  {} left",
            item.collection,
            format_time(item.remaining())
        )
    };
    paint_truncated(
        &painter,
        pos2(text_left, rect.top() + 36.0),
        text_width,
        &subtitle,
        FontId::new(11.5, FontFamily::Proportional),
        theme::TEXT_MUTED,
    );
    let detail = format!(
        "Resume at {}  ·  {:.0}% watched",
        format_time(item.position),
        item.progress() * 100.0
    );
    paint_truncated(
        &painter,
        pos2(rect.left() + 16.0, rect.top() + 66.0),
        rect.width() - 32.0,
        &detail,
        FontId::new(11.0, FontFamily::Proportional),
        theme::TEXT_FAINT,
    );

    let bar = Rect::from_min_size(
        pos2(rect.left() + 16.0, rect.bottom() - 20.0),
        vec2(rect.width() - 32.0, 4.0),
    );
    painter.rect_filled(bar, 2.0, theme::SURFACE_ACTIVE);
    let fill_width = bar.width() * item.progress().clamp(0.0, 1.0) as f32;
    if fill_width > 0.5 {
        painter.rect_filled(
            Rect::from_min_size(bar.min, vec2(fill_width, bar.height())),
            2.0,
            theme::ACCENT,
        );
    }
    let handle = pos2(bar.left() + fill_width, bar.center().y);
    painter.circle_filled(handle, 5.0, theme::ACCENT);
    painter.circle_filled(handle, 2.0, Color32::WHITE);

    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

fn folder_card(
    ui: &mut egui::Ui,
    playlist: &PlaylistSummary,
    confirming: bool,
    actions: &mut Vec<Action>,
) {
    egui::Frame::new()
        .fill(theme::SURFACE)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(14)
        .inner_margin(egui::Margin::symmetric(18, 16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(46.0), Sense::hover());
                ui.painter()
                    .rect_filled(icon_rect, 12.0, theme::ACCENT_SOFT);
                ui.painter().text(
                    icon_rect.center(),
                    Align2::CENTER_CENTER,
                    icon::FOLDER_OPEN,
                    FontId::new(21.0, FontFamily::Proportional),
                    theme::ACCENT,
                );

                let reserve = if confirming { 345.0 } else { 215.0 };
                let text_width = (ui.available_width() - reserve).max(140.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(text_width, 54.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let name_response = ui.add(
                            egui::Label::new(
                                RichText::new(&playlist.name)
                                    .size(17.0)
                                    .strong()
                                    .color(theme::TEXT),
                            )
                            .sense(Sense::click())
                            .truncate(),
                        );
                        if name_response.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if name_response.clicked() {
                            actions.push(Action::OpenPlaylist(playlist.id));
                        }
                        ui.add(
                            egui::Label::new(
                                RichText::new(playlist.path.display().to_string())
                                    .size(11.5)
                                    .color(theme::TEXT_FAINT),
                            )
                            .truncate(),
                        );
                        let meta = format!(
                            "{} {}  ·  {} watched",
                            playlist.item_count,
                            if playlist.item_count == 1 {
                                "item"
                            } else {
                                "items"
                            },
                            playlist.watched_count
                        );
                        ui.add(
                            egui::Label::new(
                                RichText::new(meta).size(12.0).color(theme::TEXT_MUTED),
                            )
                            .truncate(),
                        );
                    },
                );

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if confirming {
                        if danger_button(ui, "Remove").clicked() {
                            actions.push(Action::RemovePlaylist(playlist.id));
                        }
                        if surface_button(ui, "Keep", icon::X).clicked() {
                            actions.push(Action::CancelRemovePlaylist);
                        }
                        ui.label(
                            RichText::new("Remove from ELY?")
                                .size(12.0)
                                .color(theme::TEXT_MUTED),
                        );
                    } else {
                        if icon_button(ui, icon::TRASH, 34.0, "Remove playlist", true, None) {
                            actions.push(Action::AskRemovePlaylist(playlist.id));
                        }
                        if icon_button(ui, icon::ARROW_CLOCKWISE, 34.0, "Rescan folder", true, None)
                        {
                            actions.push(Action::RescanPlaylist(playlist.id));
                        }
                        if surface_button(ui, "Open", icon::CARET_RIGHT).clicked() {
                            actions.push(Action::OpenPlaylist(playlist.id));
                        }
                    }
                });
            });
        });
    ui.add_space(10.0);
}

fn playlist_row(
    ui: &mut egui::Ui,
    index: usize,
    item: &MediaItem,
    playlist_id: i64,
    is_current: bool,
    actions: &mut Vec<Action>,
) {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 56.0), Sense::click());
    let hovered = response.hovered();
    let painter = ui.painter().clone();

    if is_current {
        painter.rect_filled(rect, 9.0, Color32::from_rgb(30, 30, 62));
    } else if hovered {
        painter.rect_filled(rect, 9.0, theme::SURFACE_HOVER);
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let center_y = rect.center().y;
    painter.text(
        pos2(rect.left() + 24.0, center_y),
        Align2::RIGHT_CENTER,
        format!("{}", index + 1),
        FontId::new(11.5, FontFamily::Monospace),
        theme::TEXT_FAINT,
    );

    let audio = is_audio_path(&item.path);
    let (glyph, mut glyph_color) = if audio {
        (icon::MUSIC_NOTES, theme::CYAN)
    } else {
        (icon::FILM_STRIP, theme::TEXT_MUTED)
    };
    if is_current {
        glyph_color = theme::ACCENT;
    }
    painter.text(
        pos2(rect.left() + 52.0, center_y),
        Align2::CENTER_CENTER,
        glyph,
        FontId::new(17.0, FontFamily::Proportional),
        glyph_color,
    );

    let text_left = rect.left() + 74.0;
    let text_width = (rect.width() - 74.0 - 86.0).max(60.0);
    let title_color = if is_current {
        theme::ACCENT_HOVER
    } else {
        theme::TEXT
    };
    paint_truncated(
        &painter,
        pos2(text_left, center_y - 19.0),
        text_width,
        &item.title,
        FontId::new(14.5, FontFamily::Proportional),
        title_color,
    );

    let mut parts: Vec<String> = Vec::new();
    if let Some(ext) = item.path.extension().and_then(|ext| ext.to_str()) {
        parts.push(ext.to_uppercase());
    }
    if let Some(duration) = item.duration.filter(|duration| *duration > 0.0) {
        parts.push(format_time(duration));
    }
    if item.watched {
        parts.push("Watched".to_owned());
    } else if item.position >= 1.0 {
        parts.push(format!("Resume at {}", format_time(item.position)));
    }
    let meta = parts.join("  ·  ");
    paint_truncated(
        &painter,
        pos2(text_left, center_y + 1.0),
        text_width,
        &meta,
        FontId::new(11.5, FontFamily::Proportional),
        theme::TEXT_MUTED,
    );

    let progress = if item.watched { 1.0 } else { item.progress() };
    if progress > 0.005 {
        let track_width = text_width.min(260.0);
        let bar = Rect::from_min_size(
            pos2(text_left, rect.bottom() - 10.0),
            vec2(track_width, 3.0),
        );
        painter.rect_filled(bar, 1.5, theme::SURFACE_ACTIVE);
        let fill = Rect::from_min_size(bar.min, vec2(bar.width() * progress as f32, bar.height()));
        painter.rect_filled(
            fill,
            1.5,
            if item.watched {
                theme::SUCCESS
            } else {
                theme::ACCENT
            },
        );
    }

    let button_y = center_y - 15.0;
    let restart_rect = Rect::from_min_size(pos2(rect.right() - 72.0, button_y), Vec2::splat(30.0));
    let watched_rect = Rect::from_min_size(pos2(rect.right() - 38.0, button_y), Vec2::splat(30.0));

    let restart = ui
        .put(
            restart_rect,
            egui::Button::new(
                RichText::new(icon::ARROW_CLOCKWISE)
                    .size(15.0)
                    .color(theme::TEXT_MUTED),
            )
            .frame(false)
            .min_size(Vec2::splat(30.0)),
        )
        .on_hover_text("Play from start");
    if restart.clicked() {
        actions.push(Action::PlayItem {
            playlist_id,
            media_id: item.id,
            from_start: true,
        });
    }

    let (watch_glyph, watch_color, watch_tip, target) = if item.watched {
        (
            icon::CHECK_CIRCLE,
            theme::SUCCESS,
            "Mark as unwatched",
            false,
        )
    } else {
        (icon::CIRCLE, theme::TEXT_FAINT, "Mark as watched", true)
    };
    let watch = ui
        .put(
            watched_rect,
            egui::Button::new(RichText::new(watch_glyph).size(18.0).color(watch_color))
                .frame(false)
                .min_size(Vec2::splat(30.0)),
        )
        .on_hover_text(watch_tip);
    if watch.clicked() {
        actions.push(Action::ToggleWatched {
            media_id: item.id,
            watched: target,
        });
    }

    if response.clicked() && !restart.clicked() && !watch.clicked() {
        actions.push(Action::PlayItem {
            playlist_id,
            media_id: item.id,
            from_start: false,
        });
    }
}

fn progress_bar_ui(ui: &mut egui::Ui, width: f32, fraction: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 8.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 4.0, theme::SURFACE_ACTIVE);
    let fill_width = rect.width() * fraction.clamp(0.0, 1.0);
    if fill_width > 1.0 {
        painter.rect_filled(
            Rect::from_min_size(rect.min, Vec2::new(fill_width, rect.height())),
            4.0,
            color,
        );
    }
}

fn library_error_card(ui: &mut egui::Ui, error: &str, actions: &mut Vec<Action>) {
    egui::Frame::new()
        .fill(theme::SURFACE)
        .stroke(Stroke::new(1.0, Color32::from_rgb(94, 48, 57)))
        .corner_radius(14)
        .inner_margin(egui::Margin::same(18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(icon::WARNING_CIRCLE)
                        .size(26.0)
                        .color(theme::DANGER),
                );
                let text_width = (ui.available_width() - 140.0).max(140.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(text_width, 44.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(RichText::new("Library unavailable").size(15.0).strong());
                        ui.add(
                            egui::Label::new(
                                RichText::new(error).size(12.0).color(theme::TEXT_MUTED),
                            )
                            .truncate(),
                        );
                    },
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if surface_button(ui, "Retry", icon::ARROW_CLOCKWISE).clicked() {
                        actions.push(Action::RetryLibrary);
                    }
                });
            });
        });
}

fn status_pill(ui: &egui::Ui, stage: Rect, text: &str, color: Color32) {
    let painter = ui.painter();
    let pos = stage.left_top() + vec2(14.0, 14.0);
    let galley = painter.layout_no_wrap(
        text.to_owned(),
        FontId::new(10.5, FontFamily::Proportional),
        color,
    );
    let rect = Rect::from_min_size(pos, vec2(galley.size().x + 18.0, galley.size().y + 10.0));
    painter.rect_filled(rect, 7.0, Color32::from_rgba_unmultiplied(7, 9, 12, 210));
    painter.galley(rect.center() - galley.size() * 0.5, galley, color);
}

fn loading_overlay(ui: &mut egui::Ui, stage: Rect, title: &str) {
    let card = Rect::from_center_size(stage.center(), vec2(380.0, 108.0));
    ui.painter()
        .rect_filled(card, 14.0, Color32::from_rgba_unmultiplied(14, 17, 23, 245));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_center_size(
                card.center(),
                vec2(card.width() - 32.0, card.height()),
            ))
            .layout(Layout::top_down(Align::Center)),
    );
    child.add_space(18.0);
    child.add(egui::Spinner::new().size(28.0).color(theme::ACCENT));
    child.add_space(8.0);
    child.add(
        egui::Label::new(
            RichText::new(format!("Opening {title}…"))
                .size(12.5)
                .color(theme::TEXT_MUTED),
        )
        .truncate(),
    );
    ui.ctx().request_repaint_after(Duration::from_millis(60));
}

fn ended_overlay(
    ui: &mut egui::Ui,
    stage: Rect,
    snapshot: &PlayerSnapshot,
    next_title: Option<&str>,
    next_index: Option<usize>,
    actions: &mut Vec<Action>,
) {
    let has_next = next_title.is_some() && next_index.is_some();
    let card_size = if has_next {
        vec2(420.0, 200.0)
    } else {
        vec2(380.0, 172.0)
    };
    let card = Rect::from_center_size(stage.center(), card_size);
    ui.painter()
        .rect_filled(card, 16.0, Color32::from_rgba_unmultiplied(14, 17, 23, 246));
    ui.painter().rect_stroke(
        card,
        16.0,
        Stroke::new(1.0, theme::BORDER),
        egui::StrokeKind::Inside,
    );
    let inner_width = card.width() - 40.0;
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_center_size(
                card.center(),
                vec2(inner_width, card.height()),
            ))
            .layout(Layout::top_down(Align::Center)),
    );
    child.add_space(20.0);
    child.label(
        RichText::new(icon::CHECK_CIRCLE)
            .size(28.0)
            .color(theme::SUCCESS),
    );
    child.add_space(2.0);
    child.label(RichText::new("Playback finished").size(18.0).strong());
    child.add_space(2.0);

    if let (Some(title), Some(index)) = (next_title, next_index) {
        child.add(
            egui::Label::new(
                RichText::new(format!("Up next: {title}"))
                    .size(12.5)
                    .color(theme::TEXT_MUTED),
            )
            .truncate(),
        );
        child.add_space(10.0);
        child.horizontal(|ui| {
            let buttons_width = 236.0;
            ui.add_space(((inner_width - buttons_width) * 0.5).max(0.0));
            if accent_button(ui, "Play now", icon::PLAY).clicked() {
                actions.push(Action::PlayQueueIndex(index));
            }
            if surface_button(ui, "Replay", icon::ARROW_CLOCKWISE).clicked() {
                actions.push(Action::Replay { from_start: true });
            }
        });
    } else {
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
            actions.push(Action::Replay { from_start: true });
        }
    }
}

fn error_overlay(
    ui: &mut egui::Ui,
    stage: Rect,
    snapshot: &PlayerSnapshot,
    actions: &mut Vec<Action>,
) {
    let card = Rect::from_center_size(stage.center(), vec2(520.0, 218.0));
    ui.painter()
        .rect_filled(card, 16.0, Color32::from_rgba_unmultiplied(23, 14, 17, 246));
    ui.painter().rect_stroke(
        card,
        16.0,
        Stroke::new(1.0, Color32::from_rgb(94, 48, 57)),
        egui::StrokeKind::Inside,
    );
    let inner_width = card.width() - 56.0;
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_center_size(
                card.center(),
                vec2(inner_width, card.height()),
            ))
            .layout(Layout::top_down(Align::Center)),
    );
    child.add_space(20.0);
    child.label(
        RichText::new(icon::WARNING_CIRCLE)
            .size(28.0)
            .color(theme::DANGER),
    );
    child.add_space(2.0);
    child.label(RichText::new("Couldn't play this file").size(18.0).strong());
    child.add_space(4.0);
    child.add_sized(
        [inner_width - 24.0, 40.0],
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
    child.add_space(10.0);
    child.horizontal(|ui| {
        let gap = ((inner_width - (ui.spacing().item_spacing.x + 140.0 + 180.0).max(0.0) - 320.0)
            * 0.5)
            .max(0.0);
        let _ = gap;
        ui.add_space(0.0);
        if accent_button(ui, "Try again", icon::ARROW_CLOCKWISE).clicked() {
            actions.push(Action::Replay { from_start: false });
        }
        if surface_button(ui, "Open another file", icon::FOLDER_OPEN).clicked() {
            actions.push(Action::OpenFileDialog);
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

/// Mixer gain as decibels (or `-∞` at silence), matching how audio apps label faders.
fn gain_label(gain: f32) -> String {
    if gain <= 0.0005 {
        "-∞ dB".to_owned()
    } else {
        let db = 20.0 * gain.log10();
        if db.abs() < 0.05 {
            "0 dB".to_owned()
        } else if db > 0.0 {
            format!("+{db:.1} dB")
        } else {
            format!("{db:.1} dB")
        }
    }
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

    #[test]
    fn truncates_long_names() {
        assert_eq!(truncate_chars("short", 10), "short");
        assert_eq!(truncate_chars("abcdef", 4), "abc…");
    }
}
