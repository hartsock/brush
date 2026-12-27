#!/usr/bin/env bash
# Explicit --bins overrides Cargo's test=false and ran a libFuzzer driver
# during a dependency push. Check the hook's selection without launching it.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
db=$(mktemp -d)
trap 'rm -r -- "$db"' EXIT
export PRE_FLIGHT_LOG="$db/calls"
export REAL_CARGO
REAL_CARGO=$(command -v cargo)
cat > "$db/cargo" <<'PROBE'
#!/usr/bin/env bash
set -eu
if [[ $1 == metadata ]]; then exec "$REAL_CARGO" "$@"; fi
printf '%s\n' "$*" >> "$PRE_FLIGHT_LOG"
PROBE
chmod +x "$db/cargo"
# A root manifest edit must select all packages for Clippy, while test
# discovery must still honor each binary's opt-out.
git() {
    if [[ $1 == diff && $2 == --name-only ]]; then
        echo Cargo.lock
    elif [[ $1 == diff && $2 == --quiet ]]; then
        return 0
    else
        command git "$@"
    fi
}
export -f git
head=$(git rev-parse HEAD)
PATH="$db:$PATH" bash .githooks/pre-push <<< "refs/heads/change $head refs/heads/change $head"
grep -q '^clippy .* -p brush-fuzz ' "$PRE_FLIGHT_LOG"
if grep -Eq '^test .* --bins( |$)' "$PRE_FLIGHT_LOG"; then
    echo "The hook opted disabled binaries back into testing." >&2
    exit 1
fi
grep -q '^nextest run .* -p brush-ocap-core ' "$PRE_FLIGHT_LOG"

# Model: gpt-6.3-astra | Harness: Codex CLI | Operator: Shawn Hartsock | Time: 20:22 EST | Date: 2026-12-25
