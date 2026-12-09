#!/bin/sh
# Execute on the designated remote Linux build worker, never on the operator PC.
# Delegates declarative cross-build, launcher & native-catalog compilation,
# staging, ELF checks, and byte-verified packaging to `build_app.py`.
set -eu

SCRIPT_DIR=$(CDPATH= cd "$(dirname "$0")" && pwd)
REPO_ROOT=$(CDPATH= cd "$SCRIPT_DIR/.." && pwd)
# shellcheck source=third_party/kindle-dev-kit/sh/kindle-cross-build-lib.sh
. "$REPO_ROOT/third_party/kindle-dev-kit/sh/kindle-cross-build-lib.sh"

CARGO_PROFILE=${KINDLE_CARGO_PROFILE:-release}
while [ $# -gt 0 ]; do
    case "$1" in
        --release-fast)
            CARGO_PROFILE=release-fast
            shift
            ;;
        --profile)
            [ $# -ge 2 ] || { printf 'Usage: %s [--release-fast | --profile release|release-fast]\n' "$0" >&2; exit 64; }
            CARGO_PROFILE=$2
            shift 2
            ;;
        *)
            printf 'Usage: %s [--release-fast | --profile release|release-fast]\n' "$0" >&2
            exit 64
            ;;
    esac
done
CARGO_PROFILE=$(kindle_cargo_profile "$CARGO_PROFILE") || exit 64
kindle_guard_official_bundle "$CARGO_PROFILE"
if [ "$CARGO_PROFILE" = "release-fast" ]; then
    ulimit -n 65536 2>/dev/null || true
fi
CARGO_BUILD_JOBS=$(kindle_cargo_build_jobs)
export CARGO_BUILD_JOBS

exec python3 "$REPO_ROOT/third_party/kindle-dev-kit/tools/build_app.py" \
    --app-root "$REPO_ROOT" \
    --kdk-root "$REPO_ROOT/third_party/kindle-dev-kit" \
    --profile "$CARGO_PROFILE"
