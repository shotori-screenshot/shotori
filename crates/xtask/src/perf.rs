//! Linux-only, isolated benchmark runners and offline analysis.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::io::Write;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
mod canvas;
mod pin;
mod report;
mod seat;
mod trace;

#[derive(clap::Subcommand)]
pub enum Task {
    /// Print per-drag presentation statistics.
    CanvasFps {
        log: PathBuf,
    },
    /// Capture the fixed workload in private Sway.
    CanvasRun {
        #[arg(long)]
        app: Option<PathBuf>,
        #[arg(long, default_value_t = 3)]
        repeat: u16,
        #[arg(long, default_value = "/dev/dri/renderD128")]
        device: PathBuf,
        #[arg(long)]
        baseline: Option<PathBuf>,
    },
    /// Compare saved reports offline.
    CanvasCompare {
        baseline: PathBuf,
        candidate: PathBuf,
    },
    /// Benchmark the independent host against the P1 example.
    PinRun {
        baseline: PathBuf,
        #[arg(default_value_t = 3)]
        repeat: u16,
    },
    PinReport {
        directory: PathBuf,
    },
}
impl Task {
    pub fn run(self) -> Result<()> {
        match self {
            Self::CanvasFps { log } => trace::print(&log),
            Self::CanvasRun {
                app,
                repeat,
                device,
                baseline,
            } => canvas::run(app, repeat, device, baseline),
            Self::CanvasCompare {
                baseline,
                candidate,
            } => canvas::compare(&load(&candidate)?, Some(&load(&baseline)?)),
            Self::PinRun { baseline, repeat } => pin::run(&baseline, repeat),
            Self::PinReport { directory } => report::print(&directory),
        }
    }
}

const BACKGROUND: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/screenshots/shotori-en.png"
);
fn load(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(
        &fs::read(path).with_context(|| path.display().to_string())?,
    )?)
}
fn median(mut values: Vec<f64>) -> Result<f64> {
    ensure!(!values.is_empty(), "Empty sample");
    values.sort_by(f64::total_cmp);
    Ok((values[values.len() / 2] + values[(values.len() - 1) / 2]) / 2.)
}
fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms))
}
fn folder(prefix: &str) -> Result<PathBuf> {
    fs::create_dir_all("target/headless")?;
    let path = tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in("target/headless")?
        .keep()
        .canonicalize()?;
    writeln!(std::io::stdout(), "Results: {}", path.display())?;
    Ok(path)
}
fn checked(cmd: &mut Command) -> Result<()> {
    let status = cmd.status().with_context(|| format!("{cmd:?}"))?;
    ensure!(status.success(), "{cmd:?} exited with {status}");
    Ok(())
}
fn output(cmd: &mut Command) -> Result<String> {
    let result = cmd.output().with_context(|| format!("{cmd:?}"))?;
    ensure!(
        result.status.success(),
        "{cmd:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(String::from_utf8(result.stdout)?.trim().to_owned())
}
