//! # Model: pure logic and state — no elements, no Wayland wire code
//!
//! The testable heart of shotori. Everything here is a plain function or
//! a state machine over `gpui_kit` geometry types:
//! - [`selection`]: the Idle → Dragging → Selected lifecycle
//! - [`session`]: state shared by every per-output overlay (multi-monitor
//!   selections, hover tracking, click-snapping, cropping)
//! - [`export`]: logical bounds → physical crop → PNG
//! - [`placement`]: the two-zone chrome layout contract (label on top,
//!   toolbar at the bottom — disjoint by construction)
//! - [`regiondetect`]: pixel-based smart-selection candidates (hover /
//!   click snap / wheel hierarchy) for the frozen captures
//! - [`scroll_sheet`]: the long-screenshot assembler (viewport state
//!   machine + column-sampled frame matching)
//! - [`settings`]: persistent user settings (toolbar layout) in
//!   `~/.config/shotori/settings.toml`

pub(crate) mod color;
pub mod export;
pub(crate) mod geometry;
pub(crate) mod input;
pub mod pin;
pub mod pin_history;
pub mod placement;
pub mod regiondetect;
pub use stitch as scroll_sheet;
pub mod selection;
pub mod session;
pub mod settings;
