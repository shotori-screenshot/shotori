"""Reduce compositor, DRM and GTK observations, checking the actual fixture."""

import csv
import itertools
import json
import math
import statistics
import sys
from collections import defaultdict
from pathlib import Path

from PIL import Image, ImageChops


def trace(path):
    layers = defaultdict(list)
    times = {}
    for line in path.read_text().splitlines():
        if line.startswith("present "):
            _, frame, t = line.split()
            times[frame] = float(t)
        elif line.startswith("layer "):
            _, frame, pid, surface, *_, buffer, left, top, r, b, dw, dh = line.split()
            layers[int(pid)].append(
                (
                    frame,
                    surface,
                    (int(left), int(top), int(r), int(b)),
                    buffer,
                    int(dw),
                    int(dh),
                )
            )
    return {
        pid: [(times[f], *rest) for f, *rest in entries if f in times]
        for pid, entries in layers.items()
    }


def check_images(path, scale, count):
    # A solid marker alone would not catch a resampled source image.
    for name, left in [("initial", 120), ("drag", 1360)]:
        image = Image.open(path / f"{name}.png").convert("RGB")
        for i in range(count):
            x, y = (
                (left, 160)
                if i == 0
                else (90 + (i - 1) % 3 * 580, 410 + (i - 1) // 3 * 220)
            )
            source = Image.open(path.parent / str(scale) / f"{i}.png").convert("RGB")
            rect = (2 * scale, 2 * scale, 318 * scale, 198 * scale)
            actual = image.crop(
                ((x + 2) * scale, (y + 2) * scale, (x + 318) * scale, (y + 198) * scale)
            )
            if ImageChops.difference(actual, source.crop(rect)).getbbox():
                raise ValueError(f"{path} {name}: pin {i} pixel mismatch")


def geometry_changes(frames, require_buffer, start, end):
    return [
        (t, rect, dw, dh)
        for old, (t, rect, buffer, dw, dh) in itertools.pairwise(frames)
        if start <= t < end
        and rect != old[1]
        and (not require_buffer or buffer != old[2])
    ]


def measure(path, traces):
    scale, count, mode, rep = path.name.split("-")
    count, scale = int(count), int(scale[0])
    full = mode == "full"
    data = json.loads((path / "data.json").read_text())
    entries = traces[scale][data["pid"]]
    surface = next(s for _, s, rect, *_ in entries if rect == (120, 160, 440, 360))
    frames = [(t, r, b, dw, dh) for t, s, r, b, dw, dh in entries if s == surface]
    logs = (path / "app.log").read_text().splitlines()
    textures = [float(line.split()[1]) for line in logs if line.startswith("texture ")]
    if full:
        if not textures:
            raise ValueError(f"{path}: missing texture probe")
        presses = [line for line in logs if line.startswith("press ")]
        if presses != ["press 180 220"] * 2:
            raise ValueError(f"{path}: unexpected button routing {presses}")
    check_images(path, scale, count)
    result = {"scale": scale, "count": count, "mode": mode, "rep": int(rep)}
    for name, samples in data["phases"].items():
        start, end = samples[0][0], samples[-1][0]

        def cost(index, key, samples=samples, duration=end - start):
            return (samples[-1][index][key] - samples[0][index][key]) * 100 / duration

        result[name + "_app_cpu"] = cost(1, "cpu")
        result[name + "_sway_cpu"] = cost(2, "cpu")
        result[name + "_app_gfx"] = cost(1, "gfx")
        result[name + "_sway_gfx"] = cost(2, "gfx")
        for key in ("vram", "gtt", "rss"):
            result[name + "_" + key] = max(s[1][key] for s in samples)
        result[name + "_textures"] = sum(start <= t < end for t in textures)
        if name == "drag":
            # Exclude the initial vptr motion, press and compositor warmup.
            start, end = start + 0.15, start + 1.95
        if name in ("burst", "fast"):
            start, end = start + 0.10, start + 1.75
        if name == "idle":
            result["idle_frames"] = sum(start <= t < end for t, *_ in frames)
        updates = geometry_changes(frames, full or name != "drag", start, end)
        # A new buffer with unchanged input bounds can correspond to
        # a late paint. Keep that separate from confirmed geometry changes.
        swaps = sum(
            start <= new[0] < end and new[2] != old[2]
            for old, new in itertools.pairwise(frames)
        )
        result[name + "_buffer_hz"] = swaps / (end - start)
        result[name + "_updates"] = len(updates)
        if name == "drag":
            gaps = sorted((b[0] - a[0]) * 1000 for a, b in itertools.pairwise(updates))
            if not gaps or updates[-1][1][0] - updates[0][1][0] < 700:
                raise ValueError(f"missed drag {path}")
            result["hz"] = len(updates) / (end - start)
            result["p95_ms"] = gaps[math.ceil(0.95 * len(gaps)) - 1]
            result["max_ms"] = max(gaps)
            result["damage_width"] = statistics.median(u[2] for u in updates)
            result["damage_height"] = statistics.median(u[3] for u in updates)
        if name in ("burst", "fast"):
            result[name + "_hz"] = len(updates) / (end - start)
        if name == "zoom":
            if not updates:
                raise ValueError(f"{path}: no zoom updates")
            result["zoom_left"] = updates[-1][1][0]
        if name == "stress":
            large = Image.open(path / "large.png").convert("RGB")
            back = Image.open(path / "back.png").convert("RGB")
            anchor = (1421 * scale, 220 * scale)
            if (
                large.getpixel(anchor) != back.getpixel(anchor)
                or all(low == high for low, high in large.getextrema())
                or large.getpixel((0, 0)) == back.getpixel((0, 0))
            ):
                raise ValueError(f"{path}: invalid stress or recovery screenshot")
            zooms = [float(l.split()[1]) for l in logs if l.startswith("zoom ")]
            if 32000 not in zooms or not any(
                abs(w - 320) < 30 for w in zooms[zooms.index(32000) :]
            ):
                raise ValueError("stress zoom or recovery failed")
    return result


def report(root):
    if not (root / "done").exists():
        raise ValueError(f"incomplete run: {root}")
    traces = {s: trace(root / str(s) / "sway.log") for s in (1, 2)}
    rows = [measure(p.parent, traces) for p in sorted(root.glob("*/data.json"))]
    if not rows:
        raise ValueError("no fixture data")
    repeats = max(row["rep"] for row in rows) + 1
    if len(rows) != 8 * repeats:
        raise ValueError("incomplete comparison matrix")
    keys = list(dict.fromkeys(k for r in rows for k in r))
    with (root / "measurements.csv").open("w") as f:
        writer = csv.DictWriter(f, fieldnames=keys)
        writer.writeheader()
        writer.writerows(rows)
    groups = defaultdict(list)
    for r in rows:
        groups[(r["scale"], r["count"], r["mode"])].append(r)
    metrics = [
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
    ]
    metrics = [key for key in metrics if key in rows[0]]
    print("scale count mode N", *metrics)
    for k, group in sorted(groups.items()):
        print(
            *k,
            len(group),
            *(round(statistics.median(r[key] for r in group), 2) for key in metrics),
        )


if __name__ == "__main__":
    report(Path(sys.argv[1]))
