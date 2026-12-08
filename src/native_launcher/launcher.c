/* Native Kindle launcher delegating supervision to kindle_supervisor_run(). */
#define _POSIX_C_SOURCE 200809L

#include "../../third_party/kindle-dev-kit/c/launcher/kindle_supervisor_runner.h"

#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <signal.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

#define VAR_LOCAL_MIN_FREE_BYTES (200ULL * 1024ULL * 1024ULL)

static volatile sig_atomic_t g_library_signal = 0;

static void library_sig_handler(int signo) {
    g_library_signal = signo;
}

struct catalog_hook_state {
    char helper_path[PATH_MAX];
    bool pending;
};

static bool known_profile(const char *p) {
    static const char *const profiles[] = {
        "pw5", "pw6", "scribe", "scribe2", "scribe3", "scribe3-nofrontlight"
    };
    for (size_t i = 0; i < sizeof(profiles) / sizeof(*profiles); ++i) {
        if (strcmp(p, profiles[i]) == 0) {
            return true;
        }
    }
    return false;
}

static bool mkdir_p(const char *path, mode_t mode) {
    char tmp[PATH_MAX];
    size_t len = strlen(path);
    if (len == 0 || len >= sizeof(tmp)) {
        return false;
    }
    memcpy(tmp, path, len + 1);
    while (len > 1 && tmp[len - 1] == '/') {
        tmp[--len] = '\0';
    }
    for (char *p = tmp + 1; *p; ++p) {
        if (*p == '/') {
            *p = '\0';
            if (mkdir(tmp, mode) != 0 && errno != EEXIST) {
                return false;
            }
            *p = '/';
        }
    }
    return mkdir(tmp, mode) == 0 || errno == EEXIST;
}

static bool resolve_readonly_us_path(const char *path, char out[PATH_MAX]) {
    if (strncmp(path, "/mnt/us/", 8) == 0) {
        struct stat st;
        if (stat("/mnt/base-us", &st) == 0 && S_ISDIR(st.st_mode)) {
            int n = snprintf(out, PATH_MAX, "/mnt/base-us/%s", path + 8);
            if (n > 0 && (size_t)n < PATH_MAX) {
                return true;
            }
        }
    }
    int n = snprintf(out, PATH_MAX, "%s", path);
    return n > 0 && (size_t)n < PATH_MAX;
}

