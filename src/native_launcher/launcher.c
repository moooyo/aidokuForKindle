/* Slim native Kindle launcher delegating supervision, KIPC v2 SCM_RIGHTS FD
 * passing, ext3 mirroring, KHOT0001 hot-pages prefetch, and bounded FIFO log
 * rotation directly to `kindle_supervisor_run()`. */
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
    static const char *const k_profiles[] = {
        "pw5", "pw6", "scribe", "scribe2", "scribe3", "scribe3-nofrontlight"
    };
    for (size_t i = 0; i < sizeof(k_profiles) / sizeof(*k_profiles); ++i) {
        if (strcmp(p, k_profiles[i]) == 0) {
            return true;
        }
    }
    return false;
}

static bool load_device_profile(const char *data_dir, char out[32]) {
    snprintf(out, 32, "%s", "pw5");
    char path[PATH_MAX];
    if (!kindle_join_path(path, data_dir, "device-profile")) {
        return false;
    }
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) {
        return errno == ENOENT || errno == EACCES;
    }
    struct stat st;
    if (fstat(fd, &st) != 0 || !S_ISREG(st.st_mode)) {
        close(fd);
        return false;
    }
    char buf[64];
    ssize_t n = read(fd, buf, sizeof(buf) - 1);
    close(fd);
    if (n <= 0) {
        return false;
    }
    size_t end = 0;
    while (end < (size_t)n && buf[end] != '\n' && buf[end] != '\r') {
        end++;
    }
    if (end == 0 || end >= 32) {
        return false;
    }
    memcpy(out, buf, end);
    out[end] = '\0';
    return known_profile(out);
}

