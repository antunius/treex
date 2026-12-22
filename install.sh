#!/bin/sh
# Install the latest treex release (macOS, Linux and WSL):
#   curl -fsSL https://raw.githubusercontent.com/antunius/treex/main/install.sh | sh
# TREEX_VERSION=v0.1.0 picks a version, TREEX_INSTALL_DIR the folder (default ~/.local/bin).
set -eu

fail() {
    echo "treex: $*" >&2
    exit 1
}

main() {
    case "$(uname -s)" in
        Darwin) os=apple-darwin ;;
        Linux) os=unknown-linux-musl ;;
        *) fail "no binary for $(uname -s). On Windows, run this inside WSL." ;;
    esac
    case "$(uname -m)" in
        arm64 | aarch64) arch=aarch64 ;;
        x86_64 | amd64) arch=x86_64 ;;
        *) fail "no binary for $(uname -m). Build it with: cargo install --git https://github.com/antunius/treex" ;;
    esac

    file="treex-$arch-$os.tar.gz"
    releases="${TREEX_RELEASES_URL:-https://github.com/antunius/treex/releases}"
    if [ -n "${TREEX_VERSION:-}" ]; then
        url="$releases/download/$TREEX_VERSION"
    else
        url="$releases/latest/download"
    fi
    dir="${TREEX_INSTALL_DIR:-$HOME/.local/bin}"

    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT
    echo "Downloading $url/$file"
    # Give up on a stalled connection: treex runs this script to update itself.
    limits="--connect-timeout 10 --speed-limit 1 --speed-time 15"
    curl -fsSL $limits "$url/$file" -o "$tmp/$file" || fail "download failed"
    curl -fsSL $limits "$url/$file.sha256" -o "$tmp/$file.sha256" || fail "checksum download failed"
    (
        cd "$tmp"
        if command -v sha256sum >/dev/null 2>&1; then
            sha256sum -c "$file.sha256" >/dev/null
        else
            shasum -a 256 -c "$file.sha256" >/dev/null
        fi
    ) || fail "checksum mismatch"

    tar -xzf "$tmp/$file" -C "$tmp" treex
    mkdir -p "$dir"
    # Replace instead of overwriting: a running treex keeps its old file.
    cp "$tmp/treex" "$dir/.treex.new"
    chmod 755 "$dir/.treex.new"
    mv -f "$dir/.treex.new" "$dir/treex"
    echo "Installed $("$dir/treex" --version) in $dir"

    case ":$PATH:" in
        *":$dir:"*) ;;
        *) echo "Add $dir to your PATH to run it as 'treex'." ;;
    esac
    command -v tmux >/dev/null 2>&1 || echo "treex needs tmux 3.2+: install it with brew, apt, dnf, pacman..."
    command -v claude >/dev/null 2>&1 || echo "treex runs Claude Code: https://claude.com/claude-code"
}

main
