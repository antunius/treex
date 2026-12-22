#!/bin/sh
# Build the release archives of every platform into dist/. Runs on a Mac: the Linux binaries
# are static (musl) and linked with the rust-lld that ships with rustup.
#   scripts/dist.sh [target...]
# Needs cargo-about, which collects the licenses of the dependencies (about.toml, about.hbs).
set -eu
cd "$(dirname "$0")/.."

[ $# -gt 0 ] || set -- aarch64-apple-darwin x86_64-apple-darwin \
    aarch64-unknown-linux-musl x86_64-unknown-linux-musl

export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld

command -v cargo-about >/dev/null 2>&1 || {
    echo "dist.sh needs cargo-about: https://github.com/EmbarkStudios/cargo-about/releases" >&2
    exit 1
}
mkdir -p dist target
# Before the build: a dependency with a license we do not accept stops here.
cargo about generate --locked --fail about.hbs -o target/THIRD-PARTY-LICENSES

rustup target add "$@"
# One cargo run for all of them, so they build in parallel.
cargo build --release --locked $(printf -- '--target %s ' "$@")
for target; do
    # no macOS metadata in the archives: GNU tar warns about it
    COPYFILE_DISABLE=1 tar --no-xattrs -czf "dist/treex-$target.tar.gz" \
        -C "target/$target/release" treex -C "$PWD" LICENSE README.md \
        -C target THIRD-PARTY-LICENSES
    (cd dist && shasum -a 256 "treex-$target.tar.gz" > "treex-$target.tar.gz.sha256")
done
ls -l dist
