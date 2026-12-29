#!/usr/bin/env bash
# Checks one commit summary, given as an argument. See "Commits" in AGENTS.md.
set -euo pipefail

pattern='^(feat|fix|perf|refactor|docs|test|build|ci|chore)(\([a-z0-9-]+\))?!?: .+'
case $1 in
  "Merge "* | "Revert "* | "fixup! "* | "squash! "*) exit 0 ;;
esac
if ! [[ $1 =~ $pattern ]]; then
  echo "not a conventional commit: $1" >&2
  echo "expected: type(scope): summary, for example: fix(core): resume after a crash" >&2
  exit 1
fi
