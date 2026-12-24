//! Correlate presented compositor layers, texture logs and resource samples.
use super::{load, median, pin::position};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    io::Write,
    path::Path,
};

#[derive(Debug)]
struct Frame {
    time: f64,
    surface: u32,
    rect: [i32; 4],
    buffer: String,
    damage: [i32; 2],
}
type Trace = HashMap<u32, Vec<Frame>>;
fn trace(log: &str) -> Result<Trace> {
    let mut times = HashMap::new();
    let mut layers = Vec::new();
    for line in log.lines() {
        if !line.starts_with("present ") && !line.starts_with("layer ") {
            continue;
        }
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields.as_slice() {
            ["present", id, time] => {
                times.insert(*id, time.parse::<f64>()?);
            }
            ["layer", id, pid, surface, .., buffer, x, y, r, b, w, h] => {
                layers.push((
                    *id,
                    pid.parse::<u32>()?,
                    Frame {
                        time: 0.,
                        surface: surface.parse()?,
                        rect: [x.parse()?, y.parse()?, r.parse()?, b.parse()?],
                        buffer: buffer.to_string(),
                        damage: [w.parse()?, h.parse()?],
                    },
                ));
            }
            _ => anyhow::bail!("Invalid observation: {line}"),
        }
    }
    let mut result = Trace::new();
    for (id, pid, mut frame) in layers {
        if let Some(time) = times.get(id) {
            frame.time = *time;
            result.entry(pid).or_default().push(frame);
        }
    }
    Ok(result)
}
/// Sway can still be handling pointer round trips after the measured window.
/// Only consume complete lines while the compositor is appending observations.
pub(super) fn drag_presented(log: &str, pid: u32) -> Result<bool> {
    let complete = log.rsplit_once('\n').map_or("", |(lines, _)| lines);
    Ok(trace(complete)?
        .get(&pid)
        .is_some_and(|frames| frames.iter().any(|f| f.rect == [1360, 160, 1680, 360])))
}

