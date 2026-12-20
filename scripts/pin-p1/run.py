"""P1, private Sway only. Usage: python3 scripts/pin-p1/run.py INDEPENDENT_BINARY [repetitions]."""

import json
import os
import shutil
import subprocess as sp
import sys
import tempfile
import time
import traceback
from pathlib import Path

from PIL import Image

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
BIN = ROOT / "target/release"
sys.path.insert(0, str(HERE.parent))
from canvas_capture import child


def launch():
    base = ROOT / "target/headless"
    base.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="pin-p1-", dir=base))
    for name, package in [("output", "wlroots-0.20"), ("texture", "gtk4")]:
        flags = sp.check_output(
            ["pkg-config", "--cflags", "--libs", package], text=True
        )
        sp.run(
            [
                "cc",
                "-shared",
                "-fPIC",
                HERE / f"{name}.c",
                "-o",
                work / f"{name}.so",
                *flags.split(),
                "-ldl",
            ],
            check=True,
        )
    # Headless instrumentation runs without the system compositor binary's file capabilities.
    shutil.copyfile(shutil.which("sway"), work / "sway")
    (work / "sway").chmod(0o700)
    baseline = Path(sys.argv[1]).resolve(strict=True)
    repeats = int(sys.argv[2]) if len(sys.argv) > 2 else 3
    if repeats < 1:
        raise ValueError("at least one repetition is required")
    print(work, flush=True)
    sp.run(
        [
            "niri",
            "msg",
            "action",
            "spawn",
            "--",
            sys.executable,
            str(Path(__file__).resolve()),
            "--seat",
            str(work),
            str(repeats),
            str(baseline),
        ],
        check=True,
    )
    deadline = time.monotonic() + 120 + 180 * repeats
    while not (work / "done").exists():
        if (work / "failure").exists():
            raise RuntimeError((work / "failure").read_text())
        if time.monotonic() > deadline:
            raise TimeoutError(work)
        time.sleep(1)
    sp.run([sys.executable, HERE / "report.py", work], check=True)


def stats(pid):
    proc = Path(f"/proc/{pid}")
    cpu = sum(map(int, (proc / "stat").read_text().split()[13:15])) / os.sysconf(
        "SC_CLK_TCK"
    )
    rss = int((proc / "statm").read_text().split()[1]) * os.sysconf("SC_PAGE_SIZE")
    clients = {}
    for fd in (proc / "fdinfo").glob("*"):
        try:
            lines = fd.read_text().splitlines()
        except FileNotFoundError:
            continue
        fields = {
            k: v.strip()
            for k, v in (line.split(":", 1) for line in lines if ":" in line)
        }
        if "drm-client-id" in fields:
            clients[fields["drm-client-id"]] = fields

    def total(key):
        return sum(int(c.get(key, "0").split()[0]) for c in clients.values())

    return {
        "cpu": cpu,
        "rss": rss / 2**20,
        "vram": total("drm-memory-vram") / 1024,
        "gtt": total("drm-memory-gtt") / 1024,
        "gfx": total("drm-engine-gfx") / 1e9,
    }


