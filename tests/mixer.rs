//! Integration test that proves true simultaneous multitrack audio mixing:
//! two real tones are summed by the libmpv engine and the rendered output is
//! analysed to confirm both survive the mix.

use std::f64::consts::TAU;
use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ely_video_player::player::{AudioMix, Player, TrackMix};

const SAMPLE_RATE: u32 = 48_000;
const SECONDS: u32 = 4;
const LOW_HZ: f64 = 300.0;
const HIGH_HZ: f64 = 1_800.0;

fn write_tone_wav(path: &Path, freq: f64) {
    let frames = SAMPLE_RATE * SECONDS;
    let data_len = frames * 2;
    let file = File::create(path).expect("create test wav");
    let mut out = BufWriter::new(file);
    out.write_all(b"RIFF").unwrap();
    out.write_all(&(36 + data_len).to_le_bytes()).unwrap();
    out.write_all(b"WAVEfmt ").unwrap();
    out.write_all(&16u32.to_le_bytes()).unwrap();
    out.write_all(&1u16.to_le_bytes()).unwrap();
    out.write_all(&1u16.to_le_bytes()).unwrap();
    out.write_all(&SAMPLE_RATE.to_le_bytes()).unwrap();
    out.write_all(&(SAMPLE_RATE * 2).to_le_bytes()).unwrap();
    out.write_all(&2u16.to_le_bytes()).unwrap();
    out.write_all(&16u16.to_le_bytes()).unwrap();
    out.write_all(b"data").unwrap();
    out.write_all(&data_len.to_le_bytes()).unwrap();
    for i in 0..frames {
        let t = i as f64 / SAMPLE_RATE as f64;
        let sample = (TAU * freq * t).sin() * 0.25;
        out.write_all(&((sample * i16::MAX as f64) as i16).to_le_bytes())
            .unwrap();
    }
    out.flush().unwrap();
}

fn wait_until(
    player: &mut Player,
    timeout: Duration,
    mut predicate: impl FnMut(&Player) -> bool,
) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        player.pump();
        if predicate(player) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    player.pump();
    predicate(player)
}

/// Reads a WAV written by mpv's `ao=pcm` (16-bit PCM or 32-bit float).
fn read_wav_samples(path: &Path) -> (u32, u16, Vec<f32>) {
    let mut bytes = Vec::new();
    File::open(path)
        .expect("open rendered wav")
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(&bytes[0..4], b"RIFF", "not a wav file");
    assert_eq!(&bytes[8..12], b"WAVE", "not a wav file");

    let mut pos = 12;
    let mut channels = 1u16;
    let mut rate = SAMPLE_RATE;
    let mut bits = 16u16;
    let mut format = 1u16;
    let mut data: &[u8] = &[];
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let end = (pos + 8 + size).min(bytes.len());
        let body = &bytes[pos + 8..end];
        if id == b"fmt " && body.len() >= 16 {
            format = u16::from_le_bytes(body[0..2].try_into().unwrap());
            channels = u16::from_le_bytes(body[2..4].try_into().unwrap());
            rate = u32::from_le_bytes(body[4..8].try_into().unwrap());
            bits = u16::from_le_bytes(body[14..16].try_into().unwrap());
            if format == 0xFFFE && body.len() >= 40 {
                format = u16::from_le_bytes(body[24..26].try_into().unwrap());
            }
        } else if id == b"data" {
            data = body;
        }
        pos = end + (size & 1);
    }

    let samples: Vec<f32> = if format == 3 || bits == 32 {
        data.as_chunks::<4>()
            .0
            .iter()
            .map(|chunk| f32::from_le_bytes(*chunk))
            .collect()
    } else {
        data.as_chunks::<2>()
            .0
            .iter()
            .map(|chunk| i16::from_le_bytes(*chunk) as f32 / 32768.0)
            .collect()
    };
    (rate, channels, samples)
}

