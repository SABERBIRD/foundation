#!/bin/sh
# Builds Скриня, makes a small test archive and runs the window scenarios of docs/ui-scenarios.md.
# One command before every push:  rust/ui-tests/run.sh
set -e
here=$(cd "$(dirname "$0")" && pwd)
rust="$here/.."
cd "$rust"
cargo build -q -p skrynia-app -p skrynia-cli
work=$(mktemp -d /tmp/skrynia-ui-XXXX)
python3 "$here/make_archive.py" "$work/src"
./target/debug/skrynia-rs --data "$work/arch" import "$work/src" >/dev/null
./target/debug/skrynia-rs --data "$work/arch" parse >/dev/null 2>&1 || true
./target/debug/skrynia-rs --data "$work/arch" duplicates >/dev/null
python3 "$here/twins.py" "$work/arch"
mkdir -p "$work/shots"
status=0
SHOTS="$work/shots" python3 "$here/scenarios.py" ./target/debug/skrynia "$work/arch" "$@" || status=$?
echo "Screenshots of failed scenarios: $work/shots"
exit $status
