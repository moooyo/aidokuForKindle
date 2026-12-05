/* System, process, cache, bounded native-read, and display helpers for aidoku-launcher. */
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
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#include <sys/syscall.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

uint64_t monotonic_ms(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) return 0;
    return (uint64_t)ts.tv_sec * 1000ULL + (uint64_t)(ts.tv_nsec / 1000000L);
}

void sleep_us(unsigned us) {
    struct timespec ts = {
        .tv_sec = (time_t)(us / 1000000U),
        .tv_nsec = (long)((us % 1000000U) * 1000U),
    };
    while (nanosleep(&ts, &ts) < 0 && errno == EINTR) {}
}

void sleep_ms(unsigned ms) {
    sleep_us(ms * 1000U);
}

bool parse_u64_strict(const char *s, size_t len, uint64_t *out) {
    if (!s || len == 0 || len > 20) return false;
    if (len > 1 && s[0] == '0') return false;
    uint64_t v = 0;
    for (size_t i = 0; i < len; ++i) {
        if (s[i] < '0' || s[i] > '9') return false;
        uint64_t d = (uint64_t)(s[i] - '0');
        if (v > (UINT64_MAX - d) / 10ULL) return false;
        v = v * 10ULL + d;
    }
    *out = v;
    return true;
}

bool parse_pid_strict(const char *s, pid_t *out) {
    if (!s) return false;
    uint64_t v = 0;
    if (!parse_u64_strict(s, strlen(s), &v) || v <= 1 || v > (uint64_t)INT_MAX) return false;
    *out = (pid_t)v;
    return true;
}

bool write_all_fd(int fd, const void *buf, size_t len) {
    const unsigned char *p = (const unsigned char *)buf;
    while (len > 0) {
        ssize_t n = write(fd, p, len);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return false;
        p += (size_t)n;
        len -= (size_t)n;
    }
    return true;
}

bool read_all_bounded(int fd, char *buf, size_t cap, size_t *out_len) {
    size_t total = 0;
    while (total < cap) {
        ssize_t n = read(fd, buf + total, cap - total);
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) return false;
        if (n == 0) break;
        total += (size_t)n;
    }
    *out_len = total;
    return true;
}

bool mkdir_p(const char *path, mode_t mode) {
    char tmp[PATH_MAX];
    size_t len = strlen(path);
    if (len == 0 || len >= sizeof(tmp)) return false;
    memcpy(tmp, path, len + 1);
    for (char *p = tmp + 1; *p; ++p) {
        if (*p == '/') {
            *p = '\0';
            if (mkdir(tmp, mode) != 0 && errno != EEXIST) return false;
            *p = '/';
        }
    }
    if (mkdir(tmp, mode) != 0 && errno != EEXIST) return false;
    return true;
}

bool join_path(char out[PATH_MAX], const char *base, const char *leaf) {
    size_t blen = strlen(base);
    size_t llen = strlen(leaf);
    if (blen == 0 || blen + 1 + llen >= PATH_MAX) return false;
    memcpy(out, base, blen);
    out[blen] = '/';
    memcpy(out + blen + 1, leaf, llen + 1);
    return true;
}

/* Prefer Kindle's underlying kernel VFAT mount (/mnt/base-us) for read-only
 * startup probes under /mnt/us so cold launches avoid waking the user-space
 * fsp FUSE daemon before portrait/app startup. Never used for writes. */
bool resolve_readonly_us_path(const char *path, char out[PATH_MAX]) {
    if (strncmp(path, "/mnt/us/", 8) == 0) {
        static int base_us_ok = -1;
        if (base_us_ok < 0) {
            struct stat bs;
            base_us_ok = (lstat("/mnt/base-us", &bs) == 0 && S_ISDIR(bs.st_mode)) ? 1 : 0;
        }
        if (base_us_ok == 1) {
            int n = snprintf(out, PATH_MAX, "/mnt/base-us/%s", path + 8);
            if (n > 0 && (size_t)n < PATH_MAX) return true;
        }
    }
    size_t len = strlen(path);
    if (len >= PATH_MAX) return false;
    memcpy(out, path, len + 1);
    return true;
}

bool find_in_path(const char *cmd, char out[PATH_MAX]) {
    if (!cmd || !*cmd) return false;
    if (strchr(cmd, '/')) {
        if (access(cmd, X_OK) == 0) {
            if (out) snprintf(out, PATH_MAX, "%s", cmd);
            return true;
        }
        return false;
    }
    const char *path_env = getenv("PATH");
    if (!path_env || !*path_env) path_env = "/usr/sbin:/usr/bin:/sbin:/bin";
    const char *cur = path_env;
    while (*cur) {
        const char *sep = strchr(cur, ':');
        size_t dlen = sep ? (size_t)(sep - cur) : strlen(cur);
        char candidate[PATH_MAX];
        int n = (dlen == 0)
            ? snprintf(candidate, sizeof(candidate), "./%s", cmd)
            : snprintf(candidate, sizeof(candidate), "%.*s/%s", (int)dlen, cur, cmd);
        if (n > 0 && (size_t)n < sizeof(candidate)) {
            struct stat st;
            if (stat(candidate, &st) == 0 && S_ISREG(st.st_mode) && access(candidate, X_OK) == 0) {
                if (out) memcpy(out, candidate, (size_t)n + 1);
                return true;
            }
        }
        if (!sep) break;
        cur = sep + 1;
    }
    return false;
}

void launcher_diag_mark(const struct launcher_state *st, const char *phase) {
    if (!st->diag_enabled) return;
    int fd = open("/proc/uptime", O_RDONLY | O_CLOEXEC);
    if (fd < 0) return;
    char buf[128];
    size_t len = 0;
    bool ok = read_all_bounded(fd, buf, sizeof(buf) - 1, &len);
    close(fd);
    if (!ok || len == 0) return;
    buf[len] = '\0';
    char *sp = strchr(buf, ' ');
    if (sp) *sp = '\0';
    fprintf(stderr, "aidoku: launcher-diag v1 %s %s\n", phase, buf);
    fflush(stderr);
}

bool read_proc_stat(pid_t pid, struct proc_stat_info *out) {
    if (pid <= 1) return false;
    char path[64];
    snprintf(path, sizeof(path), "/proc/%ld/stat", (long)pid);
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return false;
    char buf[4096];
    size_t len = 0;
    bool ok = read_all_bounded(fd, buf, sizeof(buf) - 1, &len);
    close(fd);
    if (!ok || len == 0) return false;
    buf[len] = '\0';

    char prefix[32];
    int plen = snprintf(prefix, sizeof(prefix), "%ld (", (long)pid);
    if (plen <= 0 || (size_t)plen > len || memcmp(buf, prefix, (size_t)plen) != 0) return false;

    const char *split = NULL;
    for (size_t i = len; i >= 2; --i) {
        if (buf[i - 2] == ')' && buf[i - 1] == ' ') {
            split = buf + i;
            break;
        }
    }
    if (!split) return false;

    const char *tok[20];
    size_t tlen[20];
    size_t count = 0;
    const char *p = split;
    while (*p && count < 20) {
        while (*p == ' ' || *p == '\t' || *p == '\n' || *p == '\r') p++;
        if (!*p) break;
        const char *start = p;
        while (*p && *p != ' ' && *p != '\t' && *p != '\n' && *p != '\r') p++;
        tok[count] = start;
        tlen[count] = (size_t)(p - start);
        count++;
    }
    if (count < 20 || tlen[0] < 1) return false;
    uint64_t ppid = 0, pgrp = 0, sid = 0, birth = 0;
    if (!parse_u64_strict(tok[1], tlen[1], &ppid) ||
        !parse_u64_strict(tok[2], tlen[2], &pgrp) ||
        !parse_u64_strict(tok[3], tlen[3], &sid) ||
        !parse_u64_strict(tok[19], tlen[19], &birth))
        return false;
    out->state = tok[0][0];
    out->ppid = (pid_t)ppid;
    out->pgrp = (pid_t)pgrp;
    out->session = (pid_t)sid;
    out->birth = birth;
    return true;
}

bool owned_pid(pid_t pid, pid_t expected_parent) {
    struct proc_stat_info info;
    if (!read_proc_stat(pid, &info)) return false;
    if (info.ppid != expected_parent) return false;
    if (info.state == 'Z' || info.state == 'X' || info.state == 'x') return false;
    return kill(pid, 0) == 0;
}

bool signal_child(pid_t pid, pid_t expected_parent, int sig) {
    if (!owned_pid(pid, expected_parent)) return false;
    return kill(pid, sig) == 0;
}

bool read_proc_birth(pid_t pid, uint64_t *birth) {
    struct proc_stat_info info;
    if (!read_proc_stat(pid, &info)) return false;
    *birth = info.birth;
    return true;
}

