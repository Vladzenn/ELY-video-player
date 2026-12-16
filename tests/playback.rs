//! Integration test that drives the real bundled libmpv engine with a synthetic WAV.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ely_video_player::player::{PlaybackPhase, Player};

const SAMPLE_RATE: u32 = 48_000;
const SECONDS: u32 = 2;

fn write_test_wav(path: &PathBuf) {
    let samples = SAMPLE_RATE * SECONDS;
    let data_len = samples * 2;
    let file = File::create(path).expect("create test wav");
    let mut out = BufWriter::new(file);
    out.write_all(b"RIFF").unwrap();
    out.write_all(&(36 + data_len).to_le_bytes()).unwrap();
    out.write_all(b"WAVEfmt ").unwrap();
    out.write_all(&16u32.to_le_bytes()).unwrap();
    out.write_all(&1u16.to_le_bytes()).unwrap(); // PCM
    out.write_all(&1u16.to_le_bytes()).unwrap(); // mono
    out.write_all(&SAMPLE_RATE.to_le_bytes()).unwrap();
    out.write_all(&(SAMPLE_RATE * 2).to_le_bytes()).unwrap();
    out.write_all(&2u16.to_le_bytes()).unwrap();
    out.write_all(&16u16.to_le_bytes()).unwrap();
    out.write_all(b"data").unwrap();
    out.write_all(&data_len.to_le_bytes()).unwrap();
    for i in 0..samples {
        let phase = (i as f32 / SAMPLE_RATE as f32) * 440.0 * std::f32::consts::TAU;
        let sample = (phase.sin() * 0.2 * i16::MAX as f32) as i16;
        out.write_all(&sample.to_le_bytes()).unwrap();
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

#[test]
fn loads_seeks_and_controls_audio_through_libmpv() {
    let path = std::env::temp_dir().join(format!(
        "ely-test-{}-{}.wav",
        std::process::id(),
        Instant::now().elapsed().as_nanos()
    ));
    write_test_wav(&path);

    let ctx = eframe::egui::Context::default();
    let mut player = Player::with_extra_options(
        ctx,
        &[("ao", "null"), ("audio-display", "no"), ("vid", "no")],
    )
    .expect("create libmpv player");

    let (major, _minor) = player.client_api_version();
    assert!(major >= 2, "unexpected client API version {major}");

    player.open(&path).expect("load test wav");
    assert!(
        wait_until(&mut player, Duration::from_secs(10), |player| {
            let snapshot = player.snapshot();
            !snapshot.loading && snapshot.duration.is_some()
        }),
        "timed out waiting for the file to load; state: {:?}, logs: {:?}",
        player.snapshot(),
        player.recent_logs().collect::<Vec<_>>()
    );

    let snapshot = player.snapshot();
    assert!(snapshot.current_file.as_deref() == Some(path.as_path()));
    assert!(snapshot.duration.is_some_and(|duration| duration > 1.5));
    assert!(!snapshot.has_video());
    assert_eq!(snapshot.phase(), PlaybackPhase::Playing);

    player.seek_absolute(1.0);
    assert!(
        wait_until(&mut player, Duration::from_secs(5), |player| {
            player
                .snapshot()
                .time_pos
                .is_some_and(|position| (position - 1.0).abs() < 0.35)
        }),
        "seek did not reach ~1s; time_pos={:?}",
        player.snapshot().time_pos
    );

    player.set_paused(true);
    assert!(
        wait_until(&mut player, Duration::from_secs(5), |player| {
            player.snapshot().paused
        }),
        "pause property did not update"
    );

    player.set_volume(42.0);
    assert!(
        wait_until(&mut player, Duration::from_secs(5), |player| {
            (player.snapshot().volume - 42.0).abs() < 0.1
        }),
        "volume property did not update: {}",
        player.snapshot().volume
    );

    player.toggle_mute();
    assert!(
        wait_until(&mut player, Duration::from_secs(5), |player| {
            player.snapshot().mute
        }),
        "mute property did not update"
    );

    player.set_speed(1.5);
    assert!(
        wait_until(&mut player, Duration::from_secs(5), |player| {
            (player.snapshot().speed - 1.5).abs() < 0.01
        }),
        "speed property did not update: {}",
        player.snapshot().speed
    );

    player.stop();
    assert!(player.snapshot().current_file.is_none());
    let _ = std::fs::remove_file(path);
}
