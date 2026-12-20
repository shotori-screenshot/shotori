"""Measure pointer drags in one isolated WAYLAND_DEBUG=client capture.

Use a single Shotori surface with no tooltips or dialogs. See docs/canvas-performance.md.
"""

import argparse

from canvas_trace import measure, read_trace


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", type=argparse.FileType("r", errors="replace"))
    args = parser.parse_args()
    try:
        drags, frames = read_trace(args.trace)
    except ValueError as exc:
        parser.error(str(exc))
    print("drag,seconds,frames,fps,p95_gap_ms,max_gap_ms")
    for i, drag in enumerate(drags):
        sample = measure(drag, frames)
        stats = "NA,NA"
        if sample["p95_ms"] is not None:
            stats = f"{sample['p95_ms']:.3f},{sample['max_ms']:.3f}"
        print(f"{i},{sample['seconds']:.3f},{sample['frames']},{sample['fps']:.1f},{stats}")


if __name__ == "__main__":
    main()
