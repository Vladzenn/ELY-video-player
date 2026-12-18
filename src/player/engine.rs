//! High-level libmpv player state and commands.
//!
//! All mpv calls are made from the UI thread. mpv's wakeup callback asks egui
//! for a repaint and [`Player::pump`] drains the event queue without blocking.

use std::collections::VecDeque;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::Arc;

use eframe::egui;

use super::ffi::{
    MPV_END_FILE_REASON_EOF, MPV_END_FILE_REASON_ERROR, MPV_EVENT_AUDIO_RECONFIG,
    MPV_EVENT_END_FILE, MPV_EVENT_FILE_LOADED, MPV_EVENT_LOG_MESSAGE, MPV_EVENT_NONE,
    MPV_EVENT_PROPERTY_CHANGE, MPV_EVENT_SHUTDOWN, MPV_EVENT_START_FILE, MPV_EVENT_VIDEO_RECONFIG,
    MPV_FORMAT_DOUBLE, MPV_FORMAT_FLAG, MPV_FORMAT_INT64, MPV_FORMAT_NODE, MPV_FORMAT_STRING,
    MpvApi, MpvEvent, MpvEventEndFile, MpvEventLogMessage, MpvEventProperty, MpvHandle, MpvNode,
    MpvNodeUnion, MpvValue, WakeupFn, cstring, node_to_value,
};
use super::mixer::{AudioMix, TrackMix};

/// Options applied before `mpv_initialize`.
const BASE_OPTIONS: &[(&str, &str)] = &[
    ("vo", "libmpv"),
    ("idle", "yes"),
    ("keep-open", "no"),
    ("force-window", "no"),
    ("hwdec", "auto-safe"),
    ("osc", "no"),
    ("osd-level", "0"),
    ("input-default-bindings", "no"),
    ("input-vo-keyboard", "no"),
    ("config", "no"),
    ("load-scripts", "no"),
    ("terminal", "no"),
    ("audio-client-name", "ELY Video Player"),
    ("title", "ELY Video Player"),
    ("volume-max", "130"),
    ("save-position-on-quit", "no"),
    ("screenshot-format", "png"),
    ("sub-auto", "fuzzy"),
];

/// Properties observed for asynchronous state updates.
const OBSERVED_PROPERTIES: &[(&str, c_int)] = &[
    ("pause", MPV_FORMAT_FLAG),
    ("time-pos", MPV_FORMAT_DOUBLE),
    ("duration", MPV_FORMAT_DOUBLE),
    ("volume", MPV_FORMAT_DOUBLE),
    ("mute", MPV_FORMAT_FLAG),
    ("speed", MPV_FORMAT_DOUBLE),
    ("media-title", MPV_FORMAT_STRING),
    ("dwidth", MPV_FORMAT_INT64),
    ("dheight", MPV_FORMAT_INT64),
    ("paused-for-cache", MPV_FORMAT_FLAG),
    ("seekable", MPV_FORMAT_FLAG),
    ("track-list", MPV_FORMAT_NODE),
];

const MAX_LOG_LINES: usize = 80;

/// A media track as reported by mpv's `track-list` property.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackInfo {
    pub id: i64,
    pub kind: String,
    pub title: Option<String>,
    pub language: Option<String>,
    pub codec: Option<String>,
    pub selected: bool,
    pub external: bool,
    pub default: bool,
    pub albumart: bool,
    pub audio_channels: Option<i64>,
    pub external_filename: Option<String>,
}

impl TrackInfo {
    /// Human-friendly label for track pickers and the multitrack mixer UI.
    pub fn display_label(&self) -> String {
        if let Some(title) = self.title.as_deref().filter(|t| !t.trim().is_empty()) {
            return title.trim().to_owned();
        }
        if let Some(lang) = self.language.as_deref().filter(|l| !l.trim().is_empty()) {
            return match self.kind.as_str() {
                "audio" => format!("{} (track {})", lang.to_uppercase(), self.id),
                "sub" | "subtitle" => format!("{} (track {})", lang.to_uppercase(), self.id),
                _ => format!("{} (track {})", lang.to_uppercase(), self.id),
            };
        }
        match self.kind.as_str() {
            "audio" => format!("Audio track {}", self.id),
            "video" => format!("Video track {}", self.id),
            "sub" | "subtitle" => format!("Subtitle track {}", self.id),
            other => format!("{other} track {}", self.id),
        }
    }
}

/// Coarse playback phase derived from the raw player fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackPhase {
    Idle,
    Loading,
    Playing,
    Paused,
    Ended,
    Error,
}

/// Owned snapshot of player state consumed by the UI.
#[derive(Debug, Clone)]
pub struct PlayerSnapshot {
    pub current_file: Option<PathBuf>,
    pub media_title: Option<String>,
    pub loading: bool,
    pub paused: bool,
    pub time_pos: Option<f64>,
    pub duration: Option<f64>,
    pub volume: f64,
    pub mute: bool,
    pub speed: f64,
    pub ended: bool,
    pub error: Option<String>,
    pub paused_for_cache: bool,
    pub seekable: bool,
    pub video_width: Option<u32>,
    pub video_height: Option<u32>,
    pub tracks: Vec<TrackInfo>,
    /// Multitrack audio configuration for the current file.
    pub audio_mix: AudioMix,
    /// `lavfi-complex` errors reported by mpv while applying the mix.
    pub mix_error: Option<String>,
}

