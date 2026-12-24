//! Fixed single-surface workload and offline comparison of saved JSON reports.
use super::{
    BACKGROUND, checked, folder, load, median, output,
    seat::{Mode, Process, Seat},
    sleep, trace,
};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde_json::{Value, json};
use std::io::Write;
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, symlink},
    path::{Path, PathBuf},
    process::Command,
};

const INK: &str = "200 150 1200 660";
const CASES: [(&str, &str, &str); 10] = [
    ("select", "", "90 70 1390 780"),
    ("move", "", "640 400 750 480"),
    ("move_back", "", "750 480 640 400"),
    ("pencil", "b", INK),
    ("highlight_stacked", "h", INK),
    ("mosaic_stacked", "m", INK),
    ("highlight", "ctrl-z ctrl-z ctrl-z h", INK),
    ("mosaic", "ctrl-z m", INK),
    ("lens", "ctrl-z g", INK),
    ("pencil_over_lens", "b", INK),
];
pub fn capture(dir: &Path, device: &Path) -> Result<()> {
    let parent = dir.parent().context("Missing run directory")?;
    symlink(BACKGROUND, dir.join("background.png"))?;
    let mut seat = Seat::start(
        dir,
        Mode {
            width: 1536,
            height: 960,
            scale: 2,
            device,
            sway: Path::new("sway"),
            preload: None,
            background: "./background.png stretch",
            vptr: &parent.join("vptr"),
        },
    )?;
    let mut app = Process::start(
        seat.command(&parent.join("shotori"))?
            .arg("capture")
            .env("WAYLAND_DEBUG", "client"),
        &dir.join("app.log"),
    )?;
    sleep(2000);
    for (name, keys, route) in CASES {
        app.alive()?;
        for key in keys.split_whitespace() {
            seat.send(&format!("key {key}"))?;
            sleep(500);
        }
        seat.send(&format!("drag {route} 1000 3"))?;
        sleep(4300);
        seat.snap(&dir.join(format!("{name}.png")), "0.5")?;
    }
    app.alive()
}
fn sample(dir: &Path) -> Result<Value> {
    let bytes = fs::read(dir.join("app.log"))?;
    let log = String::from_utf8_lossy(&bytes);
    let rows = trace::read(&log)?;
    // Missing shortcuts can make a crop move look like a fast filter.
    let keys = Regex::new(r"wl_keyboard#\d+\.key\(\d+, \d+, (\d+), 1\)")?;
    let received: Vec<_> = keys.captures_iter(&log).map(|c| c[1].to_owned()).collect();
    let mut expected = Vec::new();
    for key in CASES.iter().flat_map(|case| case.1.split_whitespace()) {
        let codes: &[&str] = match key {
            "b" => &["48"],
            "h" => &["35"],
            "m" => &["50"],
            "g" => &["34"],
            "ctrl-z" => &["29", "44"],
            _ => anyhow::bail!("Unknown benchmark shortcut {key}"),
        };
        expected.extend_from_slice(codes);
    }
    ensure!(
        received == expected && rows.len() == CASES.len(),
        "Incomplete input sequence in {}",
        dir.display()
    );
    let mut run = json!({});
    for ((name, _, _), row) in CASES.into_iter().zip(rows) {
        ensure!(
            row["seconds"] == 3. && row["motions"] != 0,
            "Incomplete input for {name}"
        );
        run[name] = row;
    }
    Ok(run)
}
fn summary(report: &Value) -> Result<Vec<[f64; 4]>> {
    ensure!(report["environment"].is_object(), "Missing environment");
    let runs = report["runs"].as_array().context("Missing runs")?;
    ensure!(
        !runs.is_empty()
            && runs
                .iter()
                .all(|r| r.as_object().is_some_and(|m| m.len() == CASES.len())),
        "Empty or incomplete suite"
    );
    let mut result = Vec::new();
    for (name, _, _) in CASES {
        let mut stats = [0.; 4];
        for (stat, key) in stats.iter_mut().zip(["fps", "p95_ms", "max_ms", "motions"]) {
            *stat = median(
                runs.iter()
                    .map(|r| {
                        r[name][key]
                            .as_f64()
                            .filter(|v| v.is_finite() && *v > 0.)
                            .with_context(|| format!("Missing or invalid {key} for {name}"))
                    })
                    .collect::<Result<_>>()?,
            )?;
        }
        result.push(stats);
    }
    Ok(result)
}
pub fn compare(report: &Value, baseline: Option<&Value>) -> Result<()> {
    ensure!(
        baseline.is_none_or(|b| b["environment"] == report["environment"]),
        "Machine or workload changed. Record a new baseline."
    );
    let old = baseline.map(summary).transpose()?;
    let current = summary(report)?;
    let mut failed = false;
    writeln!(
        std::io::stdout(),
        "scenario                FPS    P95 ms   max ms  motions    FPS delta    P95 delta"
    )?;
    for (i, (name, _, _)) in CASES.iter().enumerate() {
        let [fps, p95, max, motions] = current[i];
        let mut line = format!("{name:21} {fps:6.1} {p95:9.2} {max:8.2} {motions:8.0}");
        if let Some(prev) = &old {
            let [rate, gap, _, count] = prev[i];
            ensure!(
                (motions - count).abs() <= 0.05 * count,
                "Incompatible input count for {name}"
            );
            let delta = fps / rate - 1.;
            let diff = p95 - gap;
            line += &format!(" {:+10.1}% {diff:+11.2}", delta * 100.);
            if delta < -0.10 || diff > 2f64.max(gap * 0.25) {
                line += "  REGRESSION";
                failed = true;
            }
        }
        writeln!(std::io::stdout(), "{line}")?;
    }
    ensure!(!failed, "Performance regression");
    Ok(())
}
fn digest(path: &Path) -> Result<String> {
    Ok(output(Command::new("sha256sum").arg(path))?
        .split_whitespace()
        .next()
        .context("Missing digest")?
        .into())
}
pub fn run(
    app: Option<PathBuf>,
    repeat: u16,
    device: PathBuf,
    baseline: Option<PathBuf>,
) -> Result<()> {
    ensure!(repeat > 0, "--repeat must be positive");
    let baseline = baseline.as_deref().map(load).transpose()?;
    let device = device.canonicalize()?;
    if app.is_none() {
        checked(Command::new("cargo").args([
            "build",
            "--locked",
            "--release",
            "-p",
            "shotori",
            "-p",
            "vptr",
        ]))?;
    }
    let root = folder("perf.")?;
    let binary = root.join("shotori");
    fs::copy(
        app.unwrap_or_else(|| "target/release/shotori".into()),
        &binary,
    )?;
    fs::copy("target/release/vptr", root.join("vptr"))?;
    let gpu = Path::new("/sys/class/drm")
        .join(device.file_name().context("Invalid device")?)
        .join("device")
        .canonicalize()?;
    let environment = json!({
        "suite": 1, "cases": CASES, "background": digest(Path::new(BACKGROUND))?,
        "output": "3072x1920@120/2", "device": device, "gpu": gpu,
        "machine": output(Command::new("uname").arg("-n"))?,
        "arch": output(Command::new("uname").arg("-m"))?,
        "sway": output(Command::new("sway").arg("--version"))?,
    });
    if let Some(b) = &baseline {
        summary(b)?;
        ensure!(
            b["environment"] == environment,
            "Machine or workload changed"
        );
    }
    let mut runs = Vec::new();
    for n in 1..=repeat {
        writeln!(std::io::stdout(), "Run {n}/{repeat}")?;
        let dir = root.join(n.to_string());
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
        capture(&dir, &device)?;
        fs::write(dir.join("done"), "")?;
        runs.push(sample(&dir)?);
    }
    let report = json!({"environment":environment,"binary":digest(&binary)?,"runs":runs});
    fs::write(
        root.join("report.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    compare(&report, baseline.as_ref())
}
#[test]
fn thresholds_median_and_incompatible_reports() {
    let make = |fps: f64, gap: f64, motions: u32| {
        let mut row = json!({});
        for (name, _, _) in CASES {
            row[name] = json!({"fps":fps,"p95_ms":gap,"max_ms":40,"motions":motions});
        }
        json!({"environment":{"suite":1},"runs":[row]})
    };
    let base = make(120., 8.3, 1000);
    let check = |r: &Value| compare(r, Some(&base));
    assert!(check(&make(109., 10., 1000)).is_ok());
    for r in [
        make(105., 8.3, 1000),
        make(120., 12., 1000),
        make(120., 8.3, 500),
        make(f64::NAN, 8.3, 1000),
    ] {
        assert!(check(&r).is_err());
    }
    let mut other = base.clone();
    other["runs"] = json!([
        base["runs"][0],
        base["runs"][0],
        make(35., 8.3, 1000)["runs"][0]
    ]);
    assert!(check(&other).is_ok());
    other["environment"]["suite"] = json!(2);
    assert!(check(&other).is_err());
    other["runs"][0]["select"] = Value::Null;
    assert!(summary(&other).is_err());
}
