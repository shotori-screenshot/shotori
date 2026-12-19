#!/bin/bash
# Build a local ad-hoc app and smoke-test the actual distribution archive.
set -euo pipefail
cd "$(dirname "$0")/../.."
profile=${1:-debug}
case "$profile" in
    debug)
        export CARGO_PROFILE_DEV_DEBUG=1 CARGO_PROFILE_DEV_SPLIT_DEBUGINFO=packed
        ;;
    release) ;;
    *) echo "Use debug or release" >&2; exit 2 ;;
esac
[[ $(uname -s) == Darwin && $(uname -m) == arm64 ]] || {
    echo "An Apple Silicon macOS host is required" >&2
    exit 1
}
export MACOSX_DEPLOYMENT_TARGET=14.0 CARGO_INCREMENTAL=0
export CARGO_TARGET_DIR="$PWD/target"
if [[ $profile == debug ]]; then
    cargo build --locked -p shotori
else
    cargo build --locked -p shotori --release
fi
binary="$CARGO_TARGET_DIR/$profile/shotori"
version=$(cargo metadata --locked --no-deps --format-version 1 | python3 -c '
import json, sys
print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"] == "shotori"))')
name="Shotori-$version-arm64-$profile"
out="$CARGO_TARGET_DIR/macos/$profile"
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
if [[ $profile == debug ]]; then
    ditto "$binary.dSYM" "$app.dSYM"
    install -m 755 scripts/macos/debug.command "$stage/运行调试.command"
    artifact="$name.zip"
    ditto -c -k --keepParent "$stage" "$work/$artifact"
    ditto -x -k "$work/$artifact" "$work/unpacked"
    check="$work/unpacked/$name"
    test -x "$check/运行调试.command"
    "$check/运行调试.command" --version
    uuid=$(dwarfdump --uuid "$check/Shotori.app/Contents/MacOS/shotori" | awk '{print $2}')
    test -n "$uuid"
    dwarfdump --uuid "$check/Shotori.app.dSYM" | grep -F "$uuid"
else
    ln -s /Applications "$stage/Applications"
    artifact="$name.dmg"
    hdiutil create -volname Shotori -format UDZO -srcfolder "$stage" "$work/$artifact"
    hdiutil verify "$work/$artifact"
    hdiutil attach -readonly -nobrowse -mountpoint "$mount" "$work/$artifact"
    check="$mount"
fi
codesign --verify --deep --strict "$check/Shotori.app"
exe="$check/Shotori.app/Contents/MacOS/shotori"
lipo "$exe" -verify_arch arm64
otool -L "$exe" | awk 'NR > 1 && $1 !~ /^\/(usr\/lib|System\/Library)\// { print "External dependency", $1; bad=1 } END {exit bad}'
"$exe" --version | grep -F "$version"
"$exe" --help >/dev/null
mv "$work/$artifact" "$out/$artifact"
(cd "$out" && shasum -a 256 "$artifact" | tee "$artifact.sha256")
