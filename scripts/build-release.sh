#!/usr/bin/env bash
# Builds the static binary of a release, for the architecture of this machine,
# and packs it as dist/okmp4-ARCH-linux.tar.gz. Needs Docker.
#
# Usage: scripts/build-release.sh [--test]
#   --test  Also run the tests against the same libc as the binary.
set -euo pipefail
cd "$(dirname "$0")/.."

test=0
case ${1:-} in
  "") ;;
  --test) test=1 ;;
  *) echo "usage: $0 [--test]" >&2; exit 2 ;;
esac

arch=$(uname -m)
case $arch in
  x86_64 | aarch64) ;;
  *) echo "error: no release for $arch" >&2; exit 1 ;;
esac

mkdir -p dist target/release-build
# Alpine uses musl, so a normal build there is static.
docker run --rm \
  --volume "$PWD:/src:ro" \
  --volume "$PWD/target/release-build:/build" \
  --volume "$PWD/dist:/dist" \
  --env CARGO_TARGET_DIR=/build \
  --env TEST="$test" \
  --env ARCH="$arch" \
  --env OWNER="$(id -u):$(id -g)" \
  --workdir /src \
  rust:alpine sh -euc '
    trap "chown -R $OWNER /build /dist" EXIT
    apk add --quiet --no-cache musl-dev gcc make binutils
    if [ "$TEST" = 1 ]; then
      apk add --quiet --no-cache ffmpeg bash
      cargo test --workspace --locked -- --include-ignored
    fi
    cargo build --release --locked -p okmp4
    if readelf -lW /build/release/okmp4 | grep -q INTERP ||
      readelf -dW /build/release/okmp4 | grep -q NEEDED; then
      echo "error: the binary is not static" >&2
      exit 1
    fi
    mkdir /tmp/pack
    cp /build/release/okmp4 LICENSE README.md /tmp/pack
    tar -C /tmp/pack -czf "/dist/okmp4-$ARCH-linux.tar.gz" okmp4 LICENSE README.md
  '
ls -l "dist/okmp4-$arch-linux.tar.gz"
