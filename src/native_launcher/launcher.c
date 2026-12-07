/* Native Kindle supervisor replacing launch.sh pre-app and lifecycle shell overhead. */
#include "launcher_internal.h"

#include <ctype.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

static int g_sig_write_fd = -1;
static volatile sig_atomic_t g_helper_stopping = 0;
static volatile sig_atomic_t g_helper_child = 0;
static volatile sig_atomic_t g_helper_command = 0;
static volatile sig_atomic_t g_helper_cmd_sig = SIGTERM;
static volatile sig_atomic_t g_library_signal = 0;

static void main_sig_handler(int signo) {
    unsigned char b = (unsigned char)signo;
    int fd = g_sig_write_fd;
    if (fd >= 0) {
        ssize_t unused = write(fd, &b, 1);
        (void)unused;
    }
}

static void helper_sig_handler(int signo) {
    (void)signo;
    g_helper_stopping = 1;
    pid_t c = (pid_t)g_helper_child;
    if (c > 1) (void)kill(c, SIGTERM);
    pid_t cmd = (pid_t)g_helper_command;
    if (cmd > 1) (void)kill(cmd, (int)g_helper_cmd_sig);
}

static void library_sig_handler(int signo) {
    g_library_signal = signo;
}

static bool known_profile(const char *p) {
    static const char *const profiles[] = {
        "pw5", "pw6", "scribe", "scribe2", "scribe3", "scribe3-nofrontlight"
    };
    for (size_t i = 0; i < sizeof(profiles) / sizeof(*profiles); ++i)
        if (strcmp(p, profiles[i]) == 0) return true;
    return false;
}

static void fail_early(struct launcher_state *st, const char *msg) {
    fprintf(stderr, "aidoku: %s\n", msg);
    fflush(stderr);
    finish_catalog_notification(st);
    _exit(1);
}

static void cleanup_and_exit(struct launcher_state *st, int status);

static void fail_worker(struct launcher_state *st, const char *msg) {
    fprintf(stderr, "aidoku: %s\n", msg);
    fflush(stderr);
    cleanup_and_exit(st, 1);
}

static void set_phase(struct launcher_state *st, const char *phase, bool atomic) {
    snprintf(st->app_phase, sizeof(st->app_phase), "%s", phase);
    if (atomic) (void)write_record_atomic(st, "phase", phase);
    else (void)write_record_direct(st, "phase", phase);
}

static bool ordinary_exit(const struct launcher_state *st, pid_t app_pid) {
    char rec[160];
    if (!read_record_line(st, "ordinary-exit", rec, sizeof(rec))) return false;
    char *s1 = strchr(rec, ' ');
    if (!s1) return false;
    *s1++ = '\0';
    char *s2 = strchr(s1, ' ');
    if (!s2) return false;
    *s2++ = '\0';
    if (strchr(s2, ' ') != NULL) return false;

    pid_t rec_pid = 0;
    uint64_t rec_epoch = 0;
    if (!parse_pid_strict(rec, &rec_pid) || rec_pid != app_pid) return false;
    if (strcmp(s1, st->nonce) != 0) return false;
    if (!parse_u64_strict(s2, strlen(s2), &rec_epoch)) return false;
    return rec_epoch <= st->sleep_epoch;
}

static void stop_helper_child(struct launcher_state *st, pid_t *pid_slot, const char *prefix) {
    pid_t hpid = *pid_slot;
    if (hpid <= 1) return;
    (void)signal_child(hpid, st->root_pid, SIGTERM);
    uint64_t deadline = monotonic_ms() + 2000ULL;
    while (owned_pid(hpid, st->root_pid) && monotonic_ms() < deadline) sleep_ms(10);
    if (owned_pid(hpid, st->root_pid)) {
        const char *suffixes[2] = {"child", "command"};
        for (int i = 0; i < 2; ++i) {
            char rec_name[64], rec_val[64];
            snprintf(rec_name, sizeof(rec_name), "%s-%s", prefix, suffixes[i]);
            if (read_record_line(st, rec_name, rec_val, sizeof(rec_val))) {
                pid_t cpid = 0;
                if (parse_pid_strict(rec_val, &cpid))
                    (void)signal_child(cpid, hpid, SIGKILL);
            }
        }
        sleep_ms(100);
        (void)signal_child(hpid, st->root_pid, SIGKILL);
    }
    int status = 0;
    while (waitpid(hpid, &status, 0) < 0 && errno == EINTR) {}
    *pid_slot = 0;
    char c1[64], c2[64];
    snprintf(c1, sizeof(c1), "%s-child", prefix);
    snprintf(c2, sizeof(c2), "%s-command", prefix);
    unlink_lock_record(st, c1);
    unlink_lock_record(st, c2);
}

static void stop_ack(struct launcher_state *st) { st->ack_active = false; }
static void stop_resume(struct launcher_state *st) { st->resume_active = false; }
static void stop_wake(struct launcher_state *st) { stop_helper_child(st, &st->wake_pid, "wake"); }

static void stop_application(struct launcher_state *st) {
    if (st->app_pid <= 1) {
        char buf[64];
        if (read_record_line(st, "application-pid", buf, sizeof(buf))) {
            pid_t p = 0;
            if (parse_pid_strict(buf, &p)) st->app_pid = p;
        }
    }
    if (st->app_pid > 1 && st->runner_pid > 1 && owned_pid(st->app_pid, st->runner_pid)) {
        (void)signal_child(st->app_pid, st->runner_pid, SIGCONT);
        (void)signal_child(st->app_pid, st->runner_pid, SIGTERM);
        uint64_t deadline = monotonic_ms() + 5000ULL;
        while (owned_pid(st->app_pid, st->runner_pid) && monotonic_ms() < deadline) sleep_ms(20);
        (void)signal_child(st->app_pid, st->runner_pid, SIGKILL);
    }
    stop_helper_child(st, &st->runner_pid, "runner");
    st->app_pid = 0;
    unlink_lock_record(st, "application-pid");
}

static void remove_resume_pending_files(const struct launcher_state *st) {
    DIR *d = opendir(st->lock_dir);
    if (!d) return;
    struct dirent *ent;
    const char *prefix = "resume-native-portrait-calibration-";
    size_t plen = strlen(prefix);
    while ((ent = readdir(d)) != NULL) {
        size_t nlen = strlen(ent->d_name);
        if (nlen > plen + 8 &&
            strncmp(ent->d_name, prefix, plen) == 0 &&
            strcmp(ent->d_name + nlen - 8, ".pending") == 0) {
            unlinkat(st->lock_fd, ent->d_name, 0);
        }
    }
    closedir(d);
}