/// Goertzel power of one frequency in the first channel.
fn tone_power(samples: &[f32], channels: u16, rate: u32, freq: f64) -> f64 {
    let mono: Vec<f64> = samples
        .iter()
        .step_by(usize::from(channels.max(1)))
        .map(|value| f64::from(*value))
        .collect();
    let omega = TAU * freq / f64::from(rate);
    let coeff = 2.0 * omega.cos();
    let (mut s1, mut s2) = (0.0, 0.0);
    for sample in &mono {
        let s0 = sample + coeff * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    let power = s1 * s1 + s2 * s2 - coeff * s1 * s2;
    power.sqrt() / mono.len().max(1) as f64
}

fn rms(samples: &[f32]) -> f64 {
    let sum: f64 = samples.iter().map(|v| f64::from(*v) * f64::from(*v)).sum();
    (sum / samples.len().max(1) as f64).sqrt()
}

fn audio_ids(player: &Player) -> Vec<i64> {
    player
        .snapshot()
        .tracks
        .iter()
        .filter(|track| track.kind == "audio")
        .map(|track| track.id)
        .collect()
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ely-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn mixes_multiple_audio_tracks_simultaneously() {
    let dir = temp_dir("mix-test");
    let low_wav = dir.join("low tone.wav");
    let high_wav = dir.join("high tone.wav");
    let rendered = dir.join("rendered.wav");
    write_tone_wav(&low_wav, LOW_HZ);
    write_tone_wav(&high_wav, HIGH_HZ);

    // Reference: the low tone on its own must not contain the high tone.
    let ctx = eframe::egui::Context::default();
    let mut player = Player::with_extra_options(
        ctx,
        &[
            ("ao", "pcm"),
            ("ao-pcm-file", &rendered.to_string_lossy()),
            ("audio-display", "no"),
            ("vid", "no"),
        ],
    )
    .expect("create libmpv player");

    player.open(&low_wav).expect("load low tone");
    // `ao=pcm` renders faster than realtime, so hold playback until the second
    // track is attached and the mix is in place.
    player.set_paused(true);
    assert!(
        wait_until(&mut player, Duration::from_secs(10), |player| {
            let snapshot = player.snapshot();
            !snapshot.loading && !snapshot.tracks.is_empty()
        }),
        "timed out loading the tone; snapshot: {:?}, logs: {:?}",
        player.snapshot(),
        player.recent_logs().collect::<Vec<_>>()
    );

    // Attach the second tone as a real audio track, exactly like adding a
    // commentary track, then mix both at once.
    player
        .add_audio_track(&high_wav, Some("High tone"))
        .expect("add second audio track");
    assert!(
        wait_until(&mut player, Duration::from_secs(10), |player| {
            audio_ids(player).len() == 2
        }),
        "second audio track never appeared: {:?}",
        player.snapshot().tracks
    );

    let ids = audio_ids(&player);
    let applied = player.set_audio_mix(AudioMix::new(vec![
        TrackMix::new(ids[0]),
        TrackMix::new(ids[1]),
    ]));
    assert_eq!(applied.audible_count(), 2);
    assert!(applied.graph().is_some(), "no filter graph was built");

    player.set_paused(false);
    assert!(
        wait_until(&mut player, Duration::from_secs(20), |player| {
            let snapshot = player.snapshot();
            snapshot.ended || snapshot.time_pos.is_some_and(|position| position > 1.5)
        }),
        "playback did not advance; pos={:?}",
        player.snapshot().time_pos
    );
    assert!(
        player.snapshot().mix_error.is_none(),
        "mpv rejected the mix: {:?}",
        player.snapshot().mix_error
    );
    // Let the rest of the file render so the WAV holds the full mixed output.
    let _ = wait_until(&mut player, Duration::from_secs(20), |player| {
        player.snapshot().ended
    });
    player.stop();
    player.pump();
    assert!(
        player.audio_mix().tracks.is_empty(),
        "the mix should reset when playback stops"
    );
    drop(player);

    let (rate, channels, samples) = read_wav_samples(&rendered);
    assert!(!samples.is_empty(), "mpv rendered no audio");

    let low = tone_power(&samples, channels, rate, LOW_HZ);
    let high = tone_power(&samples, channels, rate, HIGH_HZ);
    let level = rms(&samples);
    eprintln!(
        "mixed output: {:.2}s, low {LOW_HZ}Hz={low:.4}, high {HIGH_HZ}Hz={high:.4}, rms={level:.4}",
        samples.len() as f64 / f64::from(rate) / f64::from(channels.max(1))
    );
    // Keep the rendered audio next to the test artifacts for manual inspection.
    let _ = std::fs::copy(&rendered, std::env::temp_dir().join("ely-mixer-output.wav"));
    assert!(
        low > 0.01 && high > 0.01,
        "expected both tones to survive the mix, low={low:.4} high={high:.4}"
    );
    let ratio = low / high;
    assert!(
        (0.5..2.0).contains(&ratio),
        "tones should be comparable, ratio {ratio:.2} (low {low:.4}, high {high:.4})"
    );
    assert!(level > 0.01, "mixed output is silent (rms={level:.4})");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn muted_tracks_leave_the_mix_without_reloading() {
    let dir = temp_dir("mix-mute");
    let low_wav = dir.join("low tone.wav");
    let high_wav = dir.join("high tone.wav");
    write_tone_wav(&low_wav, LOW_HZ);
    write_tone_wav(&high_wav, HIGH_HZ);

    let ctx = eframe::egui::Context::default();
    let mut player = Player::with_extra_options(
        ctx,
        &[("ao", "null"), ("audio-display", "no"), ("vid", "no")],
    )
    .expect("create libmpv player");

    player.open(&low_wav).expect("load low tone");
    assert!(
        wait_until(&mut player, Duration::from_secs(10), |player| {
            !player.snapshot().loading && !audio_ids(player).is_empty()
        }),
        "timed out loading the tone"
    );
    player
        .add_audio_track(&high_wav, Some("High tone"))
        .expect("add second audio track");
    assert!(
        wait_until(&mut player, Duration::from_secs(10), |player| {
            audio_ids(player).len() == 2
        }),
        "second audio track never appeared"
    );

    let ids = audio_ids(&player);
    let mut mix = AudioMix::new(vec![TrackMix::new(ids[0]), TrackMix::new(ids[1])]);
    mix.toggle(ids[1]);
    let applied = player.set_audio_mix(mix);
    assert_eq!(applied.audible_count(), 1);
    let graph = applied.graph().expect("a graph is still required");
    assert!(graph.contains(&format!("[aid{}]", ids[0])));
    assert!(
        !graph.contains(&format!("[aid{}]", ids[1])),
        "muted track still in graph: {graph}"
    );

    // Re-enable without reloading the file.
    let file_before = player.snapshot().current_file.clone();
    let position_before = player.snapshot().time_pos.unwrap_or(0.0);
    let mut mix = applied;
    mix.toggle(ids[1]);
    let applied = player.set_audio_mix(mix);
    assert_eq!(applied.audible_count(), 2);
    assert_eq!(player.snapshot().current_file, file_before);
    assert!(
        player.snapshot().time_pos.unwrap_or(0.0) + 0.75 >= position_before,
        "mix change reset playback"
    );
    assert!(player.snapshot().mix_error.is_none());

    player.stop();
    let _ = std::fs::remove_dir_all(&dir);
}