impl Default for PlayerSnapshot {
    fn default() -> Self {
        Self {
            current_file: None,
            media_title: None,
            loading: false,
            paused: false,
            time_pos: None,
            duration: None,
            volume: 100.0,
            mute: false,
            speed: 1.0,
            ended: false,
            error: None,
            paused_for_cache: false,
            seekable: true,
            video_width: None,
            video_height: None,
            tracks: Vec::new(),
            audio_mix: AudioMix::default(),
            mix_error: None,
        }
    }
}

impl PlayerSnapshot {
    pub fn phase(&self) -> PlaybackPhase {
        if self.error.is_some() {
            PlaybackPhase::Error
        } else if self.current_file.is_none() {
            PlaybackPhase::Idle
        } else if self.loading {
            PlaybackPhase::Loading
        } else if self.ended {
            PlaybackPhase::Ended
        } else if self.paused {
            PlaybackPhase::Paused
        } else {
            PlaybackPhase::Playing
        }
    }

    pub fn has_video(&self) -> bool {
        self.video_width.is_some_and(|w| w > 0) && self.video_height.is_some_and(|h| h > 0)
    }

    pub fn progress(&self) -> f64 {
        let position = self.time_pos.unwrap_or(0.0).max(0.0);
        match self.duration {
            Some(duration) if duration > 0.0 => (position / duration).clamp(0.0, 1.0),
            _ => 0.0,
        }
    }

    pub fn audio_tracks(&self) -> Vec<&TrackInfo> {
        self.tracks
            .iter()
            .filter(|track| track.kind == "audio")
            .collect()
    }

    /// Subtitle tracks offered by the current file, embedded or external.
    pub fn subtitle_tracks(&self) -> Vec<&TrackInfo> {
        self.tracks
            .iter()
            .filter(|track| track.kind == "sub" || track.kind == "subtitle")
            .collect()
    }

    /// The subtitle track currently selected, if captions are on.
    pub fn selected_subtitle(&self) -> Option<&TrackInfo> {
        self.tracks
            .iter()
            .find(|track| (track.kind == "sub" || track.kind == "subtitle") && track.selected)
    }
}

struct Wake {
    egui_ctx: egui::Context,
}

unsafe extern "C" fn wakeup_callback(cb_ctx: *mut c_void) {
    if cb_ctx.is_null() {
        return;
    }
    // SAFETY: cb_ctx points to `Player::wake`, which outlives the callback because
    // Drop unregisters the callback before dropping the Arc.
    let wake = unsafe { &*(cb_ctx as *const Wake) };
    wake.egui_ctx.request_repaint();
}

/// A live libmpv player handle and its cached UI state.
pub struct Player {
    api: Arc<MpvApi>,
    handle: MpvHandle,
    wake: Arc<Wake>,
    snapshot: PlayerSnapshot,
    pending_seek: Option<f64>,
    logs: VecDeque<String>,
    shutdown: bool,
    /// Mix queued by the caller, applied once the file's tracks are known.
    pending_mix: Option<AudioMix>,
    /// The graph currently set on mpv; empty when normal track selection applies.
    applied_graph: String,
}

impl Player {
    /// Creates the player with the standard ELY options.
    pub fn new(egui_ctx: egui::Context) -> Result<Self, String> {
        Self::with_extra_options(egui_ctx, &[])
    }

    /// Creates the player, appending `extra_options` after the standard options.
    /// Useful for tests (`ao=null`) and future advanced settings.
    pub fn with_extra_options(
        egui_ctx: egui::Context,
        extra_options: &[(&str, &str)],
    ) -> Result<Self, String> {
        let api = Arc::new(MpvApi::load()?);
        // SAFETY: mpv_create has no preconditions and returns NULL on OOM.
        let handle = unsafe { (api.create)() };
        if handle.is_null() {
            return Err("mpv_create returned a null handle".to_owned());
        }

        let wake = Arc::new(Wake { egui_ctx });
        let mut player = Self {
            api,
            handle,
            wake,
            snapshot: PlayerSnapshot::default(),
            pending_seek: None,
            logs: VecDeque::new(),
            shutdown: false,
            pending_mix: None,
            applied_graph: String::new(),
        };

        player.configure(extra_options)?;
        Ok(player)
    }

    fn configure(&mut self, extra_options: &[(&str, &str)]) -> Result<(), String> {
        for (name, value) in BASE_OPTIONS.iter().chain(extra_options.iter()) {
            self.set_option(name, value)?;
        }

        // SAFETY: handle is a valid, uninitialized mpv handle.
        let rc = unsafe { (self.api.initialize)(self.handle) };
        if rc < 0 {
            return Err(format!(
                "Could not initialize libmpv: {}",
                self.api.error_string(rc)
            ));
        }

        // SAFETY: callback context is kept alive by `self.wake` until Drop.
        unsafe {
            (self.api.set_wakeup_callback)(
                self.handle,
                Some(wakeup_callback as WakeupFn),
                Arc::as_ptr(&self.wake) as *mut c_void,
            );
        }

        let level = cstring("warn")?;
        // SAFETY: handle initialized; level is a valid C string for the call.
        unsafe {
            (self.api.request_log_messages)(self.handle, level.as_ptr());
        }

        for (name, format) in OBSERVED_PROPERTIES {
            let name_c = cstring(name)?;
            // SAFETY: handle initialized, name is a valid property name.
            let rc =
                unsafe { (self.api.observe_property)(self.handle, 0, name_c.as_ptr(), *format) };
            if rc < 0 {
                // Non-fatal: an mpv build may lack an optional property.
                self.push_log(format!(
                    "observe {name} failed: {}",
                    self.api.error_string(rc)
                ));
            }
        }

        Ok(())
    }

