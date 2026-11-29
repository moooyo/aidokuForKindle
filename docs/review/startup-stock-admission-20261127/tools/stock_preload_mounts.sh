# Two fixed file binds within the single owned stock visit. No other mount may
# be present in the protected paths. This fragment adds no operator action.
preload_leaf() {
    case "$1" in
        app) mount_target=$app; mount_source=$stage/trace-program.elf;;
        launcher) mount_target=$home/launch.sh; mount_source=$stage/trace-launch.sh;;
        *) return 1;;
    esac
    mount_key=$state/preload-$1
}

preload_mount_id() (
    preload_leaf "$1" || exit 1
    awk -v target="$mount_target" -v src="$mount_source" '
        $5==target {count++; id=$1; parent=$2; dev=$3; root=$4; next}
        $5==src {source_mount=1; next}
        $5=="/" || index(target,$5 "/")==1 {
            n=length($5); if(n>tl){ti=$1;tl=n;tc=1}else if(n==tl)tc++
        }
        $5=="/" || index(src,$5 "/")==1 {
            n=length($5); if(n>sl){sr=$4;sm=$5;sd=$3;sl=n;sc=1}else if(n==sl)sc++
        }
        END {
            if(!tl || !sl || tc!=1 || sc!=1 || source_mount || count>1) exit 1
            if(!count){print "none";exit 0}
            suffix=(sm=="/" ? src : substr(src,length(sm)+1))
            if(sr=="/")sr=""
            if(id!~/^[1-9][0-9]*$/ || parent!=ti || dev!=sd || root!=sr suffix) exit 1
            print id
        }' "$2"
)

preload_leaf_state() (
    preload_leaf "$1" || exit 1
    regular "$mount_source" && stamp=$(identity "$mount_source") && line "$mount_key-source" "$stamp" || exit 1
    observed=$(preload_mount_id "$1" "$2") && regular "$mount_target" && stamp=$(identity "$mount_target") || exit 1
    if [ "$observed" = none ]; then
        line "$mount_key-original" "$stamp" || exit 1
    else
        line "$mount_key-source" "$stamp" || exit 1
        # Only the just-completed mount syscall may discover an unpublished
        # ID. Recovery must not adopt a same-source bind made by another job.
        if [ "$1" = "${3:-}" ]; then
            absent "$mount_key-id" || exit 1
        else
            line "$mount_key-id" "$observed" || exit 1
        fi
    fi
    printf '%s\n' "$observed"
)

preload_mount_pair() (
    state_owned && stage_owned && same_boot && line "$state/preload-bind-intent" "$label" || exit 1
    table=${1:-/proc/self/mountinfo}; pending=${2:-}
    case "$pending" in ''|app|launcher) ;; *) exit 1;; esac
    app_id=$(preload_leaf_state app "$table" "$pending") &&
        launch_id=$(preload_leaf_state launcher "$table" "$pending") || exit 1
    awk -v label=".aidoku-native-$label" -v app="$app" -v launch="$home/launch.sh" -v a="$app_id" -v b="$launch_id" '
        a!="none" && $1==a && $5==app {seen_a++;next}
        b!="none" && $1==b && $5==launch {seen_b++;next}
        index($4,label) || index($5,label) || $5 ~ /^\/mnt\/us\/(aidoku|kmc\/kpm\/packages\/aidoku|documents\/Aidoku\.sh)(\/|$)/ {bad=1}
        END {exit bad || seen_a!=(a!="none") || seen_b!=(b!="none")}
    ' "$table" || exit 1
    printf '%s %s\n' "$app_id" "$launch_id"
)

require_traced_launcher() (
    pair=$(preload_mount_pair "$1") || exit 1
    set -- $pair
    [ "$#" = 2 ] && number "$1" && number "$2" && [ "$1" != "$2" ] &&
        line "$state/preload-app-id" "$1" && line "$state/preload-launcher-id" "$2"
)

bind_preload() (
    close_scope && line "$state/armed" "$label" && stage_owned && stock_original && unissued_owned_tap &&
        no_overlay && absent "$state/preload-bind-intent" &&
        cmp -s "$home/launch.sh" "$stage/reference/aidoku/launch.sh" || exit 1
    for leaf in app launcher; do
        preload_leaf "$leaf" && regular "$mount_source" && regular "$mount_target" &&
            [ -x "$mount_source" ] && [ -x "$mount_target" ] &&
            [ "$(stat -c '%u:%g:%a' "$mount_source")" = "$(stat -c '%u:%g:%a' "$mount_target")" ] &&
            source_stamp=$(identity "$mount_source") && old_stamp=$(identity "$mount_target") &&
            [ "$source_stamp" != "$old_stamp" ] &&
            put "$mount_key-original" "$old_stamp" && put "$mount_key-source" "$source_stamp" || exit 1
    done
    # Publish intent before the first syscall, not in between the two binds.
    put "$state/preload-bind-intent" "$label" || exit 1
    expected='none none'
    for leaf in app launcher; do
        preload_leaf "$leaf" && close_scope && stock_original && unissued_owned_tap &&
            [ "$(preload_mount_pair)" = "$expected" ] && mount -o bind "$mount_source" "$mount_target" || exit 1
        pair=$(preload_mount_pair /proc/self/mountinfo "$leaf") || exit 1
        set -- $pair
        case "$leaf" in
            app) [ "$2" = none ] && number "$1" && put "$mount_key-id" "$1" || exit 1;;
            launcher) line "$state/preload-app-id" "$1" && number "$2" && put "$mount_key-id" "$2" || exit 1;;
        esac
        expected=$pair
        [ "$(preload_mount_pair)" = "$expected" ] || exit 1
    done
    require_traced_launcher /proc/self/mountinfo
)

restore_launcher() (
    if absent "$state/preload-bind-intent"; then no_overlay; exit $?; fi
    close_scope && stock_original && inspect_owned_tap || exit 1
    for leaf in launcher app; do
        pair=$(preload_mount_pair) || exit 1
        set -- $pair
        case "$leaf" in launcher) observed=$2;; app) observed=$1;; esac
        if [ "$observed" != none ]; then
            preload_leaf "$leaf" && close_scope && stock_original && inspect_owned_tap &&
                [ "$(preload_mount_pair)" = "$pair" ] && umount "$mount_target" || exit 1
        fi
    done
    [ "$(preload_mount_pair)" = 'none none' ] && no_overlay &&
        cmp -s "$home/launch.sh" "$stage/reference/aidoku/launch.sh" && installed_program_matches
)
