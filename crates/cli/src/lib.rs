//! # Command-line interface (clap)
//!
//! Subcommands follow standard Wayland screenshot-tool conventions:
//! - no subcommand: `capture` on Linux and Windows, `tray` on macOS
//! - `capture` (alias `gui`): interactive selection & annotation overlay
//!   (optionally pre-selecting all screens, the focused screen, a named
//!   output, the focused window, or an explicit region, and optionally
//!   pre-arming an annotation tool)
//! - `full`: non-interactive capture (all screens by default, or scoped to
//!   focused screen / output / window / region; clipboard, file, or stdout)
//! - `ocr`: on-device text recognition from a screen capture or image file
//! - `qr`: QR code scanning from a screen capture or image file
//! - `pin`: float an image file or screen capture as an always-on-top pin
//! - `history`: browse cached copied screenshots and pin history
//! - `record`: hardware H.264 video recording (Linux Wayland, macOS and Windows)
//! - `outputs`: inspect connected displays and their geometry
//! - `tray`: resident tray launcher; activating it starts a screenshot
//! - `settings`: regular toplevel settings window (optionally on a page)
//!
//! The internal child-process entry points (`--notify`, `--bench`, `--perf`,
//! `--file-dialog`, and `--clipboard-daemon`) are matched on `argv[1]` in `main.rs`
//! BEFORE clap runs — they carry free-form trailing arguments and must not
//! be validated as flags.

use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use clap::{ArgGroup, Args, Parser, Subcommand, ValueEnum};

#[derive(Parser, Debug)]
#[command(
    name = "shotori",
    version,
    about = "Screenshot and annotation tool",
    disable_help_subcommand = true
)]
pub struct Cli {
    /// Preinstalled theme (shotori-dark, shotori-light, capsule-light, capsule-dark, catppuccin-*,
    /// dracula, gruvbox-*, nord, rose-pine*, tokyo-night*, solarized-light,
    /// github-light) or a TOML theme file
    #[arg(long, value_name = "NAME|FILE")]
    pub theme: Option<String>,

    /// Print resolved colors and exit. Shows both palettes when follow_system is enabled
    #[arg(long)]
    pub print_theme: bool,

    /// Skip startup theme and settings files and use the system language. The settings editor still opens your files
    #[arg(long)]
    pub no_config: bool,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Take an interactive screenshot (default on Linux and Windows)
    #[command(visible_alias = "gui")]
    Capture(GuiArgs),

    /// Capture without an overlay (all screens by default, or a chosen target)
    Full(FullArgs),

    /// Recognize text on-device from a screen capture or image file
    Ocr(OcrArgs),

    /// Scan and decode QR codes from a screen capture or image file
    Qr(QrArgs),

    /// Float an image file or screen capture as an always-on-top desktop pin
    Pin(PinArgs),

    /// Browse cached copied screenshots and pin history
    History(HistoryArgs),

    /// Record a screen or region using hardware encoding
    Record(RecordArgs),

    /// List connected displays and their geometry
    Outputs(OutputsArgs),

    /// Start the resident tray or menu bar icon (default on macOS)
    Tray,

    /// Open the settings window (optionally on a specific section)
    Settings(SettingsArgs),
}

impl Default for Command {
    fn default() -> Self {
        // Existing desktop shortcuts invoke the bare executable. Finder and
        // macOS login items use the same invocation to start the menu bar app.
        if cfg!(target_os = "macos") {
            Self::Tray
        } else {
            Self::Capture(GuiArgs::default())
        }
    }
}

/// Interactive overlay flags (`shotori capture [OPTIONS]`).
#[derive(Args, Debug, Default, Clone)]
#[command(group(
    ArgGroup::new("target")
        .args(["full", "screen", "output", "region", "window"])
        .multiple(false)
))]
pub struct GuiArgs {
    /// Pre-select every connected screen (ready to annotate immediately)
    #[arg(short, long)]
    pub full: bool,

    /// Pre-select the currently focused screen
    #[arg(short, long)]
    pub screen: bool,

    /// Pre-select a specific output by name (see `shotori outputs`)
    #[arg(short, long, value_name = "NAME")]
    pub output: Option<String>,

    /// Pre-select a desktop logical region (`x,y,w,h`, `x,y wxh`, or `wxh+x+y`)
    #[arg(short, long, value_name = "GEOM", allow_hyphen_values = true)]
    pub region: Option<RegionSpec>,

    /// Pre-select the currently focused window (via compositor IPC)
    #[arg(short, long)]
    pub window: bool,

    /// Wait SECONDS before freezing screens
    #[arg(short, long, default_value_t = 0.0, value_parser = parse_delay)]
    pub delay: f32,

    /// Pre-arm an annotation tool once a selection is active
    #[arg(short, long, value_enum, value_name = "TOOL")]
    pub tool: Option<ToolArg>,
}

// Only interactive capture and pin distinguish an absent target from
// an explicit all-screen request. Recording has its own focused default.
fn explicit_target(
    full: bool,
    screen: bool,
    output: Option<&str>,
    region: Option<RegionSpec>,
    window: bool,
) -> Option<SelectionTarget> {
    if full {
        Some(SelectionTarget::AllScreens)
    } else if screen {
        Some(SelectionTarget::FocusedScreen)
    } else if let Some(output) = output {
        Some(SelectionTarget::Output(output.to_owned()))
    } else if let Some(region) = region {
        Some(SelectionTarget::Region(region))
    } else {
        window.then_some(SelectionTarget::FocusedWindow)
    }
}

impl GuiArgs {
    /// Initial pre-selection requested on the CLI (`None` = normal idle overlay).
    pub fn target(&self) -> Option<SelectionTarget> {
        explicit_target(
            self.full,
            self.screen,
            self.output.as_deref(),
            self.region,
            self.window,
        )
    }
}

/// Non-interactive capture flags (`shotori full [OPTIONS]`).
#[derive(Args, Debug, Default, Clone)]
#[command(group(
    ArgGroup::new("target")
        .args(["full", "screen", "output", "region", "window"])
        .multiple(false)
))]
pub struct FullArgs {
    /// Capture every connected screen (the default when no target flag is given)
    #[arg(short, long)]
    pub full: bool,

