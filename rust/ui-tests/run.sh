#!/bin/sh
# Builds Скриня, makes a small test archive and runs the window scenarios of docs/ui-scenarios.md.
# One command before every push:  rust/ui-tests/run.sh
set -e
here=$(cd "$(dirname "$0")" && pwd)
rust="$here/.."
cd "$rust"
# a driver left running from another run would answer instead and open its own archive
if python3 -c "import socket,sys;s=socket.socket();sys.exit(0 if s.connect_ex(('127.0.0.1',4444))==0 else 1)"; then
  echo "Port 4444 is already taken (another tauri-driver is running?). Stop it first, then run again." >&2
  exit 2
fi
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
