#!/usr/bin/env bash
# Native reference interaction. Only the two binaries and the executable
# search path cross into the private desktop. Never inherit an active seat.
set -euo pipefail
cd "$(dirname "$0")/../../../.."
app=$(realpath "${1:-target/release/shotori}")
vptr=$(realpath "${2:-target/release/vptr}")
test -x "$app" && test -x "$vptr" || { echo "Build shotori and vptr first" >&2; exit 1; }
for tool in sway swaymsg grim magick mkfifo; do command -v "$tool" >/dev/null; done
mkdir -p target/headless
out=$(mktemp -d "$PWD/target/headless/capsule.XXXXXX")
echo "Evidence in $out"
env -i PATH="$PATH" LANG=C.UTF-8 /bin/bash -s -- "$app" "$vptr" "$out" <<'PRIVATE'
set -euo pipefail
app=$1 vptr=$2 out=$3
export HOME="$out" XDG_RUNTIME_DIR="$out" XDG_CONFIG_HOME="$out/config"
export XDG_DATA_HOME="$out/data" XDG_CACHE_HOME="$out/cache" XDG_STATE_HOME="$out/state"
export GDK_BACKEND=wayland GTK_A11Y=none
export WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS=1 WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=vulkan
mkdir -p "$XDG_CONFIG_HOME"/{shotori,gtk-4.0}
cat >"$out/sway.conf" <<'SWAY'
output HEADLESS-1 mode --custom 1280x800@60Hz scale 1
output HEADLESS-1 bg #b8a78f solid_color
default_border none
SWAY
sway -c "$out/sway.conf" >"$out/sway.log" 2>&1 & compositor=$!
keeper='' client=''
cleanup() {
    for pid in "$client" "$keeper" "$compositor"; do
        if [[ -n "$pid" ]]; then kill "$pid" 2>/dev/null || true; fi
    done
}
trap cleanup EXIT
for i in {1..140}; do
    kill -0 "$compositor"
    if [[ -S "$out/wayland-1" && -S "$out/sway-ipc.$UID.$compositor.sock" ]]; then break; fi
    sleep .1
done
export WAYLAND_DISPLAY=wayland-1 SWAYSOCK="$out/sway-ipc.$UID.$compositor.sock"
[[ -S "$out/$WAYLAND_DISPLAY" && -S "$SWAYSOCK" ]]
swaymsg -t get_outputs >"$out/outputs.json"
grep -q HEADLESS-1 "$out/outputs.json"
mkfifo "$out/input"
"$vptr" keep 1280 800 <"$out/input" >"$out/seat.log" 2>&1 & keeper=$!
exec 3>"$out/input"
send() { printf '%s\n' "$@" >&3; }
sleep .5
# Locate the opaque accent on the settled footer. The sampled well is
# relative to that footer, far from the thumbnail edges and glyphs.
anchor(){
    magick "$1" -crop 400x60+440+696 +repage -fill black +opaque '#ff6a00' \
        -fill white -opaque '#ff6a00' -trim -format '%w %h %X %Y' info:
}
for mode in normal app-reduced system-reduced; do
    dir="$out/$mode"
    mkdir "$dir"
    reduced=false gtk=true
    if [[ "$mode" = app-reduced ]]; then reduced=true; fi
    if [[ "$mode" = system-reduced ]]; then gtk=false; fi
    printf '[Settings]\ngtk-enable-animations=%s\n' "$gtk" >"$XDG_CONFIG_HOME/gtk-4.0/settings.ini"
    cat >"$XDG_CONFIG_HOME/shotori/settings.toml" <<SETTINGS
language="zh-CN"
smart_region=false
[capture]
reduce_motion=$reduced
window_snap=false
a11y_region=false
[notify]
enabled=false
SETTINGS
    "$app" capture >"$dir/app.log" 2>&1 & client=$!
    sleep 1.5
    send 'drag 260 90 960 280 12' 'sleep 300' 'key ctrl-j'
    sleep 1.1
    grim -o HEADLESS-1 "$dir/closed.png"
    read -r w h x y <<<"$(anchor "$dir/closed.png")"
    (( w > 60 && h >= 28 )) || { echo "Missing accent button in $dir" >&2; exit 1; }
    x=$((440 + x)) y=$((696 + y + h / 2))
    toggle="click $((x - 44)) $y"
    roi="$((x - 32)),$((y - 167)) 8x8"
    send 'sleep 160' "$toggle"
    for i in {01..42}; do
        grim -t ppm -g "$roi" "$dir/$i.ppm"
    done
    sleep .3
    grim -o HEADLESS-1 "$dir/open.png"
    [[ "$(anchor "$dir/open.png")" = "$w $h +$((x - 440)) +$((y - 696 - h / 2))" ]] || {
        echo "Footer moved in $mode" >&2; exit 1;
    }
    magick identify -format '%[hex:p{4,4}]\n' "$dir/"*.ppm >"$dir/samples.txt"
    first=$(head -1 "$dir/samples.txt")
    last=$(tail -1 "$dir/samples.txt")
    [[ "$first" != "$last" ]] || { echo "No observed change in $mode" >&2; exit 1; }
    distinct=$(sort -u "$dir/samples.txt" | wc -l)
    echo "$mode  $first -> $last  $distinct colors"
    if [[ "$mode" = normal ]]; then
        (( distinct > 2 )) || { echo "No intermediate sample" >&2; exit 1; }
        baseline="$first $last"
    else
        [[ "$first $last" = "$baseline" && "$distinct" = 2 ]] || exit 1
    fi
    send "$toggle" 'sleep 55' "$toggle" 'sleep 460' 'move 55 80'
    sleep .9
    grim -t ppm -g "$roi" "$dir/reopened.ppm"
    [[ "$(magick identify -format '%[hex:p{4,4}]' "$dir/reopened.ppm")" = "$last" ]]
    kill "$client"
    wait "$client" || true
    client=''
done
PRIVATE
