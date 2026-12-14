#!/usr/bin/env bash
# Tests the cleanup in extensions/intellij/e2e/run-ui-tests.sh against a stub
# gradlew and curl: a passing run leaves nothing in TMPDIR (but keeps a log
# UI_IDE_LOG names), a failing one keeps the project copy and its IDE log, and
# neither deletes anything before the IDE has exited.
set -uo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d) || { echo "cannot create a temporary directory"; exit 1; }
trap 'rm -rf "$work"' EXIT

# The script finds gradlew and the fixture relative to itself, so it runs from
# a copy laid out like extensions/.
mkdir -p "$work/ext/intellij/e2e" "$work/ext/test-fixtures/lid-project" "$work/bin"
cp "$repo/extensions/intellij/e2e/run-ui-tests.sh" "$work/ext/intellij/e2e/"
echo "spec" > "$work/ext/test-fixtures/lid-project/specs.md"
# Enough files that removing the copy takes long enough to race a writer.
for i in $(seq 1 200); do echo spec > "$work/ext/test-fixtures/lid-project/s$i.md"; done

# runIdeForUiTests stands in for the IDE until the cleanup kills it; uiTest
# exits with STUB_STATUS. STUB_IDE picks how the IDE takes SIGTERM: by default
# it dies at once; `busy` keeps writing into the project's .idea for 2 s, like
# IntelliJ saving its workspace; `stuck` ignores it. In those two modes the IDE
# is a child of the stub, as IntelliJ is of Gradle, and the stub itself exits
# on SIGTERM. The IDE waits with `read -t` rather than sleep, and writes with
# builtins, so the only processes with the project on their command line are
# the stub's own.
cat > "$work/ext/intellij/gradlew" <<'EOF'
#!/usr/bin/env bash
case " $* " in
  *" runIdeForUiTests "*)
    for a in "$@"; do case $a in -PlidProject=*) proj=${a#-PlidProject=} ;; esac; done
    mkdir -p "$proj/.idea"
    [ -n "${STUB_IDE:-}" ] || exec sleep 60
    bash -c '
      proj=$1
      if [ "$STUB_IDE" = busy ]; then
        on_term() {
          trap "" TERM
          end=$((SECONDS + 2)); i=0
          while [ $SECONDS -lt $end ]; do echo x > "$proj/.idea/w$i" 2>/dev/null; i=$((i + 1)); done
          exit 0
        }
        trap on_term TERM
      else
        trap "" TERM
      fi
      while :; do read -t 0.05 <> <(:) || true; done
    ' stub-ide "$proj" &
    trap 'exit 0' TERM
    wait ;;
  *" uiTest "*) exit "${STUB_STATUS}" ;;
esac
exit 2
EOF
# The robot server is "up" at once.
printf '#!/usr/bin/env bash\nexit 0\n' > "$work/bin/curl"
# An rm that always fails, for the case where the copy cannot be removed.
mkdir -p "$work/bin-norm"
printf '#!/usr/bin/env bash\nexit 1\n' > "$work/bin-norm/rm"
chmod +x "$work/ext/intellij/gradlew" "$work/bin/curl" "$work/bin-norm/rm"

failures=0
fail() { echo "FAIL: $1"; failures=$((failures + 1)); }

# run <status> [log]: runs the script with a fresh TMPDIR (STUB_IDE,
# UI_IDE_EXIT_TIMEOUT pass through; EXTRA_PATH goes first on PATH); sets $tmp,
# $out and $took (seconds).
run() {
  tmp="$work/tmp-$1-${2:+log}-${STUB_IDE:-}-${EXTRA_PATH:+path}-${UI_IDE_EXIT_TIMEOUT:-}"
  mkdir -p "$tmp"
  local start=$SECONDS
  out=$(PATH="${EXTRA_PATH:+$EXTRA_PATH:}$work/bin:$PATH" TMPDIR="$tmp" STUB_STATUS="$1" UI_IDE_LOG="${2:-}" \
    bash "$work/ext/intellij/e2e/run-ui-tests.sh" 2>&1)
  got=$?
  took=$((SECONDS - start))
  [ "$got" -eq "$1" ] || fail "uiTest exiting $1 made the script exit $got: $out"
}