fn check_images(path: &Path, scale: u32, count: u32) -> Result<()> {
    let root = path
        .parent()
        .context("Missing fixture root")?
        .join(scale.to_string());
    for (name, left) in [("initial", 120), ("drag", 1360)] {
        let shot = image::open(path.join(format!("{name}.png")))?.into_rgb8();
        for i in 0..count {
            let (x, y) = position(i, left);
            let source = image::open(root.join(format!("{i}.png")))?.into_rgb8();
            ensure!(
                source.dimensions() == (320 * scale, 200 * scale)
                    && shot.width() >= (x + 320) * scale
                    && shot.height() >= (y + 200) * scale,
                "Invalid screenshot dimensions"
            );
            for v in 2 * scale..198 * scale {
                for u in 2 * scale..318 * scale {
                    ensure!(
                        source.get_pixel(u, v) == shot.get_pixel(x * scale + u, y * scale + v),
                        "{name}: pin {i} pixel mismatch at {u},{v}"
                    );
                }
            }
        }
    }
    Ok(())
}
fn stress(path: &Path, scale: u32, logs: &str) -> Result<()> {
    let large = image::open(path.join("large.png"))?.into_rgb8();
    let back = image::open(path.join("back.png"))?.into_rgb8();
    let anchor = |img: &image::RgbImage| img.get_pixel_checked(1421 * scale, 220 * scale).copied();
    ensure!(
        anchor(&large).is_some()
            && anchor(&large) == anchor(&back)
            && large.get_pixel(0, 0) != back.get_pixel(0, 0)
            && large.pixels().any(|p| p != large.get_pixel(0, 0)),
        "Invalid stress or recovery screenshot"
    );
    let zooms = observations(logs, "zoom ")?;
    ensure!(
        zooms
            .iter()
            .skip_while(|&&w| w != 32000.)
            .any(|w| (w - 320.).abs() < 30.),
        "Stress zoom or recovery failed"
    );
    Ok(())
}
fn observations(logs: &str, prefix: &str) -> Result<Vec<f64>> {
    logs.lines()
        .filter_map(|l| l.strip_prefix(prefix))
        .map(|s| {
            Ok(s.split_whitespace()
                .next()
                .context("Missing value")?
                .parse()?)
        })
        .collect()
}
fn changes<'a>(frames: &[&'a Frame], require_buffer: bool, start: f64, end: f64) -> Vec<&'a Frame> {
    frames
        .windows(2)
        .filter(|w| {
            (start..end).contains(&w[1].time)
                && w[0].rect != w[1].rect
                && (!require_buffer || w[0].buffer != w[1].buffer)
        })
        .map(|w| w[1])
        .collect()
}
type Row = BTreeMap<String, f64>;
fn phase(
    row: &mut Row,
    name: &str,
    values: &Value,
    frames: &[&Frame],
    textures: &[f64],
    full: bool,
) -> Result<()> {
    let samples = values.as_array().context("Invalid phase")?;
    let first = samples.first().context("Missing samples")?;
    let last = samples.last().context("Missing samples")?;
    let number = |v: &Value| v.as_f64().context("Missing counter");
    let start = number(&first[0])?;
    let end = number(&last[0])?;
    ensure!(end > start, "Invalid sample duration");
    for (i, client) in [(1, "app"), (2, "sway")] {
        for k in ["cpu", "gfx"] {
            row.insert(
                format!("{name}_{client}_{k}"),
                (number(&last[i][k])? - number(&first[i][k])?) * 100. / (end - start),
            );
        }
    }
    for key in ["vram", "gtt", "rss"] {
        let mut peak = 0f64;
        for s in samples {
            peak = peak.max(number(&s[1][key])?);
        }
        row.insert(format!("{name}_{key}"), peak);
    }
    row.insert(
        format!("{name}_textures"),
        textures
            .iter()
            .filter(|&&t| (start..end).contains(&t))
            .count() as f64,
    );
    // Trim warmup and trailing idle time before counting geometry changes.
    let (start, end) = match name {
        "drag" => (start + 0.15, start + 1.95),
        "burst" | "fast" => (start + 0.10, start + 1.75),
        _ => (start, end),
    };
    let updates = changes(frames, full || name != "drag", start, end);
    let swaps = frames
        .windows(2)
        .filter(|w| (start..end).contains(&w[1].time) && w[0].buffer != w[1].buffer)
        .count();
    row.insert(format!("{name}_buffer_hz"), swaps as f64 / (end - start));
    row.insert(format!("{name}_updates"), updates.len() as f64);
    let hz = updates.len() as f64 / (end - start);
    match name {
        "idle" => {
            row.insert(
                "idle_frames".into(),
                frames
                    .iter()
                    .filter(|f| (start..end).contains(&f.time))
                    .count() as f64,
            );
        }
        "drag" => {
            let mut gaps: Vec<_> = updates
                .windows(2)
                .map(|w| (w[1].time - w[0].time) * 1000.)
                .collect();
            ensure!(
                !gaps.is_empty() && updates[updates.len() - 1].rect[0] - updates[0].rect[0] >= 700,
                "Missed drag"
            );
            gaps.sort_by(f64::total_cmp);
            row.insert("hz".into(), hz);
            row.insert("p95_ms".into(), gaps[(gaps.len() * 95).div_ceil(100) - 1]);
            row.insert("max_ms".into(), gaps[gaps.len() - 1]);
            for (i, key) in ["damage_width", "damage_height"].into_iter().enumerate() {
                row.insert(
                    key.into(),
                    median(updates.iter().map(|u| u.damage[i] as f64).collect())?,
                );
            }
        }
        "burst" | "fast" => {
            row.insert(format!("{name}_hz"), hz);
        }
        "zoom" => {
            row.insert(
                "zoom_left".into(),
                updates.last().context("No zoom updates")?.rect[0] as f64,
            );
        }
        _ => {}
    }
    Ok(())
}
fn measure(path: &Path, trace: &Trace, scale: u32, count: u32, full: bool) -> Result<Row> {
    let data = load(&path.join("data.json"))?;
    let pid = u32::try_from(data["pid"].as_u64().context("Missing PID")?)?;
    let entries = trace.get(&pid).context("Missing client")?;
    let surface = entries
        .iter()
        .find(|f| f.rect == [120, 160, 440, 360])
        .context("Missing foreground pin")?
        .surface;
    let frames: Vec<_> = entries.iter().filter(|f| f.surface == surface).collect();
    let logs = fs::read_to_string(path.join("app.log"))?;
    let textures = observations(&logs, "texture ")?;
    if full {
        ensure!(!textures.is_empty(), "Missing texture probe");
        ensure!(
            logs.lines()
                .filter(|l| l.starts_with("press "))
                .eq(["press 180 220"; 2]),
            "Unexpected button routing"
        );
    }
    check_images(path, scale, count)?;
    let mut row = Row::new();
    for name in ["idle", "drag", "zoom", "burst", "fast", "stress"] {
        if name == "stress" {
            if data["phases"][name].is_null() {
                continue;
            }
            stress(path, scale, &logs)?;
        }
        phase(
            &mut row,
            name,
            &data["phases"][name],
            &frames,
            &textures,
            full,
        )?;
    }
    Ok(row)
}
pub fn print(root: &Path) -> Result<()> {
    ensure!(
        root.join("done").is_file(),
        "Incomplete run: {}",
        root.display()
    );
    let mut rows = BTreeMap::new();
    let mut keys = BTreeSet::new();
    for scale in [1, 2] {
        let trace = trace(&fs::read_to_string(root.join(format!("{scale}/sway.log")))?)?;
        for entry in fs::read_dir(root)? {
            let path = entry?.path();
            if !path.join("data.json").is_file() {
                continue;
            }
            let filename = entry_name(&path)?;
            let Some(rest) = filename.strip_prefix(&format!("{scale}x-")) else {
                continue;
            };
            let fields: Vec<_> = rest.split('-').collect();
            let [count, mode, rep] = fields.as_slice() else {
                anyhow::bail!("Invalid case {filename}")
            };
            let (count, rep) = (count.parse::<u32>()?, rep.parse::<u16>()?);
            ensure!(
                matches!(count, 1 | 10) && matches!(*mode, "full" | "single"),
                "Invalid case {filename}"
            );
            let row = measure(&path, &trace, scale, count, *mode == "full")
                .with_context(|| filename.to_owned())?;
            keys.extend(row.keys().cloned());
            rows.insert((scale, count, mode.to_string(), rep), row);
        }
    }
    let repeats = usize::from(rows.keys().map(|k| k.3).max().context("No fixture data")?) + 1;
    ensure!(rows.len() == 8 * repeats, "Incomplete comparison matrix");
    let mut csv = fs::File::create(root.join("measurements.csv"))?;
    writeln!(
        csv,
        "scale,count,mode,rep,{}",
        keys.iter().cloned().collect::<Vec<_>>().join(",")
    )?;
    let mut groups = BTreeMap::new();
    for ((scale, count, mode, rep), row) in &rows {
        write!(csv, "{scale},{count},{mode},{rep}")?;
        for k in &keys {
            write!(
                csv,
                ",{}",
                row.get(k).map(f64::to_string).unwrap_or_default()
            )?;
        }
        writeln!(csv)?;
        groups
            .entry((scale, count, mode))
            .or_insert_with(Vec::new)
            .push(row);
    }
    let metrics = [
        "hz",
        "p95_ms",
        "idle_vram",
        "drag_app_cpu",
        "drag_sway_cpu",
        "drag_app_gfx",
        "drag_sway_gfx",
        "zoom_updates",
        "zoom_vram",
        "burst_hz",
        "fast_hz",
    ];
    writeln!(
        std::io::stdout(),
        "scale count mode N {}",
        metrics.join(" ")
    )?;
    for ((s, c, m), group) in groups {
        write!(std::io::stdout(), "{s} {c} {m} {repeats}")?;
        for key in metrics {
            write!(
                std::io::stdout(),
                " {:.2}",
                median(
                    group
                        .iter()
                        .map(|r| r.get(key).copied().context("Missing metric"))
                        .collect::<Result<_>>()?
                )?
            )?;
        }
        writeln!(std::io::stdout())?;
    }
    Ok(())
}
fn entry_name(path: &Path) -> Result<&str> {
    path.file_name()
        .and_then(|s| s.to_str())
        .context("Invalid directory name")
}