    pub fn api(&self) -> &Arc<MpvApi> {
        &self.api
    }

    /// Raw handle for creating the render context; the caller must not destroy it.
    pub fn raw_handle(&self) -> MpvHandle {
        self.handle
    }

    pub fn snapshot(&self) -> &PlayerSnapshot {
        &self.snapshot
    }

    pub fn is_shutdown(&self) -> bool {
        self.shutdown
    }

    pub fn recent_logs(&self) -> impl Iterator<Item = &str> {
        self.logs.iter().map(String::as_str)
    }

    #[allow(clippy::unnecessary_cast)] // c_ulong is u32 on Windows and u64 elsewhere.
    pub fn client_api_version(&self) -> (u32, u32) {
        // SAFETY: symbol has no preconditions and returns a packed version number.
        let version = unsafe { (self.api.client_api_version)() };
        ((version >> 16) as u32, (version & 0xffff) as u32)
    }

    /// Loads `path`, replacing whatever is currently playing.
    pub fn open(&mut self, path: &Path) -> Result<(), String> {
        self.open_at(path, None)
    }

    /// Loads `path` and seeks to `start` seconds once the file is ready.
    pub fn open_at(&mut self, path: &Path, start: Option<f64>) -> Result<(), String> {
        let path_str = path.to_string_lossy().into_owned();
        if let Err(error) = self.command(&["loadfile", &path_str, "replace"]) {
            self.snapshot.error = Some(error.clone());
            return Err(error);
        }

        let display_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path_str.clone());
        let start = start.map(|s| s.max(0.0));
        self.snapshot.current_file = Some(path.to_path_buf());
        self.snapshot.media_title = Some(display_name);
        self.snapshot.loading = true;
        self.snapshot.paused = false;
        self.snapshot.ended = false;
        self.snapshot.error = None;
        self.snapshot.time_pos = Some(start.unwrap_or(0.0));
        self.snapshot.duration = None;
        self.snapshot.paused_for_cache = false;
        self.snapshot.seekable = true;
        self.snapshot.video_width = None;
        self.snapshot.video_height = None;
        self.snapshot.tracks.clear();
        self.pending_seek = start;

