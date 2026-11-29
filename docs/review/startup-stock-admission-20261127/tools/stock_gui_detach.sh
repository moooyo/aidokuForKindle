# Keep only the exact, pre-input application bind eligible for detachment.
# The read-only observer already holds FD 9 and has performed these checks.
verify_owned_mount_for_detach() (
    number "$1" && [ "$1" -gt 0 ] && line "$state/program-mount-id" "$1" &&
        [ "$(read_program_mount)" = "$1" ]
)
[ "$mount_state:$native_state:$nav_state:$lights_state:$catalog_state:$original:$target" = \
    'owned:exact:exact:exact:exact:unchecked:unrecorded' ] || fail detach_not_exact
close_scope && stage_owned && unissued_owned_tap && absent "$state/input-restore-intent" &&
    absent "$state/closed" && absent "$item/unique-tile" && verify_owned_mount_for_detach "$match" &&
    stock_original && stock_navigation_exact && lights compare && entry_preserved || fail detach_scope_changed
# A second invocation cannot repeat the operation, even if its first reply is lost.
put "$state/preinput-program-detach-intent" "$label" && line "$state/preinput-program-detach-intent" "$label" &&
    verify_owned_mount_for_detach "$match" || fail detach_not_admitted
restore_program || fail detach_original_program_unverified
# Do not create the normal closed record here. The original, frozen recovery
# runner independently confirms these checks and owns finalization and release.
close_scope && unissued_owned_tap && absent "$state/input-restore-intent" &&
    close_original && stock_navigation_exact || fail detach_postcheck
printf 'GUI_PREINPUT_DETACHED v1 %s %s\n' "$label" "$expected_boot"