    /// Capture only the currently focused screen
    #[arg(short, long)]
    pub screen: bool,

    /// Capture only the named output (see `shotori outputs`)
    #[arg(short, long, value_name = "NAME")]
    pub output: Option<String>,

    /// Capture a desktop logical region (`x,y,w,h`, `x,y wxh`, or `wxh+x+y`)
    #[arg(short, long, value_name = "GEOM", allow_hyphen_values = true)]
    pub region: Option<RegionSpec>,

    /// Capture only the currently focused window (via compositor IPC)
    #[arg(short, long)]
    pub window: bool,

    /// Copy the PNG image to the clipboard (default when neither --path nor --stdout is given)
    #[arg(short, long)]
    pub clipboard: bool,

    /// Write PNG to this file (`-` for stdout), or into this directory with an auto-generated name
    #[arg(short, long, value_name = "FILE|DIR")]
    pub path: Option<PathBuf>,

    /// Write encoded PNG bytes to standard output
    #[arg(long)]
    pub stdout: bool,

    /// Wait SECONDS before capturing
    #[arg(short, long, default_value_t = 0.0, value_parser = parse_delay)]
    pub delay: f32,

    /// Suppress desktop notifications
    #[arg(short = 'n', long)]
    pub no_notify: bool,
}

impl FullArgs {
    pub fn target(&self) -> SelectionTarget {
        explicit_target(
            self.full,
            self.screen,
            self.output.as_deref(),
            self.region,
            self.window,
        )
        .unwrap_or(SelectionTarget::AllScreens)
    }
}

#[cfg(target_os = "linux")]
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortalCodec {
    H264,
    Hevc,
    /// Experimental. Portal capture triggered AMD GPU context resets on Radeon 780M.
    Av1,
}

/// Video recording flags (`shotori record [OPTIONS] [PATH]`).
#[derive(Args, Debug, Clone, Default)]
#[command(group(
    ArgGroup::new("target")
        .args(["screen", "output", "region", "window"])
        .multiple(false)
))]
pub struct RecordArgs {
    /// Experimental Linux ScreenCast portal with PipeWire DMA-BUF and GStreamer VA-API
    #[cfg(target_os = "linux")]
    #[arg(long, conflicts_with_all = ["target", "stop"])]
    pub portal: bool,

    /// Hardware encoder for portal recordings
    #[cfg(target_os = "linux")]
    #[arg(long, value_enum, requires = "portal")]
    pub codec: Option<PortalCodec>,

    /// Require a BT.2100 PQ source and 10-bit P010 HEVC or AV1 encoding
    #[cfg(target_os = "linux")]
    #[arg(long, requires_all = ["portal", "codec"])]
    pub hdr: bool,

    /// Include the default output monitor as an AAC track via PipeWire-Pulse
    #[cfg(target_os = "linux")]
    #[arg(long, requires = "portal")]
    pub system_audio: bool,

    /// Include the default microphone as an AAC track via PipeWire-Pulse
    #[cfg(target_os = "linux")]
    #[arg(long, requires = "portal")]
    pub microphone: bool,

    /// Record the currently focused screen (default when no target flag is given)
    #[arg(short, long)]
    pub screen: bool,

    /// Record the named output (see `shotori outputs`)
    #[arg(short, long, value_name = "NAME")]
    pub output: Option<String>,

    /// Record a desktop logical region (`x,y,w,h`, `x,y wxh`, or `wxh+x+y`)
    #[arg(short, long, value_name = "GEOM", allow_hyphen_values = true, value_parser = parse_record_region)]
    pub region: Option<RegionSpec>,

    /// Record the area occupied by the currently focused window
    #[arg(short, long)]
    pub window: bool,

    /// Target maximum frame rate (1..=240); defaults to `[record].fps`
    #[arg(long, value_parser = parse_fps)]
    pub fps: Option<u32>,

    /// Stop automatically after SECONDS; defaults to `[record].max_duration_secs`
    #[arg(long, value_name = "SECONDS", value_parser = parse_duration_secs)]
    pub duration: Option<Duration>,

    /// Hide the pointer cursor in the recorded video
    #[arg(long)]
    pub no_cursor: bool,

    /// Copy the recorded video file to the system clipboard
    #[arg(short = 'c', long, conflicts_with = "stop")]
    pub clipboard: bool,

    /// Stop an active `shotori record` session over IPC
    #[arg(long, conflicts_with_all = ["screen", "output", "region", "window", "fps", "duration", "no_cursor", "path", "toggle"])]
    pub stop: bool,

    /// Stop an active `shotori record` session if running, otherwise start recording
    #[arg(long)]
    pub toggle: bool,

    /// Suppress desktop notifications
    #[arg(short = 'n', long)]
    pub no_notify: bool,

    /// Output MP4, GIF (post-stop via ffmpeg), or directory for a timestamped MP4
    #[arg(value_name = "FILE|DIR")]
    pub path: Option<PathBuf>,
}

impl RecordArgs {
    /// Returns the explicit target flag if one was supplied, or `None` when
    /// `shotori record` was invoked with no target selector (best-effort default).
    pub fn explicit_target(&self) -> Option<SelectionTarget> {
        if let Some(output) = &self.output {
            Some(SelectionTarget::Output(output.clone()))
        } else if let Some(region) = self.region {
            Some(SelectionTarget::Region(region))
        } else if self.window {
            Some(SelectionTarget::FocusedWindow)
        } else if self.screen {
            Some(SelectionTarget::FocusedScreen)
        } else {
            None
        }
    }

    pub fn target(&self) -> SelectionTarget {
        self.explicit_target()
            .unwrap_or(SelectionTarget::FocusedScreen)
    }
}

/// Shared capture options for recognition commands. The image argument
/// belongs to each parent so its help can name the operation.
#[derive(Args, Debug, Default, Clone)]
#[command(group(
    ArgGroup::new("target")
        .args(["full", "screen", "output", "region", "window"])
        .multiple(false)
))]
pub struct ScanCapture {
    /// Capture every connected screen (default when IMAGE is omitted)
    #[arg(short, long, conflicts_with = "image")]
    pub full: bool,

