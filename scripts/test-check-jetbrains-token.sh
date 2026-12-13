#!/usr/bin/env bash
# Tests scripts/check-jetbrains-token.sh against a stub curl: only a 4xx that
# refuses the missing file passes; a rejected token, any other status and an
# unreachable endpoint all fail.
set -uo pipefail

here=$(cd "$(dirname "$0")" && pwd)
# Without the stub dir the script would run the real curl against the network.
stub=$(mktemp -d) || { echo "cannot create a temporary directory"; exit 1; }
trap 'rm -rf "$stub"' EXIT

# Records its arguments one per line in $stub/args, then prints STUB_STATUS as
# curl's -w '%{http_code}' would, or fails like an unreachable host ("down")
# or a request that ran out of time ("timeout").
cat > "$stub/curl" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$@" > "$(dirname "$0")/args"
if [ "${STUB_STATUS}" = down ]; then exit 7; fi
if [ "${STUB_STATUS}" = timeout ]; then exit 28; fi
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
for status in 401 403 404 405 410 429 500 502 503 200 201 000 down timeout; do expect fail "$status"; done
expect fail 400 ""

# The request carries the token, is a POST to the configured endpoint, and is
# bounded in time so an endpoint that never answers fails promptly.
PATH="$stub:$PATH" STUB_STATUS=400 TOKEN=tok JETBRAINS_UPLOAD_URL=http://stub.test/upload \
  bash "$here/check-jetbrains-token.sh" >/dev/null 2>&1
for arg in "Authorization: Bearer tok" POST http://stub.test/upload --connect-timeout --max-time; do
  if grep -qxF -- "$arg" "$stub/args"; then
    echo "ok: curl was given '${arg}'"
  else
    echo "FAIL: curl was not given '${arg}'"
    failures=$((failures + 1))
  fi
done

if [ "$failures" -ne 0 ]; then
  echo "$failures case(s) failed"; exit 1
fi
echo "all cases passed"
