//! # In-binary microbenchmark harness
//!
//! `shotori --bench [name]` — dispatched in `main.rs` on `argv[1]` BEFORE
//! clap runs (same convention as the `--notify` / `--clipboard-daemon`
//! child entry points). Zero new dependencies; release build only — debug
//! timings of the pure-Rust pixel code are meaningless (10–100× slower;
//! benchmark with the release install).
//!
//! Inputs are generated ONCE per benchmark (fixed-seed LCG noise, so A/B
//! runs are bit-identical) and only the measured function runs inside the
//! timing loop. Each benchmark samples until at least ~300 ms have
//! accumulated (≥2 runs, ≤25 runs; the first run is discarded as warmup)
//! and reports mean/min ms.

mod stitch;

use anyhow::{Context as _, Result, bail};

use std::time::{Duration, Instant};

pub const BENCH_ARG: &str = "--bench";

/// Deterministic LCG (fixed seed → reproducible A/B inputs)
struct Rng(u64);
impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 32
    }
    fn next_u8(&mut self) -> u8 {
        (self.next_u64() & 0xff) as u8
    }
}

/// Smooth diagonal gradient (best-case PNG compression)
fn gradient(w: u32, h: u32) -> Vec<u8> {
    let mut v = vec![0u8; (w as usize) * (h as usize) * 4];
    let mut i = 0;
    for y in 0..h {
        for x in 0..w {
            v[i] = (x % 256) as u8;
            v[i + 1] = (y % 256) as u8;
            v[i + 2] = ((x + y) % 256) as u8;
            v[i + 3] = 255;
            i += 4;
        }
    }
    v
}

/// Pure noise (worst-case PNG compression — incompressible)
fn noise(w: u32, h: u32) -> Vec<u8> {
    let mut rng = Rng(0x9e3779b97f4a7c15);
    let mut v = vec![0u8; (w as usize) * (h as usize) * 4];
    for chunk in v.chunks_mut(4) {
        chunk[0] = rng.next_u8();
        chunk[1] = rng.next_u8();
        chunk[2] = rng.next_u8();
        chunk[3] = 255;
    }
    v
}

/// Screenshot-like: flat colored blocks separated by thin 1px lines, with
/// 1–3 LSB dither (typical desktop UI — the real-world middle ground)
fn ui(w: u32, h: u32) -> Vec<u8> {
    let mut rng = Rng(0x2545f4914f6cdd1d);
    let mut v = vec![0u8; (w as usize) * (h as usize) * 4];
    const BW: u32 = 128;
    const BH: u32 = 96;
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) as usize) * 4;
            if x % BW == 0 || y % BH == 0 {
                v[i..i + 4].copy_from_slice(&[40, 40, 44, 255]);
            } else {
                let block = (x / BW).wrapping_mul(7) + y / BH;
                let c = match block % 5 {
                    0 => [236, 238, 241],
                    1 => [245, 246, 248],
                    2 => [228, 231, 236],
                    3 => [250, 250, 252],
                    _ => [222, 226, 232],
                };
                let d = (rng.next_u8() & 3) as i32;
                v[i] = (c[0] + d) as u8;
                v[i + 1] = (c[1] + d) as u8;
                v[i + 2] = (c[2] + d) as u8;
                v[i + 3] = 255;
            }
        }
    }
    v
}

/// Deterministic dense Lissajous scribble with per-point jitter — the
/// shared stroke input for the stroke/erase benches.
fn scribble(n: usize, seed: u64, w: f32, h: f32) -> Vec<geometry::Point<geometry::Pixels>> {
    let mut rng = Rng(seed);
    let mut pts = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f32 * 0.021;
        let x = (0.5 + 0.45 * t.sin()) * w + f32::from(rng.next_u8()) * 0.8;
        let y = (0.5 + 0.45 * (2.3 * t).sin()) * h + f32::from(rng.next_u8()) * 0.8;
        pts.push(geometry::point(geometry::px(x), geometry::px(y)));
    }
    pts
}

fn run(name: &str, mut workload: impl FnMut() -> Vec<u8>) -> Result<()> {
    try_run(name, || Ok(workload()))
}

