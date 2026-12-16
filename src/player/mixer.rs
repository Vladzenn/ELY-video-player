//! Simultaneous multi-track audio mixing.
//!
//! mpv normally plays exactly one audio track. Building a `lavfi-complex` graph
//! lets every audio track be decoded at once and summed, which is what OBS
//! multitrack recordings and multi-language files need. The graph is rebuilt
//! whenever a toggle or gain changes; mpv swaps filter chains without reloading
//! the file.

/// One audio track's contribution to the mix.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackMix {
    /// mpv audio track id (`aid`).
    pub id: i64,
    /// Linear gain multiplier; `1.0` is unity.
    pub gain: f32,
    /// When false the track is silenced but keeps its gain for later.
    pub enabled: bool,
}

impl TrackMix {
    pub fn new(id: i64) -> Self {
        Self {
            id,
            gain: 1.0,
            enabled: true,
        }
    }

    fn effective_gain(&self) -> f32 {
        if self.enabled {
            self.gain.clamp(0.0, MAX_GAIN)
        } else {
            0.0
        }
    }
}

/// Highest gain the UI can request (approximately +6 dB).
pub const MAX_GAIN: f32 = 2.0;
/// Peak ceiling used to stop summed tracks from clipping.
const LIMITER_LIMIT: f32 = 0.95;

/// The full mixing configuration for the current file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AudioMix {
    pub tracks: Vec<TrackMix>,
}

impl AudioMix {
    pub fn new(tracks: Vec<TrackMix>) -> Self {
        let mut seen = Vec::with_capacity(tracks.len());
        let mut unique = Vec::with_capacity(tracks.len());
        for track in tracks {
            if !seen.contains(&track.id) {
                seen.push(track.id);
                unique.push(track);
            }
        }
        Self { tracks: unique }
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    pub fn audible_count(&self) -> usize {
        self.tracks
            .iter()
            .filter(|track| track.effective_gain() > 0.0)
            .count()
    }

    /// Builds the `lavfi-complex` filter graph, or `None` when nothing should be
    /// mixed and mpv's normal track selection applies.
    ///
    /// Every audible track is scaled, the results are summed with `normalize=0`
    /// (so a muted track really is silent and unity gains keep their level), and
    /// a limiter guards against clipping when several tracks add up.
    pub fn graph(&self) -> Option<String> {
        if self.tracks.is_empty() {
            return None;
        }

        let audible: Vec<&TrackMix> = self
            .tracks
            .iter()
            .filter(|track| track.effective_gain() > 0.0)
            .collect();

        // All tracks muted: keep the audio clock running silently on the first
        // track instead of tearing the graph down and restarting playback.
        if audible.is_empty() {
            let id = self.tracks[0].id;
            return Some(format!(
                "[aid{id}]volume=0,alimiter=limit={LIMITER_LIMIT:.2}:level=disabled[ao]"
            ));
        }

        let mut chains = Vec::with_capacity(audible.len() + 1);
        let mut labels = Vec::with_capacity(audible.len());
        for (index, track) in audible.iter().enumerate() {
            let label = format!("mix{index}");
            let gain = track.effective_gain();
            if (gain - 1.0).abs() < 0.001 {
                chains.push(format!("[aid{}]anull[{label}]", track.id));
            } else {
                chains.push(format!("[aid{}]volume={gain:.3}[{label}]", track.id));
            }
            labels.push(format!("[{label}]"));
        }

        let mixed = if labels.len() == 1 {
            format!(
                "{}alimiter=limit={LIMITER_LIMIT:.2}:level=disabled[ao]",
                labels.concat()
            )
        } else {
            format!(
                "{}amix=inputs={}:normalize=0:duration=longest,alimiter=limit={LIMITER_LIMIT:.2}:level=disabled[ao]",
                labels.concat(),
                labels.len()
            )
        };
        chains.push(mixed);
        Some(chains.join(";"))
    }

    /// Track ids referenced by the graph, used to confirm they exist before
    /// applying it to a freshly loaded file.
    pub fn ids(&self) -> Vec<i64> {
        self.tracks.iter().map(|track| track.id).collect()
    }

    /// Parses the compact `id:enabled:gain,id:enabled:gain` form stored per file.
    pub fn parse(text: &str) -> Option<Self> {
        let mut tracks = Vec::new();
        for part in text.split(',').filter(|part| !part.trim().is_empty()) {
            let mut fields = part.split(':');
            let id = fields.next()?.trim().parse::<i64>().ok()?;
            let enabled = match fields.next()?.trim() {
                "on" | "1" | "true" => true,
                "off" | "0" | "false" => false,
                _ => return None,
            };
            let gain = fields.next()?.trim().parse::<f32>().ok()?;
            if fields.next().is_some() || !gain.is_finite() {
                return None;
            }
            tracks.push(TrackMix { id, gain, enabled });
        }
        if tracks.is_empty() {
            None
        } else {
            Some(Self::new(tracks))
        }
    }

    /// Compact form written to the library so a file keeps its mix.
    pub fn serialize(&self) -> String {
        self.tracks
            .iter()
            .map(|track| {
                format!(
                    "{}:{}:{:.3}",
                    track.id,
                    if track.enabled { "on" } else { "off" },
                    track.gain
                )
            })
            .collect::<Vec<_>>()
            .join(",")
    }

    pub fn toggle(&mut self, id: i64) {
        if let Some(track) = self.tracks.iter_mut().find(|track| track.id == id) {
            track.enabled = !track.enabled;
        }
    }

    pub fn set_gain(&mut self, id: i64, gain: f32) {
        if let Some(track) = self.tracks.iter_mut().find(|track| track.id == id) {
            track.gain = gain.clamp(0.0, MAX_GAIN);
        }
    }

    pub fn set_all_enabled(&mut self, enabled: bool) {
        for track in &mut self.tracks {
            track.enabled = enabled;
        }
    }
}

/// Builds the mix used when a file is opened for the first time.
///
/// OBS multitrack recordings share one language (usually none at all), so every
/// track is mixed. Multi-language files would be unlistenable that way, so only
/// the default (or first) track starts audible.
pub fn default_mix(tracks: &[super::engine::TrackInfo]) -> AudioMix {
    let audio: Vec<&super::engine::TrackInfo> = tracks
        .iter()
        .filter(|track| track.kind == "audio")
        .collect();
    if audio.is_empty() {
        return AudioMix::default();
    }

    let languages: Vec<&str> = audio
        .iter()
        .map(|track| track.language.as_deref().unwrap_or(""))
        .collect();
    let same_language = languages.windows(2).all(|pair| pair[0] == pair[1]);

    let chosen_default = audio
        .iter()
        .find(|track| track.default)
        .map(|track| track.id);

    let mix = audio
        .iter()
        .map(|track| TrackMix {
            id: track.id,
            gain: 1.0,
            enabled: same_language || Some(track.id) == chosen_default,
        })
        .collect();
    AudioMix::new(mix)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: i64, gain: f32, enabled: bool) -> TrackMix {
        TrackMix { id, gain, enabled }
    }

