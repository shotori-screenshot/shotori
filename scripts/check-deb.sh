#!/usr/bin/env bash
# Test the same layer-shell staging tree as release.yml without building
# the whole application or opening a window.
set -euo pipefail
root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
builder="$root/scripts/build-deb.sh"
arch=$(dpkg --print-architecture)
export SOURCE_DATE_EPOCH=1680149300

# A partial dpkg installation must never publish a guess at the ABI.
mkdir "$work/path"
ln -s "$(command -v dpkg-deb)" "$work/path/dpkg-deb"
if PATH="$work/path" "$BASH" "$builder" /bin/true 1.0 "$arch" "$work/missing" 2>"$work/error"; then
    echo "expected missing dpkg-shlibdeps to fail" >&2
    exit 1
fi
grep -q 'dpkg-shlibdeps' "$work/error"
test ! -e "$work/missing"

# Even a successful command with empty output cannot establish the ABI.
mkdir "$work/bad"
ln -s /bin/true "$work/bad/dpkg-shlibdeps"
if PATH="$work/bad:$PATH" bash "$builder" /bin/true 1.0 "$arch" "$work/empty" 2>"$work/error"; then
    echo "expected empty dependency output to fail" >&2
    exit 1
fi
grep -q 'did not return a dependency list' "$work/error"

# Check both private-library exclusion and the distribution-specific GTK ABI.
cc -x c - -L"$SHOTORI_LAYER_ROOT/layer/lib" \
    -l:libgtk4-layer-shell.so.0 -l:libgtk-4.so.1 -o "$work/test" <<'C'
extern int gtk_get_major_version(void);
extern unsigned int gtk_layer_get_major_version(void);
int main(void) { return gtk_get_major_version() != 4 || gtk_layer_get_major_version() < 1; }
C

bash "$builder" "$work/test" 1.0 "$arch" "$work/dist"
deb="$work/dist/shotori_1.0_$arch.deb"
deps=$(dpkg-deb -f "$deb" Depends)
optional=$(dpkg-deb -f "$deb" Suggests)
[[ "$deps" == *libgtk-4-1* && "$deps" != *libgtk4-layer-shell* && "$deps" != *shotori* ]]
test "$(grep -o libwayland-client0 <<< "$deps" | wc -l)" -eq 1
[[ "$optional" == *ffmpeg* && "$optional" == *gstreamer1.0-tools* && "$optional" == *gstreamer1.0-pipewire* ]]
dpkg-deb -x "$deb" "$work/tree"
test -s "$work/tree/usr/lib/shotori/libgtk4-layer-shell.so.0"
patchelf --print-rpath "$work/tree/usr/bin/shotori" | grep -F /usr/lib/shotori
