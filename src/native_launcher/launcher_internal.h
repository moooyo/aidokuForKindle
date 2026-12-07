/* Shared definitions for the native Kindle launcher (aidoku-launcher). */
#ifndef AIDOKU_NATIVE_LAUNCHER_H
#define AIDOKU_NATIVE_LAUNCHER_H

#define _GNU_SOURCE
#include "../../third_party/kindle-dev-kit/c/dbus_lipc/kindle_power_observer.h"
#include "../../third_party/kindle-dev-kit/c/launcher/kindle_cover_sleep.h"
#include "../../third_party/kindle-dev-kit/c/launcher/kindle_display_ctl.h"
#include "../../third_party/kindle-dev-kit/c/launcher/kindle_launcher.h"
#include "../../third_party/kindle-dev-kit/c/launcher/kindle_supervisor.h"

#include <limits.h>
#include <signal.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <sys/types.h>

#define MAX_PAUSED_WM KINDLE_LAUNCHER_MAX_PAUSED_WM
#define MAX_NATIVE_READ_BYTES 129
#define VAR_LOCAL_MIN_FREE_BYTES (200ULL * 1024ULL * 1024ULL)

#define proc_stat_info kindle_proc_info

struct launcher_state {
    char home_dir[PATH_MAX];
    char app_dir[PATH_MAX];
    char data_dir[PATH_MAX];
    char lock_dir[PATH_MAX];
    char framebuffer[PATH_MAX];
    char profile[32];
    char cache_root[PATH_MAX];
    char cache_stamp[192];

    char catalog_helper[PATH_MAX];
    bool catalog_notify_pending;

    bool diag_enabled;
    bool lock_created;
    int lock_fd;
    int event_fd;
    int sig_pipe[2];
    pid_t root_pid;
    char nonce[33];

    pid_t app_pid;
    pid_t runner_pid;
    pid_t observer_pid;
    struct kindle_power_observer power_obs;
    bool use_power_obs;
    pid_t wake_pid;
    pid_t redraw_pid;
    pid_t prefetch_pid;
    struct kindle_statusbar_probe sb_probe;

    pid_t native_read_pid;
    uint64_t native_read_birth;
    char native_read_state;
    uint64_t native_read_seq;
    bool native_read_is_portrait_native;
    unsigned char native_read_buf[MAX_NATIVE_READ_BYTES];
    size_t native_read_len;

    uint64_t app_generation;
    char app_phase[24];
    uint64_t sleep_epoch;
    uint64_t sleep_generation;
    pid_t sleep_app_pid;
    uint64_t sleep_app_birth;
    uint64_t sleep_runner_birth;
    bool sleep_pending;
    bool wake_pending;
    unsigned native_resume_attempts;

    struct kindle_display_ctl disp;
    struct kindle_wm_scan_result preprobed_wm;
    bool preprobed_wm_valid;
    bool stock_repaint_pending;
    bool exit_redraw;

    bool cover_sleep_supported;
    bool cover_sleep_checked;
    bool sleep_cover_active;
    uint64_t cover_sequence;
    uint64_t sleep_cover_sequence;

    /* In-process timers replacing background ack/resume shell loops. */
    bool ack_active;
    uint64_t ack_epoch;
    uint64_t ack_generation;
    pid_t ack_app_pid;
    uint64_t ack_deadline_ms;

    bool resume_active;
    uint64_t resume_epoch;
    uint64_t resume_generation;
    pid_t resume_app_pid;
    int resume_remaining;
    uint64_t resume_next_check_ms;
};

/* Time & basic utilities */
uint64_t monotonic_ms(void);
void sleep_ms(unsigned ms);
void sleep_us(unsigned us);
bool parse_u64_strict(const char *s, size_t len, uint64_t *out);
bool parse_pid_strict(const char *s, pid_t *out);
bool write_all_fd(int fd, const void *buf, size_t len);
bool read_all_bounded(int fd, char *buf, size_t cap, size_t *out_len);
bool mkdir_p(const char *path, mode_t mode);
bool join_path(char out[PATH_MAX], const char *base, const char *leaf);
bool resolve_readonly_us_path(const char *path, char out[PATH_MAX]);
bool find_in_path(const char *cmd, char out[PATH_MAX]);
void launcher_diag_mark(const struct launcher_state *st, const char *phase);

/* Process inspection */
bool read_proc_stat(pid_t pid, struct proc_stat_info *out);
bool owned_pid(pid_t pid, pid_t expected_parent);
bool signal_child(pid_t pid, pid_t expected_parent, int sig);
bool read_proc_birth(pid_t pid, uint64_t *birth);

/* Private lock-dir record I/O */
bool write_record_atomic(const struct launcher_state *st, const char *name, const char *value);
bool write_record_direct(const struct launcher_state *st, const char *name, const char *value);
bool read_record_line(const struct launcher_state *st, const char *name, char *buf, size_t cap);
bool matches_record(const struct launcher_state *st, const char *name, const char *expected);
void unlink_lock_record(const struct launcher_state *st, const char *name);

/* /var/local ext3 mirror & cold-start hot-page prefetcher */
bool prepare_var_local_app_cache(struct launcher_state *st, bool *reexec_needed);
void start_hot_pages_prefetch(struct launcher_state *st);
void reap_hot_pages_prefetch(struct launcher_state *st, bool force_kill);

/* Startup portrait mode check & bounded native reader */
bool startup_portrait_native_enabled(const struct launcher_state *st);
bool native_read_command(struct launcher_state *st, char *const argv[], bool portrait_native_mode);
void stop_native_read(struct launcher_state *st);
bool native_read_matches_str(const struct launcher_state *st, const char *expected);

/* Cover sleep & display management */
void configure_cover_sleep(struct launcher_state *st);
void clear_sleep_cover_records(struct launcher_state *st);
bool cover_sleep_can_own_display(const struct launcher_state *st);
bool sleep_cover_records_match(struct launcher_state *st, bool request_only);
bool retain_sleep_cover(struct launcher_state *st);
bool cover_wake_power_is_active(struct launcher_state *st);

void start_display_preprobes(struct launcher_state *st);
void stop_display_preprobes(struct launcher_state *st);
void take_display(struct launcher_state *st);
void release_display(struct launcher_state *st, bool redraw);
void stop_redraw(struct launcher_state *st);
void handoff_power_display(struct launcher_state *st);

/* Catalog notification */
void finish_catalog_notification(struct launcher_state *st);

#endif
