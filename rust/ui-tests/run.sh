#!/bin/sh
# Builds Скриня, makes a small test archive and runs the window scenarios of docs/ui-scenarios.md.
# One command before every push:  rust/ui-tests/run.sh
# The check on GitHub runs it on Linux and Windows (docs/checks.md); JUNIT=FILE keeps the results.
set -e
here=$(cd "$(dirname "$0")" && pwd)
rust="$here/.."
cd "$rust"
python=${PYTHON:-python3}
# the settings folder on Windows belongs to the real program: asked before anything is built
if [ "${OS:-}" = Windows_NT ] && [ "${GITHUB_ACTIONS:-}" != true ]; then
  echo "On Windows these scenarios run only in the check on GitHub." >&2
  exit 2
fi
# a driver left running from another run would answer instead and open its own archive
if "$python" -c "import socket,sys;s=socket.socket();sys.exit(0 if s.connect_ex(('127.0.0.1',4444))==0 else 1)"; then
  echo "Port 4444 is already taken (another tauri-driver is running?). Stop it first, then run again." >&2
  exit 2
fi
cargo build -q -p skrynia-app -p skrynia-cli
work=$(mktemp -d /tmp/skrynia-ui-XXXX)
app=./target/debug/skrynia
if [ "${OS:-}" = Windows_NT ]; then
  work=$(cygpath -m -l "$work")
  app=./target/debug/skrynia.exe
fi
"$python" "$here/make_archive.py" "$work/src"
./target/debug/skrynia-rs --data "$work/arch" import "$work/src" >/dev/null
./target/debug/skrynia-rs --data "$work/arch" parse >/dev/null 2>&1 || true
./target/debug/skrynia-rs --data "$work/arch" duplicates >/dev/null
"$python" "$here/twins.py" "$work/arch"
mkdir -p "$work/shots"
status=0
SHOTS="$work/shots" "$python" "$here/scenarios.py" "$app" "$work/arch" "$@" || status=$?
echo "Screenshots of failed scenarios: $work/shots"
exit $status
