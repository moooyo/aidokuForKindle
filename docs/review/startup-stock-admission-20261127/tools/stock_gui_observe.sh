# Read-only observation of one diagnosed, armed but pre-input app bind.
# The immutable device script's functions and parsed arguments precede this.
[ "$action" = readback ] && [ "$kind" = measure ] && [ "$space" = 0 ] || fail observe_arguments
current_boot_is && state_owned || fail observe_scope
exec 9<"$state"
flock -n 9 || fail operation_running
close_scope && stage_owned && line "$state/armed" "$label" && absent "$state/closed" || fail observe_scope
line "$state/current" control-01 && line "$state/active-slot" control-01 &&
    item=$(case_path) && unissued_owned_tap && absent "$state/input-restore-intent" || fail observe_input_boundary
line "$state/program-bind-intent" "$label" && regular "$state/program-mount-id" || fail observe_bind_boundary

mount_state=unknown
if match=$(read_program_mount); then
    if [ "$match" = none ]; then
        if no_overlay; then mount_state=absent; fi
    elif number "$match" && line "$state/program-mount-id" "$match"; then
        mount_state=owned
    fi
fi
native_state=unreadable
nav_state=unchecked
lights_state=unchecked
catalog_state=unchecked
original=unchecked
if now=$(native 2>/dev/null); then
    native_state=changed
    if line "$state/native" "$now"; then
        native_state=exact
        nav_state=unreadable
        if here=$(stock_navigation_view) && saved=$(stock_saved_navigation); then
            if [ "$here" = "$saved" ]; then nav_state=exact; else nav_state=changed; fi
        fi
        if lights compare; then lights_state=exact; else lights_state=unverified; fi
        if entry_preserved; then catalog_state=exact; else catalog_state=unverified; fi
    fi
fi
if [ "$mount_state" = absent ]; then
    original=unverified
    if reference && stamp=$(original_stamp) && line "$state/original" "$stamp" &&
        stamp=$(identity "$app") && line "$state/program-original" "$stamp" &&
        installed_program_matches; then original=exact; fi
fi
target=unverified
if absent "$item/unique-tile"; then target=unrecorded
elif line "$item/unique-tile" control-01; then target=recorded
fi
close_scope && stage_owned && unissued_owned_tap && absent "$state/input-restore-intent" || fail observe_scope_changed
printf 'GUI_READBACK_OBS v1 %s %s %s %s %s %s %s\n' \
    "$mount_state" "$native_state" "$nav_state" "$lights_state" "$catalog_state" "$original" "$target"
