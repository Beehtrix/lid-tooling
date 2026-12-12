#!/usr/bin/env bash
# Tests scripts/check-jetbrains-token.sh against a stub curl: only a 4xx that
# refuses the missing file passes; a rejected token, any other status and an
# unreachable endpoint all fail.
set -uo pipefail

here=$(cd "$(dirname "$0")" && pwd)
stub=$(mktemp -d)
trap 'rm -rf "$stub"' EXIT

# Prints STUB_STATUS as curl's -w '%{http_code}' would, or fails like an
# unreachable host when STUB_STATUS is "down".
cat > "$stub/curl" <<'EOF'
#!/usr/bin/env bash
if [ "${STUB_STATUS}" = down ]; then exit 7; fi
printf '%s' "${STUB_STATUS}"
EOF
chmod +x "$stub/curl"

failures=0
expect() {
  local want=$1 status=$2 token=${3-token}
  local got=0
  PATH="$stub:$PATH" STUB_STATUS="$status" TOKEN="$token" bash "$here/check-jetbrains-token.sh" >/dev/null 2>&1 || got=$?
  if { [ "$want" = pass ] && [ "$got" -ne 0 ]; } || { [ "$want" = fail ] && [ "$got" -eq 0 ]; }; then
    echo "FAIL: HTTP ${status} (token '${token}') should ${want}, exit ${got}"
    failures=$((failures + 1))
  else
    echo "ok: HTTP ${status} -> ${want}"
  fi
}

for status in 400 415 422; do expect pass "$status"; done
for status in 401 403 404 405 410 429 500 502 503 200 201 000 down; do expect fail "$status"; done
expect fail 400 ""

if [ "$failures" -ne 0 ]; then
  echo "$failures case(s) failed"; exit 1
fi
echo "all cases passed"
