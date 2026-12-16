//! Playback engine: libmpv bindings, event/state handling and OpenGL rendering.

pub mod engine;
pub mod ffi;
pub mod mixer;
pub mod render;

pub use engine::{PlaybackPhase, Player, PlayerSnapshot, TrackInfo};
pub use mixer::{AudioMix, MAX_GAIN, TrackMix, default_mix};
pub use render::{RenderContext, RenderState, VideoSurface};
