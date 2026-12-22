"""Run one fixed workload on a private Sway seat. Invoked by canvas-perf.py."""

import json
import os
from contextlib import contextmanager
from pathlib import Path
import subprocess
import sys
import time
import traceback

BACKGROUND = Path(__file__).resolve().parents[1] / "assets/screenshots/shotori-en.png"
# Each entry starts with an optional command sequence followed by one drag.
# Move the crop back before testing annotation coordinates.
INK = "200 150 1200 660"
CASES = [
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
]


@contextmanager
def child(command, log, env, **kwargs):
    with open(log, "wb") as output, subprocess.Popen(
        command, env=env, stdout=output, stderr=subprocess.STDOUT, **kwargs
    ) as proc:
        try:
            yield proc
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    proc.kill()


def capture(app, vptr, device):
    root = Path.cwd()
    env = {
        "PATH": os.environ["PATH"], "LANG": "C.UTF-8", "HOME": str(root),
        "XDG_RUNTIME_DIR": str(root), "XDG_CONFIG_HOME": str(root / "config"),
        "XDG_CACHE_HOME": str(root / "cache"), "XDG_DATA_HOME": str(root / "data"),
        "XDG_STATE_HOME": str(root / "state"), "WLR_BACKENDS": "headless",
        "WLR_HEADLESS_OUTPUTS": "1", "WLR_LIBINPUT_NO_DEVICES": "1",
        "WLR_RENDERER": "vulkan", "WLR_RENDER_DRM_DEVICE": device,
        "GDK_BACKEND": "wayland",
    }
    Path("background.png").symlink_to(BACKGROUND)
    Path("sway.conf").write_text(
        "output HEADLESS-1 mode --custom 3072x1920@120Hz scale 2\n"
        "output HEADLESS-1 bg ./background.png stretch\ndefault_border none\n"
    )
    with child(["sway", "-c", str(root / "sway.conf")], "sway.log", env) as sway:
        time.sleep(1)
        socket = root / "wayland-1"
        if sway.poll() is not None or not socket.is_socket():
            raise RuntimeError("Private display unavailable, see sway.log")
        env["WAYLAND_DISPLAY"] = socket.name
        ipc = next(root.glob("sway-ipc*.sock"))
        outputs = subprocess.check_output(
            ["swaymsg", "-s", str(ipc), "-t", "get_outputs", "-r"], env=env, timeout=5
        )
        Path("outputs.json").write_bytes(outputs)
        output, = json.loads(outputs)
        if (output["name"] != "HEADLESS-1" or output["scale"] != 2 or
                output["current_mode"] != {"width": 3072, "height": 1920, "refresh": 120000}):
            raise ValueError("Unexpected output, see outputs.json")
        with child([vptr, "keep", "1536", "960"], "vptr.log", env,
                   stdin=subprocess.PIPE, text=True) as keeper:
            time.sleep(0.5)
            with child([app, "capture"], "app.log", dict(env, WAYLAND_DEBUG="client")) as editor:
                time.sleep(2)
                for name, keys, route in CASES:
                    if any(p.poll() is not None for p in (sway, keeper, editor)):
                        raise RuntimeError(f"Process exited before {name}")
                    for key in keys.split():
                        print(f"key {key}", file=keeper.stdin, flush=True)
                        time.sleep(0.5)
                    print(f"drag {route} 1000 3", file=keeper.stdin, flush=True)
                    time.sleep(4.3)
                    subprocess.run(["grim", "-o", "HEADLESS-1", "-s", "0.5", f"{name}.png"],
                                   check=True, timeout=4, env=env)
                if editor.poll() is not None or keeper.poll() is not None:
                    raise RuntimeError("Editor or keeper exited early")


if __name__ == "__main__":
    directory, app, vptr, device = sys.argv[1:]
    os.chdir(directory)
    try:
        capture(app, vptr, device)
    except Exception:
        Path("failure").write_text(traceback.format_exc())
        raise
    else:
        Path("done").touch()
