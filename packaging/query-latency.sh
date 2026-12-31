#!/usr/bin/env bash
set -euo pipefail
export CAST_QUERY_P99_US=${CAST_QUERY_P99_US:-4000}
log=$(mktemp)
trap 'rm -f "$log"' EXIT
passes=0
for trial in 1 2 3; do
  if cargo +stable test --locked --release -p cast-core --test query_latency \
      -- --ignored --nocapture 2>&1 | tee "$log"; then
    grep -q '1 passed' "$log"
    passes=$((passes + 1))
  elif ! grep -Eq 'p99 .* exceeds ' "$log"; then
    exit 1  # Never retry build failures or unrelated test failures.
  fi
  if [[ -n "${GITHUB_STEP_SUMMARY:-}" ]]; then
    grep '^10k ' "$log" | sed "s/^/- Trial $trial: /" >> "$GITHUB_STEP_SUMMARY"
  fi
done
echo "$passes/3 trials within ${CAST_QUERY_P99_US} µs p99"
[[ $passes -ge 2 ]]