static void finish_catalog_notification(struct catalog_hook_state *cs) {
    if (!cs || !cs->pending) {
        return;
    }
    cs->pending = false;
    struct stat st;
    if (cs->helper_path[0] == '/' &&
        strncmp(cs->helper_path, "/var/local/kindle-catalog-entry/v1-", 35) == 0 &&
        lstat(cs->helper_path, &st) == 0 && !S_ISLNK(st.st_mode) && S_ISREG(st.st_mode) &&
        kindle_hp_is_fuse_executable(cs->helper_path)) {
        char *args[] = {cs->helper_path, "--notify-protocol", NULL};
        char out[64] = {0};
        int exit_code = -1;
        if (kindle_run_cmd_capture(cs->helper_path, args, out, sizeof(out), 2000U, &exit_code) &&
            exit_code == 0 &&
            (strcmp(out, "NOTIFIED") == 0 || strcmp(out, "NOTIFIED\n") == 0)) {
            return;
        }
    }
    const char *doc_entry = "/mnt/us/documents/Aidoku.sh";
    if (lstat(doc_entry, &st) == 0 && S_ISREG(st.st_mode)) {
        (void)utimensat(AT_FDCWD, doc_entry, NULL, AT_SYMLINK_NOFOLLOW);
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

static bool var_local_cache_enabled(const char *app_dir) {
    const char *toggle = getenv("AIDOKU_VAR_LOCAL_CACHE");
    if (toggle && (strcmp(toggle, "0") == 0 || strcmp(toggle, "off") == 0 ||
                   strcmp(toggle, "false") == 0 || strcmp(toggle, "no") == 0)) {
        return false;
    }
    struct stat st;
    return strncmp(app_dir, "/mnt/us/", 8) == 0 &&
           lstat("/var/local", &st) == 0 && S_ISDIR(st.st_mode) && access("/var/local", W_OK) == 0;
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
    char logs_dir[PATH_MAX];
    char log_file[PATH_MAX];
    char log_fifo[PATH_MAX];
    char hot_pages_path[PATH_MAX];
    if (!kindle_join_path(aidoku_bin, app_dir, "aidoku") ||
        !kindle_join_path(logs_dir, data_dir, "logs") ||
        !kindle_join_path(log_file, logs_dir, "launcher.log") ||
        !kindle_join_path(log_fifo, lock_dir, "app.log.fifo")) {
        finish_catalog_notification(catalog);
        return 1;
    }
    (void)mkdir(data_dir, 0700);
    (void)mkdir(logs_dir, 0700);

    char *app_argv[] = {
        aidoku_bin, "--kindle", "--device", (char *)profile, "--data-dir", (char *)data_dir, NULL,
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
    cfg.pass_device_fds = true;
    cfg.log_fifo_path = log_fifo;
    cfg.log_file_path = log_file;
    cfg.log_max_bytes = 256U * 1024U;
    cfg.user_data = catalog;
    cfg.on_app_exit = on_app_exit_hook;

    char launcher_bin[PATH_MAX];
    struct kindle_sup_mirror_file mirror_files[2];
    struct kindle_sup_prefetch_plan prefetch_plan;
    memset(&prefetch_plan, 0, sizeof(prefetch_plan));

    const char *prefetch_exe = aidoku_bin;
    if (var_local_cache_enabled(app_dir)) {
        mirror_files[0].src_path = aidoku_bin;
        mirror_files[0].dst_leaf = "aidoku";
        mirror_files[0].mode = 0755;
        mirror_files[0].required = true;
        cfg.mirror_file_count = 1;
        if (kindle_join_path(launcher_bin, app_dir, "aidoku-launcher")) {
            mirror_files[1].src_path = launcher_bin;
            mirror_files[1].dst_leaf = "aidoku-launcher";
            mirror_files[1].mode = 0755;
            mirror_files[1].required = false;
            cfg.mirror_file_count = 2;
        }
        cfg.cache_dir = "/var/local/aidoku-app-cache/app";
        cfg.cache_exe_leaf = "aidoku";
        cfg.mirror_files = mirror_files;
        cfg.mirror_min_free_bytes = VAR_LOCAL_MIN_FREE_BYTES;
        prefetch_exe = "/var/local/aidoku-app-cache/app/aidoku";
    }

    if (kindle_join_path(hot_pages_path, data_dir, "hot-pages.v1")) {
        prefetch_plan.exe_path = prefetch_exe;
        prefetch_plan.hot_pages_path = hot_pages_path;
        prefetch_plan.filter_non_resident = true;
        prefetch_plan.ioprio = KINDLE_HP_IOPRIO_RT0;
        cfg.prefetch_plan = &prefetch_plan;
        setenv("AIDOKU_HOT_PAGES_PATH", hot_pages_path, 1);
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

    char app_dir[PATH_MAX], data_dir[PATH_MAX], aidoku_bin[PATH_MAX], profile[32];
    struct stat fb_st;
    if (home[0] != '/' || lock_dir[0] != '/' ||
        !kindle_join_path(app_dir, home, "app") ||
        !kindle_join_path(data_dir, home, "data") ||
        !kindle_join_path(aidoku_bin, app_dir, "aidoku") ||
        !kindle_hp_is_fuse_executable(aidoku_bin) ||
        stat(fb_path, &fb_st) != 0 || !S_ISCHR(fb_st.st_mode) ||
        !load_device_profile(data_dir, profile)) {
        finish_catalog_notification(&catalog);
        return 1;
    }

    if (argv[0] && strncmp(argv[0], "/var/local/", 11) == 0) {
        char src_launcher[PATH_MAX];
        struct stat s_src, s_self;
        if (kindle_join_path(src_launcher, app_dir, "aidoku-launcher") &&
            stat(src_launcher, &s_src) == 0 && stat(argv[0], &s_self) == 0 &&
            (s_src.st_size != s_self.st_size || s_src.st_mtime != s_self.st_mtime)) {
            execv(src_launcher, argv);
        }
    }

    if (is_foreground) {
        return run_supervisor_worker(home, app_dir, data_dir, lock_dir, fb_path, profile, &catalog);
    }

    pid_t root_pid = getpid();
    pid_t worker = fork();
    if (worker < 0) {
        finish_catalog_notification(&catalog);
        return 1;
    }
    if (worker == 0) {
        (void)setsid();
        int rc = run_supervisor_worker(home, app_dir, data_dir, lock_dir, fb_path, profile, &catalog);
        _exit(rc);
    }

    catalog.pending = false;
    if (!is_library) {
        return 0;
    }

    struct sigaction lsa;
    memset(&lsa, 0, sizeof(lsa));
    lsa.sa_handler = library_sig_handler;
    sigaction(SIGHUP, &lsa, NULL);
    sigaction(SIGINT, &lsa, NULL);
    sigaction(SIGTERM, &lsa, NULL);

    int wstatus = 0;
    for (;;) {
        pid_t w = waitpid(worker, &wstatus, 0);
        if (w == worker) {
            return WIFEXITED(wstatus) ? WEXITSTATUS(wstatus)
                                      : (WIFSIGNALED(wstatus) ? 128 + WTERMSIG(wstatus) : 1);
        }
        if (w < 0 && errno == EINTR && g_library_signal != 0) {
            (void)kindle_signal_owned_child(worker, root_pid, SIGTERM);
            while (waitpid(worker, &wstatus, 0) < 0 && errno == EINTR) {}
            return 128 + (int)g_library_signal;
        }
    }
}