    /// Capture only the currently focused screen
    #[arg(short, long, conflicts_with = "image")]
    pub screen: bool,

    /// Capture only the named output (see `shotori outputs`)
    #[arg(short, long, value_name = "NAME", conflicts_with = "image")]
    pub output: Option<String>,

    /// Capture a desktop logical region (`x,y,w,h`, `x,y wxh`, or `wxh+x+y`)
    #[arg(
        short,
        long,
        value_name = "GEOM",
        allow_hyphen_values = true,
        conflicts_with = "image"
    )]
    pub region: Option<RegionSpec>,

    /// Capture only the currently focused window (via compositor IPC)
    #[arg(short, long, conflicts_with = "image")]
    pub window: bool,

    /// Wait SECONDS before capturing from the screen
    #[arg(
        short,
        long,
        default_value_t = 0.0,
        value_parser = parse_delay,
        conflicts_with = "image"
    )]
    pub delay: f32,
}

impl ScanCapture {
    pub fn target(&self) -> SelectionTarget {
        explicit_target(
            self.full,
            self.screen,
            self.output.as_deref(),
            self.region,
            self.window,
        )
        .unwrap_or(SelectionTarget::AllScreens)
    }
}

/// Non-interactive OCR flags (`shotori ocr [OPTIONS] [IMAGE]`).
#[derive(Args, Debug, Default, Clone)]
pub struct OcrArgs {
    /// Image file to recognize (`-` for stdin); omit to capture from the screen
    #[arg(value_name = "IMAGE")]
    pub image: Option<PathBuf>,

    #[command(flatten)]
    pub capture: ScanCapture,

    /// Copy recognized text to the clipboard
    #[arg(short, long)]
    pub clipboard: bool,

    /// Write recognized text to FILE (`-` for stdout)
    #[arg(short, long, value_name = "FILE")]
    pub path: Option<PathBuf>,

    /// Print recognized text to standard output (default when neither --clipboard nor --path is given)
    #[arg(long)]
    pub stdout: bool,

    /// Suppress desktop notifications
    #[arg(short = 'n', long)]
    pub no_notify: bool,

    /// Install missing ONNX Runtime and OCR model files on first use
    #[arg(long)]
    pub download: bool,
}

impl OcrArgs {
    pub fn screen_target(&self) -> SelectionTarget {
        self.capture.target()
    }
}

/// Non-interactive QR scanner flags (`shotori qr [OPTIONS] [IMAGE]`).
#[derive(Args, Debug, Default, Clone)]
pub struct QrArgs {
    /// Image file to scan (`-` for stdin); omit to capture from the screen
    #[arg(value_name = "IMAGE")]
    pub image: Option<PathBuf>,

    #[command(flatten)]
    pub capture: ScanCapture,

    /// Copy decoded QR code text to the clipboard
    #[arg(short, long)]
    pub clipboard: bool,

    /// Write decoded QR code text to FILE (`-` for stdout)
    #[arg(short, long, value_name = "FILE")]
    pub path: Option<PathBuf>,

    /// Print decoded QR code text to standard output (default when neither --clipboard nor --path is given)
    #[arg(long)]
    pub stdout: bool,

    /// Suppress desktop notifications
    #[arg(short = 'n', long)]
    pub no_notify: bool,
}

impl QrArgs {
    pub fn screen_target(&self) -> SelectionTarget {
        self.capture.target()
    }
}

/// Desktop floating-pin flags (`shotori pin [OPTIONS] [IMAGE]`).
#[derive(Args, Debug, Default, Clone)]
#[command(
    group(
        ArgGroup::new("source")
            .args([
                "image",
                "clipboard",
                "history",
                "restore",
                "restore_id",
                "unlock",
                "toggle_hide",
                "close_all",
                "full",
                "screen",
                "output",
                "region",
                "window",
            ])
            .required(true)
            .multiple(true)
    ),
    group(
        ArgGroup::new("capture_target")
            .args(["full", "screen", "output", "region", "window"])
            .multiple(false)
    ),
    group(
        ArgGroup::new("pin_action")
            .args([
                "history",
                "restore",
                "restore_id",
                "unlock",
                "toggle_hide",
                "close_all",
            ])
            .multiple(false)
            .conflicts_with_all([
                "image",
                "clipboard",
                "full",
                "screen",
                "output",
                "region",
                "window",
                "at",
            ])
    )
)]
pub struct PinArgs {
    /// Image file to pin (`-` for stdin)
    #[arg(value_name = "IMAGE")]
    pub image: Option<PathBuf>,

    /// Pin image or plain text currently in the system clipboard
    #[arg(short, long, conflicts_with_all = ["image", "full", "screen", "region", "window"])]
    pub clipboard: bool,

    /// Open the visual Pin History window
    #[arg(long)]
    pub history: bool,

    /// Restore the most recently closed or recorded pin onto the desktop
    #[arg(long)]
    pub restore: bool,

    /// Restore a specific pin snapshot by its history ID
    #[arg(long, value_name = "ID")]
    pub restore_id: Option<String>,

    /// Unlock all click-through (ghost) pins on the active desktop
    #[arg(long, hide = !cfg!(target_os = "linux"))]
    pub unlock: bool,

    /// Hide or show all active pins on the desktop
    #[arg(long, hide = !cfg!(target_os = "linux"))]
    pub toggle_hide: bool,

    /// Close all active pins on the desktop
    #[arg(long, hide = !cfg!(target_os = "linux"))]
    pub close_all: bool,

    /// Capture and pin every connected screen
    #[arg(short, long, conflicts_with = "image")]
    pub full: bool,

    /// Capture and pin the currently focused screen
    #[arg(short, long, conflicts_with = "image")]
    pub screen: bool,

    /// Output name: captures that output, or centers IMAGE / --clipboard on it
    #[arg(short, long, value_name = "NAME")]
    pub output: Option<String>,

