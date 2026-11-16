#!/usr/bin/env bash
# Acceptance gate for one brief: scripts/accept.sh <brief.md>
#
# The brief holds a fenced ```acceptance block with one key per line:
#   SKELETON: <commit>        the coordinator's commit the agent started from
#   OWNS: <glob> ...          paths the agent may change (git pathspec globs)
#   FROZEN: <path> ...        paths that must equal SKELETON (tests, examples)
#   API: frozen | open        frozen: public API equals SKELETON's
#   CHECK: <command>          must exit 0
#   EXPECT-EMPTY: <command>   must print nothing
# Every failing check is printed; the exit code is the number of failures.
set -uo pipefail
cd "$(dirname "$0")/.."

brief=${1:?usage: scripts/accept.sh <brief.md>}
block=$(awk '/^```acceptance/{on=1; next} /^```/{on=0} on' "$brief")
[ -n "$block" ] || { echo "no acceptance block in $brief"; exit 2; }
values() { printf '%s\n' "$block" | sed -n "s/^$1: //p"; }

skeleton=$(values SKELETON | head -1)
git rev-parse --verify -q "$skeleton^{commit}" >/dev/null || { echo "SKELETON $skeleton is no commit"; exit 2; }
failures=0
fail() { printf '\033[1;31mFAIL\033[0m %s\n' "$1"; failures=$((failures + 1)); }
pass() { printf '\033[1;32mok\033[0m   %s\n' "$1"; }

# Changed paths: commits since SKELETON plus the working tree, generated output excluded.
changed=$( { git diff --name-only "$skeleton" HEAD; git diff --name-only HEAD; git ls-files --others --exclude-standard; } \
  | sort -u | grep -v -e '/tests/generated/' -e '/tests/snapshots/' )
owns=$(values OWNS | tr ' ' '\n' | sed '/^$/d')
outside=$(printf '%s\n' "$changed" | sed '/^$/d' | while read -r path; do
  printf '%s\n' "$owns" | while read -r glob; do
    # shellcheck disable=SC2053
    [[ $path == $glob ]] && echo hit && break
  done | grep -q hit || echo "$path"
done)
[ -z "$outside" ] && pass "changes stay in OWNS" || fail "changed outside OWNS: $(echo $outside)"

frozen=$(values FROZEN | tr ' ' '\n' | sed '/^$/d')
[ -z "$frozen" ] || { git diff --quiet "$skeleton" -- $frozen && pass "FROZEN unchanged" || fail "FROZEN changed: $(git diff --name-only "$skeleton" -- $frozen | tr '\n' ' ')"; }

if [ "$(values API | head -1)" = frozen ]; then
  # `diff A..B` checks out both commits; put the branch back even if it fails.
  branch=$(git symbolic-ref -q --short HEAD || git rev-parse HEAD)
  api=$(cargo bin cargo-public-api -p sofi-codegen diff "$skeleton..$(git rev-parse HEAD)" 2>&1 | grep -E '^[-+]' || true)
  git checkout -q "$branch"
  [ -z "$api" ] && pass "public API frozen" || fail "public API changed:
$api"
fi

while read -r cmd; do
  [ -n "$cmd" ] || continue
  if out=$(bash -c "$cmd" 2>&1); then pass "CHECK $cmd"; else fail "CHECK $cmd
$(printf '%s\n' "$out" | tail -20)"; fi
done <<< "$(values CHECK)"

while read -r cmd; do
  [ -n "$cmd" ] || continue
  out=$(bash -c "$cmd" 2>&1)
  [ -z "$out" ] && pass "EXPECT-EMPTY $cmd" || fail "EXPECT-EMPTY $cmd
$(printf '%s\n' "$out" | head -20)"
done <<< "$(values EXPECT-EMPTY)"

[ "$failures" -eq 0 ] && printf '\033[1;32mACCEPT OK\033[0m %s\n' "$(git rev-parse --short HEAD)"
exit "$failures"
