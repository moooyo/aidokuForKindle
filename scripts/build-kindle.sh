#!/bin/sh
# Execute on the designated remote Linux build worker, never on the operator PC.
set -eu

SCRIPT_DIR=$(CDPATH= cd "$(dirname "$0")" && pwd)
REPO_ROOT=$(CDPATH= cd "$SCRIPT_DIR/.." && pwd)
# shellcheck source=third_party/kindle-dev-kit/sh/kindle-cross-build-lib.sh
. "$REPO_ROOT/third_party/kindle-dev-kit/sh/kindle-cross-build-lib.sh"

TARGET=$KINDLE_RUST_TARGET
CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$REPO_ROOT/target}
CARGO_BUILD_JOBS=$(kindle_cargo_build_jobs)
CARGO_PROFILE=${KINDLE_CARGO_PROFILE:-release}
STAGING_ROOT=$REPO_ROOT/dist/kindle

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
case "$CARGO_PROFILE" in
    release)
        STAGING_ROOT=$REPO_ROOT/dist/kindle
        ;;
    release-fast)
        ulimit -n 65536 2>/dev/null || true
        STAGING_ROOT=$REPO_ROOT/dist/kindle-fast
        printf 'note: building with Cargo profile %s (fast ThinLTO iteration; staging under %s without official ZIP packaging)\n' "$CARGO_PROFILE" "$STAGING_ROOT" >&2
        ;;
esac
PROFILE_DIR=$CARGO_TARGET_DIR/$TARGET/$CARGO_PROFILE

if [ -n "${ZIG_BIN_DIR:-}" ]; then
    [ -x "$ZIG_BIN_DIR/zig" ] || { printf '%s\n' 'ZIG_BIN_DIR must contain an executable zig.' >&2; exit 1; }
    PATH=$ZIG_BIN_DIR:$PATH
    export PATH
fi
kindle_require_cmd cargo 'Rust Cargo is required'
kindle_require_cmd python3 'Python 3 is required'
ZIG_BIN=$(kindle_find_zig)
export CARGO_TARGET_DIR CARGO_BUILD_JOBS
cd "$REPO_ROOT"
RODATA_BUCKETS_LD=$REPO_ROOT/third_party/kindle-dev-kit/linker/kindle-rodata-buckets.ld
if [ "${AIDOKU_EINK_NATIVE:-0}" = "1" ]; then
    EINK_STAGING_ROOT=${AIDOKU_EINK_STAGING_ROOT:-$REPO_ROOT/dist/kindle-eink}
    PATH="$(dirname "$ZIG_BIN"):$PATH" \
    KINDLE_WORK_DIR="$REPO_ROOT" \
    KINDLE_TARGET="$TARGET" \
    KINDLE_APP_FEATURES="eink-native" \
    KINDLE_CARGO_EXTRA_ARGS="--bin aidoku-eink" \
    KINDLE_CARGO_PROFILE="$CARGO_PROFILE" \
    CARGO_TARGET_DIR="$CARGO_TARGET_DIR" \
    KINDLE_CARGO_OFFLINE="${KINDLE_CARGO_OFFLINE:-1}" \
    KINDLE_SYMBOL_ORDERING=0 \
    KINDLE_RODATA_SCRIPT="$RODATA_BUCKETS_LD" \
        sh "$REPO_ROOT/third_party/kindle-dev-kit/linker/build-ordered.sh" "$REPO_ROOT"
    NATIVE_LAUNCHER_HELPER=$CARGO_TARGET_DIR/native-launcher/aidoku-launcher
    sh "$SCRIPT_DIR/build-native-launcher.sh" "$NATIVE_LAUNCHER_HELPER"

    kindle_prepare_stage_dir "$EINK_STAGING_ROOT" "$CARGO_PROFILE"
    mkdir -p "$EINK_STAGING_ROOT/aidoku/app" "$EINK_STAGING_ROOT/aidoku/licenses/kindle-dev-kit"
    kindle_stage_binary "$PROFILE_DIR/aidoku-eink" "$EINK_STAGING_ROOT/aidoku/app/aidoku-eink"
    kindle_stage_binary "$NATIVE_LAUNCHER_HELPER" "$EINK_STAGING_ROOT/aidoku/app/aidoku-launcher"
    install -m 644 LICENSE "$EINK_STAGING_ROOT/aidoku/LICENSE"
    install -m 644 THIRD_PARTY_NOTICES.md "$EINK_STAGING_ROOT/aidoku/THIRD_PARTY_NOTICES.md"
    kindle_stage_notices third_party/kindle-dev-kit "$EINK_STAGING_ROOT/aidoku/licenses/kindle-dev-kit"
    python3 third_party/kindle-dev-kit/tools/arm_elf_check.py \
        --require-hard-float --require-static \
        "$EINK_STAGING_ROOT/aidoku/app/aidoku-eink"
    python3 third_party/kindle-dev-kit/tools/arm_elf_check.py \
        --require-hard-float --require-static \
        "$EINK_STAGING_ROOT/aidoku/app/aidoku-launcher"
    printf '%s\n' "Staged zero-Slint ARMv7 native frontend: $EINK_STAGING_ROOT"
    exit 0
