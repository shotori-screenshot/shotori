#!/bin/bash
# Build a local ad-hoc app and smoke-test the actual distribution archive.
set -euo pipefail
cd "$(dirname "$0")/../.."
if (( $# > 1 )) || [[ ${1-release} != release ]]; then
    echo "Usage: $0 [release]" >&2
    exit 2
fi
[[ $(uname -s) == Darwin && $(uname -m) == arm64 ]] || {
    echo "An Apple Silicon macOS host is required" >&2
    exit 1
}
export MACOSX_DEPLOYMENT_TARGET=14.0 CARGO_INCREMENTAL=0
export CARGO_TARGET_DIR="$PWD/target"
cargo build --locked -p shotori --release
binary="$CARGO_TARGET_DIR/release/shotori"
version=$(cargo metadata --locked --no-deps --format-version 1 | python3 -c '
import json, sys
print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"] == "shotori"))')
name="Shotori-$version-arm64-release"
out="$CARGO_TARGET_DIR/macos/release"
mkdir -p "$out"
work=$(mktemp -d "$CARGO_TARGET_DIR/shotori-mac.XXXXXX")
mount="$work/mounted"
cleanup() {
    if [[ -d "$mount/Shotori.app" ]]; then
        hdiutil detach "$mount" || return 1
    fi
    rm -rf "$work"
}
trap cleanup EXIT
stage="$work/$name"
app="$stage/Shotori.app"
contents="$app/Contents"
icons="$work/Shotori.iconset"
mkdir -p "$contents/MacOS" "$contents/Resources" "$icons"
install -m 755 "$binary" "$contents/MacOS/shotori"
for n in 16 32 128 256 512; do
    cp "assets/app/shotori-$n.png" "$icons/icon_${n}x${n}.png"
    cp "assets/app/shotori-$((n*2)).png" "$icons/icon_${n}x${n}@2x.png"
done
iconutil -c icns "$icons" -o "$contents/Resources/Shotori.icns"
cat > "$contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
    <key>CFBundleExecutable</key><string>shotori</string>
    <key>CFBundleIdentifier</key><string>top.mengh04.shotori</string>
    <key>CFBundleName</key><string>Shotori</string>
    <key>CFBundleIconFile</key><string>Shotori.icns</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleVersion</key><string>${GITHUB_RUN_NUMBER:-1}</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>LSMinimumSystemVersion</key><string>$MACOSX_DEPLOYMENT_TARGET</string>
    <key>LSUIElement</key><true/>
    <key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
plutil -lint "$contents/Info.plist"
codesign --force --sign - --timestamp=none "$app"
ln -s /Applications "$stage/Applications"
artifact="$name.dmg"
VOLUME=Shotori
GUIDE_NAME="Install Guide.html"
# Tuned for scripts/macos/background.tiff: the cream label plates baked
# into the artwork are centred on x=130 (app), x=525 (Applications) and
# x=636 (guide), with their top edge at y=400. Finder positions icons by
# centre, so the matching icon centre sits at y=362.
ICON_SIZE=72
APP_X=130
APPS_X=525
GUIDE_X=636
ICON_Y=362

build_plain_dmg() {
    # Drop the hidden artwork so the fallback image stays a single clean
    # app + Applications layout.
    rm -rf "$stage/.background" "$stage/.DS_Store"
    hdiutil create -volname "$VOLUME" -format UDZO -srcfolder "$stage" "$work/$artifact" >/dev/null
}

build_finder_dmg() {
    # Styles the mounted image through Finder. Works on interactive Macs
    # and on GitHub's macOS runners, but fails without Automation consent,
    # which is why build_layout_dmg stays as the fallback below.
    local rw="$work/dmg-rw.dmg" guide_line=""
    if [[ -d "/Volumes/$VOLUME" ]]; then
        # Finder would resolve `disk "$VOLUME"` to the already-mounted
        # volume, which would style the wrong window.
        echo "WARNING: /Volumes/$VOLUME is mounted; skipping Finder layout" >&2
        return 1
    fi
    if [[ -f "$stage/$GUIDE_NAME" ]]; then
        guide_line="    set position of item \"$GUIDE_NAME\" of container window to {$GUIDE_X, $ICON_Y}"
    fi
    hdiutil create -volname "$VOLUME" -srcfolder "$stage" -ov -format UDRW "$rw" >/dev/null || return 1
    mkdir -p "$mount"
    if ! hdiutil attach -readwrite -noverify -noautoopen -nobrowse -mountpoint "$mount" "$rw" >/dev/null; then
        rm -f "$rw"
        return 1
    fi
    if ! osascript <<APPLESCRIPT
tell application "Finder"
  tell disk "$VOLUME"
    open
    set current view of container window to icon view
    set toolbar visible of container window to false
    set statusbar visible of container window to false
    set the bounds of container window to {100, 100, $((100 + BG_W)), $((100 + BG_H + 28))}
    set viewOptions to the icon view options of container window
    set arrangement of viewOptions to not arranged
    set icon size of viewOptions to $ICON_SIZE
    set background picture of viewOptions to file ".background:background.tiff"
    set position of item "Shotori.app" of container window to {$APP_X, $ICON_Y}
    set position of item "Applications" of container window to {$APPS_X, $ICON_Y}
$guide_line
    update without registering applications
    delay 2
    close
  end tell
end tell
APPLESCRIPT
    then
        hdiutil detach "$mount" -force >/dev/null 2>&1 || true
        rm -f "$rw"
        return 1
    fi
    sync
    hdiutil detach "$mount" -force >/dev/null || return 1
    hdiutil convert "$rw" -format UDZO -imagekey zlib-level=9 -o "$work/$artifact" >/dev/null || return 1
    rm -f "$rw"
}

build_layout_dmg() {
    local rw="$work/dmg-rw.dmg"
    hdiutil create -volname "$VOLUME" -srcfolder "$stage" -ov -format UDRW "$rw" >/dev/null || return 1
    mkdir -p "$mount"
    hdiutil attach -readwrite -noverify -noautoopen -nobrowse -mountpoint "$mount" "$rw" >/dev/null || return 1
    if ! python3 scripts/macos/dmg_layout.py "$mount" \
        --guide "$GUIDE_NAME" \
        --window-width "$BG_W" --window-height "$BG_H" \
        --icon-size "$ICON_SIZE" \
        --app-x "$APP_X" --apps-x "$APPS_X" --guide-x "$GUIDE_X" --icon-y "$ICON_Y"
    then
        hdiutil detach "$mount" -force >/dev/null 2>&1 || true
        rm -f "$rw"
        return 1
    fi
    sync
    hdiutil detach "$mount" -force >/dev/null || return 1
    hdiutil convert "$rw" -format UDZO -imagekey zlib-level=9 -o "$work/$artifact" >/dev/null || return 1
    rm -f "$rw"
}

background="${DMG_BACKGROUND:-scripts/macos/background.tiff}"
guide="${DMG_GUIDE:-scripts/macos/dmg-guide.html}"
if [[ -f "$guide" ]]; then
    sed -e "s|{{APP_NAME}}|$VOLUME|g" -e "s|{{VOLUME}}|$VOLUME|g" "$guide" > "$stage/$GUIDE_NAME"
fi
if [[ -f "$background" ]]; then
    mkdir -p "$stage/.background"
    install -m 644 "$background" "$stage/.background/background.tiff"
fi
styled=false
if [[ -f "$background" ]]; then
    BG_W=$(sips -g pixelWidth "$background" 2>/dev/null | awk '/pixelWidth/{print $2}')
    BG_H=$(sips -g pixelHeight "$background" 2>/dev/null | awk '/pixelHeight/{print $2}')
    if [[ "$BG_W" =~ ^[0-9]+$ && "$BG_H" =~ ^[0-9]+$ ]]; then
        if command -v osascript >/dev/null 2>&1 && build_finder_dmg; then
            styled=true
        elif build_layout_dmg; then
            echo "NOTE: Finder layout unavailable; wrote .DS_Store directly" >&2
            styled=true
        else
            echo "WARNING: DMG layout generation failed; using plain layout" >&2
        fi
    else
        echo "WARNING: cannot read $background dimensions; skipping DMG layout" >&2
    fi
fi
if [[ $styled != true ]]; then
    echo "WARNING: using plain DMG layout" >&2
    build_plain_dmg
fi
hdiutil verify "$work/$artifact"
hdiutil attach -readonly -nobrowse -mountpoint "$mount" "$work/$artifact"
codesign --verify --deep --strict "$mount/Shotori.app"
exe="$mount/Shotori.app/Contents/MacOS/shotori"
lipo "$exe" -verify_arch arm64
otool -L "$exe" | awk 'NR > 1 && $1 !~ /^\/(usr\/lib|System\/Library)\// { print "External dependency", $1; bad=1 } END {exit bad}'
"$exe" --version | grep -F "$version"
"$exe" --help >/dev/null
mv "$work/$artifact" "$out/$artifact"
(cd "$out" && shasum -a 256 "$artifact" | tee "$artifact.sha256")
