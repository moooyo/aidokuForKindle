#!/bin/sh
# Build the optional startup portrait supervisor on the Linux worker.
set -eu
dir=$(CDPATH= cd "$(dirname "$0")" && pwd)
out=${1:?Pass the output path for the startup portrait supervisor}
mkdir -p "$(dirname "$out")"
"${ZIG_BIN_DIR:+$ZIG_BIN_DIR/}zig" cc -target arm-linux-musleabihf \
    -mcpu=cortex_a8 -mfpu=vfpv3-d16 -mfloat-abi=hard \
    -std=c11 -O2 -Wall -Wextra -Werror -fstack-protector-strong \
    -static -s \
    "$dir/../src/native_query/startup_portrait.c" \
    "$dir/../third_party/kindle-dev-kit/c/dbus_lipc/kindle_dbus.c" \
    "$dir/../third_party/kindle-dev-kit/c/native_query/kindle_evdev_probe.c" \
    "$dir/../third_party/kindle-dev-kit/c/native_query/kindle_native_query.c" \
    "$dir/../third_party/kindle-dev-kit/c/native_query/kindle_startup_snapshot.c" \
    -o "$out"