static void cleanup_and_exit(struct launcher_state *st, int status) {
    signal(SIGHUP, SIG_IGN);
    signal(SIGINT, SIG_IGN);
    signal(SIGTERM, SIG_IGN);
    snprintf(st->app_phase, sizeof(st->app_phase), "closing");

    stop_display_preprobes(st);
    reap_hot_pages_prefetch(st, true);
    stop_native_read(st);
    stop_redraw(st);
    stop_ack(st);
    stop_wake(st);
    stop_resume(st);
    stop_application(st);
    if (st->use_power_obs) {
        kindle_power_observer_close(&st->power_obs);
        st->use_power_obs = false;
    }
    stop_helper_child(st, &st->observer_pid, "observer");

    clear_sleep_cover_records(st);
    release_display(st, st->exit_redraw);
    finish_catalog_notification(st);

    if (st->event_fd >= 0) { close(st->event_fd); st->event_fd = -1; }
    if (st->sig_pipe[0] >= 0) { close(st->sig_pipe[0]); st->sig_pipe[0] = -1; }
    if (st->sig_pipe[1] >= 0) { close(st->sig_pipe[1]); st->sig_pipe[1] = -1; }

    if (st->lock_fd >= 0) {
        static const char *const records[] = {
            "pid", "nonce", "generation", "phase", "epoch", "application-pid",
            "power-events", "sleep-request", "sleep-ready", "resume-request",
            "resume-ready", "fallback-sleep", "ordinary-exit", "lifecycle-state.json",
            "native-portrait-calibration", "resume-native-portrait-calibration",
            "native-read-output", "native-read-done", "native-read-command",
            "native-read-go", "statusbar-status", "awesome-pids",
            "runner-child", "runner-command", "observer-child", "observer-command",
            "ack-child", "ack-command", "wake-child", "wake-command", "wake-power",
            "resume-child", "resume-command"
        };
        for (size_t i = 0; i < sizeof(records) / sizeof(*records); ++i)
            unlink_lock_record(st, records[i]);
        remove_resume_pending_files(st);
        close(st->lock_fd);
        st->lock_fd = -1;
    }
    if (st->lock_created) (void)rmdir(st->lock_dir);

    fprintf(stderr, "aidoku: Launcher worker exited with status %d.\n", status);
    fflush(stderr);
    _exit(status);
}

/* ---- Observer & Runner helpers ---- */

static int g_observer_ready_fd = -1;

static void start_observer(struct launcher_state *st) {
    launcher_diag_mark(st, "observer_start");

    bool try_dbus = true;
    const char *dbus_sock = NULL;
#ifdef AIDOKU_NATIVE_LAUNCHER_TEST
    const char *test_sock = getenv("AIDOKU_TEST_DBUS_SOCKET");
    if (test_sock && *test_sock) {
        dbus_sock = test_sock;
    } else {
        try_dbus = false;
    }
#endif
    if (try_dbus) {
        uint64_t deadline = kindle_dbus_monotonic_ms();
        if (deadline != UINT64_MAX) deadline += 2000ULL;
        if (kindle_power_observer_connect(&st->power_obs, dbus_sock,
                                          KINDLE_POWER_MASK_DEFAULT, deadline)) {
            st->use_power_obs = true;
            return;
        }
        kindle_power_observer_close(&st->power_obs);
        st->use_power_obs = false;
    }

    if (!find_in_path("lipc-wait-event", NULL))
        fail_worker(st, "Power-event observation is required.");

    int rpipe[2];
    if (pipe2(rpipe, O_CLOEXEC) != 0) fail_worker(st, "Power event observation failed to initialize.");

    pid_t pid = fork();
    if (pid < 0) {
        close(rpipe[0]);
        close(rpipe[1]);
        fail_worker(st, "Power event observation failed to start.");
    }
    if (pid == 0) {
        close(rpipe[0]);
        g_helper_stopping = 0;
        g_helper_child = 0;
        g_helper_command = 0;
        g_helper_cmd_sig = SIGINT;
        struct sigaction sa = {.sa_handler = helper_sig_handler};
        sigemptyset(&sa.sa_mask);
        sigaction(SIGHUP, &sa, NULL);
        sigaction(SIGINT, &sa, NULL);
        sigaction(SIGTERM, &sa, NULL);

        pid_t cmd = fork();
        if (cmd < 0) _exit(1);
        if (cmd == 0) {
            signal(SIGHUP, SIG_DFL);
            signal(SIGINT, SIG_DFL);
            signal(SIGTERM, SIG_DFL);
            dup2(st->event_fd, STDOUT_FILENO);
            int devnull = open("/dev/null", O_WRONLY);
            if (devnull >= 0) {
                dup2(devnull, STDERR_FILENO);
                if (devnull > 2) close(devnull);
            }
            char *args[] = {
                "lipc-wait-event", "-m", "-s", "0", "com.lab126.powerd",
                "goingToScreenSaver,outOfScreenSaver,exitingScreenSaver,usbConfigured",
                NULL
            };
            execvp("lipc-wait-event", args);
            _exit(127);
        }
        g_helper_command = cmd;
        char cpid[32];
        snprintf(cpid, sizeof(cpid), "%ld", (long)cmd);
        (void)write_record_atomic(st, "observer-command", cpid);
        (void)write_all_fd(rpipe[1], "1", 1);
        close(rpipe[1]);
        if (g_helper_stopping) (void)kill(cmd, SIGINT);

        int wstatus = 0;
        while (waitpid(cmd, &wstatus, 0) < 0 && errno == EINTR) {}
        g_helper_command = 0;
        unlink_lock_record(st, "observer-command");
        if (!g_helper_stopping) {
            int code = WIFEXITED(wstatus) ? WEXITSTATUS(wstatus)
                       : (WIFSIGNALED(wstatus) ? 128 + WTERMSIG(wstatus) : 1);
            char msg[128];
            int n = snprintf(msg, sizeof(msg), "observer-exited %s %d\n", st->nonce, code);
            if (n > 0) (void)write_all_fd(st->event_fd, msg, (size_t)n);
        }
        _exit(0);
    }
    close(rpipe[1]);
    st->observer_pid = pid;
    g_observer_ready_fd = rpipe[0];
}

static void wait_for_observer(struct launcher_state *st) {
    launcher_diag_mark(st, "observer_wait_begin");
    if (st->use_power_obs) {
        launcher_diag_mark(st, "observer_ready");
        return;
    }
    uint64_t deadline = monotonic_ms() + 2000ULL;
    if (g_observer_ready_fd >= 0) {
        while (monotonic_ms() < deadline) {
            struct pollfd p = {.fd = g_observer_ready_fd, .events = POLLIN};
            uint64_t now = monotonic_ms();
            int rem = (now < deadline) ? (int)(deadline - now) : 0;
            if (rem > 50) rem = 50;
            int r = poll(&p, 1, rem);
            if (r > 0) {
                char b;
                ssize_t ignored = read(g_observer_ready_fd, &b, 1);
                (void)ignored;
                break;
            }
            if (!owned_pid(st->observer_pid, st->root_pid))
                fail_worker(st, "Power event observation ended before startup.");
        }
        close(g_observer_ready_fd);
        g_observer_ready_fd = -1;
    }

    while (monotonic_ms() < deadline) {
        if (!owned_pid(st->observer_pid, st->root_pid))
            fail_worker(st, "Power event observation ended before startup.");
        char cmd_str[64];
        pid_t cmd_pid = 0;
        if (read_record_line(st, "observer-command", cmd_str, sizeof(cmd_str)) &&
            parse_pid_strict(cmd_str, &cmd_pid) &&
            owned_pid(cmd_pid, st->observer_pid)) {
            launcher_diag_mark(st, "observer_ready");
            return;
        }
        sleep_us(1000);
    }
    fail_worker(st, "Power event observer ownership was not established before startup.");
}

