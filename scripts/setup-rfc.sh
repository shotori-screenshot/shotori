#!/usr/bin/env bash
# Install the same book tools locally and on CI without changing the system.
set -euo pipefail
cd "$(dirname "$0")/.."
tools="$PWD/target/rfc-tools"
mkdir -p "$tools"
if [[ $(uname -sm) != "Linux x86_64" ]]; then
  echo "Install mdBook 0.5.2 and D2 0.11.0 on PATH for this host." >&2
else
  fetch_tool() {
    local name="$1" url="$2" digest="$3" member="$4"
    local archive="$tools/$name.tar.gz"
    if ! echo "$digest  $archive" | sha256sum --check --status 2>/dev/null; then
      curl --fail --silent --show-error --location --retry 3 -o "$archive" "$url"
    fi
    echo "$digest  $archive" | sha256sum --check
    tar -xOzf "$archive" "$member" > "$tools/$name.new"
    chmod +x "$tools/$name.new"
    mv "$tools/$name.new" "$tools/$name"
  }
  fetch_tool mdbook \
    https://github.com/rust-lang/mdBook/releases/download/v0.5.2/mdbook-v0.5.2-x86_64-unknown-linux-gnu.tar.gz \
    084e4342ba564db270108763e404a7d1f309d932651a22484e93c0dc1a071f6d mdbook
  fetch_tool d2 \
    https://github.com/d2lang/d2/releases/download/v0.11.0/d2-v0.11.0-linux-amd64.tar.gz \
    ea30b3d25ff70632f54f57d53970c8e782d50ae5448f3328897feea1fc280460 d2-v0.11.0/bin/d2
fi
npm ci --prefix docs/rfc --ignore-scripts --no-audit --no-fund
echo 'Run: export PATH="$PWD/target/rfc-tools:$PATH"'