fi
USE_SYMBOL_ORDERING=0
if [ "$CARGO_PROFILE" = "release" ] && [ "${AIDOKU_SYMBOL_ORDERING:-1}" = "1" ]; then
    USE_SYMBOL_ORDERING=1
fi
PATH="$(dirname "$ZIG_BIN"):$PATH" \
KINDLE_WORK_DIR="$REPO_ROOT" \
KINDLE_TARGET="$TARGET" \
KINDLE_APP_FEATURES="kindle" \
KINDLE_CARGO_PROFILE="$CARGO_PROFILE" \
CARGO_TARGET_DIR="$CARGO_TARGET_DIR" \
KINDLE_CARGO_OFFLINE="${KINDLE_CARGO_OFFLINE:-1}" \
KINDLE_SYMBOL_ORDERING="$USE_SYMBOL_ORDERING" \
KINDLE_TRACE_SYMBOLS="$REPO_ROOT/packaging/kindle/startup-trace-symbols.txt" \
KINDLE_RODATA_SCRIPT="$RODATA_BUCKETS_LD" \
    sh "$REPO_ROOT/third_party/kindle-dev-kit/linker/build-ordered.sh" "$REPO_ROOT"
NATIVE_QUERY_HELPER=$CARGO_TARGET_DIR/native-query/aidoku-native-query
sh "$SCRIPT_DIR/build-native-query.sh" "$NATIVE_QUERY_HELPER"
STARTUP_PORTRAIT_HELPER=$CARGO_TARGET_DIR/native-query/aidoku-startup-portrait
sh "$SCRIPT_DIR/build-startup-portrait.sh" "$STARTUP_PORTRAIT_HELPER"
NATIVE_LAUNCHER_HELPER=$CARGO_TARGET_DIR/native-launcher/aidoku-launcher
sh "$SCRIPT_DIR/build-native-launcher.sh" "$NATIVE_LAUNCHER_HELPER"
NATIVE_CATALOG_DIR=$CARGO_TARGET_DIR/native-catalog
sh "$SCRIPT_DIR/build-native-catalog-entry.sh" "$NATIVE_CATALOG_DIR"

kindle_prepare_stage_dir "$STAGING_ROOT" "$CARGO_PROFILE"
mkdir -p "$STAGING_ROOT/aidoku/app" "$STAGING_ROOT/aidoku/assets" \
    "$STAGING_ROOT/aidoku/licenses/launcher" "$STAGING_ROOT/aidoku/licenses/backend" \
    "$STAGING_ROOT/aidoku/licenses/kindle-dev-kit" \
    "$STAGING_ROOT/aidoku/licenses/image-triangle" \
    "$STAGING_ROOT/aidoku/licenses/libjpeg-turbo" \
    "$STAGING_ROOT/aidoku/licenses/pinyin" "$STAGING_ROOT/aidoku/licenses/sources" \
    "$STAGING_ROOT/aidoku/licenses/icons" "$STAGING_ROOT/aidoku/licenses/demo" \
    "$STAGING_ROOT/extensions/aidoku" "$STAGING_ROOT/documents" "$STAGING_ROOT/aidoku/native-catalog"