bool write_record_atomic(const struct launcher_state *st, const char *name, const char *value) {
    char pending[128];
    int n = snprintf(pending, sizeof(pending), "%s.pending", name);
    if (n <= 0 || (size_t)n >= sizeof(pending)) return false;
    int fd = openat(st->lock_fd, pending, O_WRONLY | O_CREAT | O_TRUNC | O_NOFOLLOW | O_CLOEXEC, 0600);
    if (fd < 0) return false;
    size_t vlen = strlen(value);
    bool ok = write_all_fd(fd, value, vlen) && write_all_fd(fd, "\n", 1);
    if (close(fd) != 0) ok = false;
    if (!ok) {
        unlinkat(st->lock_fd, pending, 0);
        return false;
    }
    if (renameat(st->lock_fd, pending, st->lock_fd, name) != 0) {
        unlinkat(st->lock_fd, pending, 0);
        return false;
    }
    return true;
}

bool write_record_direct(const struct launcher_state *st, const char *name, const char *value) {
    int fd = openat(st->lock_fd, name, O_WRONLY | O_CREAT | O_TRUNC | O_NOFOLLOW | O_CLOEXEC, 0600);
    if (fd < 0) return false;
    size_t vlen = strlen(value);
    bool ok = write_all_fd(fd, value, vlen) && write_all_fd(fd, "\n", 1);
    if (close(fd) != 0) ok = false;
    return ok;
}

bool read_record_line(const struct launcher_state *st, const char *name, char *buf, size_t cap) {
    int fd = openat(st->lock_fd, name, O_RDONLY | O_NOFOLLOW | O_CLOEXEC);
    if (fd < 0) return false;
    struct stat s;
    if (fstat(fd, &s) != 0 || !S_ISREG(s.st_mode)) {
        close(fd);
        return false;
    }
    size_t len = 0;
    bool ok = read_all_bounded(fd, buf, cap - 1, &len);
    close(fd);
    if (!ok) return false;
    buf[len] = '\0';
    if (len > 0 && buf[len - 1] == '\n') buf[--len] = '\0';
    return strchr(buf, '\n') == NULL;
}

bool matches_record(const struct launcher_state *st, const char *name, const char *expected) {
    char buf[256];
    if (!read_record_line(st, name, buf, sizeof(buf))) return false;
    return strcmp(buf, expected) == 0;
}

void unlink_lock_record(const struct launcher_state *st, const char *name) {
    if (st->lock_fd < 0) return;
    unlinkat(st->lock_fd, name, 0);
    char pending[128];
    int n = snprintf(pending, sizeof(pending), "%s.pending", name);
    if (n > 0 && (size_t)n < sizeof(pending)) unlinkat(st->lock_fd, pending, 0);
}

/* ---- /var/local ext3 read-only executable mirror ---- */

static bool copy_file_exact(const char *src, const char *dst, mode_t mode, bool infer_exec_from_header) {
    int in_fd = open(src, O_RDONLY | O_CLOEXEC);
    if (in_fd < 0) return false;
    int out_fd = open(dst, O_WRONLY | O_CREAT | O_TRUNC | O_NOFOLLOW | O_CLOEXEC, mode & 0777);
    if (out_fd < 0) {
        close(in_fd);
        return false;
    }
    char buf[65536];
    bool ok = true;
    bool first_chunk = true;
    for (;;) {
        ssize_t n = read(in_fd, buf, sizeof(buf));
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) { ok = false; break; }
        if (n == 0) break;
        if (first_chunk) {
            first_chunk = false;
            if (infer_exec_from_header && (mode & 0111) == 0 &&
                ((n >= 4 && memcmp(buf, "\x7f" "ELF", 4) == 0) ||
                 (n >= 2 && buf[0] == '#' && buf[1] == '!'))) {
                mode = 0755;
            }
        }
        if (!write_all_fd(out_fd, buf, (size_t)n)) { ok = false; break; }
    }
    if (close(out_fd) != 0) ok = false;
    close(in_fd);
    if (ok) (void)chmod(dst, mode & 0777);
    return ok;
}

static void remove_tree_shallow(const char *dir_path) {
    DIR *d = opendir(dir_path);
    if (!d) return;
    struct dirent *ent;
    while ((ent = readdir(d)) != NULL) {
        if (strcmp(ent->d_name, ".") == 0 || strcmp(ent->d_name, "..") == 0) continue;
        char child[PATH_MAX];
        if (snprintf(child, sizeof(child), "%s/%s", dir_path, ent->d_name) < (int)sizeof(child))
            unlink(child);
    }
    closedir(d);
    rmdir(dir_path);
}

