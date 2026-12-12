#!/usr/bin/env bash
# Offline checks of install.sh's checksum handling.
#
# curl is replaced by a stub on PATH, so no network is used. STUB_MODE says
# what the stub serves as a .sha256 file, and STUB_FAILBIN which binary gets
# that answer (the others get a valid checksum). Each case starts with an
# existing lidc in the install directory and checks what the script left there.
#
# Usage: bash scripts/test-install.sh

set -uo pipefail

here=$(cd "$(dirname "$0")" && pwd)
installer="$here/../install.sh"
stub=$(mktemp -d)
trap 'rm -rf "$stub"' EXIT

cat > "$stub/curl" <<'EOF'
#!/usr/bin/env bash
# Answers `curl -fsSL URL -o FILE` like a release download.
url="" out=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    -o) out="$2"; shift 2 ;;
    -*) shift ;;
    *)  url="$1"; shift ;;
  esac
done
if [[ "$url" != *.sha256 ]]; then
  printf 'new binary' > "$out"
  exit 0
fi
asset=$(basename "${url%.sha256}")
mode=valid
if [[ -z "${STUB_FAILBIN:-}" || "$asset" == "${STUB_FAILBIN}-"* ]]; then mode=$STUB_MODE; fi
if command -v sha256sum >/dev/null 2>&1; then sum=$(sha256sum "${out%.sha256}"); else sum=$(shasum -a 256 "${out%.sha256}"); fi
sum=${sum%% *}
case "$mode" in
  missing)   echo "curl: (22) The requested URL returned error: 404" >&2; exit 22 ;;
  mismatch)  printf '%064d  %s\n' 0 "$asset" > "$out" ;;
  malformed) printf 'not-a-checksum  %s\n' "$asset" > "$out" ;;
  star)      printf '%s *%s\n' "$sum" "$asset" > "$out" ;;
  valid)     printf '%s  %s\n' "$sum" "$asset" > "$out" ;;
esac
EOF
chmod +x "$stub/curl"

failures=0

# test_case MODE FAILBIN EXPECT ERROR_LIKE INSTALLER_FLAGS...
#   EXPECT is "install" (every requested binary installed) or "untouched"
#   (the script fails with ERROR_LIKE and the install directory is as before).
test_case() {
  local mode=$1 failbin=$2 expect=$3 error_like=$4
  shift 4
  local dir err status=0 problems=()
  dir=$(mktemp -d)
  printf 'old binary' > "$dir/lidc"
  err=$(PATH="$stub:$PATH" STUB_MODE="$mode" STUB_FAILBIN="$failbin" \
    bash "$installer" --version v9.9.9 --dir "$dir" "$@" 2>&1 >/dev/null) || status=$?

  local wanted=(lidc)
  for flag in "$@"; do
    case "$flag" in
      --mcp) wanted+=(lid-mcp) ;;
      --lsp) wanted+=(lid-lsp) ;;
    esac
  done

  if [[ "$expect" == install ]]; then
    [[ $status -eq 0 ]] || problems+=("failed ($status): $err")
    for bin in "${wanted[@]}"; do
      [[ -x "$dir/$bin" && "$(cat "$dir/$bin")" == "new binary" ]] || problems+=("$bin was not installed")
    done
  else
    if [[ $status -eq 0 ]]; then problems+=("did not fail")
    elif [[ "$err" != *$error_like* ]]; then problems+=("wrong error: $err")
    fi
    [[ "$(cat "$dir/lidc")" == "old binary" ]] || problems+=("lidc was replaced")
    local left
    left=$(cd "$dir" && ls)
    [[ "$left" == lidc ]] || problems+=("install dir holds: $(echo $left)")
  fi
  rm -rf "$dir"

  local label="$mode${failbin:+ ($failbin)}${*:+ $*}"
  if [[ ${#problems[@]} -eq 0 ]]; then
    echo "ok   $label"
  else
    echo "FAIL $label - ${problems[*]}"
    failures=$((failures + 1))
  fi
}

test_case valid     ""      install   ""
test_case star      ""      install   ""
test_case valid     ""      install   ""                    --mcp --lsp
test_case mismatch  ""      untouched "Checksum mismatch for lidc-"
test_case malformed ""      untouched "Malformed checksum file"
test_case missing   ""      untouched "404"
# All or nothing: a bad checksum for any requested binary installs none of them.
test_case mismatch  lid-mcp untouched "Checksum mismatch for lid-mcp-" --mcp
test_case missing   lid-lsp untouched "404"                 --mcp --lsp
test_case malformed lid-mcp untouched "Malformed checksum file" --mcp --lsp

if [[ $failures -gt 0 ]]; then
  echo "$failures install.sh check(s) failed"
  exit 1
fi
echo "all install.sh checks passed"
