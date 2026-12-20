#!/usr/bin/env bash
# Render and push the shotori, shotori-bin, and shotori-git AUR packages.
#
# Expected environment:
#   TAG          Release tag (e.g. v0.20.1)
#   TAG_SHA      7-character commit SHA for TAG (used for shotori-git pkgver)
#   ARTIFACT_DIR Directory containing shotori-${TAG}-{x86_64,aarch64}.tar.gz
#   AUR_SSH_KEY  Private SSH key authorized on aur.archlinux.org (required unless DRY_RUN=1)
#   DRY_RUN      Set to 1 to render PKGBUILDs + .SRCINFO locally without pushing
set -euo pipefail

: "${TAG:?TAG is required (e.g. v0.20.1)}"
: "${TAG_SHA:?TAG_SHA is required (7-char commit hash)}"
: "${ARTIFACT_DIR:?ARTIFACT_DIR is required}"
DRY_RUN=${DRY_RUN:-0}

VERSION=${TAG#v}
if [ "$VERSION" = "$TAG" ] || [ -z "$VERSION" ]; then
    echo "error: TAG must start with 'v' (got '$TAG')" >&2
    exit 1
fi

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
TARBALL_X86="${ARTIFACT_DIR}/shotori-${TAG}-x86_64.tar.gz"
TARBALL_ARM="${ARTIFACT_DIR}/shotori-${TAG}-aarch64.tar.gz"

if [ ! -f "$TARBALL_X86" ]; then
    echo "error: missing release tarball: $TARBALL_X86" >&2
    exit 1
fi
if [ ! -f "$TARBALL_ARM" ]; then
    echo "error: missing release tarball: $TARBALL_ARM" >&2
    exit 1
fi

WORK_DIR=$(mktemp -d)
trap 'rm -rf "$WORK_DIR"' EXIT

# Compute exact SHA-256 of GitHub's served source archive rather than
# synthesizing one locally, since GitHub's archive compression can vary.
SOURCE_URL="https://github.com/shotori-screenshot/shotori/archive/refs/tags/${TAG}.tar.gz"
echo "Fetching source archive to compute SHA-256: $SOURCE_URL"
curl -fsSL --retry 5 --retry-delay 3 --retry-all-errors "$SOURCE_URL" -o "$WORK_DIR/source.tar.gz"
SHA_SRC=$(sha256sum "$WORK_DIR/source.tar.gz" | cut -d' ' -f1)
SHA_X86=$(sha256sum "$TARBALL_X86" | cut -d' ' -f1)
SHA_ARM=$(sha256sum "$TARBALL_ARM" | cut -d' ' -f1)

echo "Checksums for ${TAG}:"
echo "  source:  ${SHA_SRC}"
echo "  x86_64:  ${SHA_X86}"
echo "  aarch64: ${SHA_ARM}"

verify_release_asset() {
    local arch=$1 expected=$2
    local name="shotori-${TAG}-${arch}.tar.gz"
    local url="https://github.com/shotori-screenshot/shotori/releases/download/${TAG}/${name}"
    local actual
    echo "Verifying published asset: $url"
    curl -fsSL --retry 5 --retry-delay 3 --retry-all-errors "$url" -o "$WORK_DIR/$name"
    actual=$(sha256sum "$WORK_DIR/$name" | cut -d' ' -f1)
    if [[ "$actual" != "$expected" ]]; then
        echo "::error::SHA256 mismatch for $name (expected $expected, got $actual)" >&2
        return 1
    fi
}

if [ "$DRY_RUN" != "1" ]; then
    # AUR-only reruns may have rebuilt different bytes for an existing tag.
    verify_release_asset x86_64 "$SHA_X86"
    verify_release_asset aarch64 "$SHA_ARM"

    if [ -z "${AUR_SSH_KEY:-}" ]; then
        echo "::error::AUR_SSH_KEY is not set — add it in repo Settings → Secrets and variables → Actions" >&2
        exit 1
    fi

    install -dm700 /root/.ssh
    printf '%s\n' "$AUR_SSH_KEY" > /root/.ssh/aur
    chmod 600 /root/.ssh/aur
    # Point ssh at the key explicitly; the container has no default keys or config.
    cat > /root/.ssh/config <<'EOF'
Host aur.archlinux.org
    User aur
    IdentityFile /root/.ssh/aur
    IdentitiesOnly yes
    StrictHostKeyChecking yes
    UserKnownHostsFile /root/.ssh/aur_known_hosts
    GlobalKnownHostsFile none
    UpdateHostKeys no
    HostKeyAlgorithms ssh-ed25519
EOF
    # Verify rotations against Arch's published fingerprint before changing this pin.
    # https://archlinux.org/news/aur-migration-new-ssh-hostkeys/
    cat > /root/.ssh/aur_known_hosts <<'EOF'
aur.archlinux.org ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEuBKrPzbawxA/k2g6NcyV5jmqwJ2s+zpgZGZ7tpLIcN
EOF
    git config --global user.name "shotori-release-bot"
    git config --global user.email "mengh04@users.noreply.github.com"
    # AUR strictly requires the branch to be named `master`.
    git config --global init.defaultBranch master
fi

# makepkg refuses to run as root (exit 10), even for --printsrcinfo.
if [ "$(id -u)" -eq 0 ] && ! id -u builder >/dev/null 2>&1; then
    useradd -m builder
fi

generate_srcinfo() {
    local pkgbuild_path=$1
    local out_path=$2
    if [ "$(id -u)" -eq 0 ]; then
        local bwork="/home/builder/work-$(basename -- "$(dirname -- "$pkgbuild_path")")"
        rm -rf "$bwork"
        install -d -o builder -g builder "$bwork"
        cp "$pkgbuild_path" "$bwork/PKGBUILD"
        chown builder:builder "$bwork/PKGBUILD"
        su builder -s /bin/bash -c "cd '$bwork' && makepkg --printsrcinfo" > "$out_path"
        rm -rf "$bwork"
    else
        (cd "$(dirname -- "$pkgbuild_path")" && makepkg --printsrcinfo) > "$out_path"
    fi
}

render_pkgbuild() {
    local pkg=$1
    local pkgver=$2
    local pkgrel=$3
    local dst=$4

    cp "${SCRIPT_DIR}/${pkg}/PKGBUILD" "$dst"
    sed -i "s/^pkgver=.*/pkgver=${pkgver}/" "$dst"
    sed -i "s/^pkgrel=.*/pkgrel=${pkgrel}/" "$dst"

    case "$pkg" in
        shotori)
            sed -i "s/^sha256sums=.*/sha256sums=('${SHA_SRC}')/" "$dst"
            ;;
        shotori-bin)
            sed -i "s/^sha256sums_x86_64=.*/sha256sums_x86_64=('${SHA_X86}')/" "$dst"
            sed -i "s/^sha256sums_aarch64=.*/sha256sums_aarch64=('${SHA_ARM}')/" "$dst"
            ;;
        shotori-git)
            # VCS package keeps sha256sums=('SKIP').
            ;;
        *)
            echo "error: unknown package '$pkg'" >&2
            exit 1
            ;;
    esac

    bash -n "$dst"
}