static void spawn_runner(struct launcher_state *st, uint64_t generation, bool resume) {
    pid_t pid = fork();
    if (pid < 0) fail_worker(st, "Unable to spawn application runner.");
    if (pid == 0) {
        g_helper_stopping = 0;
        g_helper_child = 0;
        g_helper_command = 0;
        g_helper_cmd_sig = SIGTERM;
        struct sigaction sa = {.sa_handler = helper_sig_handler};
        sigemptyset(&sa.sa_mask);
        sigaction(SIGHUP, &sa, NULL);
        sigaction(SIGINT, &sa, NULL);
        sigaction(SIGTERM, &sa, NULL);

        launcher_diag_mark(st, "app_spawn_begin");
        char app_path[PATH_MAX];
        if (!join_path(app_path, st->app_dir, "aidoku")) _exit(1);
        pid_t app = fork();
        if (app < 0) _exit(1);
        if (app == 0) {
            signal(SIGHUP, SIG_DFL);
            signal(SIGINT, SIG_DFL);
            signal(SIGTERM, SIG_DFL);
            char *args[9];
            int k = 0;
            args[k++] = app_path;
            args[k++] = "--kindle";
            args[k++] = "--device";
            args[k++] = st->profile;
            args[k++] = "--data-dir";
            args[k++] = st->data_dir;
            if (resume) args[k++] = "--resume";
            args[k] = NULL;
            execv(app_path, args);
            _exit(127);
        }
        launcher_diag_mark(st, "app_spawn_returned");
        g_helper_command = app;

        char apid[32];
        snprintf(apid, sizeof(apid), "%ld", (long)app);
        (void)write_record_atomic(st, "application-pid", apid);
        (void)write_record_atomic(st, "runner-command", apid);

        char msg[160];
        int n = snprintf(msg, sizeof(msg), "app-started %" PRIu64 " %ld %s\n",
                         generation, (long)app, st->nonce);
        if (n > 0) (void)write_all_fd(st->event_fd, msg, (size_t)n);
        if (g_helper_stopping) (void)kill(app, SIGTERM);

        int wstatus = 0;
        while (waitpid(app, &wstatus, 0) < 0 && errno == EINTR) {}
        g_helper_command = 0;
        unlink_lock_record(st, "runner-command");
        int code = WIFEXITED(wstatus) ? WEXITSTATUS(wstatus)
                   : (WIFSIGNALED(wstatus) ? 128 + WTERMSIG(wstatus) : 1);
        n = snprintf(msg, sizeof(msg), "app-exited %" PRIu64 " %ld %s %d\n",
                     generation, (long)app, st->nonce, code);
        if (n > 0) (void)write_all_fd(st->event_fd, msg, (size_t)n);
        _exit(0);
    }
    st->runner_pid = pid;
}

static void start_application(struct launcher_state *st, bool resume) {
    st->app_generation++;
    st->app_pid = 0;
    char gen_num[32], gen_val[96];
    snprintf(gen_num, sizeof(gen_num), "%" PRIu64, st->app_generation);
    snprintf(gen_val, sizeof(gen_val), "%" PRIu64 ":%s", st->app_generation, st->nonce);

    if (st->app_generation > 1) {
        st->diag_enabled = false;
        clear_sleep_cover_records(st);
        static const char *const stale[] = {
            "application-pid", "sleep-request", "sleep-ready", "resume-request",
            "resume-ready", "fallback-sleep", "ordinary-exit",
            "native-portrait-calibration", "resume-native-portrait-calibration"
        };
        for (size_t i = 0; i < sizeof(stale) / sizeof(*stale); ++i)
            unlink_lock_record(st, stale[i]);
        remove_resume_pending_files(st);
        (void)write_record_atomic(st, "generation", gen_val);
        setenv("AIDOKU_LAUNCH_GENERATION", gen_num, 1);
        set_phase(st, "starting", true);
    } else {
        (void)write_record_direct(st, "generation", gen_val);
        setenv("AIDOKU_LAUNCH_GENERATION", gen_num, 1);
        set_phase(st, "starting", false);
    }

    if (st->disp.display_owned) release_display(st, false);
    if (st->app_generation == 1) wait_for_observer(st);

    start_display_preprobes(st);
    if (st->app_generation == 1) start_hot_pages_prefetch(st);
    launcher_diag_mark(st, "portrait_begin");

    bool use_native = startup_portrait_native_enabled(st);
    bool observe_sleep = !st->cover_sleep_checked;
    bool ok = false;
    if (use_native) {
        char helper[PATH_MAX], rpid_s[32], seq_s[32];
        if (!join_path(helper, st->app_dir, "aidoku-startup-portrait"))
            fail_worker(st, "The native startup portrait calibration is unavailable.");
        snprintf(rpid_s, sizeof(rpid_s), "%ld", (long)st->root_pid);
        snprintf(seq_s, sizeof(seq_s), "%" PRIu64, st->native_read_seq + 1);
        char *args[6] = {
            helper, rpid_s, seq_s, st->profile,
            observe_sleep ? "--capture-sleep-capability" : NULL, NULL
        };
        ok = native_read_command(st, args, true);
    } else {
        char app_path[PATH_MAX];
        if (!join_path(app_path, st->app_dir, "aidoku"))
            fail_worker(st, "The native startup portrait calibration is unavailable.");
        char *args[8] = {
            app_path, "--kindle", "--device", st->profile, "--capture-native-portrait",
            observe_sleep ? "--capture-sleep-capability" : NULL, NULL
        };
        ok = native_read_command(st, args, false);
    }
    if (!ok) fail_worker(st, "The native startup portrait calibration is unavailable.");
    fprintf(stderr, "aidoku: Startup portrait supervisor: %s.\n", use_native ? "native" : "shell");
    fflush(stderr);

    if (native_read_matches_str(st, "PUBLISHED 1\n")) {
        st->cover_sleep_supported = true;
    } else if (native_read_matches_str(st, "PUBLISHED 0\n")) {
        st->cover_sleep_supported = false;
    } else if (native_read_matches_str(st, "PUBLISHED\n")) {
        if (!st->cover_sleep_checked) configure_cover_sleep(st);
    } else {
        fail_worker(st, "The native startup portrait publication is invalid.");
    }

    launcher_diag_mark(st, "portrait_ready");
    st->cover_sleep_checked = true;
    launcher_diag_mark(st, "display_begin");
    take_display(st);
    launcher_diag_mark(st, "display_ready");
    spawn_runner(st, st->app_generation, resume);
}

