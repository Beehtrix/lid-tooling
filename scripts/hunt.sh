#!/usr/bin/env bash
# Run every bug-finding layer of the conformance harness and write a report.
#
#   scripts/hunt.sh            the default depth (minutes)
#   scripts/hunt.sh --deep     more generated cases, plus cargo-mutants (an hour or more)
#
# The report is written to target/hunt/report.md. A gap test that starts
# passing means a fix landed: remove its #[ignore] and flip its spec to [x].
set -uo pipefail

cd "$(dirname "$0")/.."
out=target/hunt
mkdir -p "$out"
deep=false
[[ "${1:-}" == "--deep" ]] && deep=true

if $deep; then
  export LID_CASES=${LID_CASES:-3000} LID_SURFACE_CASES=${LID_SURFACE_CASES:-128}
else
  export LID_CASES=${LID_CASES:-256} LID_SURFACE_CASES=${LID_SURFACE_CASES:-24}
fi

echo "building binaries the surface drivers spawn"
cargo build --workspace --bins --quiet || exit 2

echo "1/4 contract and properties (must pass)"
cargo test -p lid-conformance --no-fail-fast >"$out/pass.log" 2>&1
pass_status=$?

echo "2/4 known gaps (#[ignore]d tests; each should fail until fixed)"
# The corpus field test is ignored for needing LID_CORPUS, not as a gap.
cargo test -p lid-conformance --no-fail-fast -- --ignored \
  --skip real_projects_load_and_every_surface_agrees >"$out/gaps.log" 2>&1
gaps_status=$?

echo "3/4 lidc check on this repository (its own agent-contract specs)"
cargo run -q -p lid-cli -- --root . --json check >"$out/self-check.json" 2>"$out/self-check.err"

mutants_summary="not run (use --deep)"
if $deep; then
  echo "4/4 cargo-mutants (scope in .cargo/mutants.toml)"
  if cargo mutants --version >/dev/null 2>&1; then
    cargo mutants -j 4 --test-workspace=true --output "$out" >"$out/mutants.log" 2>&1
    mutants_status=$?
    mutants_summary=$(grep -E "mutants tested" "$out/mutants.log" | tail -1)
    [[ -n "$mutants_summary" ]] ||
      mutants_summary="- layer 4 FAILED TO RUN (exit $mutants_status, see $out/mutants.log)"
  else
    mutants_summary="cargo-mutants is not installed (cargo install --locked cargo-mutants)"
  fi
else
  echo "4/4 cargo-mutants skipped"
fi

# A log with no "test result" line means the layer never ran its tests
# (a compile error or a crash), which would otherwise leave its section empty.
ran() { grep -qE "^test result" "$1"; }

{
  echo "# lid-tooling bug hunt — $(git rev-parse --short HEAD) — $(date -u +%Y-%m-%dT%H:%MZ)"
  echo
  echo "Cases: LID_CASES=$LID_CASES, LID_SURFACE_CASES=$LID_SURFACE_CASES"
  echo
  echo "## Must pass"
  grep -E "^test result" "$out/pass.log" | sed 's/^/    /'
  grep -E "^test .* FAILED$" "$out/pass.log" | sed 's/^/- REGRESSION: /'
  ran "$out/pass.log" || echo "- layer 1 FAILED TO RUN (exit $pass_status, see $out/pass.log)"
  echo
  echo "## Known gaps (expected to fail)"
  grep -E "^test .* (FAILED|ok)$" "$out/gaps.log" | sed -E 's/^test (.*) \.\.\. FAILED$/- open: \1/; s/^test (.*) \.\.\. ok$/- **now passing, un-ignore it**: \1/'
  ran "$out/gaps.log" || echo "- layer 2 FAILED TO RUN (exit $gaps_status, see $out/gaps.log)"
  echo
  echo "## lidc check on this repository"
  python3 - "$out/self-check.json" <<'PY'
import collections, json, sys
try:
    d = json.load(open(sys.argv[1]))
except Exception as e:
    print(f"could not read lidc output: {e}")
    raise SystemExit
c = collections.Counter((f["check"], f["severity"]) for f in d["findings"])
for (check, sev), n in sorted(c.items()):
    print(f"- {check} ({sev}): {n}")
print("\nOpen agent-contract specs cited by gap tests (spec-status-counts):")
for f in d["findings"]:
    if f["check"] == "spec-status-counts":
        print(f"- {f.get('spec')}")
PY
  echo
  echo "## Mutation testing"
  echo "$mutants_summary"
  $deep && [[ -f "$out/mutants.out/missed.txt" ]] && { echo; echo "Missed mutants (weak oracles):"; sed 's/^/- /' "$out/mutants.out/missed.txt"; }
} >"$out/report.md"

echo "report: $out/report.md"
if ! ran "$out/pass.log" || ! ran "$out/gaps.log"; then
  echo "a layer failed to run; see the report" >&2
  [[ $pass_status -ne 0 ]] && exit $pass_status
  exit 2
fi
exit $pass_status
