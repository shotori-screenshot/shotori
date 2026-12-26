//! # Model: pure logic and state — no elements, no Wayland wire code
//!
//! The testable heart of shotori. Everything here is a plain function or
//! a state machine over `geometry` geometry types:
//! - [`selection`]: the Idle → Dragging → Selected lifecycle
//! - [`session`]: state shared by every per-output overlay (multi-monitor
//!   selections, hover tracking, click-snapping, cropping)
//! - [`export`]: logical bounds → physical crop → PNG
//! - [`collage`]: ordered rendered crops and lossless multi-capture composition
//! - [`laser`]: time-based recording pointer and trail in output coordinates
//! - [`placement`]: the two-zone chrome layout contract (label on top,
//!   toolbar at the bottom — disjoint by construction)
//! - [`regiondetect`]: pixel-based smart-selection candidates (hover /
//!   click snap / wheel hierarchy) for the frozen captures
//! - [`scroll_sheet`]: the long-screenshot assembler (viewport state
//!   machine + column-sampled frame matching)
//! - [`settings`]: persistent user settings (toolbar layout) in
//!   `~/.config/shotori/settings.toml`

pub mod collage;
pub mod export;
pub mod geometry;
mod history;
pub mod input {
    pub use ::fs::{
        MAX_CONFIG_BYTES, config_text, history_png, private_dir, read_limited, regular_image,
    };
    pub use image_codec::{MAX_IMAGE_BYTES, decode};
}
pub mod laser;
pub mod pin;
pub mod pin_history;
pub mod placement;
pub use region_detect as regiondetect;
pub use stitch as scroll_sheet;
pub mod screenshot_history;
pub mod selection;
pub mod session;
pub use settings;

pub mod windowsnap;