/// Run until at least 300 ms of sample time (2–25 runs). A failed warmup
/// or sample invalidates the entire measurement.
fn try_run(name: &str, mut workload: impl FnMut() -> Result<Vec<u8>>) -> Result<()> {
    drop(workload().with_context(|| format!("{name} warmup"))?);
    let mut runs = 0;
    let mut total = Duration::ZERO;
    let mut min = Duration::MAX;
    let last = loop {
        let start = Instant::now();
        let result = std::hint::black_box(
            workload().with_context(|| format!("{name} sample {}", runs + 1))?,
        );
        let dt = start.elapsed();
        total += dt;
        min = min.min(dt);
        runs += 1;
        if runs == 25 || (runs >= 2 && total >= Duration::from_millis(300)) {
            break result;
        }
    };
    let mean = total / runs;
    let size_note = if last.len() > 1024 && name.starts_with("png") {
        format!(" → {} KB", last.len() / 1024)
    } else {
        String::new()
    };
    println!(
        "[bench] {name}: mean {:.1} ms  (min {:.1} ms, {runs} runs){size_note}",
        mean.as_secs_f64() * 1e3,
        min.as_secs_f64() * 1e3,
    );
    Ok(())
}

pub fn bench_main() -> i32 {
    let requested = std::env::args().nth(2).unwrap_or_else(|| "all".into());
    match measure(&requested) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("[bench] {error:#}");
            1
        }
    }
}

fn measure(requested: &str) -> Result<()> {
    println!(
        "[bench] shotori {} — profile: {}",
        env!("CARGO_PKG_VERSION"),
        if cfg!(debug_assertions) {
            "DEBUG (meaningless timings!)"
        } else {
            "release"
        }
    );
    run_groups(requested, desktop::benchmark::xrgb_converter())
}

fn run_groups(requested: &str, converter: Option<desktop::benchmark::Converter>) -> Result<()> {
    // Keep selection and the diagnostic in sync with backend capabilities.
    // Group dispatch happens before the inner timing loops.
    let mut available = vec!["all"];
    let mut group = |name: &'static str, measure: &dyn Fn() -> Result<()>| {
        available.push(name);
        if requested == "all" || requested == name {
            measure()?;
        }
        Ok::<(), anyhow::Error>(())
    };
    group("stitch", &stitch::measure)?;
    group("png", &measure_png)?;
    group("crop", &measure_crop)?;
    if let Some(convert) = converter {
        group("convert", &|| measure_conversion(convert))?;
    }
    group("rotate", &measure_rotation)?;
    group("filter", &measure_filters)?;
    group("stroke", &measure_strokes)?;
    group("move", &measure_drag)?;
    group("erase", &measure_erase)?;

    if !available.contains(&requested) {
        bail!(
            "unknown or unavailable benchmark '{requested}' (available: {})",
            available.join(" ")
        );
    }
    Ok(())
}

// PNG encoding: the Enter-key cost
fn measure_png() -> Result<()> {
    let cases = || -> Vec<(&'static str, u32, u32, Vec<u8>)> {
        vec![
            ("png1080-gradient", 1920, 1080, gradient(1920, 1080)),
            ("png1080-ui", 1920, 1080, ui(1920, 1080)),
            ("png1080-noise", 1920, 1080, noise(1920, 1080)),
            ("png4k-ui", 3840, 2160, ui(3840, 2160)),
            ("png4k-noise", 3840, 2160, noise(3840, 2160)),
        ]
    };
    for (suffix, encode) in [
        (
            "-bal",
            model::export::encode_png as fn(u32, u32, &[u8]) -> anyhow::Result<Vec<u8>>,
        ),
        (
            "-clipboard",
            model::export::encode_clipboard_png as fn(u32, u32, &[u8]) -> anyhow::Result<Vec<u8>>,
        ),
        (
            "-fast",
            model::export::encode_png_fast as fn(u32, u32, &[u8]) -> anyhow::Result<Vec<u8>>,
        ),
    ] {
        for (tag, w, h, input) in cases() {
            let name = format!("{tag}{suffix}");
            try_run(&name, || encode(w, h, &input))?;
        }
    }
    Ok(())
}

