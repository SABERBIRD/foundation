#!/bin/bash
# Adds results to the test statistics and puts them in the branch test-stats (docs/checks.md). Used by the checks on
# GitHub:  save_stats.sh record|broken ARGUMENTS OF test_stats.py
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
data=$(mktemp -d)/data
what=$1
shift
# two checks may end together: whoever comes second counts again on top of the first
for try in 1 2 3 4 5; do
  git worktree remove --force "$data" 2>/dev/null || true
  if git fetch -q origin test-stats; then
    git worktree add -q --detach "$data" FETCH_HEAD
  else
    git worktree add -q --detach "$data"
    git -C "$data" checkout -q --orphan new-stats
    git -C "$data" rm -rfq .
  fi
  python3 "$here/test_stats.py" "$what" --data "$data" "$@"
  git -C "$data" add -A
  if git -C "$data" diff --cached --quiet; then
    echo "Nothing new to count."
    break
  fi
  git -C "$data" -c user.name="github-actions[bot]" -c user.email="41898282+github-actions[bot]@users.noreply.github.com" \
    commit -qm "Statistics after ${GITHUB_SHA:0:7}"
  if git -C "$data" push -q origin HEAD:refs/heads/test-stats; then
    break
  fi
  [ "$try" = 5 ] && exit 1
  sleep $((RANDOM % 10 + 3))
done
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
  cat "$data/README.md" >> "$GITHUB_STEP_SUMMARY"
fi