/* ---- Sleep, Wake Probe, and Resume ---- */

static void start_wake_probe(struct launcher_state *st) {
    if (st->wake_pid > 1) return;
    uint64_t w_epoch = st->sleep_epoch;
    uint64_t w_gen = st->sleep_generation;
    pid_t w_app = st->sleep_app_pid;

    pid_t pid = fork();
    if (pid < 0) return;
    if (pid == 0) {
        g_helper_stopping = 0;
        g_helper_child = 0;
        g_helper_command = 0;
        g_helper_cmd_sig = SIGTERM;
        struct sigaction sa = {.sa_handler = helper_sig_handler};
        sigemptyset(&sa.sa_mask);
        sigaction(SIGHUP, &sa, NULL);
        sigaction(SIGINT, &sa, NULL);
        sigaction(SIGTERM, &sa, NULL);

        uint64_t deadline = monotonic_ms() + 10000ULL;
        int remaining = 10;
        bool park_reported = false;
        char app_path[PATH_MAX];
        if (!join_path(app_path, st->app_dir, "aidoku")) _exit(1);
        char expected_sleep[128];
        snprintf(expected_sleep, sizeof(expected_sleep), "%ld %s %" PRIu64,
                 (long)w_app, st->nonce, w_epoch);

        while (remaining > 0 && !g_helper_stopping) {
            uint64_t now = monotonic_ms();
            if (now >= deadline) break;
            uint64_t budget = deadline - now;
            if (budget > 700ULL) budget = 700ULL;
            if (budget < 1ULL) break;

            if (!park_reported && matches_record(st, "sleep-ready", expected_sleep)) {
                char msg[160];
                int n = snprintf(msg, sizeof(msg), "wake-parked %" PRIu64 " %" PRIu64 " %ld %s\n",
                                 w_epoch, w_gen, (long)w_app, st->nonce);
                if (n > 0) (void)write_all_fd(st->event_fd, msg, (size_t)n);
                park_reported = true;
            }
            unlink_lock_record(st, "wake-power");

            char tmo_s[32];
            snprintf(tmo_s, sizeof(tmo_s), "%" PRIu64, budget);
            pid_t q = fork();
            if (q == 0) {
                signal(SIGHUP, SIG_DFL);
                signal(SIGINT, SIG_DFL);
                signal(SIGTERM, SIG_DFL);
                int ofd = openat(st->lock_fd, "wake-power",
                                 O_WRONLY | O_CREAT | O_TRUNC | O_NOFOLLOW | O_CLOEXEC, 0600);
                if (ofd < 0) _exit(1);
                dup2(ofd, STDOUT_FILENO);
                close(ofd);
                int devnull = open("/dev/null", O_WRONLY);
                if (devnull >= 0) {
                    dup2(devnull, STDERR_FILENO);
                    if (devnull > 2) close(devnull);
                }
                char *args[] = {
                    app_path, "--native-power-state",
                    "--native-power-state-timeout-ms", tmo_s, NULL
                };
                execv(app_path, args);
                _exit(127);
            }
            if (q > 0) {
                g_helper_command = q;
                char qpid[32];
                snprintf(qpid, sizeof(qpid), "%ld", (long)q);
                (void)write_record_atomic(st, "wake-command", qpid);
                if (g_helper_stopping) (void)kill(q, SIGTERM);
                int wstatus = 0;
                while (waitpid(q, &wstatus, 0) < 0 && errno == EINTR) {}
                g_helper_command = 0;
                unlink_lock_record(st, "wake-command");
                if (g_helper_stopping) _exit(0);
                if (monotonic_ms() >= deadline) break;
                if (WIFEXITED(wstatus) && WEXITSTATUS(wstatus) == 0 &&
                    matches_record(st, "wake-power", "active")) {
                    char msg[160];
                    int n = snprintf(msg, sizeof(msg), "wake-active %" PRIu64 " %" PRIu64 " %ld %s\n",
                                     w_epoch, w_gen, (long)w_app, st->nonce);
                    if (n > 0) (void)write_all_fd(st->event_fd, msg, (size_t)n);
                    _exit(0);
                }
            }
            remaining--;
            if (remaining <= 0) break;
            now = monotonic_ms();
            if (now >= deadline || deadline - now < 1000ULL) break;
            for (int t = 0; t < 50 && !g_helper_stopping; ++t) sleep_ms(20);
        }
        if (!g_helper_stopping) {
            char msg[160];
            int n = snprintf(msg, sizeof(msg), "wake-timeout %" PRIu64 " %" PRIu64 " %ld %s\n",
                             w_epoch, w_gen, (long)w_app, st->nonce);
            if (n > 0) (void)write_all_fd(st->event_fd, msg, (size_t)n);
        }
        _exit(0);
    }
    st->wake_pid = pid;
}

static void begin_sleep(struct launcher_state *st) {
    st->sleep_generation = st->app_generation;
    st->sleep_app_pid = st->app_pid;
    st->sleep_app_birth = 0;
    st->sleep_runner_birth = 0;
    (void)read_proc_birth(st->app_pid, &st->sleep_app_birth);
    (void)read_proc_birth(st->runner_pid, &st->sleep_runner_birth);
    st->native_resume_attempts = 0;
    clear_sleep_cover_records(st);
    st->cover_sequence++;
    st->sleep_cover_sequence = st->cover_sequence;

    char req[128];
    snprintf(req, sizeof(req), "%ld %s %" PRIu64,
             (long)st->sleep_app_pid, st->nonce, st->sleep_epoch);
    (void)write_record_atomic(st, "sleep-request", req);
    unlink_lock_record(st, "sleep-ready");
    unlink_lock_record(st, "resume-request");
    unlink_lock_record(st, "resume-ready");
    unlink_lock_record(st, "fallback-sleep");
    unlink_lock_record(st, "resume-native-portrait-calibration");
    remove_resume_pending_files(st);

    uint64_t budget_ms = 5000ULL;
    if (cover_sleep_can_own_display(st)) {
        char cover_req[160];
        snprintf(cover_req, sizeof(cover_req), "%" PRIu64 " %ld %s %" PRIu64 " %" PRIu64 " suspend",
                 st->sleep_generation, (long)st->sleep_app_pid, st->nonce,
                 st->sleep_epoch, st->sleep_cover_sequence);
        (void)write_record_atomic(st, "sleep-cover-request", cover_req);
        if (sleep_cover_records_match(st, true)) {
            budget_ms = 12000ULL;
        } else {
            clear_sleep_cover_records(st);
        }
    }
    set_phase(st, "pausing", true);
    (void)signal_child(st->app_pid, st->runner_pid, SIGUSR1);

    st->ack_active = true;
    st->ack_epoch = st->sleep_epoch;
    st->ack_generation = st->sleep_generation;
    st->ack_app_pid = st->sleep_app_pid;
    st->ack_deadline_ms = monotonic_ms() + budget_ms;
}

