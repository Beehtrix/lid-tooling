#!/usr/bin/env bash
# Run the real-IDE suite: start IntelliJ with the plugin on a fresh copy of
# the shared fixture, wait for the Remote Robot server, run `uiTest`, then
# shut the IDE down, deleting the copy and its log when the suite passes.
# Needs lid-lsp and lidc built (LID_BIN_DIR, default <repo>/target/debug).
# On Linux without a display, run under xvfb-run.
set -euo pipefail

# The tests reach the IDE on fixed ports: another IDE already on them (a
# leftover run, another checkout's) would be the one driven.
for port in 8082 9222; do
  if (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
    echo "port $port is already in use; close the other IDE (or whatever holds it) first"
    exit 1
  fi
done

here="$(cd "$(dirname "$0")/.." && pwd)"
fixture="$here/../test-fixtures/lid-project"
project="$(mktemp -d "${TMPDIR:-/tmp}/lid-ij-XXXXXX")"
project="$(cd "$project" && pwd -P)"
cp -R "$fixture/." "$project/"
log="${UI_IDE_LOG:-$project.ide.log}"
# Build the Navigator page with the hook NavigatorTest reads the graph from.
export LID_NAVIGATOR_TEST_HOOKS=1

cd "$here"
./gradlew --no-daemon -q runIdeForUiTests -PlidProject="$project" >"$log" 2>&1 &
ide=$!
cleanup() {
  status=$?
  pkill -P "$ide" 2>/dev/null || true
  kill "$ide" 2>/dev/null || true
  # The IDE runs as a grandchild of Gradle. This run's processes, and no
  # other IDE's, have its project copy on their command line.
  pkill -f -- "$project" 2>/dev/null || true
  # A passing run leaves nothing behind; a failing one keeps the project
  # copy the tests edited, and the IDE log, to look at.
  if [ "$status" -eq 0 ]; then
    rm -rf "$project"
    if [ -z "${UI_IDE_LOG:-}" ]; then rm -f "$log"; fi
  else
    echo "kept for debugging: project $project, IDE log $log"
  fi
}
trap cleanup EXIT

echo "waiting for the IDE (log: $log)"
for _ in $(seq 1 600); do
  if curl -sf http://127.0.0.1:8082 >/dev/null 2>&1; then break; fi
  if ! kill -0 "$ide" 2>/dev/null; then echo "IDE exited early"; tail -40 "$log"; exit 1; fi
  sleep 1
done
curl -sf http://127.0.0.1:8082 >/dev/null || { echo "robot server never came up"; tail -40 "$log"; exit 1; }

./gradlew --no-daemon uiTest -PlidProject="$project"
