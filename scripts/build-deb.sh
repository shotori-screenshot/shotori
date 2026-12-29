#!/usr/bin/env bash
# Build a Debian/Ubuntu .deb package from a compiled shotori release binary.
#
# Usage:
#   scripts/build-deb.sh <binary> <version> <deb_arch> <output_dir>
#
# Example:
#   scripts/build-deb.sh target/release/shotori 0.20.1 amd64 dist/
set -euo pipefail
umask 022

if [[ -v SOURCE_DATE_EPOCH && ! "$SOURCE_DATE_EPOCH" =~ ^[0-9]+$ ]]; then
    echo "error: SOURCE_DATE_EPOCH must be a non-negative Unix timestamp" >&2
    exit 2
fi

if [ "$#" -ne 4 ]; then
    echo "Usage: $0 <binary> <version> <deb_arch> <output_dir>" >&2
    exit 2
fi

BINARY=$1
RAW_VERSION=$2
DEB_ARCH=$3
OUTPUT_DIR=$4

VERSION=${RAW_VERSION#v}
if [ -z "$VERSION" ]; then
    echo "error: empty version string" >&2
    exit 2
fi

if [ ! -f "$BINARY" ]; then
    echo "error: binary not found: $BINARY" >&2
    exit 1
fi

if ! command -v dpkg-deb >/dev/null 2>&1; then
    echo "error: dpkg-deb is required to build .deb packages" >&2
    exit 1
fi

if ! command -v dpkg-shlibdeps >/dev/null 2>&1; then
    echo "error: install dpkg-dev to compute runtime dependencies with dpkg-shlibdeps" >&2
    exit 1
fi

REPO_ROOT=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
# Allow backfill workflows to run this script from a newer ref while staging
# LICENSE, desktop assets, and install-desktop.sh from the checked-out tag.
SOURCE_ROOT=${SHOTORI_SOURCE_ROOT:-$REPO_ROOT}
mkdir -p "$OUTPUT_DIR"

WORK_DIR=$(mktemp -d)
trap 'rm -rf "$WORK_DIR"' EXIT

PKG_ROOT="$WORK_DIR/pkg"
install -dm0755 "$PKG_ROOT/DEBIAN"
install -Dm0755 "$BINARY" "$PKG_ROOT/usr/bin/shotori"
install -Dm0644 "$SOURCE_ROOT/LICENSE" "$PKG_ROOT/usr/share/doc/shotori/copyright"

# The release runner builds layer-shell from source. Keep that library
# private to Shotori and leave older release backfills unchanged.
shlibs_args=()
needed=""
if [[ -n "${SHOTORI_LAYER_ROOT:-}" ]]; then
    needed=$(patchelf --print-needed "$BINARY")
fi
if grep -Fxq libgtk4-layer-shell.so.0 <<< "$needed"; then
    libdir="$PKG_ROOT/usr/lib/shotori"
    docdir="$PKG_ROOT/usr/share/doc/shotori"
    install -Dm0644 "$SHOTORI_LAYER_ROOT/layer/lib/libgtk4-layer-shell.so.0" "$libdir/libgtk4-layer-shell.so.0"
    install -m0644 "$SHOTORI_LAYER_ROOT/gtk4-layer-shell-1.3.0/LICENSE" "$docdir/gtk4-layer-shell.LICENSE"
    install -m0644 "$SHOTORI_LAYER_ROOT/layer.tar.gz" "$docdir/gtk4-layer-shell-1.3.0.tar.gz"
    patchelf --add-rpath /usr/lib/shotori "$PKG_ROOT/usr/bin/shotori"
    mkdir -p "$WORK_DIR/debian"
    echo 'libgtk4-layer-shell 0 shotori' > "$WORK_DIR/debian/shlibs.local"
    shlibs_args=(-l"$libdir" -xshotori "$libdir/libgtk4-layer-shell.so.0")
fi

# Reuse the single source of truth for desktop entry + hicolor icons.
DESTDIR="$PKG_ROOT" sh "$SOURCE_ROOT/scripts/install-desktop.sh" /usr

# Use the target distro's ABI package names. For bundled layer-shell the
# local shlibs entry suppresses the self-dependency, but the library's
# own dependencies must still be scanned.
mkdir -p "$WORK_DIR/debian"
cat > "$WORK_DIR/debian/control" <<EOF
Source: shotori

Package: shotori
Architecture: $DEB_ARCH
EOF
SHLIBS_LINE=$(cd "$WORK_DIR" && dpkg-shlibdeps -O "${shlibs_args[@]}" "$PKG_ROOT/usr/bin/shotori")
if [[ "$SHLIBS_LINE" != shlibs:Depends=?* || "$SHLIBS_LINE" == *$'\n'* ]]; then
    echo "error: dpkg-shlibdeps did not return a dependency list" >&2
    exit 1
fi
SHLIBS_DEPENDS=${SHLIBS_LINE#shlibs:Depends=}

# Include runtime-loaded libraries and the icon theme even when not linked.
DEPENDS=$SHLIBS_DEPENDS
for extra in libwayland-client0 libvulkan1 hicolor-icon-theme; do
    case ", $DEPENDS," in
        *", $extra,"*|*", $extra ("*) continue ;;
    esac
    DEPENDS+=", $extra"
done

INSTALLED_SIZE=$(du -sk "$PKG_ROOT/usr" | cut -f1)

cat > "$PKG_ROOT/DEBIAN/control" <<EOF
Package: shotori
Version: ${VERSION}
Section: graphics
Priority: optional
Architecture: ${DEB_ARCH}
Maintainer: mengh04 <mengh04@users.noreply.github.com>
Homepage: https://shotori.mengh04.top
Installed-Size: ${INSTALLED_SIZE}
Depends: ${DEPENDS}
Recommends: xdg-desktop-portal, mesa-vulkan-drivers | vulkan-driver
Suggests: ffmpeg, gstreamer1.0-tools, gstreamer1.0-pipewire, gstreamer1.0-plugins-base, gstreamer1.0-plugins-good, gstreamer1.0-plugins-bad, gstreamer1.0-pulseaudio
Description: Wayland-native screenshot tool with annotations, pins, and OCR
 Shotori freezes all Wayland outputs into pixel-accurate overlays with
 re-editable vector and optical annotations, floating always-on-top pins,
 live scrolling long-captures, QR decoding, and offline on-device OCR.
 .
 GIF export uses FFmpeg. Portal recording needs GStreamer tools, PipeWire,
 a VA encoder and MP4 plugins. Audio also requires pulsesrc and fdkaacenc
 where available.
EOF

OUT_DEB="${OUTPUT_DIR%/}/shotori_${VERSION}_${DEB_ARCH}.deb"
# dpkg-deb caps newer timestamps but leaves older entries untouched.
if [[ -v SOURCE_DATE_EPOCH ]]; then
    find "$PKG_ROOT" -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +
fi
dpkg-deb --root-owner-group --build "$PKG_ROOT" "$OUT_DEB"

echo "Built $OUT_DEB"
dpkg-deb --info "$OUT_DEB"