static void send_resume(struct launcher_state *st) {
    char req[128];
    snprintf(req, sizeof(req), "%ld %s %" PRIu64,
             (long)st->app_pid, st->nonce, st->sleep_epoch);
    (void)write_record_atomic(st, "resume-request", req);
    (void)signal_child(st->app_pid, st->runner_pid, SIGCONT);
    (void)signal_child(st->app_pid, st->runner_pid, SIGUSR2);
}

static void begin_user_wake(struct launcher_state *st) {
    if (!st->sleep_pending) return;
    st->native_resume_attempts = 0;
    st->wake_pending = true;
    stop_ack(st);
    if (strcmp(st->app_phase, "pausing") == 0) set_phase(st, "wake-live", true);
    char expected[128];
    snprintf(expected, sizeof(expected), "%ld %s %" PRIu64,
             (long)st->sleep_app_pid, st->nonce, st->sleep_epoch);
    if (matches_record(st, "sleep-ready", expected)) handoff_power_display(st);
    start_wake_probe(st);
}

static void resume_application(struct launcher_state *st) {
    if (!st->sleep_pending || !st->wake_pending) return;
    stop_ack(st);
    stop_wake(st);
    if (st->sleep_cover_active && st->disp.display_owned) {
        if (!cover_sleep_can_own_display(st) || !sleep_cover_records_match(st, false)) {
            clear_sleep_cover_records(st);
            release_display(st, false);
        } else if (!cover_wake_power_is_active(st)) {
            st->wake_pending = true;
            start_wake_probe(st);
            return;
        }
    }
    st->wake_pending = false;
    if (strcmp(st->app_phase, "fallback") == 0) {
        st->sleep_pending = false;
        start_application(st, true);
        return;
    }
    if (st->app_pid > 1 && owned_pid(st->app_pid, st->runner_pid)) {
        take_display(st);
        char app_path[PATH_MAX], ep_s[32];
        if (!join_path(app_path, st->app_dir, "aidoku"))
            fail_worker(st, "The native portrait resume publication is invalid.");
        snprintf(ep_s, sizeof(ep_s), "%" PRIu64, st->sleep_epoch);
        char *args[] = {
            app_path, "--kindle", "--device", st->profile,
            "--authorize-native-portrait-resume", ep_s, NULL
        };
        if (!native_read_command(st, args, false)) {
            clear_sleep_cover_records(st);
            release_display(st, false);
            fprintf(stderr, "aidoku: Waiting for a current native portrait resume permission.\n");
            fflush(stderr);
            st->wake_pending = true;
            st->native_resume_attempts++;
            if (st->native_resume_attempts < 3) start_wake_probe(st);
            return;
        }
        if (!native_read_matches_str(st, "PUBLISHED\n"))
            fail_worker(st, "The native portrait resume publication is invalid.");
        send_resume(st);
        st->sleep_pending = false;
        set_phase(st, "resuming", true);
        st->resume_active = true;
        st->resume_epoch = st->sleep_epoch;
        st->resume_generation = st->app_generation;
        st->resume_app_pid = st->app_pid;
        st->resume_remaining = 5;
        st->resume_next_check_ms = monotonic_ms() + 1000ULL;
    } else {
        stop_application(st);
        st->sleep_pending = false;
        start_application(st, true);
    }
}

static bool valid_sleep_tuple(const struct launcher_state *st, const char *ep_s,
                              const char *gen_s, const char *pid_s, const char *nonce_s) {
    uint64_t ep = 0, gen = 0;
    pid_t pid = 0;
    if (!parse_u64_strict(ep_s, strlen(ep_s), &ep) ||
        !parse_u64_strict(gen_s, strlen(gen_s), &gen))
        return false;
    if (strcmp(pid_s, "0") == 0) pid = 0;
    else if (!parse_pid_strict(pid_s, &pid)) return false;
    return ep == st->sleep_epoch && gen == st->sleep_generation &&
           pid == st->sleep_app_pid && strcmp(nonce_s, st->nonce) == 0;
}

static int split_ws(char *line, char *toks[], int max_toks) {
    int count = 0;
    char *p = line;
    while (*p && count < max_toks) {
        while (*p == ' ' || *p == '\t' || *p == '\r' || *p == '\n') p++;
        if (!*p) break;
        toks[count++] = p;
        while (*p && *p != ' ' && *p != '\t' && *p != '\r' && *p != '\n') p++;
        if (*p) *p++ = '\0';
    }
    return count;
}

static void handle_power_event(struct launcher_state *st, enum kindle_power_event ev) {
    switch (ev) {
    case KINDLE_POWER_EVENT_GOING_TO_SCREEN_SAVER:
        stop_resume(st);
        stop_wake(st);
        st->wake_pending = false;
        if (!st->sleep_pending) {
            st->sleep_epoch++;
            char ep_s[32];
            snprintf(ep_s, sizeof(ep_s), "%" PRIu64, st->sleep_epoch);
            (void)write_record_atomic(st, "epoch", ep_s);
            st->sleep_pending = true;
            st->sleep_generation = st->app_generation;
            st->sleep_app_pid = st->app_pid;
            if (strcmp(st->app_phase, "active") == 0 || strcmp(st->app_phase, "resuming") == 0)
                begin_sleep(st);
        }
        break;
    case KINDLE_POWER_EVENT_OUT_OF_SCREEN_SAVER:
        begin_user_wake(st);
        break;
    case KINDLE_POWER_EVENT_EXITING_SCREEN_SAVER:
        if (st->wake_pending) start_wake_probe(st);
        break;
    case KINDLE_POWER_EVENT_USB_CONFIGURED:
        st->exit_redraw = false;
        cleanup_and_exit(st, 143);
        break;
    case KINDLE_POWER_EVENT_WAKEUP_FROM_SUSPEND:
    case KINDLE_POWER_EVENT_NONE:
        /* Ignored by design. */
        break;
    }
}

static void drain_in_process_power_events(struct launcher_state *st) {
    if (!st->use_power_obs) return;
    for (;;) {
        enum kindle_power_event ev = KINDLE_POWER_EVENT_NONE;
        int r = kindle_power_observer_poll(&st->power_obs, 0, &ev);
        if (r == 1) {
            handle_power_event(st, ev);
        } else if (r < 0) {
            fail_worker(st, "Power-event observation ended unexpectedly.");
        } else {
            break;
        }
    }
}