// Full export pipeline: crop (row memcpy) + encode
fn measure_crop() -> Result<()> {
    for (tag, cap, sel) in [
        (
            "crop+png1080-out-of-4k",
            ui(3840, 2160),
            (960.0_f32, 540.0, 1920.0, 1080.0),
        ),
        (
            "crop+png4k-full",
            ui(3840, 2160),
            (0.0_f32, 0.0, 3840.0, 2160.0),
        ),
    ] {
        use geometry::{Bounds, point, px, size};
        use model::export;
        let (x, y, sw, sh) = sel;
        let bounds = Bounds {
            origin: point(px(x), px(y)),
            size: size(px(sw), px(sh)),
        };
        try_run(tag, || {
            let (w, h, rgba) = export::crop(&cap, 3840, 2160, bounds, 1.0)
                .context("crop outside benchmark fixture")?;
            export::encode_png(w, h, &rgba)
        })?;
    }
    Ok(())
}

// Capture format conversion (Linux screencopy path)
fn measure_conversion(convert: desktop::benchmark::Converter) -> Result<()> {
    let (w, h) = (3840, 2160);
    // 4K XRGB8888 buffer in memory byte order B,G,R,X (stride = w*4)
    let src = ui(w, h);
    let xrgb = src
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[2], p[1], p[0], 255])
        .collect::<Vec<u8>>();
    for (name, invert) in [("convert4k-xrgb", false), ("convert4k-xrgb-yinvert", true)] {
        try_run(name, || {
            let pixels = convert(&xrgb, w as i32, h as i32, invert);
            anyhow::ensure!(pixels.len() == xrgb.len(), "incomplete pixel conversion");
            Ok(pixels)
        })?;
    }
    Ok(())
}

// Rotation (rare: rotated panels)
fn measure_rotation() -> Result<()> {
    for (name, w, h) in [("rotate1080p-90", 1920, 1080), ("rotate4k-90", 3840, 2160)] {
        let src = ui(w, h);
        run(name, || desktop::capture::rotate_clockwise(&src, w, h))?;
    }
    let src = ui(1920, 1080);
    run("rotate1080p-180-with-copy", || {
        desktop::capture::rotate_rgba(src.clone(), 1920, 1080, desktop::capture::Transform::Rot180)
    })?;
    Ok(())
}

// Annotation filters on a 1080p selection (the drag-jank path)
fn measure_filters() -> Result<()> {
    use annotation::{Annotations, ShapeKind};
    use geometry::{Bounds, point, px, size};
    let (w, h) = (1920u32, 1080u32);
    let sel = Bounds::new(point(px(0.), px(0.)), size(px(1920.), px(1080.)));
    let make = |kind: ShapeKind| {
        let mut a = Annotations::default();
        a.toggle(kind);
        a.set_tool_size(24.); // strongest filter (spec max is 48, 24 = old L)
        a.begin(point(px(100.), px(100.)), sel, false);
        a.drag_to(point(px(800.), px(600.)), sel, false);
        a.end();
        a
    };
    let base = ui(w, h);
    for (ann, tag) in [
        (make(ShapeKind::Mosaic), "mosaic1080p-strength24"),
        (make(ShapeKind::Blur), "blur1080p-strength24"),
    ] {
        run(tag, || {
            let mut rgba = base.clone();
            ann.rasterize(&mut rgba, w, h, point(px(0.), px(0.)), 1.0);
            rgba
        })?;
    }
    Ok(())
}