        // A previous pause state would otherwise carry over to the new file.
        let _ = self.set_property_flag("pause", false);
        // Let the new file pick its own default/auto subtitle track.
        let _ = self.set_property_string("sid", "auto");
        // Drop the old graph; a queued mix is applied once the new tracks exist.
        self.clear_audio_mix_state();
        Ok(())
    }

    /// Reloads the current file from the beginning.
    pub fn replay(&mut self) -> Result<(), String> {
        let Some(path) = self.snapshot.current_file.clone() else {
            return Ok(());
        };
        self.open(&path)
    }

    /// Queues or applies a multitrack mix. Returns the mix actually in effect.
    ///
    /// The mix is applied immediately when the file's tracks are known; otherwise
    /// it is held until `MPV_EVENT_FILE_LOADED`, so opening a file and choosing a
    /// mix in the same frame works.
    pub fn set_audio_mix(&mut self, mix: AudioMix) -> AudioMix {
        // Keep only tracks this file actually has, in the file's track order.
        let available = self.audio_track_ids();
        let filtered: Vec<TrackMix> = if available.is_empty() {
            mix.tracks
        } else {
            let mut tracks: Vec<TrackMix> = self
                .snapshot
                .tracks
                .iter()
                .filter(|track| track.kind == "audio")
                .filter_map(|track| {
                    mix.tracks
                        .iter()
                        .find(|entry| entry.id == track.id)
                        .copied()
                })
                .collect();
            if tracks.is_empty() {
                tracks = mix.tracks;
            }
            tracks
        };
        let mix = AudioMix::new(filtered);
        self.snapshot.mix_error = None;

        if self.snapshot.loading || self.snapshot.tracks.is_empty() {
            self.pending_mix = Some(mix.clone());
            self.snapshot.audio_mix = mix.clone();
            return mix;
        }

        self.pending_mix = None;
        let mix = self.apply_mix(mix);
        self.snapshot.audio_mix = mix.clone();
        mix
    }

    /// Turns the mixer off and restores mpv's own audio track selection.
    pub fn reset_audio_mix(&mut self) {
        self.pending_mix = Some(AudioMix::default());
        self.applied_graph.clear();
        self.snapshot.audio_mix = AudioMix::default();
        self.snapshot.mix_error = None;
        let _ = self.set_property_string("lavfi-complex", "");
    }

    /// The mix currently in effect, for seeding the per-file UI state.
    pub fn audio_mix(&self) -> &AudioMix {
        &self.snapshot.audio_mix
    }

    /// Adds an external audio file as an extra track (commentary, a second
    /// recording, a dub). The mixer can then include it in the simultaneous mix.
    pub fn add_audio_track(&mut self, path: &Path, title: Option<&str>) -> Result<(), String> {
        let path_str = path.to_string_lossy().into_owned();
        let title = title
            .map(ToOwned::to_owned)
            .or_else(|| {
                path.file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "Audio track".to_owned());
        self.command(&["audio-add", &path_str, "select", &title, "und"])?;
        Ok(())
    }

    /// Selects subtitle track `id`, or turns captions off with `None`.
    ///
    /// mpv renders the chosen track into the video frame.
    pub fn set_subtitle_track(&mut self, id: Option<i64>) -> Result<(), String> {
        let result = match id {
            Some(id) => self.set_property_string("sid", &id.to_string()),
            None => self.set_property_string("sid", "no"),
        };
        result?;
        // Reflect the choice immediately; the observed `track-list` confirms it.
        for track in &mut self.snapshot.tracks {
            if track.kind == "sub" || track.kind == "subtitle" {
                track.selected = Some(track.id) == id;
            }
        }
        Ok(())
    }

    /// Adds an external subtitle file and selects it as the active track.
    pub fn add_subtitle_file(&mut self, path: &Path) -> Result<(), String> {
        let path_str = path.to_string_lossy().into_owned();
        self.command(&["sub-add", &path_str, "select"])?;
        self.refresh_metadata();
        Ok(())
    }

    fn audio_track_ids(&self) -> Vec<i64> {
        self.snapshot
            .tracks
            .iter()
            .filter(|track| track.kind == "audio")
            .map(|track| track.id)
            .collect()
    }

    /// Sets (or clears) `lavfi-complex` to match `mix`, verifying the ids first.
    fn apply_mix(&mut self, mut mix: AudioMix) -> AudioMix {
        let available = self.audio_track_ids();
        if !available.is_empty() {
            mix.tracks.retain(|track| available.contains(&track.id));
        }
        if mix.tracks.is_empty() {
            self.applied_graph.clear();
            let _ = self.set_property_string("lavfi-complex", "");
            return mix;
        }

        let Some(graph) = mix.graph() else {
            self.applied_graph.clear();
            let _ = self.set_property_string("lavfi-complex", "");
            return mix;
        };

        match self.set_property_string("lavfi-complex", &graph) {
            Ok(()) => {
                self.applied_graph = graph;
                self.snapshot.mix_error = None;
            }
            Err(error) => {
                // Fall back to ordinary playback so audio keeps working.
                self.applied_graph.clear();
                let _ = self.set_property_string("lavfi-complex", "");
                self.snapshot.mix_error = Some(error.clone());
                self.push_log(format!("audio mix rejected: {error}"));
            }
        }
        mix
    }

    /// Applies a queued mix once `MPV_EVENT_FILE_LOADED` reports the new tracks.
    fn flush_pending_mix(&mut self) {
        let Some(mix) = self.pending_mix.take() else {
            return;
        };
        let mix = self.apply_mix(mix);
        self.snapshot.audio_mix = mix;
    }

    /// mpv drops `lavfi-complex` when the audio output is reconfigured. Since one of
    /// our own graph changes triggers that event, remember the graph we set so the
    /// mix is restored without fighting the player in a loop.
    fn reapply_mix_after_track_change(&mut self) {
        if self.pending_mix.is_some() || self.applied_graph.is_empty() {
            return;
        }
        if self.get_property_string("lavfi-complex").is_none() {
            let graph = self.applied_graph.clone();
            if self.set_property_string("lavfi-complex", &graph).is_err() {
                self.applied_graph.clear();
            }
        }
    }

    fn clear_audio_mix_state(&mut self) {
        self.pending_mix = None;
        self.applied_graph.clear();
        self.snapshot.audio_mix = AudioMix::default();
        self.snapshot.mix_error = None;
        let _ = self.set_property_string("lavfi-complex", "");
    }

    pub fn stop(&mut self) {
        let _ = self.command(&["stop"]);
        self.snapshot.current_file = None;
        self.snapshot.media_title = None;
        self.snapshot.loading = false;
        self.snapshot.paused = false;
        self.snapshot.ended = false;
        self.snapshot.error = None;
        self.snapshot.time_pos = None;
        self.snapshot.duration = None;
        self.snapshot.paused_for_cache = false;
        self.snapshot.video_width = None;
        self.snapshot.video_height = None;
        self.snapshot.tracks.clear();
        self.pending_seek = None;
        self.clear_audio_mix_state();
    }

    pub fn toggle_pause(&mut self) {
        let phase = self.snapshot.phase();
        match phase {
            PlaybackPhase::Ended | PlaybackPhase::Error => {
                let _ = self.replay();
            }
            PlaybackPhase::Playing | PlaybackPhase::Paused | PlaybackPhase::Loading => {
                let target = !self.snapshot.paused;
                if self.set_property_flag("pause", target).is_ok() {
                    self.snapshot.paused = target;
                }
            }
            PlaybackPhase::Idle => {}
        }
    }

    pub fn set_paused(&mut self, paused: bool) {
        if self.snapshot.current_file.is_none() || self.snapshot.error.is_some() {
            return;
        }
        if self.set_property_flag("pause", paused).is_ok() {
            self.snapshot.paused = paused;
        }
    }

    /// Seeks to an absolute position in seconds. Seeking back from the ended state
    /// reloads the file at that position.
    pub fn seek_absolute(&mut self, seconds: f64) {
        let target = self.clamp_time(seconds);
        if self.snapshot.current_file.is_none() {
            return;
        }
        if self.snapshot.ended || self.snapshot.error.is_some() {
            if let Some(path) = self.snapshot.current_file.clone() {
                let _ = self.open_at(&path, Some(target));
            }
            return;
        }
        if self.snapshot.loading {
            self.pending_seek = Some(target);
            self.snapshot.time_pos = Some(target);
            return;
        }
        let target_arg = format!("{target:.3}");
        if self
            .command(&["seek", &target_arg, "absolute+exact"])
            .is_ok()
        {
            self.snapshot.time_pos = Some(target);
            self.snapshot.ended = false;
        }
    }

    pub fn seek_by(&mut self, delta_seconds: f64) {
        let current = self.snapshot.time_pos.unwrap_or(0.0);
        self.seek_absolute(current + delta_seconds);
    }

    fn clamp_time(&self, seconds: f64) -> f64 {
        let max = self.snapshot.duration.unwrap_or(f64::MAX).max(0.0);
        seconds.clamp(0.0, max)
    }

    pub fn set_volume(&mut self, volume: f64) {
        let volume = volume.clamp(0.0, 130.0);
        if self.set_property_double("volume", volume).is_ok() {
            self.snapshot.volume = volume;
        }
    }

    pub fn adjust_volume(&mut self, delta: f64) {
        self.set_volume(self.snapshot.volume + delta);
    }

    pub fn toggle_mute(&mut self) {
        let target = !self.snapshot.mute;
        if self.set_property_flag("mute", target).is_ok() {
            self.snapshot.mute = target;
        }
    }

    pub fn set_speed(&mut self, speed: f64) {
        let speed = speed.clamp(0.1, 4.0);
        if self.set_property_double("speed", speed).is_ok() {
            self.snapshot.speed = speed;
        }
    }

    pub fn adjust_speed(&mut self, delta: f64) {
        let next = ((self.snapshot.speed + delta) * 100.0).round() / 100.0;
        self.set_speed(next);
    }

    /// Drains all queued mpv events, updating the cached snapshot.
    pub fn pump(&mut self) {
        if self.handle.is_null() {
            return;
        }
        // Bound the work per UI frame so a flood of log events cannot stall the UI.
        for _ in 0..4096 {
            // SAFETY: handle is valid; timeout 0 returns immediately.
            let event_ptr = unsafe { (self.api.wait_event)(self.handle, 0.0) };
            if event_ptr.is_null() {
                break;
            }
            // SAFETY: mpv owns the event and keeps it valid until the next wait_event call.
            // We copy anything we need before calling back into mpv.
            let event = unsafe { &*event_ptr };
            if event.event_id == MPV_EVENT_NONE {
                break;
            }
            self.handle_event(event);
            if self.shutdown {
                break;
            }
        }
    }

    fn handle_event(&mut self, event: &MpvEvent) {
        match event.event_id {
            MPV_EVENT_PROPERTY_CHANGE => self.handle_property_change(event),
            MPV_EVENT_START_FILE => {
                self.snapshot.loading = true;
                self.snapshot.ended = false;
            }
            MPV_EVENT_FILE_LOADED => {
                self.snapshot.loading = false;
                self.snapshot.ended = false;
                self.snapshot.error = None;
                self.refresh_metadata();
                if let Some(target) = self.pending_seek.take() {
                    let target = self.clamp_time(target);
                    if target > 0.01 {
                        let arg = format!("{target:.3}");
                        let _ = self.command(&["seek", &arg, "absolute+exact"]);
                    }
                }
                self.flush_pending_mix();
            }
            MPV_EVENT_END_FILE => self.handle_end_file(event),
            MPV_EVENT_VIDEO_RECONFIG => self.refresh_metadata(),
            MPV_EVENT_AUDIO_RECONFIG => {
                self.refresh_metadata();
                self.reapply_mix_after_track_change();
            }
            MPV_EVENT_LOG_MESSAGE => self.handle_log_message(event),
            MPV_EVENT_SHUTDOWN => {
                self.shutdown = true;
            }
            _ => {}
        }
    }

    fn handle_property_change(&mut self, event: &MpvEvent) {
        if event.data.is_null() {
            return;
        }
        // SAFETY: for PROPERTY_CHANGE, data points to mpv_event_property.
        let prop = unsafe { &*(event.data as *const MpvEventProperty) };
        if prop.name.is_null() {
            return;
        }
        // SAFETY: name is a NUL-terminated string owned by mpv for this event.
        let name = unsafe { CStr::from_ptr(prop.name) }.to_string_lossy();
        let name = name.as_ref();

        match name {
            "pause" => {
                if let Some(value) = read_flag(prop) {
                    self.snapshot.paused = value;
                }
            }
            "time-pos" => {
                if let Some(value) = read_double(prop) {
                    self.snapshot.time_pos = Some(value);
                } else if self.snapshot.current_file.is_none() {
                    self.snapshot.time_pos = None;
                }
            }
            "duration" => {
                self.snapshot.duration = read_double(prop).filter(|value| *value > 0.0);
            }
            "volume" => {
                if let Some(value) = read_double(prop) {
                    self.snapshot.volume = value.clamp(0.0, 130.0);
                }
            }
            "mute" => {
                if let Some(value) = read_flag(prop) {
                    self.snapshot.mute = value;
                }
            }
            "speed" => {
                if let Some(value) = read_double(prop) {
                    self.snapshot.speed = value;
                }
            }
            "media-title" => {
                if let Some(value) = read_string(prop).filter(|value| !value.is_empty()) {
                    self.snapshot.media_title = Some(value);
                }
            }
            "dwidth" => {
                if let Some(width) = read_i64(prop)
                    .and_then(|v| u32::try_from(v).ok())
                    .filter(|v| *v > 0)
                {
                    self.snapshot.video_width = Some(width);
                }
            }
            "dheight" => {
                if let Some(height) = read_i64(prop)
                    .and_then(|v| u32::try_from(v).ok())
                    .filter(|v| *v > 0)
                {
                    self.snapshot.video_height = Some(height);
                }
            }
            "paused-for-cache" => {
                if let Some(value) = read_flag(prop) {
                    self.snapshot.paused_for_cache = value;
                }
            }
            "seekable" => {
                if let Some(value) = read_flag(prop) {
                    self.snapshot.seekable = value;
                }
            }
            "track-list" if prop.format == MPV_FORMAT_NODE && !prop.data.is_null() => {
                // SAFETY: mpv passes a valid mpv_node for node-format properties.
                let node = unsafe { &*(prop.data as *const MpvNode) };
                // SAFETY: node is valid until the next wait_event call.
                let value = unsafe { node_to_value(node) };
                self.snapshot.tracks = parse_tracks(&value);
            }
            _ => {}
        }
    }

    fn handle_end_file(&mut self, event: &MpvEvent) {
        if event.data.is_null() {
            return;
        }
        // SAFETY: for END_FILE, data points to mpv_event_end_file.
        let end = unsafe { &*(event.data as *const MpvEventEndFile) };
        match end.reason {
            MPV_END_FILE_REASON_EOF => {
                self.snapshot.loading = false;
                self.snapshot.ended = true;
                self.snapshot.paused = true;
                self.snapshot.paused_for_cache = false;
                if let Some(duration) = self.snapshot.duration {
                    self.snapshot.time_pos = Some(duration);
                }
            }
            MPV_END_FILE_REASON_ERROR => {
                self.snapshot.loading = false;
                self.snapshot.ended = false;
                self.snapshot.paused_for_cache = false;
                self.snapshot.error = Some(self.api.error_string(end.error));
            }
            _ => {
                // STOP is emitted while replacing a file; QUIT and REDIRECT need no action.
            }
        }
    }

    fn handle_log_message(&mut self, event: &MpvEvent) {
        if event.data.is_null() {
            return;
        }
        // SAFETY: for LOG_MESSAGE, data points to mpv_event_log_message.
        let log = unsafe { &*(event.data as *const MpvEventLogMessage) };
        let prefix = cstr_to_string(log.prefix);
        let level = cstr_to_string(log.level);
        let text = cstr_to_string(log.text);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let line = if prefix.is_empty() {
            format!("[{level}] {trimmed}")
        } else {
            format!("[{level}] {prefix}: {trimmed}")
        };
        self.push_log(line);
    }

    fn push_log(&mut self, line: String) {
        if self.logs.len() >= MAX_LOG_LINES {
            self.logs.pop_front();
        }
        self.logs.push_back(line);
    }

    /// Re-queries metadata that mpv does not expose through simple scalar observations.
    fn refresh_metadata(&mut self) {
        if let Ok(value) = self.get_node_property("track-list") {
            self.snapshot.tracks = parse_tracks(&value);
        }
        if let Ok(duration) = self.get_property_double("duration")
            && duration > 0.0
        {
            self.snapshot.duration = Some(duration);
        }
        match (
            self.get_property_i64("dwidth")
                .ok()
                .and_then(|v| u32::try_from(v).ok()),
            self.get_property_i64("dheight")
                .ok()
                .and_then(|v| u32::try_from(v).ok()),
        ) {
            (Some(width), Some(height)) if width > 0 && height > 0 => {
                self.snapshot.video_width = Some(width);
                self.snapshot.video_height = Some(height);
            }
            _ => {}
        }
    }

    fn set_option(&self, name: &str, value: &str) -> Result<(), String> {
        let name_c = cstring(name)?;
        let value_c = cstring(value)?;
        // SAFETY: handle is valid and both strings are NUL-terminated for the call.
        let rc =
            unsafe { (self.api.set_option_string)(self.handle, name_c.as_ptr(), value_c.as_ptr()) };
        if rc < 0 {
            return Err(format!(
                "Could not set mpv option {name}={value}: {}",
                self.api.error_string(rc)
            ));
        }
        Ok(())
    }

    fn command(&self, args: &[&str]) -> Result<(), String> {
        let owned: Vec<CString> = args
            .iter()
            .map(|arg| cstring(arg))
            .collect::<Result<_, _>>()?;
        let mut pointers: Vec<*const c_char> = owned.iter().map(|arg| arg.as_ptr()).collect();
        pointers.push(null_mut());
        // SAFETY: handle is valid and pointers is a NULL-terminated argv array that
        // outlives the call.
        let rc = unsafe { (self.api.command)(self.handle, pointers.as_ptr()) };
        if rc < 0 {
            return Err(format!(
                "mpv command `{}` failed: {}",
                args.join(" "),
                self.api.error_string(rc)
            ));
        }
        Ok(())
    }

    fn set_property_flag(&self, name: &str, value: bool) -> Result<(), String> {
        let name_c = cstring(name)?;
        let mut flag: c_int = c_int::from(value);
        // SAFETY: flag is a valid int for MPV_FORMAT_FLAG and outlives the call.
        let rc = unsafe {
            (self.api.set_property)(
                self.handle,
                name_c.as_ptr(),
                MPV_FORMAT_FLAG,
                (&mut flag as *mut c_int).cast::<c_void>(),
            )
        };
        self.check_property_result(name, rc)
    }

    fn set_property_double(&self, name: &str, value: f64) -> Result<(), String> {
        let name_c = cstring(name)?;
        let mut number = value;
        // SAFETY: number is a valid double for MPV_FORMAT_DOUBLE and outlives the call.
        let rc = unsafe {
            (self.api.set_property)(
                self.handle,
                name_c.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&mut number as *mut f64).cast::<c_void>(),
            )
        };
        self.check_property_result(name, rc)
    }

    fn set_property_string(&self, name: &str, value: &str) -> Result<(), String> {
        let name_c = cstring(name)?;
        let value_c = cstring(value)?;
        // SAFETY: both strings are NUL-terminated and outlive the call.
        let rc = unsafe {
            (self.api.set_property_string)(self.handle, name_c.as_ptr(), value_c.as_ptr())
        };
        self.check_property_result(name, rc)
    }

    fn check_property_result(&self, name: &str, rc: c_int) -> Result<(), String> {
        if rc < 0 {
            Err(format!(
                "Could not set mpv property {name}: {}",
                self.api.error_string(rc)
            ))
        } else {
            Ok(())
        }
    }

    fn get_property_double(&self, name: &str) -> Result<f64, String> {
        let name_c = cstring(name)?;
        let mut value: f64 = 0.0;
        // SAFETY: value is writable storage for MPV_FORMAT_DOUBLE.
        let rc = unsafe {
            (self.api.get_property)(
                self.handle,
                name_c.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&mut value as *mut f64).cast::<c_void>(),
            )
        };
        if rc < 0 {
            Err(self.api.error_string(rc))
        } else {
            Ok(value)
        }
    }

    fn get_property_i64(&self, name: &str) -> Result<i64, String> {
        let name_c = cstring(name)?;
        let mut value: i64 = 0;
        // SAFETY: value is writable storage for MPV_FORMAT_INT64.
        let rc = unsafe {
            (self.api.get_property)(
                self.handle,
                name_c.as_ptr(),
                MPV_FORMAT_INT64,
                (&mut value as *mut i64).cast::<c_void>(),
            )
        };
        if rc < 0 {
            Err(self.api.error_string(rc))
        } else {
            Ok(value)
        }
    }

    /// Reads a string property; `None` when unset or empty.
    fn get_property_string(&self, name: &str) -> Option<String> {
        let name_c = cstring(name).ok()?;
        // SAFETY: the returned pointer is allocated by mpv and freed with mpv_free.
        let ptr = unsafe { (self.api.get_property_string)(self.handle, name_c.as_ptr()) };
        if ptr.is_null() {
            return None;
        }
        // SAFETY: mpv returned a NUL-terminated string we now own.
        let text = unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned();
        unsafe { (self.api.free)(ptr.cast::<c_void>()) };
        let trimmed = text.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        }
    }

    fn get_node_property(&self, name: &str) -> Result<MpvValue, String> {
        let name_c = cstring(name)?;
        let mut node = MpvNode {
            u: MpvNodeUnion { int64: 0 },
            format: 0,
        };
        // SAFETY: node is writable storage for MPV_FORMAT_NODE; mpv fills it with
        // heap-allocated contents that are freed below.
        let rc = unsafe {
            (self.api.get_property)(
                self.handle,
                name_c.as_ptr(),
                MPV_FORMAT_NODE,
                (&mut node as *mut MpvNode).cast::<c_void>(),
            )
        };
        if rc < 0 {
            return Err(self.api.error_string(rc));
        }
        // SAFETY: mpv initialized node with the requested format.
        let value = unsafe { node_to_value(&node) };
        // SAFETY: node was filled by mpv_get_property and must be freed with this call.
        unsafe {
            (self.api.free_node_contents)(&mut node);
        }
        Ok(value)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        if self.handle.is_null() {
            return;
        }
        // SAFETY: unregister the wakeup callback before destroying the handle so mpv
        // cannot call into `self.wake` during teardown. Callers must free the render
        // context before dropping the Player.
        unsafe {
            (self.api.set_wakeup_callback)(self.handle, None, null_mut());
            (self.api.terminate_destroy)(self.handle);
        }
        self.handle = null_mut();
    }
}

