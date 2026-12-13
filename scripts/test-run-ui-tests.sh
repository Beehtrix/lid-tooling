#!/usr/bin/env bash
# Tests the cleanup in extensions/intellij/e2e/run-ui-tests.sh against a stub
# gradlew and curl: a passing run leaves nothing in TMPDIR (but keeps a log
# UI_IDE_LOG names), a failing one keeps the project copy and its IDE log.
set -uo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d) || { echo "cannot create a temporary directory"; exit 1; }
trap 'rm -rf "$work"' EXIT

# The script finds gradlew and the fixture relative to itself, so it runs from
# a copy laid out like extensions/.
mkdir -p "$work/ext/intellij/e2e" "$work/ext/test-fixtures/lid-project" "$work/bin"
cp "$repo/extensions/intellij/e2e/run-ui-tests.sh" "$work/ext/intellij/e2e/"
echo "spec" > "$work/ext/test-fixtures/lid-project/specs.md"

# runIdeForUiTests stands in for the IDE until the cleanup kills it; uiTest
# exits with STUB_STATUS.
cat > "$work/ext/intellij/gradlew" <<'EOF'
#!/usr/bin/env bash
case " $* " in
  *" runIdeForUiTests "*) exec sleep 60 ;;
  *" uiTest "*) exit "${STUB_STATUS}" ;;
esac
exit 2
EOF
# The robot server is "up" at once.
printf '#!/usr/bin/env bash\nexit 0\n' > "$work/bin/curl"
chmod +x "$work/ext/intellij/gradlew" "$work/bin/curl"

failures=0
fail() { echo "FAIL: $1"; failures=$((failures + 1)); }

# run <status> [log]: runs the script with a fresh TMPDIR; sets $tmp and $out.
run() {
  tmp="$work/tmp-$1-${2:+log}"
  mkdir -p "$tmp"
  out=$(PATH="$work/bin:$PATH" TMPDIR="$tmp" STUB_STATUS="$1" UI_IDE_LOG="${2:-}" \
    bash "$work/ext/intellij/e2e/run-ui-tests.sh" 2>&1)
  got=$?
  [ "$got" -eq "$1" ] || fail "uiTest exiting $1 made the script exit $got: $out"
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

[ "$failures" -eq 0 ] || { echo "$failures failure(s)"; exit 1; }
echo "all passed"