bool prepare_var_local_app_cache(struct launcher_state *st, bool *reexec_needed) {
    if (reexec_needed) *reexec_needed = false;
    const char *toggle = getenv("AIDOKU_VAR_LOCAL_CACHE");
    if (toggle && (strcmp(toggle, "0") == 0 || strcmp(toggle, "off") == 0 ||
                   strcmp(toggle, "false") == 0 || strcmp(toggle, "no") == 0))
        return false;

    const char *var_local_base = "/var/local";
    bool test_override = false;
#ifdef AIDOKU_NATIVE_LAUNCHER_TEST
    const char *test_vl = getenv("AIDOKU_TEST_VAR_LOCAL_ROOT");
    if (test_vl && *test_vl) {
        var_local_base = test_vl;
        test_override = true;
    }
#endif
    if (!test_override && strncmp(st->app_dir, "/mnt/us/", 8) != 0) return false;

    struct stat vl_st;
    if (lstat(var_local_base, &vl_st) != 0 || !S_ISDIR(vl_st.st_mode) || access(var_local_base, W_OK) != 0)
        return false;

    char src_dir[PATH_MAX];
#ifdef AIDOKU_NATIVE_LAUNCHER_TEST
    const char *test_src = getenv("AIDOKU_TEST_VAR_LOCAL_SRC_DIR");
    if (test_src && *test_src) {
        if (snprintf(src_dir, sizeof(src_dir), "%s", test_src) >= (int)sizeof(src_dir)) return false;
    } else
#endif
    if (!resolve_readonly_us_path(st->app_dir, src_dir)) return false;

    char p_aidoku[PATH_MAX], p_portrait[PATH_MAX], p_launcher[PATH_MAX];
    if (!join_path(p_aidoku, src_dir, "aidoku") ||
        !join_path(p_portrait, src_dir, "aidoku-startup-portrait") ||
        !join_path(p_launcher, src_dir, "aidoku-launcher"))
        return false;

    struct stat st_aidoku, st_portrait, st_launcher;
    if (stat(p_aidoku, &st_aidoku) != 0 || (!test_override && st_aidoku.st_dev == vl_st.st_dev) ||
        stat(p_portrait, &st_portrait) != 0) {
        if (strcmp(src_dir, st->app_dir) == 0) return false;
        /* Fallback to original /mnt/us path if /mnt/base-us did not resolve. */
        snprintf(src_dir, sizeof(src_dir), "%s", st->app_dir);
        if (!join_path(p_aidoku, src_dir, "aidoku") ||
            !join_path(p_portrait, src_dir, "aidoku-startup-portrait") ||
            !join_path(p_launcher, src_dir, "aidoku-launcher") ||
            stat(p_aidoku, &st_aidoku) != 0 || (!test_override && st_aidoku.st_dev == vl_st.st_dev) ||
            stat(p_portrait, &st_portrait) != 0)
            return false;
    }
    bool has_launcher = (stat(p_launcher, &st_launcher) == 0 && S_ISREG(st_launcher.st_mode));

    /* Quantize mtime to FAT32 2-second granularity so drop_caches/reboot stays hit. */
    char src_stamp[192];
    if (has_launcher) {
        snprintf(src_stamp, sizeof(src_stamp), "%lld:%lld|%lld:%lld|%lld:%lld",
                 (long long)st_aidoku.st_size, (long long)(st_aidoku.st_mtime / 2),
                 (long long)st_portrait.st_size, (long long)(st_portrait.st_mtime / 2),
                 (long long)st_launcher.st_size, (long long)(st_launcher.st_mtime / 2));
    } else {
        snprintf(src_stamp, sizeof(src_stamp), "%lld:%lld|%lld:%lld",
                 (long long)st_aidoku.st_size, (long long)(st_aidoku.st_mtime / 2),
                 (long long)st_portrait.st_size, (long long)(st_portrait.st_mtime / 2));
    }

    char cache_root[PATH_MAX], cache_app[PATH_MAX], cache_stamp[PATH_MAX], cache_aidoku[PATH_MAX];
    if (!join_path(cache_root, var_local_base, "aidoku-app-cache") ||
        !join_path(cache_app, cache_root, "app") ||
        !join_path(cache_stamp, cache_root, "stamp") ||
        !join_path(cache_aidoku, cache_app, "aidoku"))
        return false;

    struct stat root_st, app_st;
    if (lstat(cache_root, &root_st) == 0 && S_ISLNK(root_st.st_mode)) return false;

    if (lstat(cache_app, &app_st) == 0 && S_ISDIR(app_st.st_mode) &&
        access(cache_aidoku, X_OK) == 0) {
        int sfd = open(cache_stamp, O_RDONLY | O_NOFOLLOW | O_CLOEXEC);
        if (sfd >= 0) {
            char cached[192];
            size_t clen = 0;
            bool rok = read_all_bounded(sfd, cached, sizeof(cached) - 1, &clen);
            close(sfd);
            if (rok) {
                cached[clen] = '\0';
                while (clen > 0 && (cached[clen - 1] == '\n' || cached[clen - 1] == '\r'))
                    cached[--clen] = '\0';
                if (strcmp(cached, src_stamp) == 0) {
                    snprintf(st->app_dir, sizeof(st->app_dir), "%s", cache_app);
                    snprintf(st->cache_root, sizeof(st->cache_root), "%s", cache_root);
                    snprintf(st->cache_stamp, sizeof(st->cache_stamp), "%s", src_stamp);
                    return true;
                }
            }
        }
    }

    if (!test_override) {
        struct statvfs vfs;
        if (statvfs(var_local_base, &vfs) != 0) return false;
        unsigned long long avail = (unsigned long long)vfs.f_bavail * (unsigned long long)vfs.f_frsize;
        if (avail < VAR_LOCAL_MIN_FREE_BYTES) return false;
    }

    if (mkdir(cache_root, 0700) != 0 && errno != EEXIST) return false;
    (void)chmod(cache_root, 0700);

    char pending_dir[PATH_MAX], pending_stamp[PATH_MAX], old_dir[PATH_MAX];
    if (snprintf(pending_dir, sizeof(pending_dir), "%s/app.pending.%ld", cache_root, (long)getpid()) >= (int)sizeof(pending_dir) ||
        snprintf(pending_stamp, sizeof(pending_stamp), "%s/stamp.pending.%ld", cache_root, (long)getpid()) >= (int)sizeof(pending_stamp) ||
        !join_path(old_dir, cache_root, "app.old"))
        return false;
    remove_tree_shallow(pending_dir);
    unlink(pending_stamp);

    if (mkdir(pending_dir, 0755) != 0) return false;
    DIR *src_d = opendir(src_dir);
    if (!src_d) {
        remove_tree_shallow(pending_dir);
        return false;
    }
    bool copy_ok = true;
    struct dirent *ent;
    while ((ent = readdir(src_d)) != NULL) {
        if (strcmp(ent->d_name, ".") == 0 || strcmp(ent->d_name, "..") == 0) continue;
        char sfile[PATH_MAX], dfile[PATH_MAX];
        if (!join_path(sfile, src_dir, ent->d_name) ||
            !join_path(dfile, pending_dir, ent->d_name)) {
            copy_ok = false;
            break;
        }
        struct stat est;
        if (lstat(sfile, &est) != 0 || !S_ISREG(est.st_mode)) continue;
        /* /mnt/base-us VFAT mounts strip POSIX execute bits (fmask=0111), so
         * infer 0755 from ELF or shebang headers when mirroring binaries. */
        mode_t mode = (est.st_mode & 0111) ? 0755 : 0644;
        if (!copy_file_exact(sfile, dfile, mode, true)) {
            copy_ok = false;
            break;
        }
    }
    closedir(src_d);

    if (copy_ok) {
        char pending_aidoku[PATH_MAX];
        if (!join_path(pending_aidoku, pending_dir, "aidoku") ||
            access(pending_aidoku, X_OK) != 0) {
            copy_ok = false;
        }
    }

    if (copy_ok) {
        int sfd = open(pending_stamp, O_WRONLY | O_CREAT | O_TRUNC | O_NOFOLLOW | O_CLOEXEC, 0600);
        if (sfd < 0) {
            copy_ok = false;
        } else {
            copy_ok = write_all_fd(sfd, src_stamp, strlen(src_stamp)) && write_all_fd(sfd, "\n", 1);
            if (close(sfd) != 0) copy_ok = false;
        }
    }
    if (!copy_ok) {
        remove_tree_shallow(pending_dir);
        unlink(pending_stamp);
        return false;
    }

    remove_tree_shallow(old_dir);
    if (lstat(cache_app, &app_st) == 0) (void)rename(cache_app, old_dir);
    if (rename(pending_dir, cache_app) == 0 && rename(pending_stamp, cache_stamp) == 0) {
        remove_tree_shallow(old_dir);
        snprintf(st->app_dir, sizeof(st->app_dir), "%s", cache_app);
        snprintf(st->cache_root, sizeof(st->cache_root), "%s", cache_root);
        snprintf(st->cache_stamp, sizeof(st->cache_stamp), "%s", src_stamp);
        if (reexec_needed && has_launcher) {
            char self_exe[PATH_MAX];
            ssize_t sl = readlink("/proc/self/exe", self_exe, sizeof(self_exe) - 1);
            if (sl > 0) {
                self_exe[sl] = '\0';
                if (strncmp(self_exe, cache_root, strlen(cache_root)) == 0)
                    *reexec_needed = true;
            }
        }
        return true;
    }
    remove_tree_shallow(pending_dir);
    unlink(pending_stamp);
    return false;
}

/* ---- Self-learning mincore(2) cold-start hot-page prefetcher ---- */

#define HOT_PAGES_MAX_RANGES 512
#define HOT_PAGES_MAX_FILE_BYTES 32768
#define HOT_PAGES_MAX_TOTAL_BYTES (12ULL * 1024ULL * 1024ULL)
#define HOT_PAGES_PREFETCH_MERGE_GAP (32ULL * 1024ULL)
#define HOT_PAGES_DB_MAX_BYTES (4ULL * 1024ULL * 1024ULL)
#define HOT_PAGES_HELPER_MAX_BYTES (512ULL * 1024ULL)
#define HOT_PAGES_IOPRIO_CLASS_SHIFT 13
#define HOT_PAGES_IOPRIO_WHO_PROCESS 1
#define HOT_PAGES_IOPRIO_CLASS_RT 1
#define HOT_PAGES_IOPRIO_CLASS_BE 2
#define HOT_PAGES_IOPRIO_VALUE(cls, data) (((cls) << HOT_PAGES_IOPRIO_CLASS_SHIFT) | (data))

struct hot_range {
    uint64_t off;
    uint64_t len;
};

static bool parse_hex_u64_strict(const char *s, size_t len, uint64_t *out) {
    if (len == 0 || len > 16) return false;
    uint64_t v = 0;
    for (size_t i = 0; i < len; ++i) {
        char c = s[i];
        uint64_t d;
        if (c >= '0' && c <= '9') d = (uint64_t)(c - '0');
        else if (c >= 'a' && c <= 'f') d = (uint64_t)(c - 'a' + 10);
        else if (c >= 'A' && c <= 'F') d = (uint64_t)(c - 'A' + 10);
        else return false;
        v = (v << 4) | d;
    }
    *out = v;
    return true;
}

static bool sample_pages_resident(int fd, uint64_t file_size,
                                  const struct hot_range *ranges, size_t count) {
    if (count == 0) return true;
    size_t indices[4] = {0, count / 3, (2 * count) / 3, count - 1};
    for (int i = 0; i < 4; ++i) {
        uint64_t page_off = ranges[indices[i]].off & ~4095ULL;
        if (page_off >= file_size) continue;
        size_t map_len = (file_size - page_off < 4096ULL) ? (size_t)(file_size - page_off) : 4096U;
        void *m = mmap(NULL, map_len, PROT_READ, MAP_SHARED, fd, (off_t)page_off);
        if (m == MAP_FAILED) return false;
        unsigned char vec = 0;
        int rc = mincore(m, map_len, &vec);
        munmap(m, map_len);
        if (rc != 0 || !(vec & 1)) return false;
    }
    return true;
}

static size_t coalesce_hot_ranges(struct hot_range *ranges, size_t count,
                                  uint64_t merge_gap, uint64_t max_total_bytes) {
    if (count <= 1) return count;
    uint64_t total_bytes = 0;
    for (size_t i = 0; i < count; ++i) total_bytes += ranges[i].len;
    size_t out = 1;
    for (size_t i = 1; i < count; ++i) {
        struct hot_range *prev = &ranges[out - 1];
        uint64_t prev_end = prev->off + prev->len;
        if (ranges[i].off >= prev_end) {
            uint64_t gap = ranges[i].off - prev_end;
            if (gap <= merge_gap && gap <= max_total_bytes - total_bytes) {
                prev->len += gap + ranges[i].len;
                total_bytes += gap;
                continue;
            }
        }
        ranges[out++] = ranges[i];
    }
    return out;
}

static bool sample_prefix_resident(int fd, uint64_t file_size) {
    if (file_size == 0) return true;
    size_t map_len = (file_size < 4096ULL) ? (size_t)file_size : 4096U;
    void *m = mmap(NULL, map_len, PROT_READ, MAP_SHARED, fd, 0);
    if (m == MAP_FAILED) return false;
    unsigned char vec = 0;
    int rc = mincore(m, map_len, &vec);
    munmap(m, map_len);
    return (rc == 0 && (vec & 1) != 0);
}