// Dense freehand stroke export (the Ctrl+C cost after a long
// pencil stroke: full coverage() replay over every capsule)
fn measure_strokes() -> Result<()> {
    use annotation::{Annotations, ShapeKind};
    use geometry::{Bounds, point, px, size};

    for (w, h, n, tag) in [
        (1920u32, 1080u32, 2000usize, "stroke1080p-p2000"),
        (3840u32, 2160u32, 6000usize, "stroke4k-p6000"),
    ] {
        let sel = Bounds::new(point(px(0.), px(0.)), size(px(w as f32), px(h as f32)));
        let pts = scribble(n, 0x51ed270b, w as f32, h as f32);
        let mut ann = Annotations::default();
        ann.toggle(ShapeKind::Pencil);
        ann.begin(pts[0], sel, false);
        for p in &pts[1..] {
            ann.drag_to(*p, sel, false);
        }
        ann.end();
        let base = ui(w, h);
        run(tag, || {
            let mut rgba = base.clone();
            ann.rasterize(&mut rgba, w, h, point(px(0.), px(0.)), 1.0);
            rgba
        })?;
    }
    Ok(())
}

// Selected-shape drag cost (the move-jank gate)
//
// `move-frame-*` — ONE frame while dragging a selected shape.
// Mirrors `filtered_preview` while a move/handle drag is in flight:
// the dragged shape's committed entry changes in place, so the
// committed-prefix cache misses and the whole composite replays
// (full-frame base copy + every committed shape re-rasterized) per
// pointer move.
fn measure_drag() -> Result<()> {
    use annotation::{Annotations, ShapeKind};
    use geometry::{Bounds, point, px, size};
    for (lens, tag) in [
        (false, "move-frame-full-1080p"),
        (true, "move-frame-full-lens-1080p"),
    ] {
        let (w, h) = (1920u32, 1080u32);
        let sel = Bounds::new(point(px(0.), px(0.)), size(px(1920.), px(1080.)));
        let mut ann = Annotations::default();
        for s in 0..3 {
            let pts = scribble(300, 0xa1 + s, w as f32, h as f32);
            ann.toggle(ShapeKind::Pencil);
            ann.begin(pts[0], sel, false);
            for p in &pts[1..] {
                ann.drag_to(*p, sel, false);
            }
            ann.end();
        }
        for k in 0..2 {
            ann.toggle(ShapeKind::Rectangle);
            ann.begin(point(px(120. + k as f32 * 400.), px(140.)), sel, false);
            ann.drag_to(point(px(360. + k as f32 * 400.), px(320.)), sel, false);
            ann.end();
        }
        ann.toggle(ShapeKind::Mosaic);
        ann.set_tool_size(24.);
        ann.begin(point(px(200.), px(500.)), sel, false);
        ann.drag_to(point(px(900.), px(950.)), sel, false);
        ann.end();
        if lens {
            ann.toggle(ShapeKind::Magnifier);
            ann.begin(point(px(1000.), px(300.)), sel, false);
            ann.drag_to(point(px(1400.), px(700.)), sel, false);
            ann.end();
        }
        // The dragged shape: stroke #1 (in-place edit, prefix miss).
        let before = ann
            .shape(1)
            .cloned()
            .context("benchmark drag fixture has no second stroke")?;
        let base = ui(w, h);
        run(tag, || {
            let mut a = ann.render_snapshot();
            let p = point(px(3.), px(2.));
            a.place_shapes(&[(1, before.clone())], p);
            let mut rgba = base.clone();
            Annotations::rasterize_shapes(a.visible(), &mut rgba, w, h, point(px(0.), px(0.)), 1.0);
            rgba
        })?;

        // Same scene through the split-plane path `filtered_preview`
        // actually takes during a drag: base composited once without
        // the replay set (dragged shape + lens), then per frame only
        // the replay set repaints over a fresh copy of that base.
        let replay: Vec<usize> = if lens { vec![1, 5] } else { vec![1] };
        let mut base_plane = base.clone();
        Annotations::rasterize_shapes(
            ann.visible()
                .enumerate()
                .filter(|(ix, _)| !replay.contains(ix))
                .map(|(_, s)| s),
            &mut base_plane,
            w,
            h,
            point(px(0.), px(0.)),
            1.0,
        );
        let split_tag = tag.replace("full", "split");
        run(&split_tag, || {
            // One pointer move: place the dragged shape at its new
            // position, then repaint only the replay set.
            let mut a = ann.render_snapshot();
            a.place_shapes(&[(1, before.clone())], point(px(3.), px(2.)));
            let mut rgba = base_plane.clone();
            Annotations::rasterize_shapes(
                a.committed()
                    .iter()
                    .enumerate()
                    .filter(|(ix, _)| replay.contains(ix))
                    .map(|(_, s)| s),
                &mut rgba,
                w,
                h,
                point(px(0.), px(0.)),
                1.0,
            );
            rgba
        })?;

        if !lens {
            // Pre-baked sprite blit over dirty-rect base buffer (#32 CPU
            // band cost, before GPU zero-upload DragPreviewPlanes reduces
            // live Overlay moves to a 0-allocation Bounds offset).
            let baked = Annotations::bake_source_over_layer(&[&before], 1.0)
                .context("baking the benchmark drag sprite")?;
            let mut working = base_plane.clone();
            run("move-frame-sprite-blit-1080p", || {
                let delta = point(px(3.), px(2.));
                let b = before.raster_dirty_bounds();
                let x0 =
                    (f32::from(b.left() + delta.x).floor() as isize).clamp(0, w as isize) as usize;
                let y0 =
                    (f32::from(b.top() + delta.y).floor() as isize).clamp(0, h as isize) as usize;
                let x1 =
                    (f32::from(b.right() + delta.x).ceil() as isize).clamp(0, w as isize) as usize;
                let y1 =
                    (f32::from(b.bottom() + delta.y).ceil() as isize).clamp(0, h as isize) as usize;
                for row in y0..y1 {
                    let start = (row * w as usize + x0) * 4;
                    let end = (row * w as usize + x1) * 4;
                    working[start..end].copy_from_slice(&base_plane[start..end]);
                }
                baked.blit(&mut working, w, h, point(px(0.), px(0.)), 1.0, delta);
                vec![working[0]]
            })?;
        }
    }
    Ok(())
}