# ide_left: fails the test if a stub IDE of this run outlived the script.
ide_left() {
  if pgrep -f -- "$tmp" >/dev/null; then
    fail "the stub IDE was still running when the script exited"
    pkill -KILL -f -- "$tmp"
  fi
}

run 0
if [ -n "$(ls -A "$tmp")" ]; then fail "a passing run left $(ls -A "$tmp") in TMPDIR"; else echo "ok: pass removes the copy and log"; fi

run 1
if ls -d "$tmp"/lid-ij-*/specs.md >/dev/null 2>&1 && ls "$tmp"/lid-ij-*.ide.log >/dev/null 2>&1 \
  && [[ "$out" == *"kept for debugging"* ]]; then
  echo "ok: failure keeps the copy and log"
else
  fail "a failing run should keep the copy and log and say so; TMPDIR has: $(ls -A "$tmp"); output: $out"
fi

run 0 "$work/named.log"
if [ -n "$(ls -A "$tmp")" ]; then fail "a passing run left $(ls -A "$tmp") in TMPDIR"
elif [ ! -f "$work/named.log" ]; then fail "a passing run deleted the log UI_IDE_LOG names"
else echo "ok: pass keeps the log UI_IDE_LOG names"; fi

STUB_IDE=busy run 0
ide_left
if [ -n "$(ls -A "$tmp")" ]; then fail "a passing run whose IDE writes on shutdown left $(ls -A "$tmp") in TMPDIR"
else echo "ok: pass waits for an IDE writing on shutdown, then removes the copy and log"; fi

STUB_IDE=busy run 1
ide_left
if ls -d "$tmp"/lid-ij-*/specs.md >/dev/null 2>&1 && ls "$tmp"/lid-ij-*.ide.log >/dev/null 2>&1 \
  && [[ "$out" == *"kept for debugging"* ]]; then
  echo "ok: failure with an IDE writing on shutdown keeps the copy and log"
else
  fail "a failing run should keep the copy and log and say so; TMPDIR has: $(ls -A "$tmp"); output: $out"
fi

STUB_IDE=stuck UI_IDE_EXIT_TIMEOUT=1 run 0
ide_left
if [ "$took" -gt 10 ]; then fail "an IDE ignoring SIGTERM held the script for ${took}s"
elif [[ "$out" != *"killing it"* ]]; then fail "an IDE ignoring SIGTERM was not reported as killed: $out"
elif [ -n "$(ls -A "$tmp")" ]; then fail "a passing run whose IDE ignores SIGTERM left $(ls -A "$tmp") in TMPDIR"
else echo "ok: an IDE ignoring SIGTERM is killed after UI_IDE_EXIT_TIMEOUT"; fi

STUB_IDE=busy UI_IDE_EXIT_TIMEOUT=1s run 0
ide_left
if [[ "$out" != *"UI_IDE_EXIT_TIMEOUT must be whole seconds"* ]]; then fail "a bad UI_IDE_EXIT_TIMEOUT was not reported: $out"
elif [ -n "$(ls -A "$tmp")" ]; then fail "a bad UI_IDE_EXIT_TIMEOUT left $(ls -A "$tmp") in TMPDIR"
else echo "ok: a bad UI_IDE_EXIT_TIMEOUT falls back to the default"; fi

EXTRA_PATH="$work/bin-norm" run 0
if [[ "$out" == *"could not remove"* ]]; then echo "ok: a copy that cannot be removed is reported, and the run still passes"
else fail "a failed removal was not reported: $out"; fi

[ "$failures" -eq 0 ] || { echo "$failures failure(s)"; exit 1; }
echo "all passed"