static void prefetch_fd_prefix(int fd, uint64_t limit, char *buf, size_t bufsz) {
    uint64_t off = 0;
    uint64_t rem = limit;
    while (rem > 0) {
        size_t chunk = (rem > bufsz) ? bufsz : (size_t)rem;
        ssize_t n = pread(fd, buf, chunk, (off_t)off);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) break;
        off += (uint64_t)n;
        rem -= (uint64_t)n;
    }
}

static int open_prefetch_db(const struct launcher_state *st, uint64_t *out_limit) {
    *out_limit = 0;
    if (!st->data_dir[0]) return -1;
    char db_path[PATH_MAX];
    if (!join_path(db_path, st->data_dir, "library.sqlite3")) return -1;
    int fd = open(db_path, O_RDONLY | O_NOFOLLOW | O_CLOEXEC);
    if (fd < 0) return -1;
    struct stat dst;
    if (fstat(fd, &dst) != 0 || !S_ISREG(dst.st_mode) || dst.st_size <= 0) {
        close(fd);
        return -1;
    }
    uint64_t sz = (uint64_t)dst.st_size;
    *out_limit = (sz > HOT_PAGES_DB_MAX_BYTES) ? HOT_PAGES_DB_MAX_BYTES : sz;
    return fd;
}

void start_hot_pages_prefetch(struct launcher_state *st) {
    unsetenv("AIDOKU_HOT_PAGES_PATH");
    unsetenv("AIDOKU_HOT_PAGES_STAMP");
    unsetenv("AIDOKU_HOT_PAGES_RECORDED_FLAGS");

    const char *toggle = getenv("AIDOKU_HOT_PAGES_PREFETCH");
    if (toggle && (strcmp(toggle, "0") == 0 || strcmp(toggle, "off") == 0 ||
                   strcmp(toggle, "false") == 0 || strcmp(toggle, "no") == 0))
        return;

    char hot_path[PATH_MAX], aidoku_path[PATH_MAX];
    bool have_cache = st->cache_root[0] && st->cache_stamp[0] &&
                      join_path(hot_path, st->cache_root, "hot-pages.v1") &&
                      join_path(aidoku_path, st->app_dir, "aidoku");

    struct hot_range ranges[HOT_PAGES_MAX_RANGES];
    size_t range_count = 0;
    bool valid = false;
    int recorded_flags = 0;
    uint64_t aidoku_size = 0;

    if (have_cache) {
        struct stat ast;
        if (stat(aidoku_path, &ast) == 0 && S_ISREG(ast.st_mode) && ast.st_size > 0) {
            aidoku_size = (uint64_t)ast.st_size;
            int hfd = open(hot_path, O_RDONLY | O_NOFOLLOW | O_CLOEXEC);
            if (hfd >= 0) {
                struct stat hst;
                if (fstat(hfd, &hst) == 0 && S_ISREG(hst.st_mode) && hst.st_size > 0 && hst.st_size <= HOT_PAGES_MAX_FILE_BYTES) {
                    char *buf = malloc(HOT_PAGES_MAX_FILE_BYTES + 1);
                    size_t len = 0;
                    if (buf && read_all_bounded(hfd, buf, HOT_PAGES_MAX_FILE_BYTES, &len)) {
                        buf[len] = '\0';
                        char *nl = strchr(buf, '\n');
                        if (nl) {
                            *nl = '\0';
                            /* Header: "v1 <stamp> <size> <0..3>" */
                            if (strncmp(buf, "v1 ", 3) == 0) {
                                char *p_stamp = buf + 3;
                                char *sp1 = strchr(p_stamp, ' ');
                                if (sp1) {
                                    *sp1 = '\0';
                                    char *p_size = sp1 + 1;
                                    char *sp2 = strchr(p_size, ' ');
                                    if (sp2) {
                                        *sp2 = '\0';
                                        char *p_flags = sp2 + 1;
                                        uint64_t parsed_size = 0;
                                        if (strcmp(p_stamp, st->cache_stamp) == 0 &&
                                            parse_u64_strict(p_size, strlen(p_size), &parsed_size) &&
                                            parsed_size == aidoku_size &&
                                            p_flags[0] >= '0' && p_flags[0] <= '3' && p_flags[1] == '\0') {
                                            recorded_flags = p_flags[0] - '0';
                                            bool ok = true;
                                            uint64_t total_bytes = 0;
                                            char *cur = nl + 1;
                                            while (*cur) {
                                                char *line_end = strchr(cur, '\n');
                                                if (line_end) *line_end = '\0';
                                                if (*cur != '\0') {
                                                    if (range_count >= HOT_PAGES_MAX_RANGES) { ok = false; break; }
                                                    char *sep = strchr(cur, ' ');
                                                    uint64_t roff = 0, rlen = 0;
                                                    if (!sep ||
                                                        !parse_hex_u64_strict(cur, (size_t)(sep - cur), &roff) ||
                                                        !parse_hex_u64_strict(sep + 1, strlen(sep + 1), &rlen) ||
                                                        rlen == 0 || roff >= aidoku_size ||
                                                        rlen > aidoku_size - roff ||
                                                        rlen > HOT_PAGES_MAX_TOTAL_BYTES - total_bytes) {
                                                        ok = false;
                                                        break;
                                                    }
                                                    ranges[range_count].off = roff;
                                                    ranges[range_count].len = rlen;
                                                    range_count++;
                                                    total_bytes += rlen;
                                                }
                                                if (!line_end) break;
                                                cur = line_end + 1;
                                            }
                                            valid = ok && (range_count > 0);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    free(buf);
                }
                close(hfd);
            }
        } else {
            have_cache = false;
        }
    }

    int afd = -1;
    if (valid) {
        afd = open(aidoku_path, O_RDONLY | O_CLOEXEC);
        if (afd < 0) {
            valid = false;
        } else if (sample_pages_resident(afd, aidoku_size, ranges, range_count)) {
            /* Skip prefetch AND upgrade recording on warm starts where hot pages are
             * already in RAM so deferred fonts/decoders from prior runs never pollute
             * hot-pages.v1. */
            close(afd);
            return;
        }
    }

    if (have_cache) {
        if (!valid) {
            setenv("AIDOKU_HOT_PAGES_PATH", hot_path, 1);
            setenv("AIDOKU_HOT_PAGES_STAMP", st->cache_stamp, 1);
        } else if (recorded_flags < 3) {
            char flags_buf[4];
            snprintf(flags_buf, sizeof(flags_buf), "%d", recorded_flags);
            setenv("AIDOKU_HOT_PAGES_PATH", hot_path, 1);
            setenv("AIDOKU_HOT_PAGES_STAMP", st->cache_stamp, 1);
            setenv("AIDOKU_HOT_PAGES_RECORDED_FLAGS", flags_buf, 1);
        }
    }

    uint64_t db_limit = 0;
    int dbfd = open_prefetch_db(st, &db_limit);
    if (dbfd >= 0 && !valid && sample_prefix_resident(dbfd, db_limit)) {
        close(dbfd);
        dbfd = -1;
    }

    if (afd < 0 && dbfd < 0) return;

    if (afd >= 0 && range_count > 1) {
        /* Bridge <=32 KiB gaps at read time so upgraded hot-pages.v1 profiles
         * issue fewer sequential eMMC DMA bursts without bloating the recorded file. */
        range_count = coalesce_hot_ranges(ranges, range_count,
                                          HOT_PAGES_PREFETCH_MERGE_GAP,
                                          HOT_PAGES_MAX_TOTAL_BYTES);
    }

    int pfd = -1;
    uint64_t p_limit = 0;
    char portrait_path[PATH_MAX];
    if (join_path(portrait_path, st->app_dir, "aidoku-startup-portrait")) {
        pfd = open(portrait_path, O_RDONLY | O_NOFOLLOW | O_CLOEXEC);
        if (pfd >= 0) {
            struct stat pst;
            if (fstat(pfd, &pst) == 0 && S_ISREG(pst.st_mode) && pst.st_size > 0) {
                uint64_t sz = (uint64_t)pst.st_size;
                p_limit = (sz > HOT_PAGES_HELPER_MAX_BYTES) ? HOT_PAGES_HELPER_MAX_BYTES : sz;
            } else {
                close(pfd);
                pfd = -1;
            }
        }
    }

    pid_t pid = fork();
    if (pid == 0) {
        if (st->event_fd >= 0) close(st->event_fd);
        if (st->lock_fd >= 0) close(st->lock_fd);
        if (st->sig_pipe[0] >= 0) close(st->sig_pipe[0]);
        if (st->sig_pipe[1] >= 0) close(st->sig_pipe[1]);
#ifdef SYS_ioprio_set
        /* Keep bulk sequential eMMC DMA reads ahead of 4 KiB CFQ ping-pong;
         * fall back silently to BE/0 or default priority when unprivileged. */
        if (syscall(SYS_ioprio_set, HOT_PAGES_IOPRIO_WHO_PROCESS, 0,
                    HOT_PAGES_IOPRIO_VALUE(HOT_PAGES_IOPRIO_CLASS_RT, 0)) != 0) {
            (void)syscall(SYS_ioprio_set, HOT_PAGES_IOPRIO_WHO_PROCESS, 0,
                          HOT_PAGES_IOPRIO_VALUE(HOT_PAGES_IOPRIO_CLASS_BE, 0));
        }
#endif
        const size_t bufsz = 512U * 1024U;
        char *buf = malloc(bufsz);
        if (buf) {
            if (pfd >= 0) {
                prefetch_fd_prefix(pfd, p_limit, buf, bufsz);
            }
            if (dbfd >= 0) {
                prefetch_fd_prefix(dbfd, db_limit, buf, bufsz);
            }
            if (afd >= 0) {
                for (size_t i = 0; i < range_count; ++i) {
                    uint64_t off = ranges[i].off;
                    uint64_t rem = ranges[i].len;
                    while (rem > 0) {
                        size_t chunk = (rem > bufsz) ? bufsz : (size_t)rem;
                        ssize_t n = pread(afd, buf, chunk, (off_t)off);
                        if (n < 0 && errno == EINTR) continue;
                        if (n <= 0) break;
                        off += (uint64_t)n;
                        rem -= (uint64_t)n;
                    }
                }
            }
            free(buf);
        }
        if (pfd >= 0) close(pfd);
        if (dbfd >= 0) close(dbfd);
        if (afd >= 0) close(afd);
        _exit(0);
    }
    if (pfd >= 0) close(pfd);
    if (dbfd >= 0) close(dbfd);
    if (afd >= 0) close(afd);
    if (pid > 0) st->prefetch_pid = pid;
}

void reap_hot_pages_prefetch(struct launcher_state *st, bool force_kill) {
    if (st->prefetch_pid <= 1) return;
    int status = 0;
    if (!force_kill) {
        pid_t r = waitpid(st->prefetch_pid, &status, WNOHANG);
        if (r == st->prefetch_pid || (r < 0 && errno == ECHILD))
            st->prefetch_pid = 0;
        return;
    }
    (void)kill(st->prefetch_pid, SIGKILL);
    while (waitpid(st->prefetch_pid, &status, 0) < 0 && errno == EINTR) {}
    st->prefetch_pid = 0;
}

/* ---- Startup portrait option check ---- */

bool startup_portrait_native_enabled(const struct launcher_state *st) {
    char helper[PATH_MAX];
    if (snprintf(helper, sizeof(helper), "%s/aidoku-startup-portrait", st->app_dir) >= (int)sizeof(helper))
        return false;
    if (access(helper, X_OK) != 0) return false;

    const char *env = getenv("AIDOKU_STARTUP_PORTRAIT");
    if (env && *env) return strcmp(env, "native") == 0;

    char raw_opt_path[PATH_MAX], opt_path[PATH_MAX];
    if (!join_path(raw_opt_path, st->data_dir, "startup-options") ||
        !resolve_readonly_us_path(raw_opt_path, opt_path))
        return true;
    struct stat os;
    if (lstat(opt_path, &os) != 0 || !S_ISREG(os.st_mode)) return true;
    if (os.st_size == 0) return true;
    if (os.st_size > 1024) return true;

    int fd = open(opt_path, O_RDONLY | O_NOFOLLOW | O_CLOEXEC);
    if (fd < 0) return true;
    char buf[1025];
    size_t len = 0;
    bool rok = read_all_bounded(fd, buf, sizeof(buf), &len);
    close(fd);
    if (!rok || len > 1024) return true;

    int matches = 0;
    bool shell = false;
    size_t pos = 0;
    while (pos <= len) {
        size_t start = pos;
        while (pos < len && buf[pos] != '\n') {
            unsigned char c = (unsigned char)buf[pos];
            if (c < 32 || c > 126) return true; /* Malformed -> default native */
            pos++;
        }
        size_t llen = pos - start;
        if (llen >= 9 && memcmp(buf + start, "portrait=", 9) == 0) {
            matches++;
            shell = (llen == 14 && memcmp(buf + start, "portrait=shell", 14) == 0);
        }
        if (pos == len) break;
        pos++;
    }
    return !(matches == 1 && shell);
}

/* ---- Bounded private native_read_command ---- */

static volatile sig_atomic_t legacy_group_id = 0;

static void legacy_stop_group(int signo) {
    (void)signo;
    pid_t g = (pid_t)legacy_group_id;
    if (g > 1 && getpgrp() == g && getsid(0) == g) (void)kill(0, SIGKILL);
    _exit(1);
}

static void run_legacy_reader_child(const struct launcher_state *st, uint64_t seq, char *const argv[]) {
    pid_t self = getpid();
    if (setsid() != self) _exit(1);
    legacy_group_id = self;

    struct sigaction sa = {.sa_handler = legacy_stop_group};
    sigemptyset(&sa.sa_mask);
    sigaction(SIGTERM, &sa, NULL);
    sigaction(SIGINT, &sa, NULL);
    sigaction(SIGHUP, &sa, NULL);
    sigaction(SIGALRM, &sa, NULL);
    signal(SIGPIPE, SIG_IGN);
    if (prctl(PR_SET_PDEATHSIG, SIGTERM) < 0 || getppid() != st->root_pid) legacy_stop_group(0);
    alarm(2);

    char expected_go[128];
    snprintf(expected_go, sizeof(expected_go), "%ld:%" PRIu64 ":%s", (long)self, seq, st->nonce);
    for (;;) {
        char got[160];
        if (read_record_line(st, "native-read-go", got, sizeof(got)) &&
            strcmp(got, expected_go) == 0)
            break;
        sleep_us(500);
    }

    int pfd[2];
    if (pipe2(pfd, O_CLOEXEC) != 0) legacy_stop_group(0);
    pid_t child = fork();
    if (child < 0) legacy_stop_group(0);
    if (child == 0) {
        dup2(pfd[1], STDOUT_FILENO);
        int devnull = open("/dev/null", O_WRONLY);
        if (devnull >= 0) {
            dup2(devnull, STDERR_FILENO);
            if (devnull > 2) close(devnull);
        }
        close(pfd[0]);
        close(pfd[1]);
        execvp(argv[0], argv);
        _exit(127);
    }
    close(pfd[1]);

    unsigned char out[MAX_NATIVE_READ_BYTES];
    size_t used = 0;
    while (used < sizeof(out)) {
        ssize_t n = read(pfd[0], out + used, sizeof(out) - used);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) break;
        used += (size_t)n;
    }
    close(pfd[0]);

    int wstatus = 0;
    while (waitpid(child, &wstatus, 0) < 0 && errno == EINTR) {}
    int cmd_ok = (WIFEXITED(wstatus) && WEXITSTATUS(wstatus) == 0) ? 0 : 1;

    int ofd = openat(st->lock_fd, "native-read-output",
                     O_WRONLY | O_CREAT | O_TRUNC | O_NOFOLLOW | O_CLOEXEC, 0600);
    if (ofd < 0 || !write_all_fd(ofd, out, used) || close(ofd) != 0) cmd_ok = 1;

    char done[128];
    snprintf(done, sizeof(done), "%" PRIu64 ":%s:%d", seq, st->nonce, cmd_ok);
    (void)write_record_atomic(st, "native-read-done", done);
    for (;;) pause();
}

static bool native_read_is_owned(const struct launcher_state *st, struct proc_stat_info *out) {
    if (st->native_read_pid <= 1 || st->native_read_birth == 0) return false;
    struct proc_stat_info info;
    if (!read_proc_stat(st->native_read_pid, &info)) return false;
    if (info.ppid != st->root_pid || info.birth != st->native_read_birth) return false;
    if (out) *out = info;
    return true;
}

void stop_native_read(struct launcher_state *st) {
    struct proc_stat_info info;
    if (native_read_is_owned(st, &info)) {
        if (info.pgrp == st->native_read_pid && info.session == st->native_read_pid) {
            (void)kill(-st->native_read_pid, SIGKILL);
        } else {
            (void)kill(st->native_read_pid, SIGKILL);
        }
    }
    if (st->native_read_pid > 1) {
        int status = 0;
        uint64_t deadline = monotonic_ms() + 1000ULL;
        int fast = 20;
        while (waitpid(st->native_read_pid, &status, WNOHANG) == 0) {
            if (monotonic_ms() >= deadline) break;
            if (fast > 0) {
                sleep_us(200);
                fast--;
            } else {
                sleep_us(1000);
            }
        }
        (void)waitpid(st->native_read_pid, &status, WNOHANG);
    }
    st->native_read_pid = 0;
    st->native_read_birth = 0;
    st->native_read_state = '\0';
    unlink_lock_record(st, "native-read-done");
    unlink_lock_record(st, "native-read-command");
    unlink_lock_record(st, "native-read-go");
}

static void scan_awesome_pids(struct launcher_state *st);

bool native_read_command(struct launcher_state *st, char *const argv[], bool portrait_native_mode) {
    if (st->native_read_seq > 0) {
        unlink_lock_record(st, "native-read-output");
        unlink_lock_record(st, "native-read-done");
        unlink_lock_record(st, "native-read-command");
        unlink_lock_record(st, "native-read-go");
    }
    st->native_read_seq++;
    st->native_read_is_portrait_native = portrait_native_mode;
    st->native_read_len = 0;

    pid_t pid = fork();
    if (pid < 0) return false;
    if (pid == 0) {
        if (portrait_native_mode) {
            int ofd = openat(st->lock_fd, "native-read-output",
                             O_WRONLY | O_CREAT | O_TRUNC | O_NOFOLLOW | O_CLOEXEC, 0600);
            if (ofd < 0) _exit(1);
            dup2(ofd, STDOUT_FILENO);
            close(ofd);
            int devnull = open("/dev/null", O_WRONLY);
            if (devnull >= 0) {
                dup2(devnull, STDERR_FILENO);
                if (devnull > 2) close(devnull);
            }
            execv(argv[0], argv);
            _exit(127);
        } else {
            run_legacy_reader_child(st, st->native_read_seq, argv);
            _exit(1);
        }
    }

    st->native_read_pid = pid;
    st->native_read_birth = 0;
    st->native_read_state = '\0';

    bool released = false;
    bool scanned_wm = false;
    bool ok = false;
    char expected_done[128];
    snprintf(expected_done, sizeof(expected_done), "%" PRIu64 ":%s:0", st->native_read_seq, st->nonce);
    uint64_t deadline = monotonic_ms() + 2000ULL;

    while (monotonic_ms() < deadline) {
        struct proc_stat_info info;
        if (!read_proc_stat(pid, &info)) break;
        if (st->native_read_birth == 0 && info.ppid == st->root_pid)
            st->native_read_birth = info.birth;
        st->native_read_state = info.state;
        if (info.state == 'Z' || info.state == 'X' || info.state == 'x') break;

        if (st->native_read_birth != 0 && info.ppid == st->root_pid &&
            info.birth == st->native_read_birth &&
            info.pgrp == pid && info.session == pid) {
            if (!released) {
                char go_val[128];
                snprintf(go_val, sizeof(go_val), "%ld:%" PRIu64 ":%s",
                         (long)pid, st->native_read_seq, st->nonce);
                if (!write_record_atomic(st, "native-read-go", go_val)) break;
                released = true;
            }
            if (!scanned_wm) {
                /* Overlap read-only /proc scan for awesome and imports dir check
                 * with portrait calibration so neither sits on the serial pre-app path. */
                if (portrait_native_mode) scan_awesome_pids(st);
                char imports_dir[PATH_MAX];
                struct stat ids;
                if (join_path(imports_dir, st->data_dir, "imports") &&
                    (stat(imports_dir, &ids) != 0 || !S_ISDIR(ids.st_mode))) {
                    (void)mkdir_p(imports_dir, 0700);
                }
                scanned_wm = true;
            }
            char done_line[160];
            if (read_record_line(st, "native-read-done", done_line, sizeof(done_line))) {
                if (strcmp(done_line, expected_done) == 0) ok = true;
                break;
            }
        }
        sleep_us(released ? 1000U : 500U);
    }

    stop_native_read(st);
    if (!ok) return false;

    int ofd = openat(st->lock_fd, "native-read-output", O_RDONLY | O_NOFOLLOW | O_CLOEXEC);
    if (ofd < 0) return false;
    size_t got = 0;
    bool rok = read_all_bounded(ofd, (char *)st->native_read_buf, sizeof(st->native_read_buf), &got);
    close(ofd);
    if (!rok) return false;
    st->native_read_len = got;
    return true;
}

bool native_read_matches_str(const struct launcher_state *st, const char *expected) {
    size_t elen = strlen(expected);
    return st->native_read_len == elen && memcmp(st->native_read_buf, expected, elen) == 0;
}

/* ---- Display pre-probes, takeover, and release ---- */

static int run_capture_cmd(char *const argv[], char *buf, size_t cap, int timeout_ms) {
    int pfd[2];
    if (pipe2(pfd, O_CLOEXEC) != 0) return -1;
    pid_t pid = fork();
    if (pid < 0) {
        close(pfd[0]);
        close(pfd[1]);
        return -1;
    }
    if (pid == 0) {
        dup2(pfd[1], STDOUT_FILENO);
        int devnull = open("/dev/null", O_WRONLY);
        if (devnull >= 0) {
            dup2(devnull, STDERR_FILENO);
            if (devnull > 2) close(devnull);
        }
        close(pfd[0]);
        close(pfd[1]);
        execvp(argv[0], argv);
        _exit(127);
    }
    close(pfd[1]);

    size_t used = 0;
    uint64_t deadline = monotonic_ms() + (uint64_t)timeout_ms;
    while (used + 1 < cap) {
        uint64_t now = monotonic_ms();
        if (now >= deadline) break;
        struct pollfd p = {.fd = pfd[0], .events = POLLIN};
        int r = poll(&p, 1, (int)(deadline - now));
        if (r < 0 && errno == EINTR) continue;
        if (r <= 0) break;
        ssize_t n = read(pfd[0], buf + used, cap - 1 - used);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) break;
        used += (size_t)n;
    }
    buf[used] = '\0';
    close(pfd[0]);

    int status = 0;
    int fast = 20;
    while (waitpid(pid, &status, WNOHANG) == 0) {
        if (monotonic_ms() >= deadline) {
            (void)kill(pid, SIGKILL);
            (void)waitpid(pid, &status, 0);
            return -1;
        }
        if (fast > 0) {
            sleep_us(200);
            fast--;
        } else {
            sleep_ms(5);
        }
    }
    return (WIFEXITED(status)) ? WEXITSTATUS(status) : -1;
}

static bool has_upstart_statusbar_tools(void) {
    return find_in_path("status", NULL) && find_in_path("stop", NULL) && find_in_path("start", NULL);
}

void start_display_preprobes(struct launcher_state *st) {
    if (st->statusbar_probe_pid <= 0 && has_upstart_statusbar_tools()) {
        int pfd[2];
        if (pipe2(pfd, O_CLOEXEC) == 0) {
            pid_t pid = fork();
            if (pid == 0) {
                dup2(pfd[1], STDOUT_FILENO);
                int devnull = open("/dev/null", O_WRONLY);
                if (devnull >= 0) {
                    dup2(devnull, STDERR_FILENO);
                    if (devnull > 2) close(devnull);
                }
                close(pfd[0]);
                close(pfd[1]);
                char *args[] = {"status", "statusbar", NULL};
                execvp("status", args);
                _exit(127);
            }
            close(pfd[1]);
            if (pid > 0) {
                st->statusbar_probe_pid = pid;
                st->statusbar_probe_fd = pfd[0];
            } else {
                close(pfd[0]);
            }
        }
    }
}

void stop_display_preprobes(struct launcher_state *st) {
    if (st->statusbar_probe_pid > 0) {
        (void)kill(st->statusbar_probe_pid, SIGTERM);
        int status = 0;
        (void)waitpid(st->statusbar_probe_pid, &status, 0);
        st->statusbar_probe_pid = 0;
    }
    if (st->statusbar_probe_fd >= 0) {
        close(st->statusbar_probe_fd);
        st->statusbar_probe_fd = -1;
    }
}

static void try_pause_wm_pid(struct launcher_state *st, pid_t pid) {
    if (st->paused_wm_count >= MAX_PAUSED_WM) return;
    for (size_t i = 0; i < st->paused_wm_count; ++i)
        if (st->paused_wm[i].pid == pid) return;
    struct proc_stat_info info;
    if (!read_proc_stat(pid, &info)) return;
    if (info.state == 'T' || info.state == 't' ||
        info.state == 'Z' || info.state == 'X' || info.state == 'x')
        return;
    if (kill(pid, SIGSTOP) == 0) {
        st->paused_wm[st->paused_wm_count].pid = pid;
        st->paused_wm[st->paused_wm_count].birth = info.birth;
        st->paused_wm_count++;
    }
}

static void scan_awesome_pids(struct launcher_state *st) {
    st->preprobed_wm_count = 0;
    st->preprobed_wm_valid = false;
#ifdef AIDOKU_NATIVE_LAUNCHER_TEST
    return;
#endif
    DIR *proc = opendir("/proc");
    if (!proc) return;
    struct dirent *ent;
    while ((ent = readdir(proc)) != NULL && st->preprobed_wm_count < MAX_PAUSED_WM) {
        if (ent->d_name[0] < '1' || ent->d_name[0] > '9') continue;
        pid_t pid = 0;
        if (!parse_pid_strict(ent->d_name, &pid)) continue;
        char comm_path[64];
        snprintf(comm_path, sizeof(comm_path), "/proc/%ld/comm", (long)pid);
        int fd = open(comm_path, O_RDONLY | O_CLOEXEC);
        if (fd < 0) continue;
        char buf[32];
        ssize_t n = read(fd, buf, sizeof(buf) - 1);
        close(fd);
        if (n == 8 && memcmp(buf, "awesome\n", 8) == 0) {
            st->preprobed_wm[st->preprobed_wm_count++] = pid;
        }
    }
    closedir(proc);
    st->preprobed_wm_valid = true;
}

static void pause_awesome_processes(struct launcher_state *st) {
#ifdef AIDOKU_NATIVE_LAUNCHER_TEST
    if (find_in_path("pidof", NULL)) {
        char out[512] = {0};
        char *args[] = {"pidof", "awesome", NULL};
        if (run_capture_cmd(args, out, sizeof(out), 2000) == 0) {
            char *p = out;
            while (*p) {
                while (*p == ' ' || *p == '\t' || *p == '\r' || *p == '\n') p++;
                if (!*p) break;
                char *start = p;
                while (*p && *p != ' ' && *p != '\t' && *p != '\r' && *p != '\n') p++;
                if (*p) *p++ = '\0';
                pid_t pid = 0;
                if (parse_pid_strict(start, &pid)) try_pause_wm_pid(st, pid);
            }
        }
        return;
    }
#endif
    if (!st->preprobed_wm_valid) scan_awesome_pids(st);
    for (size_t i = 0; i < st->preprobed_wm_count; ++i) {
        pid_t pid = st->preprobed_wm[i];
        char comm_path[64];
        snprintf(comm_path, sizeof(comm_path), "/proc/%ld/comm", (long)pid);
        int fd = open(comm_path, O_RDONLY | O_CLOEXEC);
        if (fd < 0) continue;
        char buf[32];
        ssize_t n = read(fd, buf, sizeof(buf) - 1);
        close(fd);
        if (n == 8 && memcmp(buf, "awesome\n", 8) == 0) try_pause_wm_pid(st, pid);
    }
    st->preprobed_wm_valid = false;
    st->preprobed_wm_count = 0;
}

void take_display(struct launcher_state *st) {
    if (st->display_owned) return;
    st->display_owned = true;
    st->paused_wm_count = 0;
    st->statusbar_stopped = false;
    st->statusbar_quiesced = false;
    st->stock_repaint_pending = true;

    if (st->statusbar_probe_pid <= 0) start_display_preprobes(st);

    /* Freeze awesome before stopping statusbar so stock X11 damage cannot paint. */
    pause_awesome_processes(st);

    if (st->statusbar_probe_pid > 0) {
        char out[256] = {0};
        size_t used = 0;
        if (st->statusbar_probe_fd >= 0) {
            (void)read_all_bounded(st->statusbar_probe_fd, out, sizeof(out) - 1, &used);
            out[used] = '\0';
            close(st->statusbar_probe_fd);
            st->statusbar_probe_fd = -1;
        }
        int status = 0;
        while (waitpid(st->statusbar_probe_pid, &status, 0) < 0 && errno == EINTR) {}
        st->statusbar_probe_pid = 0;

        if (strstr(out, "start/running") != NULL) {
            char stop_out[256] = {0};
            char *stop_args[] = {"stop", "statusbar", NULL};
            if (run_capture_cmd(stop_args, stop_out, sizeof(stop_out), 2000) == 0) {
                st->statusbar_stopped = true;
                if (strstr(stop_out, "stop/waiting") != NULL) {
                    st->statusbar_quiesced = true;
                } else {
                    char check_out[256] = {0};
                    char *st_args[] = {"status", "statusbar", NULL};
                    if (run_capture_cmd(st_args, check_out, sizeof(check_out), 2000) == 0 &&
                        strstr(check_out, "stop/waiting") != NULL)
                        st->statusbar_quiesced = true;
                }
            }
        }
    }
}

void stop_redraw(struct launcher_state *st) {
    if (st->redraw_pid <= 0) return;
    (void)signal_child(st->redraw_pid, st->root_pid, SIGKILL);
    int status = 0;
    (void)waitpid(st->redraw_pid, &status, 0);
    st->redraw_pid = 0;
}

static void redraw_stock(struct launcher_state *st) {
    pid_t pid = fork();
    if (pid < 0) return;
    if (pid == 0) {
        int devnull = open("/dev/null", O_WRONLY);
        if (devnull >= 0) {
            dup2(devnull, STDOUT_FILENO);
            dup2(devnull, STDERR_FILENO);
            if (devnull > 2) close(devnull);
        }
        char *args[] = {"xrefresh", "-display", ":0", "-none", NULL};
        execvp("xrefresh", args);
        _exit(127);
    }
    st->redraw_pid = pid;
    uint64_t deadline = monotonic_ms() + 2000ULL;
    while (owned_pid(pid, st->root_pid) && monotonic_ms() < deadline) sleep_ms(20);
    stop_redraw(st);
}

void release_display(struct launcher_state *st, bool redraw) {
    if (st->display_owned) {
        for (size_t i = 0; i < st->paused_wm_count; ++i) {
            uint64_t birth = 0;
            if (read_proc_birth(st->paused_wm[i].pid, &birth) &&
                birth == st->paused_wm[i].birth)
                (void)kill(st->paused_wm[i].pid, SIGCONT);
        }
        st->paused_wm_count = 0;
        if (st->statusbar_stopped) {
            char dummy[128];
            char *args[] = {"start", "statusbar", NULL};
            (void)run_capture_cmd(args, dummy, sizeof(dummy), 2000);
        }
        st->statusbar_stopped = false;
        st->statusbar_quiesced = false;
        st->display_owned = false;
    }
    if (redraw && st->stock_repaint_pending) {
        st->stock_repaint_pending = false;
        if (find_in_path("xrefresh", NULL)) redraw_stock(st);
    }
}

/* ---- Cover sleep & blanket capability ---- */

void configure_cover_sleep(struct launcher_state *st) {
    st->cover_sleep_supported = false;
    char *args[] = {"lipc-get-prop", "-s", "com.lab126.blanket", "load", NULL};
    if (!native_read_command(st, args, false)) return;
    if (st->native_read_len == 0 || st->native_read_len > 128) return;
    for (size_t i = 0; i < st->native_read_len; ++i) {
        unsigned char c = st->native_read_buf[i];
        if (!((c >= 'a' && c <= 'z') || c == '_' || c == ' ' ||
              c == '\t' || c == '\r' || c == '\n'))
            return;
    }
    bool seen_ss = false;
    size_t pos = 0;
    while (pos < st->native_read_len) {
        while (pos < st->native_read_len &&
               (st->native_read_buf[pos] == ' ' || st->native_read_buf[pos] == '\t' ||
                st->native_read_buf[pos] == '\r' || st->native_read_buf[pos] == '\n'))
            pos++;
        if (pos >= st->native_read_len) break;
        size_t start = pos;
        while (pos < st->native_read_len &&
               st->native_read_buf[pos] != ' ' && st->native_read_buf[pos] != '\t' &&
               st->native_read_buf[pos] != '\r' && st->native_read_buf[pos] != '\n')
            pos++;
        size_t tlen = pos - start;
        const char *tok = (const char *)(st->native_read_buf + start);
        if (tlen == 11 && memcmp(tok, "screensaver", 11) == 0) {
            seen_ss = true;
        } else if (!((tlen == 10 && memcmp(tok, "langpicker", 10) == 0) ||
                     (tlen == 11 && memcmp(tok, "blankwindow", 11) == 0) ||
                     (tlen == 3 && memcmp(tok, "usb", 3) == 0))) {
            return;
        }
    }
    st->cover_sleep_supported = seen_ss;
}

void clear_sleep_cover_records(struct launcher_state *st) {
    unlink_lock_record(st, "sleep-cover-request");
    unlink_lock_record(st, "sleep-cover-ready");
    st->sleep_cover_active = false;
    st->sleep_cover_sequence = 0;
}

static bool sleep_cover_context_is_current(const struct launcher_state *st) {
    if (st->sleep_generation != st->app_generation || st->sleep_app_pid != st->app_pid ||
        st->sleep_cover_sequence == 0 || st->sleep_app_birth == 0 || st->sleep_runner_birth == 0)
        return false;
    if (!owned_pid(st->app_pid, st->runner_pid) || !owned_pid(st->runner_pid, st->root_pid))
        return false;
    uint64_t ab = 0, rb = 0;
    return read_proc_birth(st->app_pid, &ab) && ab == st->sleep_app_birth &&
           read_proc_birth(st->runner_pid, &rb) && rb == st->sleep_runner_birth;
}

bool cover_sleep_can_own_display(const struct launcher_state *st) {
    if (!st->cover_sleep_supported || !st->display_owned ||
        !st->statusbar_stopped || !st->statusbar_quiesced || st->paused_wm_count == 0)
        return false;
    const char *passwd_path = "/var/local/system/userpasswdenabled";
#ifdef AIDOKU_NATIVE_LAUNCHER_TEST
    const char *test_pw = getenv("AIDOKU_TEST_PASSWD_MARKER");
    if (test_pw && *test_pw) passwd_path = test_pw;
#endif
    struct stat pw;
    if (lstat(passwd_path, &pw) == 0) return false;
    char out[256] = {0};
    char *args[] = {"status", "statusbar", NULL};
    if (run_capture_cmd(args, out, sizeof(out), 2000) != 0 || strstr(out, "stop/waiting") == NULL)
        return false;
    for (size_t i = 0; i < st->paused_wm_count; ++i) {
        struct proc_stat_info info;
        if (!read_proc_stat(st->paused_wm[i].pid, &info) ||
            info.birth != st->paused_wm[i].birth ||
            (info.state != 'T' && info.state != 't'))
            return false;
    }
    return true;
}

static bool verify_private_record_exact(const struct launcher_state *st, const char *leaf,
                                        const char *expected, uid_t owner) {
    int fd = openat(st->lock_fd, leaf, O_RDONLY | O_NONBLOCK | O_NOFOLLOW | O_CLOEXEC);
    if (fd < 0) return false;
    struct stat sb;
    size_t elen = strlen(expected);
    char buf[256];
    size_t got = 0;
    bool ok = fstat(fd, &sb) == 0 && S_ISREG(sb.st_mode) &&
              sb.st_uid == owner && (sb.st_mode & 0077) == 0 &&
              sb.st_nlink == 1 && (size_t)sb.st_size == elen + 1 &&
              elen + 1 <= sizeof(buf) &&
              read_all_bounded(fd, buf, sizeof(buf), &got) &&
              got == elen + 1 && memcmp(buf, expected, elen) == 0 && buf[elen] == '\n';
    close(fd);
    return ok;
}

bool sleep_cover_records_match(struct launcher_state *st, bool request_only) {
    if (!sleep_cover_context_is_current(st)) return false;
    uid_t owner = geteuid();
    struct stat dir_st;
    if (lstat(st->lock_dir, &dir_st) != 0 || !S_ISDIR(dir_st.st_mode) ||
        dir_st.st_uid != owner || (dir_st.st_mode & 0077) != 0)
        return false;

    char gen_val[96], pid_val[32], epoch_val[32], sleep_req[128], cover_exp[160];
    snprintf(gen_val, sizeof(gen_val), "%" PRIu64 ":%s", st->sleep_generation, st->nonce);
    snprintf(pid_val, sizeof(pid_val), "%ld", (long)st->sleep_app_pid);
    snprintf(epoch_val, sizeof(epoch_val), "%" PRIu64, st->sleep_epoch);
    snprintf(sleep_req, sizeof(sleep_req), "%ld %s %" PRIu64,
             (long)st->sleep_app_pid, st->nonce, st->sleep_epoch);
    snprintf(cover_exp, sizeof(cover_exp), "%" PRIu64 " %ld %s %" PRIu64 " %" PRIu64 " suspend",
             st->sleep_generation, (long)st->sleep_app_pid, st->nonce,
             st->sleep_epoch, st->sleep_cover_sequence);

    return verify_private_record_exact(st, "nonce", st->nonce, owner) &&
           verify_private_record_exact(st, "generation", gen_val, owner) &&
           verify_private_record_exact(st, "application-pid", pid_val, owner) &&
           verify_private_record_exact(st, "epoch", epoch_val, owner) &&
           verify_private_record_exact(st, "sleep-request", sleep_req, owner) &&
           verify_private_record_exact(st, "sleep-cover-request", cover_exp, owner) &&
           (request_only || verify_private_record_exact(st, "sleep-cover-ready", cover_exp, owner));
}

bool retain_sleep_cover(struct launcher_state *st) {
    if (!st->cover_sleep_supported) return false;
    if (!cover_sleep_can_own_display(st) || !sleep_cover_records_match(st, false)) return false;
    struct proc_stat_info info;
    if (!read_proc_stat(st->app_pid, &info) || (info.state != 'T' && info.state != 't'))
        return false;
    st->sleep_cover_active = true;
    return true;
}

void handoff_power_display(struct launcher_state *st) {
    if (retain_sleep_cover(st)) return;
    clear_sleep_cover_records(st);
    release_display(st, false);
}

bool cover_wake_power_is_active(struct launcher_state *st) {
    char *args[] = {"lipc-get-prop", "-s", "com.lab126.powerd", "state", NULL};
    if (!native_read_command(st, args, false)) return false;
    return native_read_matches_str(st, "active") || native_read_matches_str(st, "active\n");
}

/* ---- Catalog notification helper path verification ---- */

static bool is_hex64_lower(const char *s) {
    if (!s || strlen(s) != 64) return false;
    for (size_t i = 0; i < 64; ++i) {
        char c = s[i];
        if (!((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f'))) return false;
    }
    return true;
}

static bool catalog_helper_is_current(const struct launcher_state *st) {
    const char *catalog_root = "/var/local/kindle-catalog-entry";
#ifdef AIDOKU_NATIVE_LAUNCHER_TEST
    const char *test_root = getenv("AIDOKU_TEST_CATALOG_ROOT");
    if (test_root && *test_root) catalog_root = test_root;
#endif
    char prefix[PATH_MAX];
    int pn = snprintf(prefix, sizeof(prefix), "%s/v1-", catalog_root);
    if (pn <= 0 || (size_t)pn >= sizeof(prefix)) return false;
    size_t plen = (size_t)pn;
    if (strncmp(st->catalog_helper, prefix, plen) != 0) return false;
    const char *ver = st->catalog_helper + plen;
    if (strlen(ver) != 64 + 1 + strlen("aidoku-catalog-client")) return false;
    char ver_hex[65];
    memcpy(ver_hex, ver, 64);
    ver_hex[64] = '\0';
    if (!is_hex64_lower(ver_hex)) return false;
    if (strcmp(ver + 64, "/aidoku-catalog-client") != 0) return false;

    char dir_path[PATH_MAX];
    if (snprintf(dir_path, sizeof(dir_path), "%s%.64s", prefix, ver_hex) >= (int)sizeof(dir_path))
        return false;
    struct stat s1, s2, s3;
    return lstat(catalog_root, &s1) == 0 && !S_ISLNK(s1.st_mode) &&
           lstat(dir_path, &s2) == 0 && !S_ISLNK(s2.st_mode) &&
           lstat(st->catalog_helper, &s3) == 0 && !S_ISLNK(s3.st_mode) && S_ISREG(s3.st_mode) &&
           access(st->catalog_helper, X_OK) == 0;
}

void finish_catalog_notification(struct launcher_state *st) {
    if (!st->catalog_notify_pending) return;
    st->catalog_notify_pending = false;

    char pid_str[32];
    snprintf(pid_str, sizeof(pid_str), "%ld", (long)st->root_pid);
    bool owns_lock = (st->lock_fd >= 0 && st->nonce[0] != '\0' &&
                      matches_record(st, "pid", pid_str));

    if (catalog_helper_is_current(st)) {
        char *args[] = {st->catalog_helper, "--notify-protocol", NULL};
        if (owns_lock) {
            if (native_read_command(st, args, false) &&
                native_read_matches_str(st, "NOTIFIED\n")) {
                fprintf(stderr, "aidoku: Catalog notification completed.\n");
                return;
            }
        } else {
            char out[64] = {0};
            if (run_capture_cmd(args, out, sizeof(out), 2000) == 0 &&
                (strcmp(out, "NOTIFIED") == 0 || strcmp(out, "NOTIFIED\n") == 0))
                return;
        }
    }

    const char *doc_entry = "/mnt/us/documents/Aidoku.sh";
#ifdef AIDOKU_NATIVE_LAUNCHER_TEST
    const char *test_doc = getenv("AIDOKU_TEST_DOCUMENT_ENTRY");
    if (test_doc && *test_doc) doc_entry = test_doc;
#endif
    fprintf(stderr, "aidoku: Catalog notification unavailable; using standard reindex recovery.\n");
    if (owns_lock) {
        struct stat ds;
        if (lstat(doc_entry, &ds) == 0 && S_ISREG(ds.st_mode))
            (void)utimensat(AT_FDCWD, doc_entry, NULL, AT_SYMLINK_NOFOLLOW);
        char *args[] = {"lipc-set-prop", "-i", "com.lab126.scanner", "doFullScan", "1", NULL};
        (void)native_read_command(st, args, false);
    } else {
        struct stat ds;
        if (lstat(doc_entry, &ds) == 0 && S_ISREG(ds.st_mode))
            (void)utimensat(AT_FDCWD, doc_entry, NULL, AT_SYMLINK_NOFOLLOW);
    }
}
