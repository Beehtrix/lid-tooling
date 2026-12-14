#!/usr/bin/env bash
# Run the real-IDE suite: start IntelliJ with the plugin on a fresh copy of
# the shared fixture, wait for the Remote Robot server, run `uiTest`, then
# shut the IDE down and wait for it to exit (killing it after
# UI_IDE_EXIT_TIMEOUT seconds, default 30), deleting the copy and its log when
# the suite passes. The exit status is the suite's.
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
  # IntelliJ writes the project's .idea while it shuts down, so the copy is
  # removed only once nothing of this run is left. `wait` alone would not do:
  # it covers Gradle, not the IDE under it, and blocks on an IDE that ignores
  # SIGTERM.
  local timeout=${UI_IDE_EXIT_TIMEOUT:-30}
  if ! [[ "$timeout" =~ ^[0-9]+$ ]]; then
    echo "UI_IDE_EXIT_TIMEOUT must be whole seconds, not '$timeout'; using 30"
    timeout=30
  fi
  local deadline=$((SECONDS + timeout))
  while pgrep -f -- "$project" >/dev/null && [ "$SECONDS" -lt "$deadline" ]; do sleep 0.5; done
  if pgrep -f -- "$project" >/dev/null; then
    echo "the IDE did not exit in ${timeout}s; killing it"
    pkill -KILL -f -- "$project" 2>/dev/null || true
    for _ in {1..10}; do pgrep -f -- "$project" >/dev/null || break; sleep 0.5; done
  fi
  if pgrep -f -- "$project" >/dev/null; then
    echo "still running after SIGKILL: $(pgrep -f -- "$project" | tr '\n' ' ')"
  else
    wait "$ide" 2>/dev/null || true
  fi
  # A passing run leaves nothing behind; a failing one keeps the project
  # copy the tests edited, and the IDE log, to look at. Neither outcome
  # changes the status: that is the suite's.
  if [ "$status" -eq 0 ]; then
    rm -rf "$project" || echo "could not remove $project"
    if [ -z "${UI_IDE_LOG:-}" ]; then rm -f "$log" || echo "could not remove $log"; fi
  else
    echo "kept for debugging: project $project, IDE log $log"
  fi
  exit "$status"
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