publish_one() {
    local pkg=$1
    local new_pkgver=$2
    local repo_dir="$WORK_DIR/aur-${pkg}"

    echo "=== Processing AUR package: ${pkg} (${new_pkgver}) ==="

    if [ "$DRY_RUN" = "1" ]; then
        mkdir -p "$repo_dir"
        render_pkgbuild "$pkg" "$new_pkgver" 1 "$repo_dir/PKGBUILD"
        generate_srcinfo "$repo_dir/PKGBUILD" "$repo_dir/.SRCINFO"
        echo "--- ${pkg} .SRCINFO (dry-run) ---"
        cat "$repo_dir/.SRCINFO"
        return 0
    fi

    git clone "ssh://aur@aur.archlinux.org/${pkg}.git" "$repo_dir"
    cd "$repo_dir"
    # Ensure new empty AUR repositories start on `master`.
    if git rev-parse --verify HEAD >/dev/null 2>&1; then
        git checkout master
    else
        git checkout -B master
    fi

    local new_pkgrel=1
    if [ -f PKGBUILD ]; then
        local old_pkgver old_pkgrel
        old_pkgver=$(sed -n 's/^pkgver=//p' PKGBUILD | head -n1)
        old_pkgrel=$(sed -n 's/^pkgrel=//p' PKGBUILD | head -n1)
        old_pkgrel=${old_pkgrel:-1}
        # VCS builds derive their version from the checkout. Compare the
        # recipe at its published version so a new tag alone never triggers a push.
        if [[ "$pkg" == shotori-git || "$old_pkgver" == "$new_pkgver" ]]; then
            render_pkgbuild "$pkg" "$old_pkgver" "$old_pkgrel" "$WORK_DIR/${pkg}.candidate"
            if cmp -s PKGBUILD "$WORK_DIR/${pkg}.candidate"; then
                echo "No packaging changes for ${pkg} ${old_pkgver}-${old_pkgrel}; skipping push."
                return 0
            fi
        fi
        if [ "$old_pkgver" = "$new_pkgver" ]; then
            new_pkgrel=$((old_pkgrel + 1))
        fi
    fi

    render_pkgbuild "$pkg" "$new_pkgver" "$new_pkgrel" "$repo_dir/PKGBUILD"
    generate_srcinfo "$repo_dir/PKGBUILD" "$repo_dir/.SRCINFO"

    git add PKGBUILD .SRCINFO
    if git diff --cached --quiet; then
        echo "No staged changes for ${pkg}; skipping push."
        return 0
    fi

    git commit -m "${pkg} ${new_pkgver}-${new_pkgrel}"
    git push -u origin master
    echo "Pushed ${pkg} ${new_pkgver}-${new_pkgrel} to AUR."
}

publish_one "shotori" "${VERSION}"
publish_one "shotori-bin" "${VERSION}"
publish_one "shotori-git" "${VERSION}.r0.g${TAG_SHA}"
