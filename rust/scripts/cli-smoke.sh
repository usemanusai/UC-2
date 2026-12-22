#!/usr/bin/env bash
# Black-box smoke of every `uc` command that needs no live Chrome.
#
# Usage: bash scripts/cli-smoke.sh [path-to-uc]
#
# Exercises the CLI the way an operator would — parse a config, verify an action
# sequence, import credentials, export a table, discover models — and reports a
# pass/fail line per command. Commands that need a browser or the network are
# deliberately absent; the integration tests cover those.
#
# The binary is native, so paths are handed to it in Windows form when `cygpath`
# is available and left alone everywhere else.
set -uo pipefail

UC="${1:-./target/debug/uc}"
[[ -f "${UC}.exe" ]] && UC="${UC}.exe"
if [[ ! -x "$UC" ]]; then
  echo "no uc binary at $UC — build it first (cargo build --release -p uc-cli)" >&2
  exit 2
fi

WORK=$(mktemp -d)
if command -v cygpath >/dev/null 2>&1; then
  WIN=$(cygpath -w "$WORK")
else
  WIN="$WORK"
fi

pass=0
fail=0
declare -a FAILED

check() {
  local name="$1"; shift
  local out
  if out=$("$@" 2>&1); then
    pass=$((pass + 1))
    printf 'ok   %-30s %s\n' "$name" "$(echo "$out" | head -n2 | tail -n1 | cut -c1-70)"
  else
    fail=$((fail + 1))
    FAILED+=("$name")
    printf 'FAIL %-30s %s\n' "$name" "$(echo "$out" | grep -v WARN | head -n2 | tail -n1 | cut -c1-90)"
  fi
}

cat > "$WORK/actions.json" <<'JSON'
[
  {"type": "click", "x": 100, "y": 120, "width": 300, "height": 40, "timestamp": 0},
  {"type": "type", "x": 100, "y": 200, "width": 300, "height": 40, "timestamp": 150, "text": "secret"},
  {"type": "submit", "x": 100, "y": 260, "width": 120, "height": 40, "timestamp": 300}
]
JSON

cat > "$WORK/config.loli" <<'LOLI'
BLOCK:HttpRequest
  url = "https://app.test/login"
ENDBLOCK
BLOCK:KeyCheck
  KEYCHAIN SUCCESS
ENDBLOCK
LOLI

# The ingestion pipeline rejects records the reference rejects, so the fixture
# uses credentials that survive `validate_record` (a three-character password is
# below the reference's floor).
printf 'first@example.com:SuperSecret1\nsecond@example.com:SuperSecret2\n' > "$WORK/credentials.txt"
printf 'http://127.0.0.1:8080\n' > "$WORK/proxies.txt"
printf '[[0,0],[1,0],[0,1]]' > "$WORK/points.json"

check "host"                     "$UC" host
check "config"                   "$UC" config --json
check "heuristics"               "$UC" heuristics --field email
check "detect-error captcha"     "$UC" detect-error --kind captcha --text "please solve the captcha"
check "detect-error invalid"     "$UC" detect-error --kind invalid --text "incorrect password"
check "entropy"                  "$UC" entropy ..
check "verify actions"           "$UC" verify "$WIN/actions.json"
check "fingerprint"              "$UC" fingerprint --seed 7
check "proxy validate"           "$UC" proxy "$WIN/proxies.txt" --mode rotating
check "stats"                    "$UC" stats --json
check "settings show"            "$UC" settings show --json
check "persona"                  "$UC" persona --json
check "chrome discovery"         "$UC" chrome --json
check "extensions list"          "$UC" extensions --json
check "sessions list"            "$UC" sessions list --json
check "solvers list"             "$UC" solvers list --json
check "solvers plan"             "$UC" solvers plan --kind recaptcha --host example.com --json
check "solvers status"           "$UC" solvers status --json
check "ai providers"             "$UC" ai providers --json
check "convert loli"             "$UC" convert "$WIN/config.loli" --name Smoke --output "$WIN/out.txt"
check "ingest scan"              "$UC" ingest scan "$WIN" --json
check "ingest import"            "$UC" ingest import "$WIN/credentials.txt" --db "$WIN/accounts.db" --json
check "export csv"               "$UC" export --db "$WIN/accounts.db" --table accounts --format csv --output "$WIN/accounts.csv"
check "export json"              "$UC" export --db "$WIN/accounts.db" --table accounts --format json
check "tda"                      "$UC" tda "$WIN/points.json"

echo
echo "passed: $pass  failed: $fail"
(( fail > 0 )) && printf 'failures: %s\n' "${FAILED[*]}"
echo "work: $WORK"
(( fail == 0 ))
