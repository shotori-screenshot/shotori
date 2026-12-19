#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
logs="$HOME/Library/Logs/Shotori"
mkdir -p "$logs"
log="$logs/shotori-$(date +%Y%m%d-%H%M%S)-$$.log"
umask 077
echo "Log: $log"
export RUST_BACKTRACE=full
./Shotori.app/Contents/MacOS/shotori "$@" 2>&1 | tee "$log"
