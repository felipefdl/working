#!/usr/bin/env bash
# Builds libvpx (the VP8 and VP9 codec of a call's shared screen) as a static library for one macOS target, into
# target/libvpx/<target>, and prints the variables a cargo build takes it through:
#
#   eval "$(./scripts/libvpx.sh aarch64-apple-darwin)"
#   cargo build --release -p working --target aarch64-apple-darwin
#
# Release builds use this (.github/workflows/publish.yml) instead of Homebrew's libvpx, which exists only for the
# runner's own architecture and is built for the runner's macOS rather than the oldest one the app runs on. Local
# builds and the gate take Homebrew's (`brew install libvpx`).
#
# Needs nasm for x86_64 (`brew install nasm`).
set -euo pipefail

version="1.17.0"
sha256="1020f184046187baa2985dbde38e0691f49c44088bca7a1842b0236c6081dc0a"

target="${1:?usage: libvpx.sh <aarch64-apple-darwin|x86_64-apple-darwin>}"
# The oldest macOS the app runs on (LSMinimumSystemVersion); darwin22 is its name in libvpx's targets.
oldest="13.0"
case "$target" in
  aarch64-apple-darwin) platform="arm64-darwin22-gcc" ;;
  x86_64-apple-darwin) platform="x86_64-darwin22-gcc" ;;
  *) echo "libvpx.sh: no libvpx build for $target" >&2; exit 1 ;;
esac

root="$(cd "$(dirname "$0")/.." && pwd)"
prefix="$root/target/libvpx/$target"
stamp="$prefix/.built-$version"

if [[ ! -f "$stamp" ]]; then
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' EXIT
  archive="$work/libvpx.tar.gz"
  curl -fsSL -o "$archive" "https://github.com/webmproject/libvpx/archive/refs/tags/v$version.tar.gz"
  echo "$sha256  $archive" | shasum -a 256 -c - >&2
  tar -xzf "$archive" -C "$work"
  rm -rf "$prefix"
  (
    cd "$work/libvpx-$version"
    ./configure \
      --target="$platform" \
      --prefix="$prefix" \
      --enable-static --disable-shared \
      --enable-vp8 --enable-vp9 \
      --extra-cflags="-mmacosx-version-min=$oldest" \
      --extra-cxxflags="-mmacosx-version-min=$oldest" \
      --disable-examples --disable-tools --disable-docs --disable-unit-tests
    make -j"$(sysctl -n hw.ncpu)"
    make install
  ) >&2
  touch "$stamp"
fi

echo "export VPX_LIB_DIR='$prefix/lib'"
echo "export VPX_INCLUDE_DIR='$prefix/include'"
echo "export VPX_VERSION='$version'"
echo "export VPX_STATIC=1"