    #[test]
    fn empty_mix_disables_graph() {
        assert_eq!(AudioMix::default().graph(), None);
    }

    #[test]
    fn two_tracks_are_summed_without_normalization() {
        let mix = AudioMix::new(vec![track(1, 1.0, true), track(2, 1.0, true)]);
        assert_eq!(
            mix.graph().as_deref(),
            Some(
                "[aid1]anull[mix0];[aid2]anull[mix1];[mix0][mix1]amix=inputs=2:normalize=0:duration=longest,alimiter=limit=0.95:level=disabled[ao]"
            )
        );
        assert_eq!(mix.audible_count(), 2);
    }

    #[test]
    fn disabled_track_is_dropped_from_the_mix() {
        let mix = AudioMix::new(vec![track(1, 1.0, true), track(2, 1.0, false)]);
        assert_eq!(
            mix.graph().as_deref(),
            Some("[aid1]anull[mix0];[mix0]alimiter=limit=0.95:level=disabled[ao]")
        );
        assert_eq!(mix.audible_count(), 1);
    }

    #[test]
    fn gain_is_applied_per_track() {
        let mix = AudioMix::new(vec![track(1, 0.5, true), track(2, 1.5, true)]);
        let graph = mix.graph().unwrap();
        assert!(graph.contains("[aid1]volume=0.500[mix0]"), "{graph}");
        assert!(graph.contains("[aid2]volume=1.500[mix1]"), "{graph}");
    }

