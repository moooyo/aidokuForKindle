#!/bin/sh
# Name: Aidoku for Kindle
# DontUseFBInk
# Thin POSIX sh entrypoint delegating supervision to `aidoku-launcher`
# (`kindle_supervisor_run`) and shared helpers in `kindle-launcher-lib.sh`.
set -eu
umask 077

AIDOKU_HOME=${AIDOKU_HOME:-/mnt/us/aidoku}
APP_DIR=$AIDOKU_HOME/app
DATA_DIR=$AIDOKU_HOME/data
LOCK_DIR=${AIDOKU_LOCK_DIR:-/tmp/aidoku-launcher.lock}
FRAMEBUFFER=${AIDOKU_FRAMEBUFFER:-/dev/fb0}

LAUNCHER_LIB=''
for _cand in \
    "$APP_DIR/kindle-launcher-lib.sh" \
    "$(CDPATH= cd "$(dirname "$0")" && pwd)/../../third_party/kindle-dev-kit/sh/kindle-launcher-lib.sh"
do
    if [ -r "$_cand" ]; then
        LAUNCHER_LIB=$_cand
        break
    fi
done
[ -n "$LAUNCHER_LIB" ] || { printf '%s\n' 'aidoku: kindle-launcher-lib.sh missing.' >&2; exit 1; }
# shellcheck source=third_party/kindle-dev-kit/sh/kindle-launcher-lib.sh
. "$LAUNCHER_LIB"

# Prefer the native C11 supervisor (`aidoku-launcher`, using `kindle_supervisor_run`).
_use_cache=0
if [ "$APP_DIR" = /mnt/us/aidoku/app ] && [ "${AIDOKU_VAR_LOCAL_CACHE:-1}" != 0 ]; then
    _use_cache=1
fi
kindle_maybe_exec_native \
    "${AIDOKU_LAUNCHER_MODE:-native}" \
    "$_use_cache" \
    /var/local/aidoku-app-cache/app/aidoku-launcher \
    "$APP_DIR/aidoku-launcher" \
    "$@"

# Minimal shell fallback when AIDOKU_LAUNCHER_MODE=shell or native binary is absent.
[ -x "$APP_DIR/aidoku" ] && [ ! -L "$APP_DIR/aidoku" ] || {
    printf '%s\n' 'aidoku: ARM application executable is missing.' >&2
    exit 1
}
[ -c "$FRAMEBUFFER" ] || {
    printf '%s\n' 'aidoku: native Kindle framebuffer is required.' >&2
    exit 1
}

PROFILE='pw5'
if kindle_read_bounded_line "$DATA_DIR/device-profile" 32 && [ -n "$KINDLE_LINE" ]; then
    case "$KINDLE_LINE" in
        pw5|pw6|scribe|scribe2|scribe3|scribe3-nofrontlight) PROFILE=$KINDLE_LINE ;;
    esac
fi

OWNER="$$"
if ! kindle_acquire_lock_dir "$LOCK_DIR" "$OWNER"; then
    printf '%s\n' 'aidoku: another launcher instance is active.' >&2
    exit 0
fi

KINDLE_STATUSBAR_OWNED=0
cleanup() {
    _rc=$?
    trap - 0 HUP INT TERM
    kindle_statusbar_restore_owned "$KINDLE_STATUSBAR_OWNED" || true
    kindle_release_lock_dir "$LOCK_DIR" "$OWNER" || true
    if [ -n "${AIDOKU_CATALOG_NOTIFY_HELPER:-}" ] && [ -x "$AIDOKU_CATALOG_NOTIFY_HELPER" ] && [ ! -L "$AIDOKU_CATALOG_NOTIFY_HELPER" ]; then
        kindle_run_bounded 2 "$AIDOKU_CATALOG_NOTIFY_HELPER" --notify-protocol >/dev/null 2>&1 || true
    fi
    exit "$_rc"
}
trap cleanup 0 HUP INT TERM

mkdir -p "$DATA_DIR" "$DATA_DIR/logs" 2>/dev/null || true
kindle_statusbar_stop_owned || true

export AIDOKU_HOME
"$APP_DIR/aidoku" --kindle --device "$PROFILE" --data-dir "$DATA_DIR"
