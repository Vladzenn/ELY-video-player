# ELY Video Player

A fast, lightweight, native video player for Windows, built in Rust on top of the mpv engine.

ELY aims to pair mpv's playback quality with:

- **Multitrack audio mixing** — replay OBS multitrack recordings with every audio track audible at once, and toggle individual tracks off (for example, unwanted dubs in a multilingual video).
- **Folder playlists** — add a folder as a playlist, rescan it, and keep your place.
- **Watched tracking** — resume positions, watched state, and a Continue Watching view shared across playlists.

> Status: early development. Single-file playback plus folder playlists, resume/watched tracking and Continue Watching are working; multitrack audio mixing is the next milestone.

## Stack

| Layer | Choice |
| --- | --- |
| UI | Rust, `eframe`/`egui` with the OpenGL (`glow`) renderer |
| Playback engine | `libmpv` (LGPL Windows build), loaded dynamically and rendered into an app-owned GPU texture |
| Storage | SQLite (`rusqlite`, bundled) |
| Platform | Windows 10/11 x86-64 |

No Electron, no WebView, no browser runtime.

## Prerequisites

- Windows 10/11 x86-64
- Rust 1.95 or newer with the MSVC toolchain
- Visual Studio Build Tools (C++ linker)
- PowerShell 5.1+ (to fetch `libmpv`)

## Getting started

```powershell
# Download the pinned libmpv build into vendor/libmpv (ignored by git)
.\scripts\fetch-libmpv.ps1

# Run
cargo run

# Checks
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

`vendor/` is intentionally not committed. The fetch script verifies the pinned archive's SHA-256 before extracting `libmpv-2.dll` and the mpv headers.

## Playback

- Open a file from the button, drag and drop it onto the window, or pass its path on the command line: `cargo run -- "D:\videos\clip.mp4"`. Drop or pass a folder to add it as a playlist.
- Video is rendered by mpv's OpenGL renderer directly into the app window; audio files get a dedicated audio stage and metadata.
- Transport controls: play/pause, replay, stop, previous/next in the queue, seek bar with drag preview, ±5 s skip, volume (up to 130%), mute and playback speed.
- Keyboard: `Space`/`K` play or pause, `←`/`→` seek 5 s (`Shift` for 1 s), `↑`/`↓` volume, `M` mute, `P`/`N` previous/next, `F`/`F11` fullscreen, `Esc` leave fullscreen, `[`/`]` speed, `Home`/`End`, `Ctrl+O` open.

## Library

- **Folder playlists** — add any folder from Home or Playlists. Nested folders are scanned up to 12 levels deep, hidden and system folders are skipped, and files are ordered naturally (`episode 2` before `episode 10`). Rescanning picks up added/removed files without losing progress.
- **Resume and watched state** — playback position is saved per file (shared between playlists and direct single-file opens) and resumed unless the file is nearly finished. Files within the trailing 5% (capped for short clips) or 10 seconds count as watched.
- **Continue Watching** — Home lists in-progress items with their remaining time and collection; click a card to resume. `Play all` starts from the first unwatched item, and the queue automatically advances when a file finishes.
- Progress, playlists and settings are stored in `%APPDATA%\ELY Video Player\library.db`. Set `ELY_DATA_DIR` to use a different profile directory (handy for testing).

## Roadmap

1. Bootstrap and CI
2. libmpv playback foundation and OpenGL rendering
3. Library, SQLite, folder playlists, watched tracking
4. Multitrack audio mixer (simultaneous audio tracks with per-track toggles)
5. mpv feature parity: track selection, subtitles, shortcuts, screenshots, filters, options and more
6. Packaging and release

## Licence

ELY Video Player is licensed under GPL-3.0-or-later. Bundled third-party components and their licences are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
