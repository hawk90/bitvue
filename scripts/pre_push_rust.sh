#!/usr/bin/env bash
# Pre-push Rust checks, scoped to what the pushed commits change (lefthook passes {push_files}).
#
# Same commands as CI, on the crates CI would pick:
#   - scripts/check_test_alloc.sh                (rust-lint job)
#   - cargo clippy --workspace --all-targets ... (rust-lint job; --locked also checks Cargo.lock)
#   - cargo test -p <crate>... --no-fail-fast    (rust-test job, crates from scripts/ci_select.py:
#     the changed crates and every crate depending on them, plus the crate a changed
#     include_str! target belongs to, e.g. frontend/*.ts read by the sidecar's contract tests)
#
# `--event local` leaves out CI-only files (workflows, actions, ci_select.py itself): they change
# what CI runs, not what a test sees. Cargo.toml, Cargo.lock, rust-toolchain.toml, .cargo/ and
# test_data/ still run every tested crate. Measured on 2026-12-12: the old hook (check + clippy
# --lib + test --workspace) took 578 s from a cold target, and never linted the sidecar or mcp
# (no lib target) nor tested anything for a test_data/ or frontend-only push.
#
# One difference from CI stays: CI tests each crate in its own job, this runs them in one cargo
# call, so features are unified across the selected crates (as `cargo test --workspace` did).
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

if [ $# -eq 0 ]; then
  echo "pre-push rust: no changed files"
  exit 0
fi

files_json=$(python3 -c 'import json, sys; print(json.dumps(sys.argv[1:]))' "$@")
for f in "$@"; do
  if [ "$f" = scripts/ci_select.py ]; then
    python3 scripts/ci_select.py --self-test
    break
  fi
done
selection=$(python3 scripts/ci_select.py --event local --files-json "$files_json")
crates=$(sed -n 's/^crates=//p' <<<"$selection")
rust=$(sed -n 's/^rust=//p' <<<"$selection")

if [ "$rust" != "true" ]; then
  echo "pre-push rust: no Rust change"
  exit 0
fi

scripts/check_test_alloc.sh
cargo clippy --workspace --all-targets --exclude abseil --locked -- -D warnings

if [ "$crates" = "[]" ]; then
  echo "pre-push rust: no tested crate reached"
  exit 0
fi
read -r -a args <<<"$(python3 -c 'import json, sys; print(" ".join("-p " + c for c in json.loads(sys.argv[1])))' "$crates")"
echo "pre-push rust: cargo test ${args[*]}"
cargo test "${args[@]}" --no-fail-fast