    /// Capture and pin a desktop logical region (`x,y,w,h`, `x,y wxh`, or `wxh+x+y`)
    #[arg(
        short,
        long,
        value_name = "GEOM",
        allow_hyphen_values = true,
        conflicts_with = "image"
    )]
    pub region: Option<RegionSpec>,

    /// Capture and pin the currently focused window (via compositor IPC)
    #[arg(short, long, conflicts_with = "image")]
    pub window: bool,

    /// Wait SECONDS before capturing from the screen
    #[arg(
        short,
        long,
        default_value_t = 0.0,
        value_parser = parse_delay,
        conflicts_with_all = ["image", "clipboard", "history", "restore", "restore_id", "unlock", "toggle_hide", "close_all"]
    )]
    pub delay: f32,

    /// Place the pin's top-left corner at global logical coordinates `x,y`
    #[arg(long, value_name = "X,Y", allow_hyphen_values = true)]
    pub at: Option<PointSpec>,
}

impl PinArgs {
    /// Screen capture target when `image` and `--clipboard` are omitted.
    pub fn capture_target(&self) -> Option<SelectionTarget> {
        if self.image.is_some() || self.clipboard {
            return None;
        }
        explicit_target(
            self.full,
            self.screen,
            self.output.as_deref(),
            self.region,
            self.window,
        )
    }
}

/// Output inspection flags (`shotori outputs [OPTIONS]`).
#[derive(Args, Debug, Default, Clone)]
pub struct OutputsArgs {
    /// Format output metadata as JSON
    #[arg(short, long)]
    pub json: bool,
}

/// Settings window flags (`shotori settings [PAGE]`).
#[derive(Args, Debug, Default, Clone)]
pub struct SettingsArgs {
    /// Initial settings section to open
    #[arg(value_enum, value_name = "PAGE")]
    pub page: Option<SettingsPage>,
}

/// Which tab opens first in the unified History window (`shotori history [TAB]`).
#[derive(ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HistoryTab {
    #[default]
    #[value(aliases = ["copied", "screenshot", "captures"])]
    Screenshots,
    #[value(alias = "pin")]
    Pins,
}

/// History browser and quick actions (`shotori history [OPTIONS] [TAB]`).
#[derive(Args, Debug, Default, Clone)]
pub struct HistoryArgs {
    /// Initial history tab to open (`screenshots` or `pins`)
    #[arg(value_enum, value_name = "TAB", conflicts_with_all = ["edit", "pin"])]
    pub tab: Option<HistoryTab>,

    /// Open a cached copied screenshot in the annotation editor by history ID
    #[arg(long, value_name = "ID", conflicts_with = "pin")]
    pub edit: Option<String>,

    /// Float a cached copied screenshot as a desktop pin by history ID
    #[arg(long, value_name = "ID")]
    pub pin: Option<String>,
}

/// Which desktop region a command targets.
#[derive(Clone, Debug, PartialEq)]
pub enum SelectionTarget {
    AllScreens,
    FocusedScreen,
    Output(String),
    Region(RegionSpec),
    FocusedWindow,
}

impl SelectionTarget {
    /// Whether resolving this target benefits from querying compositor IPC.
    pub fn uses_compositor_ipc(&self) -> bool {
        matches!(
            self,
            Self::AllScreens | Self::FocusedScreen | Self::FocusedWindow
        )
    }
}

/// Annotation tool selectable via `shotori capture --tool <TOOL>`.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolArg {
    Select,
    #[value(alias = "rect")]
    Rectangle,
    Ellipse,
    Line,
    Polyline,
    Arrow,
    Number,
    Text,
    Pencil,
    Highlighter,
    Mosaic,
    Blur,
    Magnifier,
    Spotlight,
    Eraser,
}

/// Settings window section selectable via `shotori settings [PAGE]`.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsPage {
    General,
    Appearance,
    #[value(alias = "toolbar")]
    Capture,
    Annotation,
    #[value(alias = "save")]
    Export,
    #[value(alias = "pins")]
    Pin,
    #[value(aliases = ["notify", "desktop"])]
    Notifications,
    #[value(alias = "shortcuts")]
    Keys,
    Ocr,
    #[value(alias = "record")]
    Video,
    Advanced,
    About,
}

/// Desktop logical rectangle parsed from CLI geometry strings.
///
/// Accepted forms:
/// - `x,y,w,h` (Shotori CSV, e.g. `100,200,800,600` or `-720,-100,1920,1080`)
/// - `x,y wxh` (`slurp` output, e.g. `100,200 800x600`)
/// - `wxh+x+y` / `wxh-x+y` (X11 geometry, e.g. `800x600+100+200` or `800x600-720-100`)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RegionSpec {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl fmt::Display for RegionSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{},{},{},{}", self.x, self.y, self.width, self.height)
    }
}

impl RegionSpec {
    /// The recording backends use signed 32-bit logical coordinates. Keep
    /// edge differences wide until the output origin has been subtracted.
    pub fn record_edges(self) -> Result<[i64; 4], String> {
        // Add in f64 so even a small width survives near a large origin.
        // Half pixels round towards the positive side, just as they do
        // after translating to the output's non-negative grid.
        let x = f64::from(self.x);
        let y = f64::from(self.y);
        let edges = [x, y, x + f64::from(self.width), y + f64::from(self.height)]
            .map(|v| (v + 0.5).floor());
        let range = f64::from(i32::MIN)..=f64::from(i32::MAX);
        if !edges.iter().all(|v| range.contains(v)) {
            return Err(format!(
                "recording region coordinates out of range ({self})"
            ));
        }
        let [left, top, right, bottom] = edges.map(|edge| edge as i64);
        let size = 1..=i64::from(i32::MAX);
        if !size.contains(&(right - left)) || !size.contains(&(bottom - top)) {
            return Err(format!("recording region size out of range ({self})"));
        }
        Ok([left, top, right, bottom])
    }
}

fn parse_record_region(raw: &str) -> Result<RegionSpec, String> {
    let region = raw.parse::<RegionSpec>()?;
    region.record_edges()?;
    Ok(region)
}

impl FromStr for RegionSpec {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let s = raw.trim();
        let parsed = if let Some((xy, wh)) = s.split_once(char::is_whitespace) {
            let (x, y) = parse_pair(xy.trim(), ',')?;
            let (w, h) = parse_dims(wh.trim())?;
            (x, y, w, h)
        } else if s.contains(',') {
            let parts: Vec<&str> = s.split(',').collect();
            if parts.len() != 4 {
                return Err(format!(
                    "expected 4 comma-separated numbers 'x,y,w,h', got '{raw}'"
                ));
            }
            (
                parse_num(parts[0])?,
                parse_num(parts[1])?,
                parse_num(parts[2])?,
                parse_num(parts[3])?,
            )
        } else if let Some(geom) = parse_x11_geometry(s) {
            geom
        } else {
            return Err(format!(
                "invalid region '{raw}' (expected 'x,y,w,h', 'x,y wxh', or 'wxh+x+y')"
            ));
        };