static bool load_device_profile(const char *data_dir, char profile_out[32]) {
    snprintf(profile_out, 32, "%s", "pw5");
    char raw_path[PATH_MAX];
    char ppath[PATH_MAX];
    if (!kindle_join_path(raw_path, data_dir, "device-profile") ||
        !resolve_readonly_us_path(raw_path, ppath)) {
        return false;
    }
    int fd = open(ppath, O_RDONLY | O_CLOEXEC);
    if (fd < 0 && strcmp(ppath, raw_path) != 0) {
        fd = open(raw_path, O_RDONLY | O_CLOEXEC);
    }
    if (fd < 0) {
        return errno == ENOENT || errno == EACCES;
    }
    struct stat ps;
    if (fstat(fd, &ps) != 0 || !S_ISREG(ps.st_mode)) {
        close(fd);
        return false;
    }
    char buf[128];
    ssize_t n = read(fd, buf, sizeof(buf) - 1);
    close(fd);
    if (n <= 0) {
        return false;
    }
    size_t len = (size_t)n;
    size_t end = 0;
    while (end < len && buf[end] != '\n') {
        end++;
    }
    if (end > 0 && buf[end - 1] == '\r') {
        end--;
    }
    if (end == 0 || end >= 32) {
        return false;
    }
    for (size_t i = 0; i < end; ++i) {
        char c = buf[i];
        if (!((c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '-')) {
            return false;
        }
    }
    memcpy(profile_out, buf, end);
    profile_out[end] = '\0';
    return known_profile(profile_out);
}

static bool is_hex64_lower(const char *s) {
    for (size_t i = 0; i < 64; ++i) {
        char c = s[i];
        if (!((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f'))) {
            return false;
        }
    }
    return true;
}

static bool catalog_helper_is_current(const char *helper_path) {
    const char *catalog_root = "/var/local/kindle-catalog-entry";
    char prefix[PATH_MAX];
    int pn = snprintf(prefix, sizeof(prefix), "%s/v1-", catalog_root);
    if (pn <= 0 || (size_t)pn >= sizeof(prefix)) {
        return false;
    }
    size_t plen = (size_t)pn;
    if (strncmp(helper_path, prefix, plen) != 0) {
        return false;
    }
    const char *ver = helper_path + plen;
    if (strlen(ver) != 64 + 1 + strlen("aidoku-catalog-client")) {
        return false;
    }
    if (!is_hex64_lower(ver) || strcmp(ver + 64, "/aidoku-catalog-client") != 0) {
        return false;
    }
    char dir_path[PATH_MAX];
    if (snprintf(dir_path, sizeof(dir_path), "%s%.64s", prefix, ver) >= (int)sizeof(dir_path)) {
        return false;
    }
    struct stat s1, s2, s3;
    return lstat(catalog_root, &s1) == 0 && !S_ISLNK(s1.st_mode) &&
           lstat(dir_path, &s2) == 0 && !S_ISLNK(s2.st_mode) &&
           lstat(helper_path, &s3) == 0 && !S_ISLNK(s3.st_mode) && S_ISREG(s3.st_mode) &&
           kindle_hp_is_fuse_executable(helper_path);
}

static void finish_catalog_notification(struct catalog_hook_state *cs) {
    if (!cs || !cs->pending) {
        return;
    }
    cs->pending = false;

    if (catalog_helper_is_current(cs->helper_path)) {
        char *args[] = {cs->helper_path, "--notify-protocol", NULL};
        char out[64] = {0};
        int exit_code = -1;
        if (kindle_run_cmd_capture(cs->helper_path, args, out, sizeof(out), 2000U, &exit_code) &&
            exit_code == 0 &&
            (strcmp(out, "NOTIFIED") == 0 || strcmp(out, "NOTIFIED\n") == 0)) {
            fprintf(stderr, "aidoku: Catalog notification completed.\n");
            fflush(stderr);
            return;
        }
    }

    const char *doc_entry = "/mnt/us/documents/Aidoku.sh";
    fprintf(stderr, "aidoku: Catalog notification unavailable; using standard reindex recovery.\n");
    fflush(stderr);
    struct stat ds;
    if (lstat(doc_entry, &ds) == 0 && S_ISREG(ds.st_mode)) {
        (void)utimensat(AT_FDCWD, doc_entry, NULL, AT_SYMLINK_NOFOLLOW);
    }
    char lipc_bin[PATH_MAX];
    if (kindle_find_in_path("lipc-set-prop", lipc_bin)) {
        char *args[] = {lipc_bin, "-i", "com.lab126.scanner", "doFullScan", "1", NULL};
        char out[32] = {0};
        int exit_code = -1;
        (void)kindle_run_cmd_capture(lipc_bin, args, out, sizeof(out), 2000U, &exit_code);
    }
}

static enum kindle_sup_exit_action on_app_exit_hook(struct kindle_supervisor_ctx *ctx,
                                                    int exit_code,
                                                    void *user_data) {
    (void)ctx;
    (void)exit_code;
    finish_catalog_notification((struct catalog_hook_state *)user_data);
    return KINDLE_SUP_EXIT_STOP;
}

static void fail_early(struct catalog_hook_state *cs, const char *msg) {
    fprintf(stderr, "aidoku: %s\n", msg);
    fflush(stderr);
    finish_catalog_notification(cs);
    _exit(1);
}

static bool var_local_cache_enabled(const char *app_dir) {
    const char *toggle = getenv("AIDOKU_VAR_LOCAL_CACHE");
    if (toggle && (strcmp(toggle, "0") == 0 || strcmp(toggle, "off") == 0 ||
                   strcmp(toggle, "false") == 0 || strcmp(toggle, "no") == 0)) {
        return false;
    }
    if (strncmp(app_dir, "/mnt/us/", 8) != 0) {
        return false;
    }
    struct stat st;
    return lstat("/var/local", &st) == 0 && S_ISDIR(st.st_mode) && access("/var/local", W_OK) == 0;
}

static int run_supervisor_worker(const char *home_dir,
                                 const char *app_dir,
                                 const char *data_dir,
                                 const char *lock_dir,
                                 const char *fb_path,
                                 const char *profile,
                                 struct catalog_hook_state *catalog) {
    unsetenv("AIDOKU_CATALOG_NOTIFY_HELPER");
    setenv("AIDOKU_HOME", home_dir, 1);

    char aidoku_bin[PATH_MAX];
    if (!kindle_join_path(aidoku_bin, app_dir, "aidoku")) {
        fail_early(catalog, "The ARM application path is too long.");
    }

    char *app_argv[] = {
        aidoku_bin,
        "--kindle",
        "--device",
        (char *)profile,
        "--data-dir",
        (char *)data_dir,
        NULL,
    };

    struct kindle_supervisor_config cfg;
    kindle_supervisor_config_init(&cfg);
    cfg.app_id = "aidoku";
    cfg.lock_dir = lock_dir;
    cfg.exe_path = aidoku_bin;
    cfg.app_argv = app_argv;
    cfg.data_dir = data_dir;
    cfg.device_profile = profile;
    cfg.fb_path = fb_path;
    cfg.manage_statusbar = true;
    cfg.cover_sleep_enabled = true;
    cfg.park_with_sigstop = true;
    cfg.cold_restart_on_sleep_timeout = true;
    cfg.wait_display_ready = false;
    static const char *const k_extra_cleanup_records[] = {
        "lifecycle-state.json",
        "lifecycle-state.json.pending",
        NULL,
    };
    cfg.extra_cleanup_records = k_extra_cleanup_records;
    cfg.user_data = catalog;
    cfg.on_app_exit = on_app_exit_hook;

    struct kindle_sup_mirror_file mirror_files[1];
    char mirror_src[PATH_MAX];
    char hot_pages_path[PATH_MAX];
    struct kindle_sup_prefetch_plan prefetch_plan;
    memset(&prefetch_plan, 0, sizeof(prefetch_plan));

    const char *prefetch_exe = aidoku_bin;
    if (var_local_cache_enabled(app_dir)) {
        if (!resolve_readonly_us_path(aidoku_bin, mirror_src)) {
            snprintf(mirror_src, sizeof(mirror_src), "%s", aidoku_bin);
        }
        mirror_files[0].src_path = mirror_src;
        mirror_files[0].dst_leaf = "aidoku";
        mirror_files[0].mode = 0755;
        mirror_files[0].required = true;
        cfg.cache_dir = "/var/local/aidoku-app-cache/app";
        cfg.cache_exe_leaf = "aidoku";
        cfg.mirror_files = mirror_files;
        cfg.mirror_file_count = 1;
        cfg.mirror_min_free_bytes = VAR_LOCAL_MIN_FREE_BYTES;
        prefetch_exe = "/var/local/aidoku-app-cache/app/aidoku";
    }

    if (kindle_join_path(hot_pages_path, data_dir, "hot-pages.v1")) {
        prefetch_plan.exe_path = prefetch_exe;
        prefetch_plan.hot_pages_path = hot_pages_path;
        prefetch_plan.fallback_prefix_bytes = 0;
        prefetch_plan.filter_non_resident = true;
        prefetch_plan.ioprio = KINDLE_HP_IOPRIO_RT0;
        cfg.prefetch_plan = &prefetch_plan;

        /* Export AIDOKU_HOT_PAGES_PATH so aidoku records KHOT0001 hot-pages on
         * cold boots when missing, stale, or eligible for flag upgrades, while
         * skipping recording on warm launches with an already-matching profile. */
        unsetenv("AIDOKU_HOT_PAGES_PATH");
        unsetenv("AIDOKU_HOT_PAGES_RECORDED_FLAGS");
        struct kindle_hp_stamp exe_stamp;
        bool stamp_ok = kindle_hp_stat_file(prefetch_exe, &exe_stamp) ||
                        kindle_hp_stat_file(aidoku_bin, &exe_stamp);
        struct kindle_hp_run *probe_runs = NULL;
        struct kindle_hp_header probe_hdr;
        memset(&probe_hdr, 0, sizeof(probe_hdr));
        size_t probe_n = 0;
        bool hp_valid = false;
        if (stamp_ok) {
            probe_runs = (struct kindle_hp_run *)malloc(KINDLE_HP_MAX_RUNS * sizeof(*probe_runs));
            if (probe_runs) {
                hp_valid = kindle_hp_load_file(hot_pages_path, &exe_stamp, true,
                                               &probe_hdr, probe_runs,
                                               KINDLE_HP_MAX_RUNS, &probe_n) &&
                           probe_n > 0;
            }
        }
        uint8_t recorded_flags = probe_hdr.flags;
        if (!hp_valid) {
            setenv("AIDOKU_HOT_PAGES_PATH", hot_pages_path, 1);
        } else if (recorded_flags < 3U && probe_runs) {
            struct kindle_hp_run *cold_runs =
                (struct kindle_hp_run *)malloc(KINDLE_HP_MAX_RUNS * sizeof(*cold_runs));
            if (cold_runs) {
                size_t cold_n = kindle_hp_filter_non_resident(
                    prefetch_exe, probe_runs, probe_n, cold_runs, KINDLE_HP_MAX_RUNS);
                if (cold_n > 0) {
                    char flags_buf[8];
                    snprintf(flags_buf, sizeof(flags_buf), "%u", (unsigned)recorded_flags);
                    setenv("AIDOKU_HOT_PAGES_PATH", hot_pages_path, 1);
                    setenv("AIDOKU_HOT_PAGES_RECORDED_FLAGS", flags_buf, 1);
                }
                free(cold_runs);
            }
        }
        free(probe_runs);
    }

    int rc = kindle_supervisor_run(&cfg);
    finish_catalog_notification(catalog);
    return rc;
}

int main(int argc, char **argv) {
    umask(077);

    const char *arg1 = (argc > 1) ? argv[1] : "";
    bool is_library = (strcmp(arg1, "--library") == 0);
    bool is_foreground = (strcmp(arg1, "--foreground") == 0);

    const char *home = getenv("AIDOKU_HOME");
    if (!home || !*home) {
        home = "/mnt/us/aidoku";
    }
    const char *lock_dir = getenv("AIDOKU_LOCK_DIR");
    if (!lock_dir || !*lock_dir) {
        lock_dir = "/tmp/aidoku-launcher.lock";
    }
    const char *fb_path = getenv("AIDOKU_FRAMEBUFFER");
    if (!fb_path || !*fb_path) {
        fb_path = "/dev/fb0";
    }

    struct catalog_hook_state catalog;
    memset(&catalog, 0, sizeof(catalog));
    if (is_library || is_foreground) {
        const char *ch = getenv("AIDOKU_CATALOG_NOTIFY_HELPER");
        if (ch && *ch) {
            snprintf(catalog.helper_path, sizeof(catalog.helper_path), "%s", ch);
            catalog.pending = true;
        }
    } else {
        unsetenv("AIDOKU_CATALOG_NOTIFY_HELPER");
    }

    if (home[0] != '/' || lock_dir[0] != '/') {
        fail_early(&catalog, "Application and lock directories must be absolute.");
    }

    char app_dir[PATH_MAX];
    char data_dir[PATH_MAX];
    char aidoku_bin[PATH_MAX];
    char logs_dir[PATH_MAX];
    if (!kindle_join_path(app_dir, home, "app") ||
        !kindle_join_path(data_dir, home, "data") ||
        !kindle_join_path(aidoku_bin, app_dir, "aidoku") ||
        !kindle_join_path(logs_dir, data_dir, "logs")) {
        fail_early(&catalog, "Application directory path is too long.");
    }

    if (!kindle_hp_is_fuse_executable(aidoku_bin)) {
        fail_early(&catalog, "The ARM application executable is missing.");
    }

    struct stat fb_st;
    if (stat(fb_path, &fb_st) != 0 || !S_ISCHR(fb_st.st_mode)) {
        fail_early(&catalog, "A native Kindle framebuffer is required.");
    }

    char profile[32];
    if (!load_device_profile(data_dir, profile)) {
        fail_early(&catalog, "Unknown device profile.");
    }

    if (is_foreground) {
        struct stat ds;
        if (stat(logs_dir, &ds) != 0 || !S_ISDIR(ds.st_mode)) {
            if (!mkdir_p(logs_dir, 0700)) {
                fail_early(&catalog, "Unable to create logs directory.");
            }
        }
        return run_supervisor_worker(home, app_dir, data_dir, lock_dir, fb_path, profile, &catalog);
    }

    setenv("AIDOKU_HOME", home, 1);
    if (is_library) {
        setenv("AIDOKU_MANAGED_LIBRARY", "1", 1);
    } else {
        unsetenv("AIDOKU_MANAGED_LIBRARY");
    }

    char log_path[PATH_MAX];
    if (!kindle_join_path(log_path, logs_dir, "launcher.log")) {
        fail_early(&catalog, "Launcher log path is too long.");
    }

    pid_t root_pid = getpid();
    pid_t worker = fork();
    if (worker < 0) {
        fail_early(&catalog, "Unable to start launcher worker.");
    }
    if (worker == 0) {
        (void)setsid();
        int devnull = open("/dev/null", O_RDONLY);
        if (devnull >= 0) {
            dup2(devnull, STDIN_FILENO);
            if (devnull > 2) {
                close(devnull);
            }
        }
        int logfd = open(log_path, O_WRONLY | O_CREAT | O_APPEND, 0600);
        if (logfd < 0 && errno == ENOENT) {
            (void)mkdir_p(logs_dir, 0700);
            logfd = open(log_path, O_WRONLY | O_CREAT | O_APPEND, 0600);
        }
        if (logfd >= 0) {
            dup2(logfd, STDOUT_FILENO);
            dup2(logfd, STDERR_FILENO);
            if (logfd > 2) {
                close(logfd);
            }
        }
        int rc = run_supervisor_worker(home, app_dir, data_dir, lock_dir, fb_path, profile, &catalog);
        _exit(rc);
    }

    /* Worker now owns catalog notification. */
    catalog.pending = false;
    if (!is_library) {
        return 0;
    }

    struct sigaction lsa;
    memset(&lsa, 0, sizeof(lsa));
    lsa.sa_handler = library_sig_handler;
    sigemptyset(&lsa.sa_mask);
    sigaction(SIGHUP, &lsa, NULL);
    sigaction(SIGINT, &lsa, NULL);
    sigaction(SIGTERM, &lsa, NULL);

    int wstatus = 0;
    for (;;) {
        pid_t w = waitpid(worker, &wstatus, 0);
        if (w == worker) {
            break;
        }
        if (w < 0 && errno == EINTR) {
            if (g_library_signal != 0) {
                int sig = (int)g_library_signal;
                (void)kindle_signal_owned_child(worker, root_pid, SIGTERM);
                while (waitpid(worker, &wstatus, 0) < 0 && errno == EINTR) {
                }
                return (sig == SIGHUP) ? 129 : (sig == SIGINT) ? 130 : 143;
            }
            continue;
        }
        return 1;
    }
    if (WIFEXITED(wstatus)) {
        return WEXITSTATUS(wstatus);
    }
    if (WIFSIGNALED(wstatus)) {
        return 128 + WTERMSIG(wstatus);
    }
    return 1;
}