#[test]
fn presentation_and_buffer_reuse() {
    let log = "layer 1 23 45 0 0 1 1 1 a 0 0 1 1 0 0
layer 2 23 45 0 0 1 1 2 a 1 0 2 1 3 4
layer 2 24 45 0 0 1 1 3 c 0 0 1 1 0 0
layer 3 23 45 0 0 1 1 3 a 2 0 3 1 3 4
layer 4 23 45 0 0 1 1 4 b 3 0 4 1 3 4
layer 5 23 45 0 0 1 1 5 c 3 0 4 1 3 4
present 2 1.23
present 3 1.24
present 4 1.25
present 5 1.26";
    let t = trace(log).unwrap();
    let f: Vec<_> = t[&23].iter().collect();
    assert_eq!(f.len(), 4);
    assert_eq!(t[&24].len(), 1);
    assert_eq!(changes(&f, false, 1.24, 1.26).len(), 2);
    assert_eq!(changes(&f, true, 1.24, 1.26).len(), 1);
    assert!(changes(&f, true, 1.24, 1.25).is_empty());
}

#[test]
fn drag_waits_for_complete_presentation_from_the_right_client() {
    let log = "layer 7 23 45 0 0 1 1 1 a 1360 160 1680 360 0 0\npresent 7 1.23";
    assert!(!drag_presented(log, 23).unwrap());
    let complete = format!("{log}\n");
    assert!(!drag_presented(&complete, 24).unwrap());
    assert!(drag_presented(&complete, 23).unwrap());
}
