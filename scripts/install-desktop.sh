#!/bin/sh
# AUR and Debian packages stage the same files. The package manager refreshes caches.
set -eu
if [ "$#" -eq 0 ] && [ -z "${DESTDIR:-}" ]; then
    destination=${HOME:?}/.local/share
elif [ "$#" -eq 1 ] && [ "$1" = /usr ] && [ -d "${DESTDIR:-}" ] && [ ! "$DESTDIR" -ef / ]; then
    destination=$DESTDIR/usr/share
else
    echo "Usage: sh $0 or DESTDIR=<package-directory> sh $0 /usr" >&2
    exit 2
fi
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
install -Dm644 "$root/assets/shotori.desktop" "$destination/applications/shotori.desktop"
install -Dm644 "$root/assets/app/shotori.svg" "$destination/icons/hicolor/scalable/apps/shotori.svg"
for source in "$root"/assets/app/shotori-*.png; do
    [ -f "$source" ] || continue
    size=${source##*/shotori-}
    size=${size%.png}
    install -Dm644 "$source" "$destination/icons/hicolor/${size}x${size}/apps/shotori.png"
done

if [ -z "${DESTDIR:-}" ]; then
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -f -t "$destination/icons/hicolor" || echo "warning: icon cache refresh failed" >&2
    fi
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database "$destination/applications" || echo "warning: desktop database refresh failed" >&2
    fi
fi