static void handle_event_line(struct launcher_state *st, char *line) {
    if (strncmp(line, "goingToScreenSaver", 18) == 0) {
        handle_power_event(st, KINDLE_POWER_EVENT_GOING_TO_SCREEN_SAVER);
    } else if (strncmp(line, "outOfScreenSaver", 16) == 0) {
        handle_power_event(st, KINDLE_POWER_EVENT_OUT_OF_SCREEN_SAVER);
    } else if (strncmp(line, "exitingScreenSaver", 18) == 0) {
        handle_power_event(st, KINDLE_POWER_EVENT_EXITING_SCREEN_SAVER);
    } else if (strncmp(line, "wakeupFromSuspend", 17) == 0) {
        handle_power_event(st, KINDLE_POWER_EVENT_WAKEUP_FROM_SUSPEND);
    } else if (strncmp(line, "usbConfigured", 13) == 0) {
        handle_power_event(st, KINDLE_POWER_EVENT_USB_CONFIGURED);
    } else if (strncmp(line, "app-started ", 12) == 0) {
        reap_hot_pages_prefetch(st, false);
        char *t[6];
        if (split_ws(line, t, 6) != 4) return;
        uint64_t gen = 0;
        pid_t apid = 0;
        if (!parse_u64_strict(t[1], strlen(t[1]), &gen) || gen != st->app_generation ||
            !parse_pid_strict(t[2], &apid) || strcmp(t[3], st->nonce) != 0)
            return;
        if (strcmp(st->app_phase, "starting") != 0 || !matches_record(st, "application-pid", t[2]))
            return;
        st->app_pid = apid;
        set_phase(st, "active", true);
        if (st->sleep_pending) {
            begin_sleep(st);
            if (st->wake_pending) {
                stop_ack(st);
                set_phase(st, "wake-live", true);
                stop_wake(st);
                start_wake_probe(st);
            }
        }
    } else if (strncmp(line, "app-exited ", 11) == 0) {
        char *t[7];
        if (split_ws(line, t, 7) != 5) return;
        uint64_t gen = 0, code = 0;
        pid_t apid = 0;
        if (!parse_u64_strict(t[1], strlen(t[1]), &gen) || gen != st->app_generation ||
            !parse_pid_strict(t[2], &apid) || apid != st->app_pid ||
            strcmp(t[3], st->nonce) != 0 || !parse_u64_strict(t[4], strlen(t[4]), &code))
            return;
        char exit_phase[24];
        snprintf(exit_phase, sizeof(exit_phase), "%s", st->app_phase);
        if (st->runner_pid > 1) {
            int ws = 0;
            while (waitpid(st->runner_pid, &ws, 0) < 0 && errno == EINTR) {}
        }
        st->runner_pid = 0;
        st->app_pid = 0;
        if (ordinary_exit(st, apid)) cleanup_and_exit(st, (int)code);
        if (!st->sleep_pending && strcmp(exit_phase, "resuming") != 0)
            cleanup_and_exit(st, (int)code);
        if (strcmp(exit_phase, "resuming") == 0) {
            stop_resume(st);
            st->sleep_pending = true;
            st->wake_pending = true;
        }
        stop_ack(st);
        clear_sleep_cover_records(st);
        release_display(st, true);
        set_phase(st, "fallback", true);
        if (st->wake_pending) start_wake_probe(st);
    } else if (strncmp(line, "wake-parked ", 12) == 0) {
        char *t[7];
        if (split_ws(line, t, 7) != 5 || !valid_sleep_tuple(st, t[1], t[2], t[3], t[4])) return;
        char exp[128];
        snprintf(exp, sizeof(exp), "%ld %s %" PRIu64,
                 (long)st->sleep_app_pid, st->nonce, st->sleep_epoch);
        if (st->sleep_pending && st->wake_pending && matches_record(st, "sleep-ready", exp))
            handoff_power_display(st);
    } else if (strncmp(line, "wake-active ", 12) == 0) {
        char *t[7];
        if (split_ws(line, t, 7) != 5 || !valid_sleep_tuple(st, t[1], t[2], t[3], t[4])) return;
        if (!st->sleep_pending || !st->wake_pending) return;
        if (ordinary_exit(st, st->sleep_app_pid)) cleanup_and_exit(st, 0);
        resume_application(st);
    } else if (strncmp(line, "wake-timeout ", 13) == 0) {
        char *t[7];
        if (split_ws(line, t, 7) != 5 || !valid_sleep_tuple(st, t[1], t[2], t[3], t[4])) return;
        stop_wake(st);
        if (st->sleep_cover_active) {
            clear_sleep_cover_records(st);
            release_display(st, false);
        }
        fprintf(stderr, "aidoku: Waiting for native screen-saver dismissal or unlock.\n");
        fflush(stderr);
    } else if (strncmp(line, "observer-exited ", 16) == 0) {
        char *t[5];
        if (split_ws(line, t, 5) == 3 && strcmp(t[1], st->nonce) == 0)
            fail_worker(st, "Power-event observation ended unexpectedly.");
    }
}

static void tick_timers(struct launcher_state *st) {
    uint64_t now = monotonic_ms();
    if (st->ack_active) {
        char exp[128];
        snprintf(exp, sizeof(exp), "%ld %s %" PRIu64,
                 (long)st->ack_app_pid, st->nonce, st->ack_epoch);
        if (matches_record(st, "sleep-ready", exp)) {
            st->ack_active = false;
            if (st->sleep_pending && st->ack_epoch == st->sleep_epoch &&
                st->ack_generation == st->sleep_generation && st->ack_app_pid == st->sleep_app_pid) {
                if (ordinary_exit(st, st->sleep_app_pid)) cleanup_and_exit(st, 0);
                if (st->wake_pending) {
                    handoff_power_display(st);
                } else if (strcmp(st->app_phase, "pausing") == 0) {
                    if (signal_child(st->app_pid, st->runner_pid, SIGSTOP)) {
                        set_phase(st, "parked", true);
                        handoff_power_display(st);
                    }
                }
            }
        } else if (now >= st->ack_deadline_ms) {
            st->ack_active = false;
            if (strcmp(st->app_phase, "pausing") == 0 && st->sleep_pending && !st->wake_pending) {
                if (ordinary_exit(st, st->sleep_app_pid)) cleanup_and_exit(st, 0);
                (void)write_record_atomic(st, "fallback-sleep", exp);
                stop_application(st);
                clear_sleep_cover_records(st);
                release_display(st, true);
                set_phase(st, "fallback", true);
            }
        }
    }

    if (st->resume_active) {
        char exp[128];
        snprintf(exp, sizeof(exp), "%ld %s %" PRIu64,
                 (long)st->resume_app_pid, st->nonce, st->resume_epoch);
        if (matches_record(st, "resume-ready", exp)) {
            st->resume_active = false;
            if (strcmp(st->app_phase, "resuming") == 0 && st->resume_app_pid == st->app_pid) {
                clear_sleep_cover_records(st);
                set_phase(st, "active", true);
            }
        } else if (now >= st->resume_next_check_ms) {
            st->resume_remaining--;
            if (st->resume_remaining > 0) {
                if (strcmp(st->app_phase, "resuming") == 0 && !st->sleep_pending &&
                    st->resume_app_pid == st->app_pid) {
                    send_resume(st);
                }
                st->resume_next_check_ms = now + 1000ULL;
            } else {
                st->resume_active = false;
                if (strcmp(st->app_phase, "resuming") == 0 && st->resume_app_pid == st->app_pid) {
                    if (matches_record(st, "resume-ready", exp)) {
                        clear_sleep_cover_records(st);
                        set_phase(st, "active", true);
                    } else if (ordinary_exit(st, st->app_pid)) {
                        cleanup_and_exit(st, 0);
                    } else {
                        (void)write_record_atomic(st, "fallback-sleep", exp);
                        stop_application(st);
                        clear_sleep_cover_records(st);
                        release_display(st, true);
                        set_phase(st, "fallback", true);
                        st->sleep_pending = true;
                        st->wake_pending = true;
                        start_wake_probe(st);
                    }
                }
            }
        }
    }
}

