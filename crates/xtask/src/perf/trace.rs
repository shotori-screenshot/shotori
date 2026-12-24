//! Align Wayland debug timestamps to the presentation clock.
use anyhow::{Result, ensure};
use regex::Regex;
use serde_json::{Value, json};
use std::io::Write;
use std::{collections::HashSet, fs, path::Path};

pub fn read(log: &str) -> Result<Vec<Value>> {
    let stamp = Regex::new(r"^\[(\d+):(\d+):([\d.]+)\]")?;
    let button = Regex::new(r"wl_pointer#\d+\.button\(\d+, \d+, 272, ([01])\)")?;
    let request = Regex::new(r"\.feedback\(wl_surface#(\d+), new id wp_presentation_feedback#")?;
    let present = Regex::new(r"wp_presentation_feedback#\d+\.presented\((\d+), (\d+), (\d+),")?;
    let mut surfaces = HashSet::new();
    let mut drags = Vec::new();
    let mut frames = Vec::new();
    let (mut previous, mut days, mut offset) = (0., 0., f64::INFINITY);
    let mut start = None;
    let mut motions = 0;
    for line in log.lines() {
        let Some(c) = stamp.captures(line) else {
            continue;
        };
        let clock =
            c[1].parse::<f64>()? * 3600. + c[2].parse::<f64>()? * 60. + c[3].parse::<f64>()?;
        if previous - clock > 43200. {
            days += 86400.;
        }
        previous = clock;
        let time = clock + days;
        if let Some(c) = request.captures(line) {
            surfaces.insert(c[1].to_owned());
        }
        if let Some(c) = button.captures(line) {
            if &c[1] == "1" {
                ensure!(start.is_none(), "Duplicate pointer press");
                start = Some(time);
                motions = 0;
            } else if let Some(begin) = start.take() {
                ensure!(time > begin, "Invalid gesture duration");
                drags.push((begin, time, motions));
            }
        }
        if start.is_some() && line.contains("wl_pointer#") && line.contains(".motion(") {
            motions += 1;
        }
        if let Some(c) = present.captures(line) {
            let frame = ((c[1].parse::<u64>()? << 32) | c[2].parse::<u32>()? as u64) as f64
                + c[3].parse::<f64>()? / 1e9;
            // Least delayed feedback estimates the offset between epochs.
            offset = offset.min(time - frame);
            frames.push(frame);
        }
    }
    ensure!(
        surfaces.len() == 1 && !frames.is_empty() && !drags.is_empty() && start.is_none(),
        "Expected one surface with presentation feedback and complete drags"
    );
    frames.sort_by(f64::total_cmp);
    let mut rows = Vec::new();
    for (begin, end, motions) in drags {
        let seconds = (end - begin).min(3.);
        let index = |t| frames.partition_point(|frame| frame + offset < t);
        let window = &frames[index(begin)..index(begin + seconds)];
        let mut gaps: Vec<_> = window.windows(2).map(|w| (w[1] - w[0]) * 1000.).collect();
        gaps.sort_by(f64::total_cmp);
        let p95 = (gaps.len() * 95).div_ceil(100).saturating_sub(1);
        rows.push(json!({
            "seconds": seconds, "motions": motions, "frames": window.len(),
            "fps": window.len() as f64 / seconds,
            "p95_ms": gaps.get(p95), "max_ms": gaps.last(),
        }));
    }
    Ok(rows)
}
pub fn print(path: &Path) -> Result<()> {
    let rows = read(&String::from_utf8_lossy(&fs::read(path)?))?;
    writeln!(
        std::io::stdout(),
        "drag,seconds,frames,fps,p95_gap_ms,max_gap_ms"
    )?;
    for (i, row) in rows.iter().enumerate() {
        let gap = |key: &str| row[key].as_f64().map_or("NA".into(), |v| format!("{v:.3}"));
        writeln!(
            std::io::stdout(),
            "{i},{},{},{:.1},{},{}",
            gap("seconds"),
            row["frames"],
            row["fps"].as_f64().unwrap_or_default(),
            gap("p95_ms"),
            gap("max_ms")
        )?;
    }
    Ok(())
}

#[test]
fn midnight_and_incomplete_or_ambiguous_traces() {
    let log =
        "[23:59:59.970] wp_presentation#1.feedback(wl_surface#2, new id wp_presentation_feedback#3)
[23:59:59.980] wl_pointer#4.button(1, 1000, 272, 1)
[23:59:59.990] wp_presentation_feedback#3.presented(0, 20, 1000000, 0)
[00:00:00.000] wl_pointer#4.motion(1001, 2, 3)
[00:00:00.002] wp_presentation_feedback#5.presented(0, 20, 11000000, 0)
[00:00:03.005] wl_pointer#4.button(2, 1010, 272, 0)";
    let row = &read(log).unwrap()[0];
    assert_eq!(row["motions"], 1);
    assert_eq!(row["frames"], 2);
    assert_eq!(row["seconds"], 3.);
    assert!((row["p95_ms"].as_f64().unwrap() - 10.).abs() < 1e-6);
    assert!(read("").is_err());
    assert!(read(log.rsplit_once('\n').unwrap().0).is_err());
    assert!(read(&format!("{log}\n{}", log.replace("#2", "#6"))).is_err());
}
