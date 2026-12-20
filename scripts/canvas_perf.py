"""Record or compare repeatable Shotori canvas drags on private Sway."""

import argparse
import hashlib
import json
import math
import re
from pathlib import Path
import platform
import shutil
from statistics import median
import subprocess
import sys
import tempfile
import time

from canvas_capture import BACKGROUND, CASES
from canvas_trace import measure, read_trace

ROOT = Path(__file__).resolve().parents[1]
NAMES = [case[0] for case in CASES]


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def read_run(folder):
    # Key codes are the Linux evdev events sent by vptr. Missing shortcuts
    # could otherwise make a cheap crop move look like a fast filter.
    codes = {"b": [48], "h": [35], "m": [50], "g": [34], "ctrl-z": [29, 44]}
    expected = [code for _, keys, _ in CASES for key in keys.split() for code in codes[key]]
    with (folder / "app.log").open(errors="replace") as f:
        drags, frames = read_trace(f)
        f.seek(0)
        pressed = re.compile(r"wl_keyboard#\d+\.key\(\d+, \d+, (\d+), 1\)")
        received = [int(key[1]) for line in f if (key := pressed.search(line))]
    if received != expected or len(drags) != len(CASES):
        raise ValueError(f"Incomplete input sequence in {folder}")
    result = {}
    for name, drag in zip(NAMES, drags):
        sample = measure(drag, frames)
        if sample["seconds"] < 3 or not sample["motions"]:
            raise ValueError(f"Incomplete input for {name}")
        result[name] = sample
    return result


def record(folder, app, vptr, device):
    folder.mkdir(mode=0o700)
    worker = Path(__file__).resolve().with_name("canvas_capture.py")
    subprocess.run(["niri", "msg", "action", "spawn", "--", "timeout", "90",
                    sys.executable, worker, folder, app, vptr, device], check=True, timeout=10)
    deadline = time.monotonic() + 95
    while not (folder / "done").exists():
        if (folder / "failure").exists():
            raise ValueError((folder / "failure").read_text())
        if time.monotonic() > deadline:
            raise ValueError(f"Capture timed out in {folder}")
        time.sleep(0.5)
    return read_run(folder)


def summarize(samples):
    if not samples or any(set(run) != set(NAMES) for run in samples):
        raise ValueError("Empty or incomplete suite")
    summary = {}
    for name in NAMES:
        rows = [s[name] for s in samples]
        for row in rows:
            for key in ("fps", "p95_ms", "max_ms", "motions"):
                if row[key] is None or not math.isfinite(row[key]) or row[key] <= 0:
                    raise ValueError(f"Missing or invalid {key} for {name}")
        summary[name] = {
            key: median(row[key] for row in rows)
            for key in ("fps", "p95_ms", "max_ms", "motions")
        }
    return summary


def compare(report, baseline=None):
    if baseline is not None and report["environment"] != baseline["environment"]:
        raise ValueError("Machine or workload changed. Record a new baseline.")
    current = summarize(report["runs"])
    old = summarize(baseline["runs"]) if baseline is not None else None
    failed = False
    print("scenario                FPS    P95 ms   max ms  motions    FPS delta    P95 delta")
    for name, row in current.items():
        line = (f"{name:21} {row['fps']:6.1f} {row['p95_ms']:9.2f}"
                f" {row['max_ms']:8.2f} {row['motions']:8.0f}")
        if old:
            prev = old[name]
            if abs(row["motions"] - prev["motions"]) > 0.05 * prev["motions"]:
                raise ValueError(f"Incompatible input count for {name}")
            delta = row["fps"] / prev["fps"] - 1
            gap = row["p95_ms"] - prev["p95_ms"]
            line += f" {delta:+11.1%} {gap:+11.2f}"
            if delta < -0.10 or gap > max(2.0, prev["p95_ms"] * 0.25):
                line += "  REGRESSION"
                failed = True
        print(line)
    return int(failed)


def run(args):
    for name in ("niri", "sway", "swaymsg", "swaybg", "grim", "timeout"):
        if not shutil.which(name):
            raise ValueError(f"Missing {name}")
    device = args.device.resolve(strict=True)
    if not args.app:
        subprocess.run(["cargo", "build", "--locked", "--release", "-p", "shotori",
                        "-p", "vptr"], cwd=ROOT, check=True)
    app = (args.app or ROOT / "target/release/shotori").resolve(strict=True)
    vptr = (ROOT / "target/release/vptr").resolve(strict=True)
    output = ROOT / "target/headless"
    output.mkdir(exist_ok=True, parents=True)
    folder = Path(tempfile.mkdtemp(prefix="perf.", dir=output))
    print(f"Results: {folder}", flush=True)
    # Use fixed executable copies even if a developer rebuilds during a run.
    app, vptr = (shutil.copy2(src, folder / name)
                 for src, name in ((app, "shotori"), (vptr, "vptr")))
    environment = {
        "suite": 1, "cases": [list(c) for c in CASES], "background": digest(BACKGROUND),
        "output": "3072x1920@120/2", "device": str(device),
        "gpu": str((Path("/sys/class/drm") / device.name / "device").resolve()),
        "machine": platform.node(), "arch": platform.machine(),
        "sway": subprocess.check_output(["sway", "--version"], text=True).strip(),
    }
    report = {"environment": environment, "binary": digest(app), "runs": []}
    if args.baseline is not None and args.baseline["environment"] != environment:
        raise ValueError("Machine or workload changed. Record a new baseline.")
    for number in range(args.repeat):
        print(f"Run {number + 1}/{args.repeat}", flush=True)
        report["runs"].append(record(folder / str(number + 1), app, vptr, device))
    (folder / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    return compare(report, args.baseline)


def load(path):
    report = json.loads(Path(path).read_text())
    if not isinstance(report, dict) or not isinstance(report.get("environment"), dict):
        raise ValueError(f"Invalid report in {path}")
    summarize(report["runs"])
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="mode", required=True)
    capture = sub.add_parser("run", help="Build and record the release workload")
    capture.add_argument("--app", type=Path, help="Use an existing binary and target/release/vptr")
    capture.add_argument("--repeat", type=int, default=3)
    capture.add_argument("--device", type=Path, default=Path("/dev/dri/renderD128"))
    capture.add_argument("--baseline", type=Path)
    diff = sub.add_parser("compare", help="Compare two saved reports offline")
    diff.add_argument("baseline", type=Path)
    diff.add_argument("candidate", type=Path)
    args = parser.parse_args()
    try:
        if args.baseline is not None:
            args.baseline = load(args.baseline)
        if args.mode == "compare":
            return compare(load(args.candidate), args.baseline)
        if args.repeat < 1:
            parser.error("--repeat must be positive")
        return run(args)
    except (OSError, subprocess.SubprocessError, ValueError, KeyError, TypeError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    sys.exit(main())
