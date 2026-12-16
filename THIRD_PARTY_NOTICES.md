# Third-party notices

ELY Video Player dynamically loads and redistributes third-party libraries in its packaged builds.

## libmpv

- Project: mpv — https://github.com/mpv-player/mpv
- Licence: LGPL-2.1-or-later (LGPL build)
- Windows build used: zhongfly/mpv-winbuild — https://github.com/zhongfly/mpv-winbuild
- Pinned build: `mpv-dev-lgpl-x86_64-20261216-git-9880c3f7a5.7z`
- Licence text: [licenses/LGPL-2.1.txt](licenses/LGPL-2.1.txt)

libmpv is loaded as a separate shared library (`libmpv-2.dll`) next to the executable, so it can be replaced by the user with a compatible build. Source code for libmpv and its build scripts is available at the project URLs above.

## Phosphor Icons

- Project: Phosphor Icons — https://phosphoricons.com
- Rust crate: `egui-phosphor` — https://github.com/amPerl/egui-phosphor
- Licence: MIT
- Fonts are embedded at compile time through the crate.

## Rust crates

Other Rust dependencies are listed in `Cargo.lock` with their respective licences.
