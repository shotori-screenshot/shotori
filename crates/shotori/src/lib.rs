//! Shotori application entry points. The binary assembles the native desktop,
//! editor and standalone windows. CLI commands and benchmarks share the
//! same capture, image and export paths as the editor.
//!
//! See docs/agents/architecture.md for the workspace dependency graph.

use i18n::_rust_i18n_try_translate;
pub mod bench;
pub mod commands;
#[cfg(feature = "perf")]
pub mod perf;