/// Parses mpv's `track-list` node tree into owned, UI-friendly records.
pub fn parse_tracks(value: &MpvValue) -> Vec<TrackInfo> {
    let Some(entries) = value.as_array() else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|entry| {
            let kind = string_field(entry, "type")?;
            let id = int_field(entry, "id")?;
            Some(TrackInfo {
                id,
                kind,
                title: string_field(entry, "title"),
                language: string_field(entry, "lang"),
                codec: string_field(entry, "codec"),
                selected: bool_field(entry, "selected").unwrap_or(false),
                external: bool_field(entry, "external").unwrap_or(false),
                default: bool_field(entry, "default").unwrap_or(false),
                albumart: bool_field(entry, "albumart").unwrap_or(false),
                audio_channels: int_field(entry, "audio-channels"),
                external_filename: string_field(entry, "external-filename"),
            })
        })
        .collect()
}

fn string_field(value: &MpvValue, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(MpvValue::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(ToOwned::to_owned)
}

fn int_field(value: &MpvValue, key: &str) -> Option<i64> {
    value.get(key).and_then(MpvValue::as_i64)
}

fn bool_field(value: &MpvValue, key: &str) -> Option<bool> {
    value.get(key).and_then(MpvValue::as_bool)
}

fn cstr_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        // SAFETY: mpv event strings are NUL-terminated for the lifetime of the event.
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }
}