static bool generate_nonce(char out[33]) {
    return kindle_generate_nonce_hex32(out);
}

static bool load_device_profile(struct launcher_state *st);

static void worker_main(struct launcher_state *st) {
    st->root_pid = getpid();
    const char *diag = getenv("AIDOKU_LAUNCHER_DIAGNOSTICS");
    if (diag && strcmp(diag, "launcher-v1") == 0) st->diag_enabled = true;
    unsetenv("AIDOKU_LAUNCHER_DIAGNOSTICS");
    launcher_diag_mark(st, "worker_enter");

    unsetenv("AIDOKU_CATALOG_NOTIFY_HELPER");

    if (mkdir(st->lock_dir, 0700) != 0)
        fail_early(st, "Another Aidoku launcher owns the display lock.");
    st->lock_created = true;
    st->lock_fd = open(st->lock_dir, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (st->lock_fd < 0) fail_worker(st, "Unable to open the display lock directory.");

    char pid_s[32];
    snprintf(pid_s, sizeof(pid_s), "%ld", (long)st->root_pid);
    (void)write_record_direct(st, "pid", pid_s);
    fprintf(stderr, "aidoku: Launcher worker started (pid=%ld).\n", (long)st->root_pid);
    fflush(stderr);

    if (pipe2(st->sig_pipe, O_CLOEXEC | O_NONBLOCK) != 0)
        fail_worker(st, "Unable to initialize signal channel.");
    g_sig_write_fd = st->sig_pipe[1];

    struct sigaction sa = {.sa_handler = main_sig_handler};
    sigemptyset(&sa.sa_mask);
    sigaction(SIGHUP, &sa, NULL);
    sigaction(SIGINT, &sa, NULL);
    sigaction(SIGTERM, &sa, NULL);
    signal(SIGPIPE, SIG_IGN);

    if (!generate_nonce(st->nonce))
        fail_worker(st, "The launcher nonce is invalid.");

    setenv("AIDOKU_HOME", st->home_dir, 1);
    setenv("AIDOKU_LAUNCHER_DIR", st->lock_dir, 1);
    setenv("AIDOKU_LAUNCH_NONCE", st->nonce, 1);

    char fifo_path[PATH_MAX];
    if (snprintf(fifo_path, sizeof(fifo_path), "%s/power-events", st->lock_dir) >= (int)sizeof(fifo_path) ||
        mkfifo(fifo_path, 0600) != 0)
        fail_worker(st, "Unable to create the power-event channel.");
    st->event_fd = open(fifo_path, O_RDWR | O_CLOEXEC);
    if (st->event_fd < 0) fail_worker(st, "Unable to open the power-event channel.");

    start_observer(st);
    (void)write_record_direct(st, "nonce", st->nonce);
    (void)write_record_direct(st, "epoch", "0");
    start_application(st, false);

    char line_buf[2048];
    size_t line_used = 0;
    for (;;) {
        reap_hot_pages_prefetch(st, false);
        tick_timers(st);
        if (st->use_power_obs && kindle_power_observer_has_queued(&st->power_obs)) {
            drain_in_process_power_events(st);
        }
        int timeout_ms = (st->ack_active || st->resume_active) ? 100 : -1;
        struct pollfd fds[3];
        nfds_t nfds = 0;
        fds[nfds++] = (struct pollfd){.fd = st->event_fd, .events = POLLIN};
        fds[nfds++] = (struct pollfd){.fd = st->sig_pipe[0], .events = POLLIN};
        int idx_dbus = -1;
        if (st->use_power_obs) {
            int dfd = kindle_power_observer_fd(&st->power_obs);
            if (dfd >= 0) {
                idx_dbus = (int)nfds;
                fds[nfds++] = (struct pollfd){.fd = dfd, .events = POLLIN};
            }
        }
        int r = poll(fds, nfds, timeout_ms);
        if (r < 0 && errno == EINTR) continue;
        if (r < 0) fail_worker(st, "Power-event wait failed.");

        if (fds[1].revents & POLLIN) {
            unsigned char signo = 0;
            if (read(st->sig_pipe[0], &signo, 1) == 1) {
                int code = (signo == SIGHUP) ? 129 : (signo == SIGINT) ? 130 : 143;
                cleanup_and_exit(st, code);
            }
        }
        if (idx_dbus >= 0 && (fds[idx_dbus].revents & (POLLIN | POLLHUP | POLLERR))) {
            drain_in_process_power_events(st);
        }
        if (fds[0].revents & POLLIN) {
            char chunk[512];
            ssize_t n = read(st->event_fd, chunk, sizeof(chunk));
            if (n < 0 && errno == EINTR) continue;
            if (n <= 0) fail_worker(st, "The power-event channel closed unexpectedly.");
            for (ssize_t i = 0; i < n; ++i) {
                if (chunk[i] == '\n') {
                    line_buf[line_used] = '\0';
                    handle_event_line(st, line_buf);
                    line_used = 0;
                } else if (line_used + 1 < sizeof(line_buf)) {
                    line_buf[line_used++] = chunk[i];
                }
            }
        }
    }
}

static bool load_device_profile(struct launcher_state *st) {
    snprintf(st->profile, sizeof(st->profile), "pw5");
    char raw_path[PATH_MAX], ppath[PATH_MAX];
    if (!join_path(raw_path, st->data_dir, "device-profile") ||
        !resolve_readonly_us_path(raw_path, ppath))
        return false;
    int fd = open(ppath, O_RDONLY | O_CLOEXEC);
    if (fd < 0 && strcmp(ppath, raw_path) != 0)
        fd = open(raw_path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) {
        return (errno == ENOENT || errno == EACCES);
    }
    struct stat ps;
    if (fstat(fd, &ps) != 0 || !S_ISREG(ps.st_mode)) {
        close(fd);
        return false;
    }
    char buf[128];
    size_t len = 0;
    bool rok = read_all_bounded(fd, buf, sizeof(buf) - 1, &len);
    close(fd);
    if (!rok) return false;
    size_t end = 0;
    while (end < len && buf[end] != '\n') end++;
    if (end > 0 && buf[end - 1] == '\r') end--;
    if (end == 0 || end >= sizeof(st->profile)) return false;
    for (size_t i = 0; i < end; ++i) {
        char c = buf[i];
        if (!((c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '-')) return false;
    }
    memcpy(st->profile, buf, end);
    st->profile[end] = '\0';
    return known_profile(st->profile);
}

int main(int argc, char **argv) {
    umask(077);
    struct launcher_state st;
    memset(&st, 0, sizeof(st));
    st.lock_fd = -1;
    st.event_fd = -1;
    st.sig_pipe[0] = -1;
    st.sig_pipe[1] = -1;
    kindle_display_ctl_init(&st.disp);
    kindle_statusbar_probe_init(&st.sb_probe);
    kindle_power_observer_init(&st.power_obs);
    st.exit_redraw = true;
    st.root_pid = getpid();

    const char *arg1 = (argc > 1) ? argv[1] : "";
    bool is_library = (strcmp(arg1, "--library") == 0);
    bool is_foreground = (strcmp(arg1, "--foreground") == 0);

    const char *home = getenv("AIDOKU_HOME");
    if (!home || !*home) home = "/mnt/us/aidoku";
    const char *lock_dir = getenv("AIDOKU_LOCK_DIR");
    if (!lock_dir || !*lock_dir) lock_dir = "/tmp/aidoku-launcher.lock";
    const char *fb = getenv("AIDOKU_FRAMEBUFFER");
    if (!fb || !*fb) fb = "/dev/fb0";

    snprintf(st.home_dir, sizeof(st.home_dir), "%s", home);
    snprintf(st.app_dir, sizeof(st.app_dir), "%s/app", st.home_dir);
    snprintf(st.data_dir, sizeof(st.data_dir), "%s/data", st.home_dir);
    snprintf(st.lock_dir, sizeof(st.lock_dir), "%s", lock_dir);
    snprintf(st.framebuffer, sizeof(st.framebuffer), "%s", fb);

    if (is_library || is_foreground) {
        const char *ch = getenv("AIDOKU_CATALOG_NOTIFY_HELPER");
        if (ch && *ch) {
            snprintf(st.catalog_helper, sizeof(st.catalog_helper), "%s", ch);
            st.catalog_notify_pending = true;
        }
    } else {
        unsetenv("AIDOKU_CATALOG_NOTIFY_HELPER");
    }

    if (st.home_dir[0] != '/' || st.lock_dir[0] != '/')
        fail_early(&st, "Application and lock directories must be absolute.");

    /* Resolve /var/local ext3 mirror (via read-only /mnt/base-us VFAT probes)
     * before spawning the worker so upgraded binaries re-exec once and
     * observer/portrait/display pre-probes start with zero delay. */
    const char *reexec_env = getenv("AIDOKU_LAUNCHER_REEXEC");
    bool reexec = false;
    if (prepare_var_local_app_cache(&st, &reexec) && reexec && !reexec_env) {
        setenv("AIDOKU_LAUNCHER_REEXEC", "1", 1);
        char fresh_bin[PATH_MAX];
        if (join_path(fresh_bin, st.app_dir, "aidoku-launcher")) {
            argv[0] = fresh_bin;
            execv(fresh_bin, argv);
        }
    }
    unsetenv("AIDOKU_LAUNCHER_REEXEC");

    char aidoku_bin[PATH_MAX];
    if (!join_path(aidoku_bin, st.app_dir, "aidoku") || !kindle_hp_is_fuse_executable(aidoku_bin))
        fail_early(&st, "The ARM application executable is missing.");

    struct stat fb_st;
    if (stat(st.framebuffer, &fb_st) != 0 || !S_ISCHR(fb_st.st_mode))
        fail_early(&st, "A native Kindle framebuffer is required.");

    if (!load_device_profile(&st)) fail_early(&st, "Unknown device profile.");

    char logs_dir[PATH_MAX];
    if (!join_path(logs_dir, st.data_dir, "logs"))
        fail_early(&st, "Application data path is too long.");

    if (is_foreground) {
        struct stat ds;
        if (stat(logs_dir, &ds) != 0 || !S_ISDIR(ds.st_mode)) {
            if (!mkdir_p(logs_dir, 0700)) fail_early(&st, "Unable to create logs directory.");
        }
        worker_main(&st);
        return 0;
    }

    setenv("AIDOKU_HOME", st.home_dir, 1);
    if (is_library) setenv("AIDOKU_MANAGED_LIBRARY", "1", 1);
    else unsetenv("AIDOKU_MANAGED_LIBRARY");

    char log_path[PATH_MAX];
    if (!join_path(log_path, logs_dir, "launcher.log"))
        fail_early(&st, "Launcher log path is too long.");

    pid_t worker = fork();
    if (worker < 0) fail_early(&st, "Unable to start launcher worker.");
    if (worker == 0) {
        (void)setsid();
        int devnull = open("/dev/null", O_RDONLY);
        if (devnull >= 0) {
            dup2(devnull, STDIN_FILENO);
            if (devnull > 2) close(devnull);
        }
        int logfd = open(log_path, O_WRONLY | O_CREAT | O_APPEND, 0600);
        if (logfd < 0 && errno == ENOENT) {
            (void)mkdir_p(logs_dir, 0700);
            logfd = open(log_path, O_WRONLY | O_CREAT | O_APPEND, 0600);
        }
        if (logfd >= 0) {
            dup2(logfd, STDOUT_FILENO);
            dup2(logfd, STDERR_FILENO);
            if (logfd > 2) close(logfd);
        }
        worker_main(&st);
        _exit(0);
    }

    /* Worker now owns catalog notification. */
    st.catalog_notify_pending = false;
    if (!is_library) return 0;

    struct sigaction lsa = {.sa_handler = library_sig_handler};
    sigemptyset(&lsa.sa_mask);
    sigaction(SIGHUP, &lsa, NULL);
    sigaction(SIGINT, &lsa, NULL);
    sigaction(SIGTERM, &lsa, NULL);

    int wstatus = 0;
    for (;;) {
        pid_t w = waitpid(worker, &wstatus, 0);
        if (w == worker) break;
        if (w < 0 && errno == EINTR) {
            if (g_library_signal != 0) {
                int sig = (int)g_library_signal;
                (void)signal_child(worker, st.root_pid, SIGTERM);
                while (waitpid(worker, &wstatus, 0) < 0 && errno == EINTR) {}
                return (sig == SIGHUP) ? 129 : (sig == SIGINT) ? 130 : 143;
            }
            continue;
        }
        return 1;
    }
    if (WIFEXITED(wstatus)) return WEXITSTATUS(wstatus);
    if (WIFSIGNALED(wstatus)) return 128 + WTERMSIG(wstatus);
    return 1;
}
