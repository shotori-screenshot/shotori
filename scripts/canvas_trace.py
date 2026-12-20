"""Wayland presentation timings for one isolated overlay."""

import math
import re

STAMP = re.compile(r"^\[(\d+):(\d+):([\d.]+)\]")
BUTTON = re.compile(r"wl_pointer#\d+\.button\(\d+, \d+, 272, ([01])\)")
REQUEST = re.compile(r"\.feedback\(wl_surface#(\d+), new id wp_presentation_feedback#")
PRESENT = re.compile(r"wp_presentation_feedback#\d+\.presented\((\d+), (\d+), (\d+),")


def read_trace(lines):
    drags, frames, surfaces = [], [], set()
    start = None
    motions = 0
    previous = days = 0
    for line in lines:
        stamp = STAMP.match(line)
        if not stamp:
            continue
        h, m, s = map(float, stamp.groups())
        clock = h * 3600 + m * 60 + s
        if previous - clock > 43200:
            days += 1
        previous = clock
        time = clock + days * 86400
        if request := REQUEST.search(line):
            surfaces.add(request[1])
        if button := BUTTON.search(line):
            if button[1] == "1":
                if start is not None:
                    raise ValueError("Duplicate pointer press")
                motions = 0
                start = time
            elif start is not None:
                if time <= start:
                    raise ValueError("Invalid gesture duration")
                drags.append((start, time, motions))
                start = None
        if start is not None and "wl_pointer#" in line and ".motion(" in line:
            motions += 1
        if present := PRESENT.search(line):
            high, low, ns = map(int, present.groups())
            frames.append((time, (high << 32) + low + ns / 1e9))
    if len(surfaces) != 1 or not frames or not drags or start is not None:
        raise ValueError("Expected one surface with presentation feedback and complete drags")
    # The two clocks can have different epochs. Use the least delayed feedback
    # as their offset estimate. All gaps still use the presentation clock.
    offset = min(t - f for t, f in frames)
    return drags, sorted(f + offset for _, f in frames)


def measure(drag, frames):
    start, end, motions = drag
    duration = min(3.0, end - start)
    window = [f for f in frames if start <= f < start + duration]
    gaps = sorted((b - a) * 1000 for a, b in zip(window, window[1:]))
    return {
        "seconds": duration,
        "motions": motions,
        "frames": len(window),
        "fps": len(window) / duration,
        "p95_ms": gaps[math.ceil(len(gaps) * 0.95) - 1] if gaps else None,
        "max_ms": gaps[-1] if gaps else None,
    }
