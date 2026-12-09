#!/bin/sh
# Build the native Kindle launcher executable from kindle-dev-kit's shared
# `kindle_generic_launcher.c` on the designated Linux worker.
set -eu
dir=$(CDPATH= cd "$(dirname "$0")" && pwd)
out=${1:?Pass the output path for aidoku-launcher}
kdk="$dir/../third_party/kindle-dev-kit"
mkdir -p "$(dirname "$out")"
"${ZIG_BIN_DIR:+$ZIG_BIN_DIR/}zig" cc -target arm-linux-musleabihf \
    -mcpu=cortex_a8 -mfpu=vfpv3-d16 -mfloat-abi=hard \
    -std=c11 -O2 -Wall -Wextra -Werror -fstack-protector-strong -static -s \
    -ffunction-sections -fdata-sections -Wl,--gc-sections \
    -DAPP_ID='"aidoku"' \
    -DAPP_BIN_LEAF='"aidoku"' \
    -DAPP_LAUNCHER_LEAF='"aidoku-launcher"' \
    -DAPP_DEFAULT_PROFILE='"pw5"' \
    -DAPP_HOME_ENV_VAR='"AIDOKU_HOME"' \
    -DAPP_LOCK_ENV_VAR='"AIDOKU_LOCK_DIR"' \
    -DAPP_CATALOG_ENV_VAR='"AIDOKU_CATALOG_NOTIFY_HELPER"' \
    -DAPP_MIN_FREE_BYTES=209715200ULL \
    -DAPP_SQLITE_PREFETCH_1='"aidoku.sqlite"' \
    -I"$kdk/c/hot_pages" \
    -I"$kdk/c/dbus_lipc" \
    -I"$kdk/c/native_query" \
    -I"$kdk/c/launcher" \
    -I"$kdk/c/kindled" \
    "$kdk/c/dbus_lipc/kindle_dbus.c" \
    "$kdk/c/dbus_lipc/kindle_power_observer.c" \
    "$kdk/c/dbus_lipc/kindle_upstart_dbus.c" \
    "$kdk/c/hot_pages/kindle_hot_pages.c" \
    "$kdk/c/native_query/kindle_evdev_probe.c" \
    "$kdk/c/native_query/kindle_native_query.c" \
    "$kdk/c/native_query/kindle_startup_snapshot.c" \
    "$kdk/c/launcher/kindle_launcher.c" \
    "$kdk/c/launcher/kindle_display_ctl.c" \
    "$kdk/c/launcher/kindle_cover_sleep.c" \
    "$kdk/c/launcher/kindle_ipc_sock.c" \
    "$kdk/c/launcher/kindle_supervisor.c" \
    "$kdk/c/launcher/kindle_supervisor_runner.c" \
    "$kdk/c/launcher/kindle_generic_launcher.c" \
    -o "$out"