// Object eraser cost profile
//
// Whole-shape deletion paths (issues #14, #41):
// * `erase-sweep-20x100pt` — brush sweep interpolated across 20
//   committed 100-point strokes (live `shape_erased` + removal).
fn measure_erase() -> Result<()> {
    use annotation::{Annotations, ShapeKind};
    use geometry::{Bounds, point, px, size};

    let (w, h) = (1920u32, 1080u32);
    let sel = Bounds::new(point(px(0.), px(0.)), size(px(w as f32), px(h as f32)));
    let mut ann = Annotations::default();
    for s in 0..20 {
        let pts = scribble(100, 0xb00 + s, w as f32, h as f32);
        ann.toggle(ShapeKind::Pencil);
        ann.begin(pts[0], sel, false);
        for p in &pts[1..] {
            ann.drag_to(*p, sel, false);
        }
        ann.end();
    }
    let primed = ann.render_snapshot();

    {
        let trail = scribble(400, 0xb00 + 5, w as f32, h as f32);
        run("erase-sweep-20x100pt", || {
            let mut a = primed.render_snapshot();
            a.toggle(ShapeKind::Eraser);
            a.begin(trail[0], sel, false);
            for p in &trail[1..] {
                a.drag_to(*p, sel, false);
            }
            a.end();
            vec![a.committed().len() as u8]
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_benchmark_is_excluded_from_the_suggestion() {
        let error = run_groups("convert", None).unwrap_err().to_string();
        let (_, choices) = error.split_once("available: ").unwrap();
        assert!(choices.contains("stitch"));
        assert!(!choices.contains("convert"));

        let converter =
            |_: &[u8], _: i32, _: i32, _: bool| unreachable!("unknown group must not run");
        let error = run_groups("absent", Some(converter))
            .unwrap_err()
            .to_string();
        assert!(error.contains(" convert "));
    }

    #[test]
    fn failed_samples_abort_before_reporting_a_timing() {
        for (failure, message) in [(0, "warmup"), (1, "sample 1"), (2, "sample 2")] {
            let mut calls = 0;
            let error = try_run("broken", || {
                calls += 1;
                if calls == failure + 1 {
                    bail!("fixture failed");
                }
                Ok(Vec::new())
            })
            .unwrap_err();
            assert_eq!(calls, failure + 1);
            assert_eq!(
                format!("{error:#}"),
                format!("broken {message}: fixture failed")
            );
        }
    }
}
