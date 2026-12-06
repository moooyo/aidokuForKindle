#!/bin/sh
# Build static ARMv7 musl native query helper over D-Bus on the Linux worker.
set -eu
NATIVE_QUERY_SCRIPT_DIR=$(CDPATH= cd "$(dirname "$0")" && pwd)
NATIVE_QUERY_REPO=$(CDPATH= cd "$NATIVE_QUERY_SCRIPT_DIR/.." && pwd)
NATIVE_QUERY_OUTPUT=${1:?Pass the helper output path}
if [ -n "${ZIG_BIN_DIR:-}" ]; then
    NATIVE_QUERY_ZIG=$ZIG_BIN_DIR/zig
else
    NATIVE_QUERY_ZIG=zig
fi
mkdir -p "$(dirname "$NATIVE_QUERY_OUTPUT")"
"$NATIVE_QUERY_ZIG" cc -target arm-linux-musleabihf \
    -mcpu=cortex_a8 -mfpu=vfpv3-d16 -mfloat-abi=hard \
    -std=c11 -O2 -Wall -Wextra -Werror -fstack-protector-strong -static -s \
    "$NATIVE_QUERY_REPO/src/native_query/worker.c" \
    "$NATIVE_QUERY_REPO/third_party/kindle-dev-kit/c/dbus_lipc/kindle_dbus.c" \
    -o "$NATIVE_QUERY_OUTPUT"