fn read_flag(prop: &MpvEventProperty) -> Option<bool> {
    if prop.format != MPV_FORMAT_FLAG || prop.data.is_null() {
        return None;
    }
    // SAFETY: for FLAG format, data points to an int.
    let value = unsafe { *(prop.data as *const c_int) };
    Some(value != 0)
}

fn read_double(prop: &MpvEventProperty) -> Option<f64> {
    if prop.format != MPV_FORMAT_DOUBLE || prop.data.is_null() {
        return None;
    }
    // SAFETY: for DOUBLE format, data points to a double.
    Some(unsafe { *(prop.data as *const f64) })
}

fn read_i64(prop: &MpvEventProperty) -> Option<i64> {
    if prop.format != MPV_FORMAT_INT64 || prop.data.is_null() {
        return None;
    }
    // SAFETY: for INT64 format, data points to an i64.
    Some(unsafe { *(prop.data as *const i64) })
}

fn read_string(prop: &MpvEventProperty) -> Option<String> {
    if prop.format != MPV_FORMAT_STRING || prop.data.is_null() {
        return None;
    }
    // SAFETY: for STRING format, data points to a `char *` owned by mpv.
    let ptr = unsafe { *(prop.data as *const *const c_char) };
    if ptr.is_null() {
        None
    } else {
        // SAFETY: pointer is a NUL-terminated string valid until the next wait_event.
        Some(
            unsafe { CStr::from_ptr(ptr) }
                .to_string_lossy()
                .into_owned(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(entries: &[(&str, MpvValue)]) -> MpvValue {
        MpvValue::Map(
            entries
                .iter()
                .map(|(key, value)| ((*key).to_owned(), value.clone()))
                .collect(),
        )
    }

    #[test]
    fn parses_track_list_into_tracks() {
        let node = MpvValue::Array(vec![
            map(&[
                ("id", MpvValue::Int(1)),
                ("type", MpvValue::String("video".to_owned())),
                ("codec", MpvValue::String("h264".to_owned())),
                ("selected", MpvValue::Flag(true)),
                ("default", MpvValue::Flag(true)),
            ]),
            map(&[
                ("id", MpvValue::Int(1)),
                ("type", MpvValue::String("audio".to_owned())),
                ("title", MpvValue::String("Track 1".to_owned())),
                ("lang", MpvValue::String("eng".to_owned())),
                ("selected", MpvValue::Flag(true)),
                ("audio-channels", MpvValue::Int(2)),
            ]),
            map(&[
                ("id", MpvValue::Int(2)),
                ("type", MpvValue::String("audio".to_owned())),
                ("lang", MpvValue::String("jpn".to_owned())),
                ("selected", MpvValue::Flag(false)),
                ("external", MpvValue::Flag(true)),
                (
                    "external-filename",
                    MpvValue::String("extra.flac".to_owned()),
                ),
            ]),
        ]);

        let tracks = parse_tracks(&node);
        assert_eq!(tracks.len(), 3);
        assert_eq!(tracks[0].kind, "video");
        assert!(tracks[0].selected);
        assert_eq!(tracks[1].display_label(), "Track 1");
        assert_eq!(tracks[1].audio_channels, Some(2));
        assert_eq!(tracks[2].display_label(), "JPN (track 2)");
        assert!(tracks[2].external);
        assert_eq!(tracks[2].external_filename.as_deref(), Some("extra.flac"));
    }

    #[test]
    fn reports_subtitle_tracks_and_selection() {
        let node = MpvValue::Array(vec![
            map(&[
                ("id", MpvValue::Int(1)),
                ("type", MpvValue::String("video".to_owned())),
                ("selected", MpvValue::Flag(true)),
            ]),
            map(&[
                ("id", MpvValue::Int(1)),
                ("type", MpvValue::String("audio".to_owned())),
                ("selected", MpvValue::Flag(true)),
            ]),
            map(&[
                ("id", MpvValue::Int(1)),
                ("type", MpvValue::String("sub".to_owned())),
                ("title", MpvValue::String("English".to_owned())),
                ("selected", MpvValue::Flag(true)),
                ("external", MpvValue::Flag(true)),
            ]),
            map(&[
                ("id", MpvValue::Int(2)),
                ("type", MpvValue::String("sub".to_owned())),
                ("lang", MpvValue::String("spa".to_owned())),
                ("selected", MpvValue::Flag(false)),
            ]),
        ]);
        let snapshot = PlayerSnapshot {
            tracks: parse_tracks(&node),
            ..PlayerSnapshot::default()
        };

        assert_eq!(snapshot.subtitle_tracks().len(), 2);
        let selected = snapshot.selected_subtitle().expect("subtitle selected");
        assert_eq!(selected.id, 1);
        assert_eq!(selected.display_label(), "English");
        assert!(selected.external);
        assert_eq!(
            snapshot.subtitle_tracks()[1].display_label(),
            "SPA (track 2)"
        );
        assert!(
            snapshot
                .audio_tracks()
                .iter()
                .all(|track| track.kind == "audio")
        );
    }

    #[test]
    fn phases_follow_snapshot_fields() {
        let mut snapshot = PlayerSnapshot::default();
        assert_eq!(snapshot.phase(), PlaybackPhase::Idle);

        snapshot.current_file = Some(PathBuf::from("clip.mp4"));
        snapshot.loading = true;
        assert_eq!(snapshot.phase(), PlaybackPhase::Loading);

        snapshot.loading = false;
        assert_eq!(snapshot.phase(), PlaybackPhase::Playing);

        snapshot.paused = true;
        assert_eq!(snapshot.phase(), PlaybackPhase::Paused);

        snapshot.paused = false;
        snapshot.ended = true;
        assert_eq!(snapshot.phase(), PlaybackPhase::Ended);

        snapshot.error = Some("boom".to_owned());
        assert_eq!(snapshot.phase(), PlaybackPhase::Error);
    }
}
