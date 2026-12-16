# ELY Video Player

A fast, lightweight, native video player for Windows, built in Rust on top of the mpv engine.

ELY aims to pair mpv's playback quality with:

- **Multitrack audio mixing** — replay OBS multitrack recordings with every audio track audible at once, and toggle individual tracks off (for example, unwanted dubs in a multilingual video).
- **Folder playlists** — add a folder as a playlist, rescan it, and keep your place.
- **Watched tracking** — resume positions, watched state, and a Continue Watching view shared across playlists.

> Status: early development. The repository is being built milestone by milestone.

## Stack

| Layer | Choice |
| --- | --- |
| UI | Rust, `eframe`/`egui` with the OpenGL (`glow`) renderer |
| Playback engine | `libmpv` (LGPL Windows build), loaded dynamically and rendered into an app-owned GPU texture |
| Storage | SQLite (planned) |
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

## Roadmap

1. Bootstrap and CI
2. libmpv playback foundation and OpenGL rendering
3. Library, SQLite, folder playlists, watched tracking
4. Multitrack audio mixer (simultaneous audio tracks with per-track toggles)
5. mpv feature parity: track selection, subtitles, shortcuts, screenshots, filters, options and more
6. Packaging and release

## Licence

ELY Video Player is licensed under GPL-3.0-or-later. Bundled third-party components and their licences are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
