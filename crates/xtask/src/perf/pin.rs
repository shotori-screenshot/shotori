//! Run the P1 comparison matrix with a private compositor per scale.
use super::{
    BACKGROUND, checked, folder, output, report,
    seat::{Mode, Process, Seat},
    sleep,
};
use anyhow::{Context, Result, ensure};
use rustix::{
    param,
    time::{ClockId, clock_gettime},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

pub fn run(baseline: &Path, repeat: u16) -> Result<()> {
    ensure!(repeat > 0, "At least one repetition is required");
    let baseline = baseline.canonicalize()?;
    let root = folder("pin-p1-")?;
    for (name, pkg) in [("output", "wlroots-0.20"), ("texture", "gtk4")] {
        let flags = output(Command::new("pkg-config").args(["--cflags", "--libs", pkg]))?;
        checked(
            Command::new("cc")
                .args(["-shared", "-fPIC"])
                .arg(format!("scripts/pin-p1/{name}.c"))
                .arg("-o")
                .arg(root.join(format!("{name}.so")))
                .args(flags.split_whitespace())
                .arg("-ldl"),
        )?;
    }
    // Copy without compositor file capabilities for the private probe.
    let sway = root.join("sway");
    fs::copy(output(Command::new("which").arg("sway"))?, &sway)?;
    fs::set_permissions(sway, fs::Permissions::from_mode(0o700))?;
    for name in ["vptr", "examples/pin_p1"] {
        fs::copy(
            Path::new("target/release").join(name),
            root.join(Path::new(name).file_name().context("Missing binary name")?),
        )?;
    }
    capture(&root, &baseline, repeat)?;
    fs::write(root.join("done"), "")?;
    report::print(&root)
}
pub fn position(i: u32, left: u32) -> (u32, u32) {
    if i == 0 {
        (left, 160)
    } else {
        (90 + (i - 1) % 3 * 580, 410 + (i - 1) / 3 * 220)
    }
}
fn stats(pid: u32) -> Result<Value> {
    let root = Path::new("/proc").join(pid.to_string());
    let stat = fs::read_to_string(root.join("stat"))?;
    let mut fields = stat
        .rsplit_once(')')
        .context("Bad proc stat")?
        .1
        .split_whitespace()
        .skip(11);
    let cpu = fields.next().context("Missing utime")?.parse::<f64>()?
        + fields.next().context("Missing stime")?.parse::<f64>()?;
    let pages = fs::read_to_string(root.join("statm"))?
        .split_whitespace()
        .nth(1)
        .context("Missing RSS")?
        .parse::<f64>()?;
    let mut clients = HashMap::new();
    for fd in fs::read_dir(root.join("fdinfo"))? {
        let text = match fs::read_to_string(fd?.path()) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            other => other?,
        };
        let map: HashMap<_, _> = text.lines().filter_map(|s| s.split_once(':')).collect();
        if let Some(id) = map.get("drm-client-id") {
            let field = |key: &str| {
                map.get(key)
                    .and_then(|s| s.split_whitespace().next())
                    .unwrap_or("0")
                    .parse::<f64>()
            };
            clients.insert(
                id.trim().to_owned(),
                [
                    field("drm-memory-vram")?,
                    field("drm-memory-gtt")?,
                    field("drm-engine-gfx")?,
                ],
            );
        }
    }
    let sum = |i: usize| clients.values().map(|v| v[i]).sum::<f64>();
    Ok(json!({
        "cpu": cpu / param::clock_ticks_per_second() as f64,
        "rss": pages * param::page_size() as f64 / 1048576.,
        "vram": sum(0)/1024., "gtt": sum(1)/1024., "gfx": sum(2)/1e9,
    }))
}
struct Case<'a> {
    seat: &'a mut Seat,
    app: Process,
    dir: &'a Path,
    scale: u32,
    data: Value,
}
impl Case<'_> {
    fn snap(&self, name: &str) -> Result<()> {
        self.seat.snap(
            &self.dir.join(format!("{name}.png")),
            &self.scale.to_string(),
        )
    }
    fn phase(&mut self, name: &str, cmd: &str, ms: u64) -> Result<()> {
        self.app.alive()?;
        let begin = Instant::now();
        if !cmd.is_empty() {
            self.seat.send(cmd)?;
        }
        let mut rows = Vec::new();
        loop {
            let done = begin.elapsed() >= Duration::from_millis(ms);
            let t = clock_gettime(ClockId::Monotonic);
            rows.push(json!([
                t.tv_sec as f64 + t.tv_nsec as f64 / 1e9,
                stats(self.app.id())?,
                stats(self.seat.sway.id())?
            ]));
            if done {
                break;
            }
            sleep(95);
        }
        self.data["phases"][name] = Value::Array(rows);
        fs::write(self.dir.join("data.json"), serde_json::to_vec(&self.data)?)?;
        Ok(())
    }
    fn exercise(&mut self, stress: bool) -> Result<()> {
        self.seat.send("click 115 220\nclick 180 220")?;
        sleep(550);
        self.snap("initial")?;
        self.phase("idle", "", 1050)?;
        self.phase("drag", "drag 180 220 1420 220 700 3", 2000)?;
        let deadline = Instant::now() + Duration::from_secs(5);
        let log = self.seat.root.join("sway.log");
        while !report::drag_presented(&fs::read_to_string(&log)?, self.app.id())? {
            self.app.alive()?;
            self.seat.sway.alive()?;
            ensure!(
                Instant::now() < deadline,
                "No presented drag endpoint in {}",
                log.display()
            );
            sleep(50);
        }
        // Allow the release and final border paint to settle before the pixel check.
        sleep(120);
        self.snap("drag")?;
        self.seat.send("move 1421 220")?;
        sleep(120);
        self.phase("zoom", "scroll 1 14", 750)?;
        self.snap("zoom")?;
        if stress {
            self.seat.send("move 1421 220")?;
            sleep(120);
            self.phase("stress", "scroll 1 40", 2200)?;
            self.snap("large")?;
            self.seat.send("move 1421 220\nscroll -1 41")?;
            sleep(2300);
            self.snap("back")?;
            self.seat.send("move 1421 220\nscroll 1 14")?;
            sleep(850);
        }
        self.seat.send("move 1421 220")?;
        sleep(150);
        let burst = ("scroll -1\n".repeat(6) + &"scroll 1\n".repeat(6)).repeat(10);
        self.phase("burst", burst.trim_end(), 2250)?;
        self.snap("burst")?;
        self.seat.send("move 1422 220")?;
        sleep(180);
        self.phase(
            "fast",
            "scroll -1 6 6\nscroll 1 6 6\n".repeat(26).trim_end(),
            2500,
        )?;
        self.snap("fast")?;
        self.app.alive()
    }
}
fn case(
    seat: &mut Seat,
    root: &Path,
    baseline: &Path,
    scale: u32,
    count: u32,
    full: bool,
    rep: u16,
) -> Result<()> {
    let mode = if full { "full" } else { "single" };
    let dir = root.join(format!("{scale}x-{count}-{mode}-{rep}"));
    fs::create_dir(&dir)?;
    seat.send("move 50 50")?;
    let independent = |cmd: &mut Command, i: u32| {
        let (x, y) = position(i, 120);
        cmd.arg("pin")
            .arg(seat.root.join(format!("{i}.png")))
            .arg("--at")
            .arg(format!("{x},{y}"));
    };
    let mut cmd = if full {
        let mut cmd = seat.command(&root.join("pin_p1"))?;
        cmd.args((0..count).map(|i| seat.root.join(format!("{i}.rgba"))));
        cmd
    } else {
        let mut cmd = seat.command(baseline)?;
        independent(&mut cmd, 0);
        cmd
    };
    let app = Process::start(
        cmd.env("LD_PRELOAD", root.join("texture.so")),
        &dir.join("app.log"),
    )?;
    sleep(950);
    if !full {
        for i in 1..count {
            let mut cmd = seat.command(Path::new("timeout"))?;
            cmd.arg("5").arg(baseline);
            independent(&mut cmd, i);
            checked(&mut cmd)?;
        }
    }
    sleep(450);
    let data = json!({"pid":app.id(),"phases":{}});
    Case {
        seat,
        app,
        dir: &dir,
        scale,
        data,
    }
    .exercise(full && count == 1 && rep == 0)
}
pub fn capture(root: &Path, baseline: &Path, repeat: u16) -> Result<()> {
    let source = image::open(BACKGROUND)?;
    for scale in [1, 2] {
        let work = root.join(scale.to_string());
        fs::DirBuilder::new().mode(0o700).create(&work)?;
        fs::write(work.join("pin-p1-seat"), "")?;
        let mut image = source
            .resize_exact(
                320 * scale,
                200 * scale,
                image::imageops::FilterType::CatmullRom,
            )
            .to_rgba8();
        for i in 0..10 {
            for y in 4..50 * scale {
                for x in 4..50 * scale {
                    image.put_pixel(x, y, image::Rgba([240, 30 + i * 20, 60, 255]));
                }
            }
            image.save(work.join(format!("{i}.png")))?;
            fs::write(work.join(format!("{i}.rgba")), image.as_raw())?;
        }
        let mut seat = Seat::start(
            &work,
            Mode {
                width: 1920,
                height: 1080,
                scale,
                device: Path::new("/dev/dri/renderD128"),
                sway: &root.join("sway"),
                preload: Some(root.join("output.so")),
                background: "#333333 solid_color",
                vptr: &root.join("vptr"),
            },
        )?;
        for rep in 0..repeat {
            for count in [1, 10] {
                for full in [rep % 2 != 0, rep % 2 == 0] {
                    case(&mut seat, root, baseline, scale, count, full, rep)?;
                    sleep(160);
                }
            }
        }
    }
    Ok(())
}
