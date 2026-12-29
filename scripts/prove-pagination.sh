#!/usr/bin/env bash
set -euo pipefail
root=${RATTLE_ROOT:-$HOME/rattle}/rattle
src="$(cd "$(dirname "$0")/../crates/outlook-core/pagination" && pwd)"
cd "$root"
# Use the existing toolchain, lockfile and verified library cache.
pkg=$(mktemp -d outlook_pagination_XXXXXXXX)
trap 'rm -rf -- "$pkg"' EXIT
cp -R "$src"/{BUILD.bazel,src,specs,proofs} "$pkg/"
bazel build "//$pkg:pagination" "$@"
