#!/bin/sh
# Installs the latest release of okmp4, after checking it against the SHA-256
# that the release publishes.
#
#   curl -fsSL https://raw.githubusercontent.com/morganbyte/okmp4/main/install.sh | sh
#
# OKMP4_VERSION      Version to install, such as 0.3.1. Default: the latest.
# OKMP4_INSTALL_DIR  Where to put it. Default: ~/.local/bin.
set -eu

releases=https://github.com/morganbyte/okmp4/releases

fail() {
  echo "error: $*" >&2
  exit 1
}

need() {
  command -v "$1" >/dev/null 2>&1 || fail "$1 is needed to install okmp4"
}

# download URL FILE
download() {
  if command -v curl >/dev/null 2>&1; then
    curl --proto '=https' --tlsv1.2 -fsSL -o "$2" "$1"
  else
    wget -q -O "$2" "$1"
  fi || fail "could not download $1"
}

main() {
  command -v curl >/dev/null 2>&1 || command -v wget >/dev/null 2>&1 ||
    fail "curl or wget is needed to install okmp4"
  for tool in uname mktemp sha256sum tar gzip; do
    need "$tool"
  done

  [ "$(uname -s)" = Linux ] || fail "there are releases for Linux only"
  arch=$(uname -m)
  case $arch in
    x86_64 | aarch64) ;;
    *) fail "there is no release for $arch" ;;
  esac

  version=${OKMP4_VERSION:-}
  version=${version#v}
  case $version in
    "") from=$releases/latest/download ;;
    *[!0-9.]*) fail "OKMP4_VERSION must be a version such as 0.3.1" ;;
    *) from=$releases/download/v$version ;;
  esac

  dir=${OKMP4_INSTALL_DIR:-${HOME:?is not set}/.local/bin}
  file=okmp4-$arch-linux.tar.gz

  work=$(mktemp -d)
  partial=
  trap 'rm -rf "$work"; [ -z "$partial" ] || rm -f "$partial"' EXIT
  trap 'exit 130' INT TERM

  echo "Downloading $file" >&2
  download "$from/$file" "$work/$file"
  download "$from/SHA256SUMS" "$work/SHA256SUMS"

  expected=$(awk -v file="$file" '$2 == file { print $1 }' "$work/SHA256SUMS")
  [ -n "$expected" ] || fail "SHA256SUMS has no line for $file"
  actual=$(sha256sum "$work/$file")
  [ "${actual%% *}" = "$expected" ] ||
    fail "$file does not match its SHA-256, so it was not installed"

  tar -xzf "$work/$file" -C "$work" okmp4 || fail "could not unpack $file"

  # Renamed into place, so that a running or a previous copy is never half written.
  mkdir -p "$dir"
  partial=$dir/.okmp4.$$
  cp "$work/okmp4" "$partial"
  chmod 755 "$partial"
  mv -f "$partial" "$dir/okmp4"
  partial=

  installed=$("$dir/okmp4" --version) || fail "$dir/okmp4 does not run here"
  echo "Installed $installed to $dir/okmp4" >&2
  case ":${PATH:-}:" in
    *":$dir:"*) ;;
    *) echo "Add $dir to your PATH to run it as okmp4." >&2 ;;
  esac
}

# Called at the end, so that a script cut in half by the network does nothing.
main
