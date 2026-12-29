#!/usr/bin/env bash
# Checks that documentation keeps up with the code.
#
# Usage: scripts/check-docs.sh [BASE]
#   BASE     Also check the commits since this branch or commit.
#   NO_DOCS  Set to 1 when the change needs no documentation.
set -euo pipefail
cd "$(dirname "$0")/.."
failed=0
fail() {
  echo "error: $*" >&2
  failed=1
}

# Relative links must point to something that exists.
while IFS= read -r file; do
  while IFS= read -r link; do
    target=${link%%#*}
    case $target in
      "" | *://* | mailto:*) continue ;;
    esac
    [ -e "$(dirname "$file")/$target" ] || fail "$file: broken link: $link"
  done < <(grep -oE '\]\([^) ]+\)' "$file" | sed -E 's/^\]\((.*)\)$/\1/')
done < <(git ls-files --cached --others --exclude-standard '*.md')

if [ $# -gt 0 ]; then
  base=$(git merge-base "$1" HEAD)
  while IFS= read -r subject; do
    [ -z "$subject" ] || scripts/check-commit-msg.sh "$subject" || failed=1
  done < <(git log --format=%s "$base..HEAD")

  changed=$(git diff --name-only "$base" HEAD)
  if [ "${NO_DOCS:-0}" != 1 ] &&
    grep -qE '^crates/[^/]+/src/' <<<"$changed" &&
    ! grep -qE '^(docs/|README\.md)' <<<"$changed"; then
    fail "code changed but docs/ and README.md did not (see AGENTS.md)"
  fi
fi
exit "$failed"
