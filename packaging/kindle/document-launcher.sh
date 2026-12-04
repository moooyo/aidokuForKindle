#!/bin/sh
# Name: Aidoku
# DontUseFBInk
# Author: Aidoku
# Icon: /mnt/us/aidoku/assets/aidoku-cover-v2.png
# AidokuCatalogAccess: deferred-v1
set -eu
umask 077
LOG_DIR=/mnt/us/aidoku/data/logs
[ -d "$LOG_DIR" ] || mkdir -p "$LOG_DIR"
exec </dev/null >>"$LOG_DIR/document-entry.log" 2>&1
if [ "${AIDOKU_LAUNCHER_MODE:-native}" != shell ]; then
    if [ "${AIDOKU_VAR_LOCAL_CACHE:-1}" != 0 ] &&
        [ -x /var/local/aidoku-app-cache/app/aidoku-launcher ] && [ ! -L /var/local/aidoku-app-cache/app/aidoku-launcher ]; then
        exec /var/local/aidoku-app-cache/app/aidoku-launcher --library
    elif [ -x /mnt/us/aidoku/app/aidoku-launcher ] && [ ! -L /mnt/us/aidoku/app/aidoku-launcher ]; then
        exec /mnt/us/aidoku/app/aidoku-launcher --library
    fi
fi
exec sh /mnt/us/aidoku/launch.sh --library
