#!/bin/sh
# Build the native Kindle launcher executable on the designated Linux worker.
set -eu
dir=$(CDPATH= cd "$(dirname "$0")" && pwd)
out=${1:?Pass the output path for aidoku-launcher}
mkdir -p "$(dirname "$out")"
"${ZIG_BIN_DIR:+$ZIG_BIN_DIR/}zig" cc -target arm-linux-musleabihf \
    -mcpu=cortex_a8 -mfpu=vfpv3-d16 -mfloat-abi=hard \
    -std=c11 -O2 -Wall -Wextra -Werror -fstack-protector-strong -static -s \
    "$dir/../src/native_launcher/launcher.c" \
    "$dir/../third_party/kindle-dev-kit/c/dbus_lipc/kindle_dbus.c" \
    "$dir/../third_party/kindle-dev-kit/c/dbus_lipc/kindle_power_observer.c" \
    "$dir/../third_party/kindle-dev-kit/c/dbus_lipc/kindle_upstart_dbus.c" \
    "$dir/../third_party/kindle-dev-kit/c/hot_pages/kindle_hot_pages.c" \
    "$dir/../third_party/kindle-dev-kit/c/native_query/kindle_evdev_probe.c" \
    "$dir/../third_party/kindle-dev-kit/c/native_query/kindle_native_query.c" \
    "$dir/../third_party/kindle-dev-kit/c/native_query/kindle_startup_snapshot.c" \
    "$dir/../third_party/kindle-dev-kit/c/launcher/kindle_launcher.c" \
    "$dir/../third_party/kindle-dev-kit/c/launcher/kindle_display_ctl.c" \
    "$dir/../third_party/kindle-dev-kit/c/launcher/kindle_cover_sleep.c" \
    "$dir/../third_party/kindle-dev-kit/c/launcher/kindle_ipc_sock.c" \
    "$dir/../third_party/kindle-dev-kit/c/launcher/kindle_supervisor.c" \
    "$dir/../third_party/kindle-dev-kit/c/launcher/kindle_supervisor_runner.c" \
    -o "$out"