def case(work, env, sway, keeper, scale, count, full, rep):
    directory = work / f"{scale}x-{count}-{'full' if full else 'single'}-{rep}"
    directory.mkdir()

    def send(cmd):
        print(cmd, file=keeper.stdin, flush=True)

    def snap(name):
        sp.run(
            ["grim", "-o", "HEADLESS-1", "-s", str(scale), directory / f"{name}.png"],
            env=env,
            check=True,
            timeout=5,
        )

    send("move 50 50")

    def independent(i):
        x, y = (
            (120, 160) if not i else (90 + (i - 1) % 3 * 580, 410 + (i - 1) // 3 * 220)
        )
        return [BASELINE, "pin", Path.cwd() / f"{i}.png", "--at", f"{x},{y}"]

    command = (
        [BIN / "examples/pin_p1", *(Path.cwd() / f"{i}.rgba" for i in range(count))]
        if full
        else independent(0)
    )
    with child(
        command, directory / "app.log", dict(env, LD_PRELOAD=str(work / "texture.so"))
    ) as app:
        time.sleep(0.95)
        if not full:
            for i in range(1, count):
                sp.run(independent(i), env=env, timeout=5, check=True)
        time.sleep(0.45)
        send("click 115 220\nclick 180 220")
        time.sleep(0.55)
        snap("initial")
        data = {"pid": app.pid, "phases": {}}

        def phase(name, cmd, duration):
            if any(p.poll() is not None for p in (sway, keeper, app)):
                raise RuntimeError(f"dead process in {directory} before {name}")
            begin = time.monotonic()
            samples = []
            if cmd:
                send(cmd)
            while time.monotonic() - begin < duration:
                samples.append([time.monotonic(), stats(app.pid), stats(sway.pid)])
                time.sleep(0.095)
            samples.append([time.monotonic(), stats(app.pid), stats(sway.pid)])
            data["phases"][name] = samples
            (directory / "data.json").write_text(json.dumps(data))

        phase("idle", "", 1.05)
        phase("drag", "drag 180 220 1420 220 700 3", 2.0)
        time.sleep(0.65)
        snap("drag")
        send("move 1421 220")
        time.sleep(0.12)
        phase("zoom", "scroll 1 14", 0.75)
        snap("zoom")
        if full and count == 1 and rep == 0:
            send("move 1421 220")
            time.sleep(0.12)
            phase("stress", "scroll 1 40", 2.2)
            snap("large")
            send("move 1421 220\nscroll -1 41")
            time.sleep(2.3)
            snap("back")
        # Separate commands avoid the 25 ms gap inserted between vptr steps.
        # Return the stress fixture to the same starting zoom as the other runs.
        if full and count == 1 and rep == 0:
            send("move 1421 220\nscroll 1 14")
            time.sleep(0.85)
        send("move 1421 220")
        time.sleep(0.15)
        burst = ["scroll -1"] * 6 + ["scroll 1"] * 6
        phase("burst", "\n".join(burst * 10), 2.25)
        snap("burst")
        send("move 1422 220")
        time.sleep(0.18)
        phase("fast", "\n".join(["scroll -1 6 6", "scroll 1 6 6"] * 26), 2.5)
        snap("fast")
        if app.poll() is not None:
            raise RuntimeError(str(directory))
    time.sleep(0.16)


def run(base, repeats):
    for scale in (1, 2):
        work = base / str(scale)
        work.mkdir(mode=0o700)
        os.chdir(work)
        (work / "pin-p1-seat").touch()
        for i in range(10):
            img = Image.open(ROOT / "assets/screenshots/shotori-en.png").convert("RGBA")
            img = img.resize((320 * scale, 200 * scale))
            img.paste((240, 30 + i * 20, 60, 255), (4, 4, 50 * scale, 50 * scale))
            img.save(f"{i}.png")
            Path(f"{i}.rgba").write_bytes(img.tobytes())
        env = {
            "PATH": os.environ["PATH"],
            "LANG": "C.UTF-8",
            "HOME": str(work),
            "XDG_RUNTIME_DIR": str(work),
            "XDG_CONFIG_HOME": str(work / "config"),
            "XDG_CACHE_HOME": str(work / "cache"),
            "XDG_DATA_HOME": str(work / "data"),
            "XDG_STATE_HOME": str(work / "state"),
            "GDK_BACKEND": "wayland",
            "WLR_BACKENDS": "headless",
            "WLR_HEADLESS_OUTPUTS": "1",
            "WLR_LIBINPUT_NO_DEVICES": "1",
            "WLR_RENDERER": "vulkan",
            "WLR_RENDER_DRM_DEVICE": "/dev/dri/renderD128",
        }
        Path("sway.conf").write_text(
            f"output HEADLESS-1 mode --custom {1920 * scale}x{1080 * scale}@120Hz scale {scale}\n"
            "output HEADLESS-1 bg #333333 solid_color\ndefault_border none\n"
        )
        with child(
            [base / "sway", "-c", work / "sway.conf"],
            "sway.log",
            dict(env, LD_PRELOAD=str(base / "output.so")),
        ) as sway:
            time.sleep(1)
            if sway.poll() is not None or not Path("wayland-1").is_socket():
                raise RuntimeError("private display unavailable")
            env["WAYLAND_DISPLAY"] = "wayland-1"
            ipc = next(work.glob("sway-ipc*.sock"))
            out = sp.check_output(
                ["swaymsg", "-s", ipc, "-t", "get_outputs", "-r"], env=env
            )
            Path("outputs.json").write_bytes(out)
            (output,) = json.loads(out)
            if (
                output["name"] != "HEADLESS-1"
                or output["scale"] != scale
                or output["current_mode"]
                != {"width": 1920 * scale, "height": 1080 * scale, "refresh": 120000}
            ):
                raise RuntimeError("wrong display mode")
            with child(
                [BIN / "vptr", "keep", "1920", "1080"],
                "vptr.log",
                env,
                stdin=sp.PIPE,
                text=True,
            ) as keeper:
                time.sleep(0.4)
                for rep in range(repeats):
                    for count in (1, 10):
                        for full in [False, True] if rep % 2 == 0 else [True, False]:
                            case(base, env, sway, keeper, scale, count, full, rep)
        if sway.returncode not in (0, -15):
            raise RuntimeError(f"Sway exit {sway.returncode}, see {work}/sway.log")


if __name__ == "__main__":
    if sys.argv[1:2] == ["--seat"]:
        BASELINE = Path(sys.argv[4])
        directory = Path(sys.argv[2])
        try:
            run(directory, int(sys.argv[3]))
        except Exception:
            (directory / "failure").write_text(traceback.format_exc())
            raise
        (directory / "done").touch()
    else:
        launch()