        let (x, y, width, height) = parsed;
        if width < 2.0 || height < 2.0 {
            return Err(format!(
                "region size must be at least 2x2 logical pixels (got {width}x{height})"
            ));
        }
        Ok(Self {
            x,
            y,
            width,
            height,
        })
    }
}

/// Desktop logical point parsed from `x,y`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointSpec {
    pub x: f32,
    pub y: f32,
}

impl FromStr for PointSpec {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let (x, y) = parse_pair(raw.trim(), ',')?;
        Ok(Self { x, y })
    }
}

fn parse_delay(raw: &str) -> Result<f32, String> {
    let val: f32 = raw
        .trim()
        .parse()
        .map_err(|_| format!("invalid delay '{raw}' (expected non-negative seconds)"))?;
    if !val.is_finite() || val < 0.0 {
        return Err(format!("delay must be finite and >= 0 (got '{raw}')"));
    }
    Ok(val)
}

fn parse_fps(raw: &str) -> Result<u32, String> {
    let val: u32 = raw
        .trim()
        .parse()
        .map_err(|_| format!("invalid fps '{raw}' (expected integer 1..=240)"))?;
    if !(1..=240).contains(&val) {
        return Err(format!("fps must be between 1 and 240 (got '{raw}')"));
    }
    Ok(val)
}

fn parse_duration_secs(raw: &str) -> Result<Duration, String> {
    let val: f32 = raw
        .trim()
        .parse()
        .map_err(|_| format!("invalid duration '{raw}' (expected positive seconds)"))?;
    let duration = Duration::try_from_secs_f32(val)
        .map_err(|_| format!("duration must be finite, positive and in range (got '{raw}')"))?;
    if duration.is_zero() {
        return Err(format!(
            "duration must round to at least one nanosecond (got '{raw}')"
        ));
    }
    Ok(duration)
}

fn parse_num(raw: &str) -> Result<f32, String> {
    let v: f32 = raw
        .trim()
        .parse()
        .map_err(|_| format!("invalid number '{}'", raw.trim()))?;
    if !v.is_finite() {
        return Err(format!("coordinate '{}' must be finite", raw.trim()));
    }
    Ok(v)
}

fn parse_pair(raw: &str, sep: char) -> Result<(f32, f32), String> {
    let (a, b) = raw
        .split_once(sep)
        .ok_or_else(|| format!("expected 'x{sep}y', got '{raw}'"))?;
    Ok((parse_num(a)?, parse_num(b)?))
}

fn parse_dims(raw: &str) -> Result<(f32, f32), String> {
    let (w, h) = raw
        .split_once(['x', 'X'])
        .ok_or_else(|| format!("expected 'wxh', got '{raw}'"))?;
    Ok((parse_num(w)?, parse_num(h)?))
}

