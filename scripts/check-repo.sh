#!/bin/sh
# Canonical Linux verification entrypoint for Aidoku on test-env.
# Runs formatting, Rust unit/contract tests, launcher tests, shell syntax checks,
# and repository invariant tests.
set -eu

SCRIPT_DIR=$(CDPATH= cd "$(dirname "$0")" && pwd)
REPO_ROOT=$(CDPATH= cd "$SCRIPT_DIR/.." && pwd)

if [ -f /opt/kindle-toolchain/env.sh ]; then
    # shellcheck disable=SC1091
    . /opt/kindle-toolchain/env.sh
fi

export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-10}"
cd "$REPO_ROOT"

FULL=0
for arg in "$@"; do
    case "$arg" in
        --full) FULL=1 ;;
        *) printf 'Usage: %s [--full]\n' "$0" >&2; exit 64 ;;
    esac
done

if cargo fmt --version >/dev/null 2>&1; then
    cargo fmt --all -- --check
fi
cargo test --locked --lib
cargo test --locked --test architecture_contracts
cargo test --locked --lib --features kindle eink_ui::
python3 third_party/kindle-dev-kit/tools/repo_lint.py --check-app .
python3 -m unittest discover -s scripts/tests -v
sh -n packaging/kindle/launch.sh
sh -n packaging/kual/set-profile.sh
sh -n packaging/tests/emulator-wrapper.sh
if [ "$FULL" = "1" ]; then
    python3 packaging/tests/launcher_test.py
fi