    #[test]
    fn muting_every_track_keeps_a_silent_stream() {
        let mix = AudioMix::new(vec![track(1, 1.0, false), track(2, 1.0, false)]);
        assert_eq!(
            mix.graph().as_deref(),
            Some("[aid1]volume=0,alimiter=limit=0.95:level=disabled[ao]")
        );
        assert_eq!(mix.audible_count(), 0);
    }

    #[test]
    fn duplicate_ids_are_collapsed() {
        let mix = AudioMix::new(vec![track(1, 1.0, true), track(1, 0.5, false)]);
        assert_eq!(mix.tracks.len(), 1);
        assert_eq!(mix.ids(), vec![1]);
    }

    #[test]
    fn gain_is_clamped_to_the_supported_range() {
        let mix = AudioMix::new(vec![track(1, 99.0, true), track(2, -4.0, true)]);
        let graph = mix.graph().unwrap();
        assert!(graph.contains("[aid1]volume=2.000[mix0]"), "{graph}");
        // A negative gain clamps to silence, so it drops out of the sum entirely.
        assert!(!graph.contains("[aid2]"), "{graph}");
    }

    #[test]
    fn mix_round_trips_through_its_stored_form() {
        let mix = AudioMix::new(vec![track(1, 1.0, true), track(2, 0.35, false)]);
        let text = mix.serialize();
        assert_eq!(text, "1:on:1.000,2:off:0.350");
        assert_eq!(AudioMix::parse(&text), Some(mix));
    }

    #[test]
    fn malformed_stored_mix_is_rejected() {
        assert_eq!(AudioMix::parse(""), None);
        assert_eq!(AudioMix::parse("1:on"), None);
        assert_eq!(AudioMix::parse("1:maybe:1.0"), None);
        assert_eq!(AudioMix::parse("x:on:1.0"), None);
        assert_eq!(AudioMix::parse("1:on:1.0:extra"), None);
    }

    #[test]
    fn toggles_and_gains_update_in_place() {
        let mut mix = AudioMix::new(vec![track(1, 1.0, true), track(2, 1.0, true)]);
        mix.toggle(2);
        mix.set_gain(1, 0.25);
        mix.set_gain(2, 9.0);
        assert!(!mix.tracks[1].enabled);
        assert!((mix.tracks[0].gain - 0.25).abs() < 1e-6);
        assert!((mix.tracks[1].gain - MAX_GAIN).abs() < 1e-6);
        mix.set_all_enabled(false);
        assert!(mix.tracks.iter().all(|entry| !entry.enabled));
    }

    fn info(
        id: i64,
        kind: &str,
        lang: Option<&str>,
        default: bool,
    ) -> super::super::engine::TrackInfo {
        super::super::engine::TrackInfo {
            id,
            kind: kind.to_owned(),
            title: None,
            language: lang.map(ToOwned::to_owned),
            codec: None,
            selected: default,
            external: false,
            default,
            albumart: false,
            audio_channels: None,
            external_filename: None,
        }
    }

    #[test]
    fn obs_tracks_without_languages_start_all_audible() {
        let tracks = vec![
            info(1, "video", None, true),
            info(1, "audio", None, true),
            info(2, "audio", None, false),
            info(3, "audio", None, false),
        ];
        let mix = default_mix(&tracks);
        assert_eq!(mix.audible_count(), 3);
    }

    #[test]
    fn same_language_multitrack_also_starts_mixed() {
        let tracks = vec![
            info(1, "audio", Some("eng"), true),
            info(2, "audio", Some("eng"), false),
        ];
        assert_eq!(default_mix(&tracks).audible_count(), 2);
    }

    #[test]
    fn multi_language_file_starts_on_the_default_track_only() {
        let tracks = vec![
            info(1, "audio", Some("eng"), true),
            info(2, "audio", Some("spa"), false),
            info(3, "audio", Some("deu"), false),
        ];
        let mix = default_mix(&tracks);
        assert_eq!(mix.audible_count(), 1);
        assert!(mix.tracks[0].enabled);
        assert!(!mix.tracks[1].enabled);
    }

    #[test]
    fn files_without_audio_need_no_graph() {
        let tracks = vec![info(1, "video", None, true)];
        assert!(default_mix(&tracks).is_empty());
    }
}