/// Parse `WxH+X+Y` (where `+X`/`+Y` may be `+` or `-` signed offsets).
fn parse_x11_geometry(s: &str) -> Option<(f32, f32, f32, f32)> {
    let (w_str, rest) = s.split_once(['x', 'X'])?;
    let sign_1 = rest.find(['+', '-'])?;
    let h_str = &rest[..sign_1];
    let xy_rest = &rest[sign_1..];
    // Find the second sign after the first sign character
    let sign_2 = xy_rest[1..].find(['+', '-'])? + 1;
    let x_str = &xy_rest[..sign_2];
    let y_str = &xy_rest[sign_2..];
    Some((
        parse_num(x_str).ok()?,
        parse_num(y_str).ok()?,
        parse_num(w_str).ok()?,
        parse_num(h_str).ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn cli(v: &[&str]) -> Cli {
        Cli::try_parse_from(std::iter::once("shotori").chain(v.iter().copied())).unwrap()
    }

    #[test]
    fn bare_invocation_preserves_platform_defaults() {
        let command = cli(&[]).command.unwrap_or_default();
        #[cfg(target_os = "macos")]
        assert!(matches!(command, Command::Tray));
        #[cfg(not(target_os = "macos"))]
        {
            let Command::Capture(args) = command else {
                panic!("bare screenshot shortcut must start capture");
            };
            assert_eq!(args.target(), None);
            assert_eq!(args.tool, None);
            assert_eq!(args.delay, 0.0);
        }
        assert!(matches!(cli(&["tray"]).command, Some(Command::Tray)));
    }

    #[test]
    fn capture_supports_fullscreen_and_tool_preselection() {
        let a = cli(&["capture", "--full", "--tool", "arrow", "-d", "1.5"]);
        match a.command {
            Some(Command::Capture(g)) => {
                assert_eq!(g.target(), Some(SelectionTarget::AllScreens));
                assert_eq!(g.tool, Some(ToolArg::Arrow));
                assert_eq!(g.delay, 1.5);
            }
            other => panic!("{other:?}"),
        }

        // Short flags and rect alias
        let b = cli(&["gui", "-f", "-t", "rect"]);
        match b.command {
            Some(Command::Capture(g)) => {
                assert_eq!(g.target(), Some(SelectionTarget::AllScreens));
                assert_eq!(g.tool, Some(ToolArg::Rectangle));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn gui_targets_are_mutually_exclusive() {
        assert!(Cli::try_parse_from(["shotori", "gui", "--full", "--screen"]).is_err());
        assert!(Cli::try_parse_from(["shotori", "gui", "--full", "-o", "DP-1"]).is_err());
        assert!(Cli::try_parse_from(["shotori", "gui", "--window", "-r", "0,0,10,10"]).is_err());
    }

    #[test]
    fn region_parses_csv_slurp_x11_and_negative_origins() {
        assert_eq!(
            "10,20,300,200".parse::<RegionSpec>().unwrap(),
            RegionSpec {
                x: 10.0,
                y: 20.0,
                width: 300.0,
                height: 200.0,
            }
        );
        // Negative multi-monitor global coordinates via clap without `--`
        let a = cli(&["gui", "-r", "-720,-100,1080,1920"]);
        match a.command {
            Some(Command::Capture(g)) => assert_eq!(
                g.region,
                Some(RegionSpec {
                    x: -720.0,
                    y: -100.0,
                    width: 1080.0,
                    height: 1920.0,
                })
            ),
            other => panic!("{other:?}"),
        }
        // slurp default format: "x,y wxh"
        assert_eq!(
            "-720,-100 1080x1920".parse::<RegionSpec>().unwrap(),
            RegionSpec {
                x: -720.0,
                y: -100.0,
                width: 1080.0,
                height: 1920.0,
            }
        );
        // X11 geometry format: "wxh+x+y" and negative offsets
        assert_eq!(
            "800x600+100+200".parse::<RegionSpec>().unwrap(),
            RegionSpec {
                x: 100.0,
                y: 200.0,
                width: 800.0,
                height: 600.0,
            }
        );
        assert_eq!(
            "800x600-720-100".parse::<RegionSpec>().unwrap(),
            RegionSpec {
                x: -720.0,
                y: -100.0,
                width: 800.0,
                height: 600.0,
            }
        );
        // Degenerate dimensions are rejected
        assert!("0,0,1,100".parse::<RegionSpec>().is_err());
        assert!("0,0,-10,100".parse::<RegionSpec>().is_err());
        assert!("garbage".parse::<RegionSpec>().is_err());
    }

    #[test]
    fn full_flags_and_targets() {
        let a = cli(&[
            "full",
            "--clipboard",
            "-p",
            "/tmp",
            "-d",
            "2.5",
            "-o",
            "DP-1",
            "--stdout",
            "--no-notify",
        ]);
        match a.command {
            Some(Command::Full(f)) => {
                assert!(f.clipboard);
                assert_eq!(f.path.as_deref(), Some(Path::new("/tmp")));
                assert_eq!(f.delay, 2.5);
                assert_eq!(f.target(), SelectionTarget::Output("DP-1".into()));
                assert!(f.stdout);
                assert!(f.no_notify);
            }
            other => panic!("{other:?}"),
        }
        assert!(Cli::try_parse_from(["shotori", "full", "-s", "-o", "DP-1"]).is_err());
        assert!(Cli::try_parse_from(["shotori", "full", "-d", "-1"]).is_err());
    }

    #[test]
    fn recognition_commands_share_targets_conflicts_and_keep_operation_specific_help() {
        use clap::{CommandFactory, error::ErrorKind};
        for (cmd, description) in [
            ("ocr", "Image file to recognize"),
            ("qr", "Image file to scan"),
        ] {
            let mut parser = Cli::command();
            let help = parser
                .find_subcommand_mut(cmd)
                .unwrap()
                .render_help()
                .to_string();
            assert!(help.contains(description));
            assert_eq!(help.contains("--download"), cmd == "ocr");
            for option in [
                "--full", "--screen", "--output", "--region", "--window", "--delay",
            ] {
                assert!(help.contains(option), "{cmd} {option}");
            }
            for flags in [
                vec!["source.png", "--full"],
                vec!["source.png", "--output", "DP-1"],
                vec!["source.png", "--region", "1,2,3,4"],
                vec!["source.png", "--window"],
                vec!["--screen", "--window"],
                vec!["--full", "--output", "DP-1"],
            ] {
                let err =
                    Cli::try_parse_from(["shotori", cmd].into_iter().chain(flags)).unwrap_err();
                assert_eq!(err.kind(), ErrorKind::ArgumentConflict);
            }
            let target = |flags: &[&str]| match cli(&[&[cmd][..], flags].concat()).command {
                Some(Command::Ocr(args)) => args.screen_target(),
                Some(Command::Qr(args)) => args.screen_target(),
                other => panic!("{other:?}"),
            };
            assert_eq!(target(&[]), SelectionTarget::AllScreens);
            assert_eq!(target(&["--full"]), SelectionTarget::AllScreens);
            assert_eq!(
                target(&["-o", "DP-1"]),
                SelectionTarget::Output("DP-1".into())
            );
            assert_eq!(
                target(&["--window", "-d", "0.5"]),
                SelectionTarget::FocusedWindow
            );
            assert_eq!(
                target(&["-r", "-1,2,3,4"]),
                SelectionTarget::Region("-1,2,3,4".parse().unwrap())
            );
        }
    }

    #[test]
    fn ocr_supports_image_and_screen_targets() {
        let img = cli(&["ocr", "scan.png", "--clipboard", "--no-notify"]);
        match img.command {
            Some(Command::Ocr(o)) => {
                assert_eq!(o.image.as_deref(), Some(Path::new("scan.png")));
                assert!(o.clipboard);
                assert!(o.no_notify);
            }
            other => panic!("{other:?}"),
        }
        // Image conflicts with screen-capture flags
        assert!(Cli::try_parse_from(["shotori", "ocr", "scan.png", "--screen"]).is_err());
        assert!(Cli::try_parse_from(["shotori", "ocr", "scan.png", "-d", "1"]).is_err());

        let scr = cli(&["ocr", "--screen", "--download"]);
        match scr.command {
            Some(Command::Ocr(o)) => {
                assert!(o.image.is_none());
                assert_eq!(o.screen_target(), SelectionTarget::FocusedScreen);
                assert!(o.download);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn qr_supports_image_and_screen_targets() {
        let img = cli(&["qr", "code.png", "--clipboard", "--no-notify"]);
        match img.command {
            Some(Command::Qr(q)) => {
                assert_eq!(q.image.as_deref(), Some(Path::new("code.png")));
                assert!(q.clipboard);
                assert!(q.no_notify);
            }
            other => panic!("{other:?}"),
        }
        // Image conflicts with screen-capture flags
        assert!(Cli::try_parse_from(["shotori", "qr", "code.png", "--screen"]).is_err());
        assert!(Cli::try_parse_from(["shotori", "qr", "code.png", "-d", "1"]).is_err());

        let scr = cli(&["qr", "--screen", "--stdout"]);
        match scr.command {
            Some(Command::Qr(q)) => {
                assert!(q.image.is_none());
                assert_eq!(q.screen_target(), SelectionTarget::FocusedScreen);
                assert!(q.stdout);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn pin_requires_source_and_allows_output_placement_for_image() {
        // Bare `shotori pin` must ask for an image or capture flag
        assert!(Cli::try_parse_from(["shotori", "pin"]).is_err());

        // Image + output placement + negative `--at`
        let img = cli(&["pin", "diagram.png", "-o", "DP-1", "--at", "-300,50"]);
        match img.command {
            Some(Command::Pin(p)) => {
                assert_eq!(p.image.as_deref(), Some(Path::new("diagram.png")));
                assert_eq!(p.output.as_deref(), Some("DP-1"));
                assert_eq!(p.capture_target(), None);
                assert_eq!(p.at, Some(PointSpec { x: -300.0, y: 50.0 }));
            }
            other => panic!("{other:?}"),
        }

        // Capture-and-pin output without IMAGE
        let cap = cli(&["pin", "-o", "DP-1"]);
        match cap.command {
            Some(Command::Pin(p)) => {
                assert!(p.image.is_none());
                assert_eq!(
                    p.capture_target(),
                    Some(SelectionTarget::Output("DP-1".into()))
                );
            }
            other => panic!("{other:?}"),
        }

        // Non-output capture flags still conflict with IMAGE
        assert!(Cli::try_parse_from(["shotori", "pin", "diagram.png", "--screen"]).is_err());
        assert!(Cli::try_parse_from(["shotori", "pin", "--full", "--screen"]).is_err());

        // Clipboard, history, restore, and management flags
        assert!(matches!(
            cli(&["pin", "-c", "-o", "DP-1"]).command,
            Some(Command::Pin(PinArgs {
                clipboard: true,
                ..
            }))
        ));
        assert!(matches!(
            cli(&["pin", "--history"]).command,
            Some(Command::Pin(PinArgs { history: true, .. }))
        ));
        assert!(matches!(
            cli(&["pin", "--restore"]).command,
            Some(Command::Pin(PinArgs { restore: true, .. }))
        ));
        assert!(matches!(
            cli(&["pin", "--unlock"]).command,
            Some(Command::Pin(PinArgs { unlock: true, .. }))
        ));
        assert!(Cli::try_parse_from(["shotori", "pin", "--history", "--unlock"]).is_err());
        assert!(Cli::try_parse_from(["shotori", "pin", "--clipboard", "--screen"]).is_err());
    }

    #[test]
    fn outputs_and_settings_subcommands() {
        let out = cli(&["outputs", "--json"]);
        assert!(matches!(
            out.command,
            Some(Command::Outputs(OutputsArgs { json: true }))
        ));

        assert!(matches!(
            cli(&["settings"]).command,
            Some(Command::Settings(SettingsArgs { page: None }))
        ));
        for (name, expected) in [
            ("general", SettingsPage::General),
            ("appearance", SettingsPage::Appearance),
            ("advanced", SettingsPage::Advanced),
        ] {
            assert!(matches!(
                cli(&["settings", name]).command,
                Some(Command::Settings(SettingsArgs { page: Some(page) })) if page == expected
            ));
        }
        for name in ["video", "record"] {
            assert!(matches!(
                cli(&["settings", name]).command,
                Some(Command::Settings(SettingsArgs {
                    page: Some(SettingsPage::Video)
                }))
            ));
        }
        assert!(matches!(
            cli(&["settings", "ocr"]).command,
            Some(Command::Settings(SettingsArgs {
                page: Some(SettingsPage::Ocr)
            }))
        ));
        assert!(matches!(
            cli(&["settings", "toolbar"]).command,
            Some(Command::Settings(SettingsArgs {
                page: Some(SettingsPage::Capture)
            }))
        ));
        assert!(matches!(
            cli(&["settings", "shortcuts"]).command,
            Some(Command::Settings(SettingsArgs {
                page: Some(SettingsPage::Keys)
            }))
        ));
        assert!(matches!(
            cli(&["settings", "annotation"]).command,
            Some(Command::Settings(SettingsArgs {
                page: Some(SettingsPage::Annotation)
            }))
        ));
        for alias in ["export", "save"] {
            assert!(matches!(
                cli(&["settings", alias]).command,
                Some(Command::Settings(SettingsArgs {
                    page: Some(SettingsPage::Export)
                }))
            ));
        }
        for alias in ["pin", "pins"] {
            assert!(matches!(
                cli(&["settings", alias]).command,
                Some(Command::Settings(SettingsArgs {
                    page: Some(SettingsPage::Pin)
                }))
            ));
        }
        for alias in ["notifications", "notify", "desktop"] {
            assert!(matches!(
                cli(&["settings", alias]).command,
                Some(Command::Settings(SettingsArgs {
                    page: Some(SettingsPage::Notifications)
                }))
            ));
        }
    }

    #[test]
    fn theme_flags_carry_into_subcommands() {
        let a = cli(&["--theme", "light", "--no-config", "full", "-c"]);
        assert_eq!(a.theme.as_deref(), Some("light"));
        assert!(a.no_config);
        assert!(matches!(
            a.command,
            Some(Command::Full(FullArgs {
                clipboard: true,
                ..
            }))
        ));
    }

    #[test]
    fn capture_and_legacy_gui_accept_the_same_options() {
        for name in ["capture", "gui"] {
            let Some(Command::Capture(args)) = cli(&[name, "--window"]).command else {
                panic!("expected interactive capture");
            };
            assert_eq!(args.target(), Some(SelectionTarget::FocusedWindow));
            assert!(Cli::try_parse_from(["shotori", name, "--window", "--full"]).is_err());
        }
    }

    #[test]
    fn unknown_arguments_error() {
        assert!(Cli::try_parse_from(["shotori", "--them"]).is_err());
        assert!(Cli::try_parse_from(["shotori", "fullscreen"]).is_err());
        assert!(Cli::try_parse_from(["shotori", "full", "-x"]).is_err());
    }

    /// The generated help must stay renderable (guards the derive and ArgGroups).
    #[test]
    fn help_renders() {
        let mut buf = Vec::new();
        <Cli as clap::CommandFactory>::command()
            .write_help(&mut buf)
            .unwrap();
        let help = String::from_utf8(buf).unwrap();
        assert!(help.contains("Usage: shotori"));
        assert!(help.contains("--theme"));
        for term in [
            "capsule-light",
            "capsule-dark",
            "follow_system",
            "system language",
        ] {
            assert!(help.contains(term), "{help}");
        }
        for sub in [
            "capture", "gui", "full", "ocr", "qr", "pin", "history", "record", "outputs", "tray",
            "settings",
        ] {
            assert!(
                help.contains(sub),
                "missing subcommand {sub} in help:\n{help}"
            );
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn portal_owns_target_and_audio_requires_opt_in() {
        let parsed = cli(&[
            "record",
            "--portal",
            "--codec",
            "hevc",
            "--hdr",
            "--system-audio",
            "--microphone",
        ]);
        assert!(matches!(
            parsed.command,
            Some(Command::Record(RecordArgs {
                portal: true,
                hdr: true,
                system_audio: true,
                microphone: true,
                ..
            }))
        ));
        for args in [
            vec!["--portal", "--screen"],
            vec!["--portal", "--stop"],
            vec!["--microphone"],
            vec!["--codec", "hevc"],
        ] {
            assert!(Cli::try_parse_from(["shotori", "record"].into_iter().chain(args)).is_err());
        }
    }

    #[test]
    fn record_rejects_unrepresentable_duration_or_region_before_opening_a_session() {
        for seconds in ["1e30", "1e-20", "NaN", "inf", "-1", "0"] {
            assert!(
                Cli::try_parse_from(["shotori", "record", "--duration", seconds]).is_err(),
                "{seconds}"
            );
        }
        for region in [
            "-2000000000,0,4000000000,100",
            "0,-2000000000,100,4000000000",
            "2147483520,0,256,100",
            "0,1e30,100,100",
            "1e30,0 200x100",
            "4000000000x100-2000000000+0",
        ] {
            assert!(
                Cli::try_parse_from(["shotori", "record", "--region", region]).is_err(),
                "{region}"
            );
        }
        assert!(
            Cli::try_parse_from([
                "shotori",
                "record",
                "--duration",
                "1e-9",
                "--region",
                "-720,-100 100x200"
            ])
            .is_ok()
        );
    }

    #[test]
    fn record_subcommand_parses_defaults_targets_and_stop() {
        let a = cli(&["record"]);
        let Some(Command::Record(r)) = a.command else {
            panic!("expected record");
        };
        assert_eq!(r.fps, None);
        assert_eq!(r.duration, None);
        assert!(!r.no_cursor);
        assert!(!r.stop);
        assert_eq!(r.explicit_target(), None);
        assert_eq!(r.target(), SelectionTarget::FocusedScreen);

        let b = cli(&[
            "record",
            "--region",
            "100,200,641,481",
            "--fps",
            "30",
            "--duration",
            "5.5",
            "--no-cursor",
            "out.mp4",
        ]);
        let Some(Command::Record(r)) = b.command else {
            panic!("expected record");
        };
        assert_eq!(r.fps, Some(30));
        assert_eq!(r.duration, Some(Duration::from_millis(5500)));
        assert!(r.no_cursor);
        assert_eq!(r.path, Some(PathBuf::from("out.mp4")));
        assert!(matches!(r.target(), SelectionTarget::Region(_)));

        let c = cli(&["record", "--stop"]);
        assert!(matches!(
            c.command,
            Some(Command::Record(RecordArgs { stop: true, .. }))
        ));

        let t = cli(&["record", "--toggle", "clip.mp4"]);
        assert!(matches!(
            t.command,
            Some(Command::Record(RecordArgs { toggle: true, .. }))
        ));

        let clip = cli(&["record", "--clipboard"]);
        assert!(matches!(
            clip.command,
            Some(Command::Record(RecordArgs {
                clipboard: true,
                ..
            }))
        ));

        assert!(Cli::try_parse_from(["shotori", "record", "--fps", "0"]).is_err());
        assert!(Cli::try_parse_from(["shotori", "record", "--fps", "300"]).is_err());
        assert!(Cli::try_parse_from(["shotori", "record", "--duration", "0"]).is_err());
        assert!(Cli::try_parse_from(["shotori", "record", "--screen", "--window"]).is_err());
        assert!(Cli::try_parse_from(["shotori", "record", "--stop", "--screen"]).is_err());
        assert!(Cli::try_parse_from(["shotori", "record", "--stop", "--toggle"]).is_err());
        assert!(Cli::try_parse_from(["shotori", "record", "--stop", "--clipboard"]).is_err());
    }

    #[test]
    fn history_subcommand_parses_tabs_and_actions() {
        let default_cmd = cli(&["history"]);
        assert!(matches!(
            default_cmd.command,
            Some(Command::History(HistoryArgs {
                tab: None,
                edit: None,
                pin: None
            }))
        ));

        let pins_cmd = cli(&["history", "pins"]);
        assert!(matches!(
            pins_cmd.command,
            Some(Command::History(HistoryArgs {
                tab: Some(HistoryTab::Pins),
                ..
            }))
        ));

        let copied_alias = cli(&["history", "copied"]);
        assert!(matches!(
            copied_alias.command,
            Some(Command::History(HistoryArgs {
                tab: Some(HistoryTab::Screenshots),
                ..
            }))
        ));

        let edit_cmd = cli(&["history", "--edit", "123-45-0001"]);
        assert!(matches!(
            edit_cmd.command,
            Some(Command::History(HistoryArgs {
                edit: Some(ref id),
                ..
            })) if id == "123-45-0001"
        ));

        let pin_cmd = cli(&["history", "--pin", "123-45-0001"]);
        assert!(matches!(
            pin_cmd.command,
            Some(Command::History(HistoryArgs {
                pin: Some(ref id),
                ..
            })) if id == "123-45-0001"
        ));

        assert!(Cli::try_parse_from(["shotori", "history", "pins", "--edit", "1"]).is_err());
        assert!(Cli::try_parse_from(["shotori", "history", "--edit", "1", "--pin", "1"]).is_err());
    }
}