kindle_stage_binary "$PROFILE_DIR/aidoku" "$STAGING_ROOT/aidoku/app/aidoku"
kindle_stage_binary "$NATIVE_QUERY_HELPER" "$STAGING_ROOT/aidoku/app/aidoku-native-query"
kindle_stage_binary "$STARTUP_PORTRAIT_HELPER" "$STAGING_ROOT/aidoku/app/aidoku-startup-portrait"
kindle_stage_binary "$NATIVE_LAUNCHER_HELPER" "$STAGING_ROOT/aidoku/app/aidoku-launcher"
install -m 755 packaging/kindle/launch.sh "$STAGING_ROOT/aidoku/launch.sh"
install -m 755 packaging/kindle/install-catalog-entry.sh "$STAGING_ROOT/aidoku/install-catalog-entry.sh"
kindle_stage_binary "$NATIVE_CATALOG_DIR/aidoku-library-dispatch" "$STAGING_ROOT/aidoku/native-catalog/aidoku-library-dispatch"
kindle_stage_binary "$NATIVE_CATALOG_DIR/aidoku-catalog-client" "$STAGING_ROOT/aidoku/native-catalog/aidoku-catalog-client"
install -m 644 "$NATIVE_CATALOG_DIR/aidoku-entry-hooks.so" "$NATIVE_CATALOG_DIR/SHA256SUMS" "$STAGING_ROOT/aidoku/native-catalog/"
install -m 644 assets/launcher/aidoku-cover.png "$STAGING_ROOT/aidoku/assets/aidoku-cover.png"
install -m 644 assets/launcher/aidoku-cover-v2.png "$STAGING_ROOT/aidoku/assets/aidoku-cover-v2.png"
install -m 644 assets/launcher/README.md "$STAGING_ROOT/aidoku/licenses/launcher/README.md"
install -m 644 assets/launcher/AIDOKU-LOGO-LICENSE.txt assets/launcher/official-logo-provenance.json "$STAGING_ROOT/aidoku/licenses/launcher/"
install -m 755 packaging/kindle/document-launcher.sh "$STAGING_ROOT/documents/Aidoku.sh"
install -m 644 packaging/kindle/README.md "$STAGING_ROOT/aidoku/README.md"
install -m 644 LICENSE "$STAGING_ROOT/aidoku/LICENSE"
install -m 644 THIRD_PARTY_NOTICES.md "$STAGING_ROOT/aidoku/THIRD_PARTY_NOTICES.md"
install -m 644 packaging/kual/menu.json packaging/kual/config.xml "$STAGING_ROOT/extensions/aidoku/"
install -m 755 packaging/kual/set-profile.sh "$STAGING_ROOT/extensions/aidoku/"
for notice in LICENSE-MIT LICENSE-APACHE UPSTREAM_REVISION PATCHES.md; do
    install -m 644 "third_party/kindle-dev-kit/crates/slint-backend-kindle/$notice" "$STAGING_ROOT/aidoku/licenses/backend/$notice"
done
kindle_stage_notices third_party/kindle-dev-kit "$STAGING_ROOT/aidoku/licenses/kindle-dev-kit"
for notice in README.md LICENSE-MIT LICENSE-APACHE; do
    install -m 644 "third_party/kindle-dev-kit/vendor/image-triangle-reference-0.25.10/$notice" "$STAGING_ROOT/aidoku/licenses/image-triangle/$notice"
done
for notice in LICENSE.md README.ijg; do
    install -m 644 "third_party/kindle-dev-kit/vendor/libjpeg-turbo-3.1.0/$notice" "$STAGING_ROOT/aidoku/licenses/libjpeg-turbo/$notice"
done
# Fonts, dictionary data, and icons are embedded in the ELF. Retain their full
# license/provenance records without staging another copy of those payloads.
install -m 644 third_party/kindle-dev-kit/assets/pinyin/LICENSE-AOSP.txt assets/pinyin/README.md "$STAGING_ROOT/aidoku/licenses/pinyin/"
install -m 644 src/sources/aidoku-rs.LICENSE src/sources/README.md "$STAGING_ROOT/aidoku/licenses/sources/"
install -m 644 assets/icons/README.md "$STAGING_ROOT/aidoku/licenses/icons/README.md"
install -m 644 assets/demo/README.md assets/demo/manifest.json "$STAGING_ROOT/aidoku/licenses/demo/"
if [ -d assets/fonts ]; then
    mkdir -p "$STAGING_ROOT/aidoku/licenses/fonts"
    for notice in assets/fonts/*.txt assets/fonts/*.json assets/fonts/*.md; do
        [ -f "$notice" ] || continue
        install -m 644 "$notice" "$STAGING_ROOT/aidoku/licenses/fonts/$(basename "$notice")"
    done
    for notice in NotoSansCJK-LICENSE.txt NotoSerifCJK-LICENSE.txt; do
        install -m 644 "third_party/kindle-dev-kit/assets/fonts/$notice" "$STAGING_ROOT/aidoku/licenses/fonts/$notice"
    done
fi
if [ "$CARGO_PROFILE" = "release" ]; then
    rm -f -- "$STAGING_ROOT/.kindle-build-profile"
    python3 third_party/kindle-dev-kit/tools/package_dev_bundle.py --check-staging \
        --staging "$STAGING_ROOT" \
        --require-notices-dir aidoku/licenses/kindle-dev-kit \
        --static-arm aidoku/app/aidoku \
        --static-arm aidoku/app/aidoku-native-query \
        --static-arm aidoku/app/aidoku-startup-portrait \
        --static-arm aidoku/app/aidoku-launcher \
        --dynamic-arm aidoku/native-catalog/aidoku-library-dispatch \
        --dynamic-arm aidoku/native-catalog/aidoku-catalog-client
    python3 scripts/package-kindle.py --staging "$STAGING_ROOT" --output dist/aidoku-kindle-development.zip --byte-verified
    printf '%s\n' "Staged ARM development bundle: $STAGING_ROOT"
else
    kindle_write_build_profile_marker "$STAGING_ROOT" "$CARGO_PROFILE"
    printf '%s\n' "Staged ARM fast-iteration tree (non-release, not packaged): $STAGING_ROOT"
fi
