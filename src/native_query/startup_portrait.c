/* Single-process bounded native startup portrait calibrator and publisher.
 *
 * Replaces the nested shell/aidoku/aidoku-native-query startup calibration path
 * with one private-session static C executable speaking read-only LIPC over the
 * system D-Bus Unix socket. It enforces the same launcher ownership, permission
 * gating, read-only LIPC/framebuffer/evdev checks, and exclusive RENAME_NOREPLACE
 * record commit before display takeover.
 */
#define _GNU_SOURCE
#include <ctype.h>
#ifdef AIDOKU_STARTUP_PORTRAIT_TEST
#include <dlfcn.h>
#endif
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <limits.h>
#include <linux/fb.h>
#include <poll.h>
#include <pthread.h>
#include <signal.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/prctl.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/sysmacros.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>

#ifndef RENAME_NOREPLACE
#define RENAME_NOREPLACE (1U << 0)
#endif

#ifndef SYS_renameat2
#if defined(__arm__)
#define SYS_renameat2 382
#elif defined(__x86_64__)
#define SYS_renameat2 316
#elif defined(__aarch64__)
#define SYS_renameat2 276
#else
#error "SYS_renameat2 must be defined for this architecture"
#endif
#endif

enum {
    MAX_MARKER_BYTES = 8192,
    MAX_STATUS_BYTES = 65536,
    MAX_NATIVE_VALUE_BYTES = 128,
    MAX_EVENT_INDEX = 31,
    EV_KEY_CODE = 1,
    EV_ABS_CODE = 3,
    ABS_PRESSURE_CODE = 0x18,
    SENSOR_NAME_BYTES = 128,
    LAYOUT_WORDS = 35,
    TRANSACTION_TIMEOUT_MS = 1700,
    CAPABILITY_TIMEOUT_MS = 700,
};

#define WORD_BITS (sizeof(unsigned long) * 8U)
#define ABS_WORDS (64U / WORD_BITS)
#define KEY_WORDS (768U / WORD_BITS)

static pid_t group_id;

/* Either guardian can die first. A member can only stop its own private
 * group, whose ID cannot be reused while that member is still alive. */
static void stop_group(int signo) {
    (void)signo;
    if (group_id > 1 && getpgrp() == group_id && getsid(0) == group_id)
        (void)kill(0, SIGKILL);
    _exit(1);
}

static int arm_guard(pid_t parent) {
    struct sigaction action = {.sa_handler = stop_group};
    sigemptyset(&action.sa_mask);
    sigset_t signals;
    sigemptyset(&signals);
    const int guarded[] = {SIGTERM, SIGINT, SIGHUP, SIGALRM};
    for (unsigned i = 0; i < sizeof(guarded) / sizeof(*guarded); ++i) {
        if (sigaction(guarded[i], &action, NULL) < 0) return -1;
        sigaddset(&signals, guarded[i]);
    }
    if (sigprocmask(SIG_UNBLOCK, &signals, NULL) < 0 ||
        signal(SIGPIPE, SIG_IGN) == SIG_ERR ||
        prctl(PR_SET_PDEATHSIG, SIGTERM) < 0 || getppid() != parent) return -1;
    alarm(2);
    return 0;
}

static uint64_t monotonic_ms(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) return UINT64_MAX;
    return (uint64_t)ts.tv_sec * 1000ULL + (uint64_t)(ts.tv_nsec / 1000000L);
}

static bool deadline_ok(uint64_t deadline_ms) {
    uint64_t now = monotonic_ms();
    return now != UINT64_MAX && now < deadline_ms;
}

static bool write_all_fd(int fd, const void *buffer, size_t length) {
    const unsigned char *cursor = buffer;
    while (length != 0) {
        ssize_t written = write(fd, cursor, length);
        if (written < 0 && errno == EINTR) continue;
        if (written <= 0) return false;
        cursor += written;
        length -= (size_t)written;
    }
    return true;
}

static bool parse_u64_strict(const char *text, size_t len, uint64_t *out) {
    if (len == 0 || len > 20) return false;
    if (len > 1 && text[0] == '0') return false;
    uint64_t value = 0;
    for (size_t i = 0; i < len; ++i) {
        if (text[i] < '0' || text[i] > '9') return false;
        uint64_t digit = (uint64_t)(text[i] - '0');
        if (value > (UINT64_MAX - digit) / 10ULL) return false;
        value = value * 10ULL + digit;
    }
    *out = value;
    return true;
}

static bool parse_u32_strict(const char *text, size_t len, uint32_t *out) {
    uint64_t value = 0;
    if (!parse_u64_strict(text, len, &value) || value > UINT32_MAX) return false;
    *out = (uint32_t)value;
    return true;
}

static bool positive_decimal(const char *value) {
    if (!value || value[0] < '1' || value[0] > '9') return false;
    for (const char *p = value + 1; *p; ++p)
        if (*p < '0' || *p > '9') return false;
    return true;
}

static bool valid_nonce(const char *value) {
    if (!value || strlen(value) != 32) return false;
    for (size_t i = 0; i < 32; ++i) {
        unsigned char c = (unsigned char)value[i];
        if (!((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F')))
            return false;
    }
    return true;
}

static bool known_profile(const char *value) {
    const char *const profiles[] = {"pw5", "pw6", "scribe", "scribe2", "scribe3", "scribe3-nofrontlight"};
    for (unsigned i = 0; i < sizeof(profiles) / sizeof(*profiles); ++i)
        if (!strcmp(value, profiles[i])) return true;
    return false;
}

static bool valid_utf8(const unsigned char *s, size_t len) {
    size_t i = 0;
    while (i < len) {
        unsigned char c = s[i];
        if (c < 0x80) {
            i += 1;
        } else if ((c & 0xE0) == 0xC0) {
            if (i + 1 >= len || (s[i + 1] & 0xC0) != 0x80) return false;
            unsigned cp = ((unsigned)(c & 0x1F) << 6) | (unsigned)(s[i + 1] & 0x3F);
            if (cp < 0x80) return false;
            i += 2;
        } else if ((c & 0xF0) == 0xE0) {
            if (i + 2 >= len || (s[i + 1] & 0xC0) != 0x80 || (s[i + 2] & 0xC0) != 0x80) return false;
            unsigned cp = ((unsigned)(c & 0x0F) << 12) | ((unsigned)(s[i + 1] & 0x3F) << 6) |
                          (unsigned)(s[i + 2] & 0x3F);
            if (cp < 0x800 || (cp >= 0xD800 && cp <= 0xDFFF)) return false;
            i += 3;
        } else if ((c & 0xF8) == 0xF0) {
            if (i + 3 >= len || (s[i + 1] & 0xC0) != 0x80 ||
                (s[i + 2] & 0xC0) != 0x80 || (s[i + 3] & 0xC0) != 0x80) return false;
            unsigned cp = ((unsigned)(c & 0x07) << 18) | ((unsigned)(s[i + 1] & 0x3F) << 12) |
                          ((unsigned)(s[i + 2] & 0x3F) << 6) | (unsigned)(s[i + 3] & 0x3F);
            if (cp < 0x10000 || cp > 0x10FFFF) return false;
            i += 4;
        } else {
            return false;
        }
    }
    return true;
}

/* ---- Private directory & lease identity ---- */

static bool private_directory(const struct stat *st) {
    return S_ISDIR(st->st_mode) && st->st_uid == geteuid() && (st->st_mode & 0077) == 0;
}

static bool private_regular(const struct stat *st) {
    return S_ISREG(st->st_mode) && st->st_uid == geteuid() &&
           (st->st_mode & 0077) == 0 && st->st_nlink == 1;
}

static bool same_identity(const struct stat *a, const struct stat *b) {
    return a->st_dev == b->st_dev && a->st_ino == b->st_ino;
}

struct private_dir {
    int fd;
    const char *path;
    struct stat identity;
};

static bool private_dir_current(const struct private_dir *dir) {
    struct stat current;
    return lstat(dir->path, &current) == 0 && private_directory(&current) &&
           same_identity(&dir->identity, &current);
}

static bool private_dir_open(const char *path, struct private_dir *out) {
    if (!path || path[0] != '/') return false;
    int fd = open(path, O_RDONLY | O_DIRECTORY | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return false;
    struct stat identity;
    if (fstat(fd, &identity) != 0 || !private_directory(&identity)) {
        close(fd);
        return false;
    }
    out->fd = fd;
    out->path = path;
    out->identity = identity;
    if (!private_dir_current(out)) {
        close(fd);
        out->fd = -1;
        return false;
    }
    return true;
}

static bool read_all_bounded(int fd, char *buffer, size_t capacity, size_t *out_len) {
    size_t total = 0;
    for (;;) {
        ssize_t got = read(fd, buffer + total, capacity - total);
        if (got < 0 && errno == EINTR) continue;
        if (got < 0) return false;
        if (got == 0) break;
        total += (size_t)got;
        if (total == capacity) {
            char extra;
            for (;;) {
                ssize_t more = read(fd, &extra, 1);
                if (more < 0 && errno == EINTR) continue;
                if (more != 0) return false;
                break;
            }
            break;
        }
    }
    *out_len = total;
    return true;
}

enum read_status { READ_ERROR = -1, READ_MISSING = 0, READ_OK = 1 };

static enum read_status private_dir_read(const struct private_dir *dir, const char *leaf,
                                         char *buffer, size_t capacity, size_t *out_len) {
    int fd = openat(dir->fd, leaf, O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return errno == ENOENT ? READ_MISSING : READ_ERROR;
    struct stat st;
    size_t got = 0;
    bool ok = fstat(fd, &st) == 0 && private_regular(&st) &&
              st.st_size >= 0 && (size_t)st.st_size <= MAX_MARKER_BYTES &&
              (size_t)st.st_size <= capacity &&
              read_all_bounded(fd, buffer, capacity, &got);
    close(fd);
    if (!ok) return READ_ERROR;
    if (!valid_utf8((const unsigned char *)buffer, got)) return READ_ERROR;
    *out_len = got;
    return READ_OK;
}

struct exec_identity {
    char path[PATH_MAX];
    size_t path_len;
    uint64_t device;
    uint64_t inode;
};

struct proc_identity {
    uint32_t pid;
    uint32_t parent;
    uint32_t group;
    uint32_t session;
    uint64_t birth;
    struct exec_identity executable;
};

static bool exec_identity_equal(const struct exec_identity *a, const struct exec_identity *b) {
    return a->device == b->device && a->inode == b->inode &&
           a->path_len == b->path_len && memcmp(a->path, b->path, a->path_len) == 0;
}

static bool proc_identity_equal(const struct proc_identity *a, const struct proc_identity *b) {
    return a->pid == b->pid && a->parent == b->parent && a->group == b->group &&
           a->session == b->session && a->birth == b->birth &&
           exec_identity_equal(&a->executable, &b->executable);
}

static bool read_proc_identity(uint32_t pid, struct proc_identity *out) {
    if (pid <= 1) return false;
    char stat_path[64], exe_path[64];
    snprintf(stat_path, sizeof(stat_path), "/proc/%" PRIu32 "/stat", pid);
    snprintf(exe_path, sizeof(exe_path), "/proc/%" PRIu32 "/exe", pid);

    int fd = open(stat_path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return false;
    static char raw[MAX_STATUS_BYTES];
    size_t raw_len = 0;
    bool got = read_all_bounded(fd, raw, sizeof(raw), &raw_len);
    close(fd);
    if (!got || raw_len == 0 || raw_len > MAX_STATUS_BYTES) return false;

    char prefix[32];
    int prefix_len = snprintf(prefix, sizeof(prefix), "%" PRIu32 " (", pid);
    if (prefix_len <= 0 || (size_t)prefix_len > raw_len ||
        memcmp(raw, prefix, (size_t)prefix_len) != 0)
        return false;

    size_t split = 0;
    bool found_split = false;
    for (size_t i = raw_len; i >= 2; --i) {
        if (raw[i - 2] == ')' && raw[i - 1] == ' ') {
            split = i;
            found_split = true;
            break;
        }
    }
    if (!found_split) return false;

    const char *tokens[21];
    size_t token_lens[21];
    size_t count = 0;
    size_t pos = split;
    while (pos < raw_len && count < 20) {
        while (pos < raw_len && (raw[pos] == ' ' || raw[pos] == '\t' ||
                                 raw[pos] == '\n' || raw[pos] == '\r'))
            pos++;
        if (pos >= raw_len) break;
        size_t start = pos;
        while (pos < raw_len && raw[pos] != ' ' && raw[pos] != '\t' &&
               raw[pos] != '\n' && raw[pos] != '\r')
            pos++;
        tokens[count] = raw + start;
        token_lens[count] = pos - start;
        count++;
    }
    if (count < 20) return false;
    if (token_lens[0] == 1 &&
        (tokens[0][0] == 'Z' || tokens[0][0] == 'X' || tokens[0][0] == 'x'))
        return false;

    struct proc_identity id = {0};
    id.pid = pid;
    if (!parse_u32_strict(tokens[1], token_lens[1], &id.parent) ||
        !parse_u32_strict(tokens[2], token_lens[2], &id.group) ||
        !parse_u32_strict(tokens[3], token_lens[3], &id.session) ||
        !parse_u64_strict(tokens[19], token_lens[19], &id.birth))
        return false;

    struct stat exe_st;
    if (stat(exe_path, &exe_st) != 0) return false;
    ssize_t link_len = readlink(exe_path, id.executable.path, sizeof(id.executable.path) - 1);
    if (link_len <= 0 || (size_t)link_len >= sizeof(id.executable.path) - 1) return false;
    id.executable.path[link_len] = '\0';
    id.executable.path_len = (size_t)link_len;
    if (!valid_utf8((const unsigned char *)id.executable.path, id.executable.path_len))
        return false;
    id.executable.device = (uint64_t)exe_st.st_dev;
    id.executable.inode = (uint64_t)exe_st.st_ino;
    *out = id;
    return true;
}

static const char *const LEASE_OPTIONALS[5] = {
    "application-pid", "epoch", "sleep-request", "resume-request", "phase"
};

struct record_snapshot {
    bool present;
    size_t len;
    char data[256];
};

struct lease_identity {
    uint64_t sequence;
    struct proc_identity launcher;
    struct proc_identity self;
    struct record_snapshot optionals[5];
};

static bool snapshot_equal(const struct record_snapshot *a, const struct record_snapshot *b) {
    return a->present == b->present && a->len == b->len &&
           (!a->present || memcmp(a->data, b->data, a->len) == 0);
}

static bool lease_equal(const struct lease_identity *a, const struct lease_identity *b) {
    if (a->sequence != b->sequence ||
        !proc_identity_equal(&a->launcher, &b->launcher) ||
        !proc_identity_equal(&a->self, &b->self))
        return false;
    for (size_t i = 0; i < 5; ++i)
        if (!snapshot_equal(&a->optionals[i], &b->optionals[i])) return false;
    return true;
}

struct lease_context {
    struct private_dir dir;
    uint64_t generation;
    uint64_t sequence;
    uint32_t expected_launcher_pid;
    const char *nonce;
    char expected_generation[96];
    char expected_nonce[40];
    char expected_pid[32];
    char expected_permission[96];
};

static bool exact_record_match(const struct private_dir *dir, const char *leaf,
                               const char *expected, size_t expected_len) {
    char buf[160];
    size_t got = 0;
    if (expected_len > sizeof(buf)) return false;
    return private_dir_read(dir, leaf, buf, sizeof(buf), &got) == READ_OK &&
           got == expected_len && memcmp(buf, expected, expected_len) == 0;
}

static bool capture_lease(const struct lease_context *ctx, struct lease_identity *out) {
    if (!private_dir_current(&ctx->dir)) return false;
    if (!exact_record_match(&ctx->dir, "generation", ctx->expected_generation,
                            strlen(ctx->expected_generation)) ||
        !exact_record_match(&ctx->dir, "nonce", ctx->expected_nonce,
                            strlen(ctx->expected_nonce)) ||
        !exact_record_match(&ctx->dir, "pid", ctx->expected_pid,
                            strlen(ctx->expected_pid)) ||
        !exact_record_match(&ctx->dir, "native-read-go", ctx->expected_permission,
                            strlen(ctx->expected_permission)))
        return false;

    struct lease_identity lease = {0};
    lease.sequence = ctx->sequence;
    if (!read_proc_identity(ctx->expected_launcher_pid, &lease.launcher)) return false;
    if (!read_proc_identity((uint32_t)group_id, &lease.self)) return false;
    if (lease.self.parent != lease.launcher.pid ||
        lease.self.group != lease.self.pid ||
        lease.self.session != lease.self.pid)
        return false;

    for (size_t i = 0; i < 5; ++i) {
        enum read_status st = private_dir_read(&ctx->dir, LEASE_OPTIONALS[i],
                                               lease.optionals[i].data,
                                               sizeof(lease.optionals[i].data),
                                               &lease.optionals[i].len);
        if (st == READ_ERROR) return false;
        lease.optionals[i].present = (st == READ_OK);
    }
    *out = lease;
    return true;
}

/* ---- Direct read-only LIPC over system D-Bus Unix socket ---- */

enum {
    DBUS_MAX_FRAME_BYTES = 8192,
};

#ifdef AIDOKU_STARTUP_PORTRAIT_TEST
typedef void LipcHandle;
#endif

struct lipc_api {
    int dbus_fd;
    uint32_t dbus_serial;
#ifdef AIDOKU_STARTUP_PORTRAIT_TEST
    void *library;
    LipcHandle *handle;
    LipcHandle *(*open)(void);
    void (*close)(LipcHandle *);
    int (*get_string)(LipcHandle *, const char *, const char *, char **);
    void (*free_string)(char *);
#endif
};

static int remaining_ms(uint64_t deadline_ms) {
    uint64_t now = monotonic_ms();
    if (now == UINT64_MAX || now >= deadline_ms) return 0;
    uint64_t diff = deadline_ms - now;
    return diff > (uint64_t)INT_MAX ? INT_MAX : (int)diff;
}

static bool dbus_write_all(int fd, const void *buf, size_t len, uint64_t deadline_ms) {
    const unsigned char *p = (const unsigned char *)buf;
    while (len > 0) {
        int timeout = remaining_ms(deadline_ms);
        if (timeout <= 0) return false;
        struct pollfd pfd = {.fd = fd, .events = POLLOUT};
        int pr = poll(&pfd, 1, timeout);
        if (pr < 0 && errno == EINTR) continue;
        if (pr <= 0) return false;
        ssize_t n = send(fd, p, len, MSG_NOSIGNAL);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return false;
        p += (size_t)n;
        len -= (size_t)n;
    }
    return true;
}

static bool dbus_read_exact(int fd, void *buf, size_t len, uint64_t deadline_ms) {
    unsigned char *p = (unsigned char *)buf;
    while (len > 0) {
        int timeout = remaining_ms(deadline_ms);
        if (timeout <= 0) return false;
        struct pollfd pfd = {.fd = fd, .events = POLLIN};
        int pr = poll(&pfd, 1, timeout);
        if (pr < 0 && errno == EINTR) continue;
        if (pr <= 0) return false;
        ssize_t n = read(fd, p, len);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return false;
        p += (size_t)n;
        len -= (size_t)n;
    }
    return true;
}

static bool dbus_read_line_crlf(int fd, char *buf, size_t cap, uint64_t deadline_ms) {
    size_t used = 0;
    while (used + 1 < cap) {
        char c = 0;
        if (!dbus_read_exact(fd, &c, 1, deadline_ms)) return false;
        buf[used++] = c;
        if (used >= 2 && buf[used - 2] == '\r' && buf[used - 1] == '\n') {
            buf[used] = '\0';
            return true;
        }
    }
    return false;
}

struct dbus_msg_buf {
    unsigned char data[1024];
    size_t len;
    bool overflow;
};

static void dmb_align(struct dbus_msg_buf *m, size_t align) {
    while ((m->len % align) != 0) {
        if (m->len >= sizeof(m->data)) { m->overflow = true; return; }
        m->data[m->len++] = 0;
    }
}

static void dmb_u8(struct dbus_msg_buf *m, uint8_t v) {
    if (m->len >= sizeof(m->data)) { m->overflow = true; return; }
    m->data[m->len++] = v;
}

static void dmb_u32(struct dbus_msg_buf *m, uint32_t v) {
    dmb_align(m, 4);
    if (m->overflow || sizeof(m->data) - m->len < 4) { m->overflow = true; return; }
    memcpy(m->data + m->len, &v, 4);
    m->len += 4;
}

static void dmb_str(struct dbus_msg_buf *m, const char *s) {
    size_t n = strlen(s);
    dmb_u32(m, (uint32_t)n);
    if (m->overflow || sizeof(m->data) - m->len < n + 1) { m->overflow = true; return; }
    memcpy(m->data + m->len, s, n + 1);
    m->len += n + 1;
}

static void dmb_hdr_field(struct dbus_msg_buf *m, uint8_t code, char sig, const char *val) {
    dmb_align(m, 8);
    dmb_u8(m, code);
    dmb_u8(m, 1);
    dmb_u8(m, (uint8_t)sig);
    dmb_u8(m, 0);
    dmb_str(m, val);
}

static bool dbus_encode_empty_call(struct dbus_msg_buf *m, uint32_t serial,
                                   const char *dest, const char *path,
                                   const char *iface, const char *member) {
    m->len = 0;
    m->overflow = false;
    dmb_u8(m, 'l'); /* little-endian */
    dmb_u8(m, 1);   /* METHOD_CALL */
    dmb_u8(m, 0);   /* flags */
    dmb_u8(m, 1);   /* protocol version 1 */
    dmb_u32(m, 0);  /* body length = 0 */
    dmb_u32(m, serial);
    size_t arr_len_pos = m->len;
    dmb_u32(m, 0);  /* header fields array byte length placeholder */
    size_t arr_start = m->len;
    dmb_hdr_field(m, 1, 'o', path);
    dmb_hdr_field(m, 2, 's', iface);
    dmb_hdr_field(m, 3, 's', member);
    dmb_hdr_field(m, 6, 's', dest);
    if (m->overflow) return false;
    uint32_t arr_len = (uint32_t)(m->len - arr_start);
    memcpy(m->data + arr_len_pos, &arr_len, 4);
    dmb_align(m, 8);
    return !m->overflow;
}

static uint32_t dbus_next_serial(struct lipc_api *api) {
    uint32_t serial = ++api->dbus_serial;
    if (serial == 0) serial = ++api->dbus_serial;
    return serial;
}

static bool dbus_send_empty_call(struct lipc_api *api, const char *dest, const char *path,
                                 const char *iface, const char *member,
                                 uint64_t deadline_ms, uint32_t *serial_out) {
    uint32_t serial = dbus_next_serial(api);
    struct dbus_msg_buf m;
    if (!dbus_encode_empty_call(&m, serial, dest, path, iface, member)) return false;
    if (!dbus_write_all(api->dbus_fd, m.data, m.len, deadline_ms)) return false;
    *serial_out = serial;
    return true;
}

struct dbus_frame {
    uint8_t mtype;
    uint32_t reply_serial;
    char body_sig[32];
    unsigned char *payload;
    const unsigned char *body;
    uint32_t body_len;
};

static bool dbus_read_frame(int fd, uint64_t deadline_ms, struct dbus_frame *out) {
    memset(out, 0, sizeof(*out));
    unsigned char hdr[16];
    if (!dbus_read_exact(fd, hdr, sizeof(hdr), deadline_ms)) return false;
    if (hdr[0] != 'l' || hdr[3] != 1) return false;
    uint8_t mtype = hdr[1];
    uint32_t body_len = 0, fields_len = 0;
    memcpy(&body_len, hdr + 4, 4);
    memcpy(&fields_len, hdr + 12, 4);
    if (fields_len > DBUS_MAX_FRAME_BYTES || body_len > DBUS_MAX_FRAME_BYTES) return false;
    size_t fields_padded = (fields_len + 7U) & ~7U;
    size_t total_payload = fields_padded + body_len;
    unsigned char *payload = malloc(total_payload + 1);
    if (!payload) return false;
    if (total_payload > 0 && !dbus_read_exact(fd, payload, total_payload, deadline_ms)) {
        free(payload);
        return false;
    }

    uint32_t reply_serial = 0;
    char body_sig[32] = {0};
    size_t pos = 0;
    while (pos < fields_len) {
        pos = (pos + 7U) & ~7U;
        if (pos + 3 > fields_len) break;
        uint8_t code = payload[pos++];
        uint8_t siglen = payload[pos++];
        if (siglen == 0 || pos + siglen + 1 > fields_len) break;
        char vsig = (char)payload[pos];
        pos += (size_t)siglen + 1;
        if (vsig == 'u') {
            pos = (pos + 3U) & ~3U;
            if (pos + 4 > fields_len) break;
            uint32_t v = 0;
            memcpy(&v, payload + pos, 4);
            pos += 4;
            if (code == 5) reply_serial = v;
        } else if (vsig == 's' || vsig == 'o') {
            pos = (pos + 3U) & ~3U;
            if (pos + 4 > fields_len) break;
            uint32_t sl = 0;
            memcpy(&sl, payload + pos, 4);
            pos += 4;
            if (sl >= fields_len - pos) break;
            pos += (size_t)sl + 1;
        } else if (vsig == 'g') {
            if (pos >= fields_len) break;
            uint8_t sl = payload[pos++];
            if ((size_t)sl >= fields_len - pos) break;
            if (code == 8 && sl < sizeof(body_sig)) {
                memcpy(body_sig, payload + pos, sl);
                body_sig[sl] = '\0';
            }
            pos += (size_t)sl + 1;
        } else {
            break;
        }
    }

    out->mtype = mtype;
    out->reply_serial = reply_serial;
    memcpy(out->body_sig, body_sig, sizeof(out->body_sig));
    out->payload = payload;
    out->body = payload + fields_padded;
    out->body_len = body_len;
    return true;
}

static bool dbus_extract_string_body(const struct dbus_frame *f, bool expect_lipc_status,
                                     char *out_str, size_t out_cap, size_t *out_len) {
    if (f->mtype != 2) return false;
    if (expect_lipc_status) {
        if (strcmp(f->body_sig, "us") == 0 && f->body_len >= 9) {
            uint32_t st = 0, slen = 0;
            memcpy(&st, f->body, 4);
            memcpy(&slen, f->body + 4, 4);
            if (st == 0 && slen < f->body_len - 8 && f->body[8 + slen] == '\0' && slen < out_cap) {
                memcpy(out_str, f->body + 8, slen);
                out_str[slen] = '\0';
                if (out_len) *out_len = slen;
                return true;
            }
        }
        return false;
    }
    if (strcmp(f->body_sig, "s") == 0 && f->body_len >= 5) {
        uint32_t slen = 0;
        memcpy(&slen, f->body, 4);
        if (slen < f->body_len - 4 && f->body[4 + slen] == '\0' && slen < out_cap) {
            memcpy(out_str, f->body + 4, slen);
            out_str[slen] = '\0';
            if (out_len) *out_len = slen;
            return true;
        }
    }
    return false;
}

static bool dbus_recv_string_reply(struct lipc_api *api, uint32_t want_serial,
                                   bool expect_lipc_status, uint64_t deadline_ms,
                                   char *out_str, size_t out_cap, size_t *out_len) {
    for (;;) {
        struct dbus_frame f;
        if (!dbus_read_frame(api->dbus_fd, deadline_ms, &f)) return false;
        if ((f.mtype == 2 || f.mtype == 3) && f.reply_serial == want_serial) {
            bool ok = dbus_extract_string_body(&f, expect_lipc_status, out_str, out_cap, out_len);
            free(f.payload);
            return ok;
        }
        free(f.payload);
    }
}

static bool lipc_open_dbus_session(struct lipc_api *api, const char *socket_path, uint64_t deadline_ms) {
    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd < 0) return false;
    struct sockaddr_un sa;
    memset(&sa, 0, sizeof(sa));
    sa.sun_family = AF_UNIX;
    if (strlen(socket_path) >= sizeof(sa.sun_path)) {
        close(fd);
        return false;
    }
    strcpy(sa.sun_path, socket_path);
    if (connect(fd, (struct sockaddr *)&sa, sizeof(sa)) != 0) {
        close(fd);
        return false;
    }

    char uid_dec[32], auth[128];
    int uid_len = snprintf(uid_dec, sizeof(uid_dec), "%u", (unsigned)geteuid());
    if (uid_len <= 0 || (size_t)uid_len >= sizeof(uid_dec)) {
        close(fd);
        return false;
    }
    size_t pos = 0;
    auth[pos++] = '\0';
    memcpy(auth + pos, "AUTH EXTERNAL ", 14);
    pos += 14;
    for (int i = 0; i < uid_len; ++i) {
        int w = snprintf(auth + pos, sizeof(auth) - pos, "%02x", (unsigned char)uid_dec[i]);
        if (w != 2) { close(fd); return false; }
        pos += 2;
    }
    if (sizeof(auth) - pos < 2) { close(fd); return false; }
    auth[pos++] = '\r';
    auth[pos++] = '\n';

    char line[256];
    if (!dbus_write_all(fd, auth, pos, deadline_ms) ||
        !dbus_read_line_crlf(fd, line, sizeof(line), deadline_ms) ||
        strncmp(line, "OK ", 3) != 0) {
        close(fd);
        return false;
    }

    api->dbus_fd = fd;
    api->dbus_serial = 0;
    uint32_t hello_serial = dbus_next_serial(api);
    struct dbus_msg_buf hello;
    if (!dbus_encode_empty_call(&hello, hello_serial, "org.freedesktop.DBus",
                                "/org/freedesktop/DBus", "org.freedesktop.DBus", "Hello")) {
        close(fd);
        api->dbus_fd = -1;
        return false;
    }
    /* Pipeline BEGIN\r\n and org.freedesktop.DBus.Hello in one socket write. */
    unsigned char begin_and_hello[7 + sizeof(hello.data)];
    memcpy(begin_and_hello, "BEGIN\r\n", 7);
    memcpy(begin_and_hello + 7, hello.data, hello.len);
    char unique_name[128];
    if (!dbus_write_all(fd, begin_and_hello, 7 + hello.len, deadline_ms) ||
        !dbus_recv_string_reply(api, hello_serial, false, deadline_ms,
                                unique_name, sizeof(unique_name), NULL)) {
        close(fd);
        api->dbus_fd = -1;
        return false;
    }
    return true;
}

static bool lipc_open_session(struct lipc_api *api, uint64_t deadline_ms) {
    memset(api, 0, sizeof(*api));
    api->dbus_fd = -1;
#ifdef AIDOKU_STARTUP_PORTRAIT_TEST
    const char *test_sock = getenv("AIDOKU_TEST_DBUS_SOCKET");
    if (test_sock && *test_sock) {
        return lipc_open_dbus_session(api, test_sock, deadline_ms);
    }
    const char *override = getenv("AIDOKU_TEST_LIPC_LIBRARY");
    if (!override || !*override) return false;
    api->library = dlopen(override, RTLD_NOW | RTLD_LOCAL);
    if (!api->library) return false;
    api->open = (LipcHandle *(*)(void))dlsym(api->library, "LipcOpenNoName");
    api->close = (void (*)(LipcHandle *))dlsym(api->library, "LipcClose");
    api->get_string = (int (*)(LipcHandle *, const char *, const char *, char **))
        dlsym(api->library, "LipcGetStringProperty");
    api->free_string = (void (*)(char *))dlsym(api->library, "LipcFreeString");
    if (!api->open || !api->close || !api->get_string || !api->free_string) {
        dlclose(api->library);
        memset(api, 0, sizeof(*api));
        api->dbus_fd = -1;
        return false;
    }
    api->handle = api->open();
    if (!api->handle) {
        dlclose(api->library);
        memset(api, 0, sizeof(*api));
        api->dbus_fd = -1;
        return false;
    }
    return true;
#else
    return lipc_open_dbus_session(api, "/var/run/dbus/system_bus_socket", deadline_ms);
#endif
}

static void lipc_close_session(struct lipc_api *api) {
    if (api->dbus_fd >= 0) close(api->dbus_fd);
#ifdef AIDOKU_STARTUP_PORTRAIT_TEST
    if (api->handle && api->close) api->close(api->handle);
    if (api->library) dlclose(api->library);
#endif
    memset(api, 0, sizeof(*api));
    api->dbus_fd = -1;
}

static bool is_rust_ascii_ws(unsigned char c) {
    return c == ' ' || c == '\t' || c == '\n' || c == '\r' || c == '\x0c';
}

static bool normalize_lipc_string(const char *raw, size_t len, bool trim, size_t max_len,
                                  char out[MAX_NATIVE_VALUE_BYTES + 1], size_t *out_len) {
    if (len > max_len || !valid_utf8((const unsigned char *)raw, len)) return false;
    const char *start = raw;
    size_t span = len;
    if (trim) {
        while (span > 0 && is_rust_ascii_ws((unsigned char)*start)) {
            start++;
            span--;
        }
        while (span > 0 && is_rust_ascii_ws((unsigned char)start[span - 1]))
            span--;
    }
    memcpy(out, start, span);
    out[span] = '\0';
    *out_len = span;
    return true;
}

static bool lipc_query_string(struct lipc_api *api, const char *service,
                              const char *property, uint64_t deadline_ms,
                              bool trim, size_t max_len,
                              char out[MAX_NATIVE_VALUE_BYTES + 1], size_t *out_len) {
    if (!deadline_ok(deadline_ms)) return false;
    char raw_buf[MAX_NATIVE_VALUE_BYTES + 2];
    const char *raw = NULL;
    size_t len = 0;
#ifdef AIDOKU_STARTUP_PORTRAIT_TEST
    char *heap_raw = NULL;
    if (api->dbus_fd < 0) {
        int status = api->get_string(api->handle, service, property, &heap_raw);
        if (!deadline_ok(deadline_ms)) {
            if (status == 0 && heap_raw) api->free_string(heap_raw);
            return false;
        }
        if (status != 0 || heap_raw == NULL) return false;
        len = strnlen(heap_raw, max_len + 1);
        raw = heap_raw;
    } else
#endif
    {
        char member[128];
        int mn = snprintf(member, sizeof(member), "get%sStr", property);
        if (mn <= 0 || (size_t)mn >= sizeof(member)) return false;
        uint32_t serial = 0;
        if (!dbus_send_empty_call(api, service, "/default", service, member, deadline_ms, &serial) ||
            !dbus_recv_string_reply(api, serial, true, deadline_ms,
                                    raw_buf, sizeof(raw_buf), &len))
            return false;
        if (!deadline_ok(deadline_ms)) return false;
        raw = raw_buf;
    }

    bool ok = normalize_lipc_string(raw, len, trim, max_len, out, out_len);
#ifdef AIDOKU_STARTUP_PORTRAIT_TEST
    if (heap_raw) api->free_string(heap_raw);
#endif
    return ok;
}

struct lipc_batch_item {
    const char *service;
    const char *property;
    bool trim;
    bool optional;
    size_t max_len;
    uint64_t item_deadline_ms;
    uint32_t serial;
    bool done;
    bool ok;
    char val[MAX_NATIVE_VALUE_BYTES + 1];
    size_t val_len;
};

/* Pipeline up to 4 read-only LIPC queries in one D-Bus socket write and match
 * replies by serial (handling out-of-order daemon responses and signals). */
static bool lipc_query_batch(struct lipc_api *api, struct lipc_batch_item *items,
                             size_t count, uint64_t deadline_ms) {
    if (count == 0 || count > 4) return false;
    for (size_t i = 0; i < count; ++i) {
        items[i].serial = 0;
        items[i].done = false;
        items[i].ok = false;
        items[i].val[0] = '\0';
        items[i].val_len = 0;
    }
#ifdef AIDOKU_STARTUP_PORTRAIT_TEST
    if (api->dbus_fd < 0) {
        for (size_t i = 0; i < count; ++i) {
            uint64_t dl = items[i].item_deadline_ms ? items[i].item_deadline_ms : deadline_ms;
            items[i].ok = lipc_query_string(api, items[i].service, items[i].property, dl,
                                            items[i].trim, items[i].max_len,
                                            items[i].val, &items[i].val_len);
            items[i].done = true;
            if (!items[i].ok && !items[i].optional) return false;
        }
        return true;
    }
#endif
    if (!deadline_ok(deadline_ms)) return false;
    unsigned char wire[4096];
    size_t wire_len = 0;
    for (size_t i = 0; i < count; ++i) {
        char member[128];
        int mn = snprintf(member, sizeof(member), "get%sStr", items[i].property);
        if (mn <= 0 || (size_t)mn >= sizeof(member)) return false;
        uint32_t serial = dbus_next_serial(api);
        struct dbus_msg_buf call;
        if (!dbus_encode_empty_call(&call, serial, items[i].service, "/default",
                                    items[i].service, member))
            return false;
        if (call.len > sizeof(wire) - wire_len) return false;
        memcpy(wire + wire_len, call.data, call.len);
        wire_len += call.len;
        items[i].serial = serial;
    }
    if (!dbus_write_all(api->dbus_fd, wire, wire_len, deadline_ms)) return false;

    for (;;) {
        size_t pending_req = 0;
        uint64_t opt_deadline = 0;
        bool any_pending = false;
        for (size_t i = 0; i < count; ++i) {
            if (items[i].done) continue;
            any_pending = true;
            if (!items[i].optional) {
                pending_req++;
            } else {
                uint64_t dl = items[i].item_deadline_ms ? items[i].item_deadline_ms : deadline_ms;
                if (dl > opt_deadline) opt_deadline = dl;
            }
        }
        if (!any_pending) return true;

        uint64_t wait_dl = (pending_req > 0) ? deadline_ms : opt_deadline;
        if (!deadline_ok(wait_dl)) return (pending_req == 0);

        struct dbus_frame f;
        if (!dbus_read_frame(api->dbus_fd, wait_dl, &f)) {
            return (pending_req == 0);
        }
        if (f.mtype == 2 || f.mtype == 3) {
            for (size_t i = 0; i < count; ++i) {
                if (items[i].done || items[i].serial != f.reply_serial) continue;
                items[i].done = true;
                uint64_t item_dl = items[i].item_deadline_ms ? items[i].item_deadline_ms : deadline_ms;
                char raw_buf[MAX_NATIVE_VALUE_BYTES + 2];
                size_t raw_len = 0;
                if (deadline_ok(item_dl) &&
                    dbus_extract_string_body(&f, true, raw_buf, sizeof(raw_buf), &raw_len) &&
                    normalize_lipc_string(raw_buf, raw_len, items[i].trim, items[i].max_len,
                                          items[i].val, &items[i].val_len)) {
                    items[i].ok = true;
                }
                if (!items[i].ok && !items[i].optional) {
                    free(f.payload);
                    return false;
                }
                break;
            }
        }
        free(f.payload);
    }
}

static bool stock_sleep_modules(const char *value, size_t len) {
    if (len == 0 || len >= MAX_NATIVE_VALUE_BYTES) return false;
    for (size_t i = 0; i < len; ++i) {
        unsigned char c = (unsigned char)value[i];
        if (!((c >= 'a' && c <= 'z') || c == '_' || c == ' ' ||
              c == '\t' || c == '\r' || c == '\n'))
            return false;
    }
    bool screensaver = false;
    size_t pos = 0;
    while (pos < len) {
        while (pos < len && (value[pos] == ' ' || value[pos] == '\t' ||
                             value[pos] == '\r' || value[pos] == '\n'))
            pos++;
        if (pos >= len) break;
        size_t start = pos;
        while (pos < len && value[pos] != ' ' && value[pos] != '\t' &&
               value[pos] != '\r' && value[pos] != '\n')
            pos++;
        size_t tok_len = pos - start;
        if (tok_len == 11 && memcmp(value + start, "screensaver", 11) == 0) {
            screensaver = true;
        } else if (!((tok_len == 10 && memcmp(value + start, "langpicker", 10) == 0) ||
                     (tok_len == 11 && memcmp(value + start, "blankwindow", 11) == 0) ||
                     (tok_len == 3 && memcmp(value + start, "usb", 3) == 0))) {
            return false;
        }
    }
    return screensaver;
}

static bool parse_active_str(const char *val, size_t len) {
    return len == 6 && memcmp(val, "active", 6) == 0;
}

static const char *parse_mode_str(const char *val, size_t len) {
    if (len == 2 && memcmp(val, "Y8", 2) == 0) return "Y8";
    if (len == 5 && memcmp(val, "Y8INV", 5) == 0) return "Y8INV";
    return NULL;
}

static const char *parse_direction_str(const char *val, size_t len, const char *profile) {
    if (len != 1) return NULL;
    if (val[0] == 'U') return "U";
    if (val[0] == 'D') return "D";
    if (strcmp(profile, "scribe") == 0) {
        if (val[0] == 'L') return "U";
        if (val[0] == 'R') return "D";
    }
    return NULL;
}

static const char *lipc_read_direction(struct lipc_api *api, const char *profile,
                                       uint64_t deadline_ms) {
    char val[MAX_NATIVE_VALUE_BYTES + 1];
    size_t len = 0;
    if (!lipc_query_string(api, "com.lab126.winmgr", "accelerometer", deadline_ms,
                           true, MAX_NATIVE_VALUE_BYTES, val, &len))
        return NULL;
    return parse_direction_str(val, len, profile);
}

/* ---- Read-only framebuffer observation ---- */

struct fb_observation {
    uint32_t rotation;
    uint64_t words[LAYOUT_WORDS];
};

static bool fb_build_layout(const struct fb_var_screeninfo *var,
                            const struct fb_fix_screeninfo *fix,
                            uint64_t words[LAYOUT_WORDS]) {
    uint64_t bpp = 0;
    if (var->bits_per_pixel == 8) bpp = 1;
    else if (var->bits_per_pixel == 32) bpp = 4;
    else return false;

    if (var->xres == 0 || var->yres == 0) return false;
    if ((uint64_t)var->xres > (uint64_t)SIZE_MAX / bpp) return false;
    uint64_t row_bytes = (uint64_t)var->xres * bpp;
    if ((uint64_t)fix->line_length < row_bytes) return false;
    if ((uint64_t)fix->line_length > (uint64_t)SSIZE_MAX / (uint64_t)var->yres) return false;
    uint64_t visible_bytes = (uint64_t)fix->line_length * (uint64_t)var->yres;
    if (var->xres_virtual < var->xres || var->yres_virtual < var->yres ||
        var->xoffset != 0 || var->yoffset != 0 ||
        (uint64_t)fix->smem_len < visible_bytes || var->rotate > 3)
        return false;

    words[0] = var->xres;
    words[1] = var->yres;
    words[2] = var->xres_virtual;
    words[3] = var->yres_virtual;
    words[4] = var->xoffset;
    words[5] = var->yoffset;
    words[6] = var->bits_per_pixel;
    words[7] = var->grayscale;
    words[8] = var->nonstd;
    words[9] = var->red.offset;
    words[10] = var->red.length;
    words[11] = var->red.msb_right;
    words[12] = var->green.offset;
    words[13] = var->green.length;
    words[14] = var->green.msb_right;
    words[15] = var->blue.offset;
    words[16] = var->blue.length;
    words[17] = var->blue.msb_right;
    words[18] = var->transp.offset;
    words[19] = var->transp.length;
    words[20] = var->transp.msb_right;
    words[21] = (uint64_t)fix->smem_start;
    words[22] = fix->smem_len;
    words[23] = fix->type;
    words[24] = fix->type_aux;
    words[25] = fix->visual;
    words[26] = fix->line_length;
    words[27] = fix->xpanstep;
    words[28] = fix->ypanstep;
    words[29] = fix->ywrapstep;
    words[30] = (uint64_t)fix->mmio_start;
    words[31] = fix->mmio_len;
    words[32] = fix->accel;
    words[33] = fix->capabilities;
    words[34] = var->vmode;
    return true;
}

static bool fb_read_once(int fd, struct fb_var_screeninfo *var,
                         struct fb_fix_screeninfo *fix) {
    memset(var, 0, sizeof(*var));
    memset(fix, 0, sizeof(*fix));
#ifdef AIDOKU_STARTUP_PORTRAIT_TEST
    (void)fd;
    typedef int (*test_fb_fn)(struct fb_var_screeninfo *, struct fb_fix_screeninfo *);
    static test_fb_fn hook = NULL;
    static bool looked_up = false;
    if (!looked_up) {
        looked_up = true;
        const char *lib_path = getenv("AIDOKU_TEST_LIPC_LIBRARY");
        if (lib_path && *lib_path) {
            void *h = dlopen(lib_path, RTLD_NOW | RTLD_LOCAL);
            if (h) hook = (test_fb_fn)dlsym(h, "aidoku_test_fb_probe");
        }
    }
    if (hook) return hook(var, fix) == 0;
#endif
    return ioctl(fd, FBIOGET_VSCREENINFO, var) == 0 &&
           ioctl(fd, FBIOGET_FSCREENINFO, fix) == 0;
}

static bool probe_native_framebuffer(struct fb_observation *out) {
#ifdef AIDOKU_STARTUP_PORTRAIT_TEST
    int fd = -1;
    const char *lib_path = getenv("AIDOKU_TEST_LIPC_LIBRARY");
    if (!lib_path || !*lib_path) {
        fd = open("/dev/fb0", O_RDONLY | O_CLOEXEC);
        if (fd < 0) return false;
    }
#else
    int fd = open("/dev/fb0", O_RDONLY | O_CLOEXEC);
    if (fd < 0) return false;
#endif
    struct fb_var_screeninfo v1, v2;
    struct fb_fix_screeninfo f1, f2;
    uint64_t w1[LAYOUT_WORDS], w2[LAYOUT_WORDS];
    bool ok = fb_read_once(fd, &v1, &f1) && fb_build_layout(&v1, &f1, w1) &&
              fb_read_once(fd, &v2, &f2) && fb_build_layout(&v2, &f2, w2) &&
              v1.rotate == v2.rotate && memcmp(w1, w2, sizeof(w1)) == 0;
    if (fd >= 0) close(fd);
    if (!ok) return false;
    out->rotation = v1.rotate;
    memcpy(out->words, w1, sizeof(w1));
    return true;
}

static bool fb_observation_equal(const struct fb_observation *a, const struct fb_observation *b) {
    return a->rotation == b->rotation && memcmp(a->words, b->words, sizeof(a->words)) == 0;
}

static bool format_layout_token(const struct fb_observation *fb, char *buf, size_t cap) {
    size_t used = 0;
    for (size_t i = 0; i < LAYOUT_WORDS; ++i) {
        int n = snprintf(buf + used, cap - used, "%s%" PRIu64, i == 0 ? "" : ":", fb->words[i]);
        if (n <= 0 || (size_t)n >= cap - used) return false;
        used += (size_t)n;
    }
    return used > 0 && used <= 2048;
}

/* ---- Read-only portrait sensor discovery (evdev + sysfs shortlist) ---- */

static unsigned long evdev_ior(unsigned number, size_t bytes) {
    return (2UL << 30) | ((unsigned long)bytes << 16) | ((unsigned long)'E' << 8) | number;
}

static bool has_bit(const unsigned long *bits, size_t words, size_t bit) {
    size_t idx = bit / WORD_BITS;
    return idx < words && (bits[idx] & (1UL << (bit % WORD_BITS))) != 0;
}

static bool pressure_only_axes(const unsigned long axes[ABS_WORDS]) {
    for (size_t i = 0; i < ABS_WORDS; ++i) {
        unsigned long expected = (i == (size_t)ABS_PRESSURE_CODE / WORD_BITS)
                                     ? (1UL << ((size_t)ABS_PRESSURE_CODE % WORD_BITS))
                                     : 0UL;
        if (axes[i] != expected) return false;
    }
    return true;
}

static bool has_digitizer_keys(const unsigned long keys[KEY_WORDS]) {
    for (size_t key = 0x140; key <= 0x14f; ++key)
        if (has_bit(keys, KEY_WORDS, key)) return true;
    return false;
}

static bool ascii_ieq(const char *a, const char *b, size_t len) {
    for (size_t i = 0; i < len; ++i) {
        unsigned char ca = (unsigned char)a[i];
        unsigned char cb = (unsigned char)b[i];
        if (ca >= 'A' && ca <= 'Z') ca = (unsigned char)(ca - 'A' + 'a');
        if (cb >= 'A' && cb <= 'Z') cb = (unsigned char)(cb - 'A' + 'a');
        if (ca != cb) return false;
    }
    return true;
}

static bool known_portrait_sensor_name(const char *name, size_t len) {
    if (len == 14 && ascii_ieq(name, "bma4xy_feature", 14)) return true;
    if (len >= 5) {
        for (size_t i = 0; i + 5 <= len; ++i)
            if (ascii_ieq(name + i, "kx132", 5)) return true;
    }
    return false;
}

struct evdev_entry {
    unsigned index;
    uint64_t fs_dev;
    uint64_t inode;
    dev_t rdev;
    char name[SENSOR_NAME_BYTES];
    size_t name_len;
};

struct evdev_snapshot {
    size_t count;
    struct evdev_entry entries[MAX_EVENT_INDEX + 1];
};

static bool read_small_file(const char *path, char *buf, size_t max_bytes, size_t *out_len) {
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return false;
    size_t total = 0;
    for (;;) {
        ssize_t got = read(fd, buf + total, max_bytes - total);
        if (got < 0 && errno == EINTR) continue;
        if (got < 0) { close(fd); return false; }
        if (got == 0) break;
        total += (size_t)got;
        if (total == max_bytes) {
            char extra;
            ssize_t more;
            do { more = read(fd, &extra, 1); } while (more < 0 && errno == EINTR);
            close(fd);
            if (more != 0) return false;
            *out_len = total;
            return true;
        }
    }
    close(fd);
    *out_len = total;
    return true;
}

static bool parse_sysfs_dev(const char *buf, size_t len, uint64_t *maj, uint64_t *min) {
    if (len > 0 && buf[len - 1] == '\n') len--;
    const char *colon = memchr(buf, ':', len);
    if (!colon) return false;
    size_t left_len = (size_t)(colon - buf);
    size_t right_len = len - left_len - 1;
    return parse_u64_strict(buf, left_len, maj) &&
           parse_u64_strict(colon + 1, right_len, min);
}

static bool capture_evdev_snapshot(struct evdev_snapshot *snap) {
    snap->count = 0;
    for (unsigned idx = 0; idx <= MAX_EVENT_INDEX; ++idx) {
        char dev_path[64], sys_dev[96], sys_name[96];
        snprintf(dev_path, sizeof(dev_path), "/dev/input/event%u", idx);
        struct stat st;
        if (lstat(dev_path, &st) != 0) {
            if (errno == ENOENT) continue;
            return false;
        }
        if (!S_ISCHR(st.st_mode)) return false;

        snprintf(sys_dev, sizeof(sys_dev), "/sys/class/input/event%u/dev", idx);
        char dev_buf[64];
        size_t dev_len = 0;
        uint64_t maj = 0, min = 0;
        if (!read_small_file(sys_dev, dev_buf, sizeof(dev_buf), &dev_len) ||
            !parse_sysfs_dev(dev_buf, dev_len, &maj, &min) ||
            (uint64_t)major(st.st_rdev) != maj ||
            (uint64_t)minor(st.st_rdev) != min)
            return false;

        snprintf(sys_name, sizeof(sys_name), "/sys/class/input/event%u/device/name", idx);
        char name_buf[SENSOR_NAME_BYTES];
        size_t name_len = 0;
        if (!read_small_file(sys_name, name_buf, sizeof(name_buf), &name_len))
            return false;
        if (name_len > 0 && name_buf[name_len - 1] == '\n') name_len--;
        if (name_len > SENSOR_NAME_BYTES - 1) return false;
        for (size_t j = 0; j < name_len; ++j)
            if (name_buf[j] == '\0' || name_buf[j] == '\n' || name_buf[j] == '\r')
                return false;

        struct evdev_entry *e = &snap->entries[snap->count++];
        e->index = idx;
        e->fs_dev = (uint64_t)st.st_dev;
        e->inode = (uint64_t)st.st_ino;
        e->rdev = st.st_rdev;
        memcpy(e->name, name_buf, name_len);
        e->name[name_len] = '\0';
        e->name_len = name_len;
    }
    return true;
}

static bool evdev_snapshot_equal(const struct evdev_snapshot *a, const struct evdev_snapshot *b) {
    if (a->count != b->count) return false;
    for (size_t i = 0; i < a->count; ++i) {
        const struct evdev_entry *ea = &a->entries[i];
        const struct evdev_entry *eb = &b->entries[i];
        if (ea->index != eb->index || ea->fs_dev != eb->fs_dev ||
            ea->inode != eb->inode || ea->rdev != eb->rdev ||
            ea->name_len != eb->name_len ||
            memcmp(ea->name, eb->name, ea->name_len) != 0)
            return false;
    }
    return true;
}

/* Returns 1 if recognized sensor, 0 if not a sensor, -1 on I/O error. */
static int inspect_evdev_sensor(int fd, char name_out[SENSOR_NAME_BYTES], size_t *name_len_out) {
    struct stat st;
    if (fstat(fd, &st) != 0) return -1;
    if (!S_ISCHR(st.st_mode)) return 0;

    unsigned long ev_bits[1] = {0};
    if (ioctl(fd, evdev_ior(0x20, sizeof(ev_bits)), ev_bits) < 0) return -1;
    if (!has_bit(ev_bits, 1, EV_ABS_CODE)) return 0;

    unsigned long abs_bits[ABS_WORDS] = {0};
    if (ioctl(fd, evdev_ior(0x20 + EV_ABS_CODE, sizeof(abs_bits)), abs_bits) < 0) return -1;
    if (!pressure_only_axes(abs_bits)) return 0;

    if (has_bit(ev_bits, 1, EV_KEY_CODE)) {
        unsigned long key_bits[KEY_WORDS] = {0};
        if (ioctl(fd, evdev_ior(0x20 + EV_KEY_CODE, sizeof(key_bits)), key_bits) < 0) return -1;
        if (has_digitizer_keys(key_bits)) return 0;
    }

    char name[SENSOR_NAME_BYTES];
    memset(name, 0, sizeof(name));
    if (ioctl(fd, evdev_ior(0x06, sizeof(name)), name) < 0) return -1;
    name[SENSOR_NAME_BYTES - 1] = '\0';
    size_t len = strlen(name);
    if (!known_portrait_sensor_name(name, len)) return 0;
    memcpy(name_out, name, len + 1);
    *name_len_out = len;
    return 1;
}

static bool query_sensor_pressure(int fd) {
    int32_t info[6] = {0};
    return ioctl(fd, evdev_ior(0x40 + ABS_PRESSURE_CODE, sizeof(info)), info) == 0;
}

struct sensor_probe_state {
    pthread_mutex_t mu;
    pthread_cond_t cv;
    bool ready;
    bool ok;
    bool automatic;
};

static void sensor_probe_publish(struct sensor_probe_state *state, bool ok, bool automatic) {
    if (!state) return;
    pthread_mutex_lock(&state->mu);
    if (!state->ready) {
        state->ok = ok;
        state->automatic = automatic;
        state->ready = true;
        pthread_cond_signal(&state->cv);
    }
    pthread_mutex_unlock(&state->mu);
}

static bool parse_sysfs_bitmap(const char *buf, size_t len, unsigned long *out, size_t out_words) {
    memset(out, 0, out_words * sizeof(*out));
    while (len > 0 && (buf[len - 1] == '\n' || buf[len - 1] == '\r' || buf[len - 1] == ' ')) len--;
    if (len == 0) return false;
    unsigned long parsed[64];
    size_t count = 0, pos = 0;
    const size_t max_hex_digits = sizeof(unsigned long) * 2U;
    while (pos < len) {
        if (count >= sizeof(parsed) / sizeof(*parsed)) return false;
        size_t start = pos;
        unsigned long word = 0;
        while (pos < len && buf[pos] != ' ') {
            unsigned char c = (unsigned char)buf[pos];
            unsigned long digit;
            if (c >= '0' && c <= '9') digit = (unsigned long)(c - '0');
            else if (c >= 'a' && c <= 'f') digit = (unsigned long)(c - 'a' + 10);
            else if (c >= 'A' && c <= 'F') digit = (unsigned long)(c - 'A' + 10);
            else return false;
            if (pos - start >= max_hex_digits) return false;
            word = (word << 4) | digit;
            pos++;
        }
        if (pos == start) return false;
        parsed[count++] = word;
        if (pos < len) {
            if (buf[pos] != ' ') return false;
            pos++;
        }
    }
    for (size_t i = 0; i < count; ++i) {
        size_t lsb_index = count - 1 - i;
        if (lsb_index < out_words) out[lsb_index] = parsed[i];
        else if (parsed[i] != 0) return false;
    }
    return true;
}

/* Verify capabilities of one name-matched candidate purely via kernel sysfs so
 * we avoid opening/closing evdev (which blocks ~85 ms in Linux 4.9 RCU release).
 * Returns 1 if verified portrait sensor, 0 if not matching, -1 if sysfs unreadable. */
static int verify_sensor_via_sysfs_caps(unsigned idx) {
    char path[128], buf[512];
    size_t len = 0;
    unsigned long ev_bits[1], abs_bits[ABS_WORDS], key_bits[KEY_WORDS];
    snprintf(path, sizeof(path), "/sys/class/input/event%u/device/capabilities/ev", idx);
    if (!read_small_file(path, buf, sizeof(buf), &len) || !parse_sysfs_bitmap(buf, len, ev_bits, 1))
        return -1;
    snprintf(path, sizeof(path), "/sys/class/input/event%u/device/capabilities/abs", idx);
    if (!read_small_file(path, buf, sizeof(buf), &len) || !parse_sysfs_bitmap(buf, len, abs_bits, ABS_WORDS))
        return -1;
    snprintf(path, sizeof(path), "/sys/class/input/event%u/device/capabilities/key", idx);
    if (!read_small_file(path, buf, sizeof(buf), &len) || !parse_sysfs_bitmap(buf, len, key_bits, KEY_WORDS))
        return -1;
    if (!has_bit(ev_bits, 1, EV_ABS_CODE)) return 0;
    if (!pressure_only_axes(abs_bits)) return 0;
    if (has_bit(ev_bits, 1, EV_KEY_CODE) && has_digitizer_keys(key_bits)) return 0;
    return 1;
}

/* Returns true on success (setting *automatic), false on I/O or ambiguity error. */
static bool observe_native_portrait_sensor(bool *automatic, struct sensor_probe_state *notify) {
#ifdef AIDOKU_STARTUP_PORTRAIT_TEST
    const char *lib_path = getenv("AIDOKU_TEST_LIPC_LIBRARY");
    if (lib_path && *lib_path) {
        void *h = dlopen(lib_path, RTLD_NOW | RTLD_LOCAL);
        if (h) {
            typedef int (*test_sensor_fn)(bool *);
            test_sensor_fn hook = (test_sensor_fn)dlsym(h, "aidoku_test_sensor_observe");
            if (hook) {
                bool ok = (hook(automatic) == 0);
                sensor_probe_publish(notify, ok, ok ? *automatic : false);
                return ok;
            }
        }
    }
#endif
    struct evdev_snapshot snap;
    if (capture_evdev_snapshot(&snap)) {
        /* Fast read-only sysfs path: only read capabilities for name-matched
         * candidates (1 device on Scribe, 0 on PW6), avoiding evdev close RCU wait. */
        bool sysfs_ok = true;
        size_t sysfs_matches = 0;
        for (size_t i = 0; i < snap.count; ++i) {
            const struct evdev_entry *e = &snap.entries[i];
            if (!known_portrait_sensor_name(e->name, e->name_len)) continue;
            int v = verify_sensor_via_sysfs_caps(e->index);
            if (v < 0) { sysfs_ok = false; break; }
            if (v == 1) sysfs_matches++;
        }
        if (sysfs_ok) {
            if (sysfs_matches > 1) return false;
            struct evdev_snapshot recheck;
            if (capture_evdev_snapshot(&recheck) && evdev_snapshot_equal(&snap, &recheck)) {
                *automatic = (sysfs_matches == 1);
                sensor_probe_publish(notify, true, *automatic);
                return true;
            }
        }

        int found_fd = -1;
        bool current = true;
        for (size_t i = 0; i < snap.count; ++i) {
            const struct evdev_entry *e = &snap.entries[i];
            if (!known_portrait_sensor_name(e->name, e->name_len)) continue;
            char dev_path[64];
            snprintf(dev_path, sizeof(dev_path), "/dev/input/event%u", e->index);
            int fd = open(dev_path, O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
            if (fd < 0) {
                current = false;
                break;
            }
            struct stat st;
            if (fstat(fd, &st) != 0 || !S_ISCHR(st.st_mode) ||
                (uint64_t)st.st_dev != e->fs_dev || (uint64_t)st.st_ino != e->inode ||
                st.st_rdev != e->rdev) {
                close(fd);
                current = false;
                break;
            }
            char name[SENSOR_NAME_BYTES];
            size_t name_len = 0;
            int inspected = inspect_evdev_sensor(fd, name, &name_len);
            if (inspected != 1 || name_len != e->name_len ||
                memcmp(name, e->name, name_len) != 0) {
                close(fd);
                current = false;
                break;
            }
            if (found_fd >= 0) {
                close(fd);
                close(found_fd);
                return false; /* Multiple recognized sensors are ambiguous. */
            }
            found_fd = fd;
        }
        if (current && found_fd >= 0) {
            struct evdev_snapshot recheck;
            if (capture_evdev_snapshot(&recheck) && evdev_snapshot_equal(&snap, &recheck)) {
                bool ok = query_sensor_pressure(found_fd);
                if (ok) {
                    *automatic = true;
                    /* Publish readiness before closing the read-only evdev fd so
                     * Linux 4.9 evdev_release() synchronize_rcu() overlaps the
                     * remaining LIPC queries and calibration publication. */
                    sensor_probe_publish(notify, true, true);
                    close(found_fd);
                    return true;
                }
                close(found_fd);
                return false;
            }
        }
        if (found_fd >= 0) close(found_fd);
    }

    /* Authoritative fallback scan across event0..event31. */
    int found_fd = -1;
    for (unsigned idx = 0; idx <= MAX_EVENT_INDEX; ++idx) {
        char dev_path[64];
        snprintf(dev_path, sizeof(dev_path), "/dev/input/event%u", idx);
        int fd = open(dev_path, O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
        if (fd < 0) {
            if (errno == ENOENT) continue;
            if (found_fd >= 0) close(found_fd);
            return false;
        }
        char name[SENSOR_NAME_BYTES];
        size_t name_len = 0;
        int inspected = inspect_evdev_sensor(fd, name, &name_len);
        if (inspected < 0) {
            close(fd);
            if (found_fd >= 0) close(found_fd);
            return false;
        }
        if (inspected == 1) {
            if (found_fd >= 0) {
                close(fd);
                close(found_fd);
                return false;
            }
            found_fd = fd;
        } else {
            close(fd);
        }
    }
    if (found_fd >= 0) {
        bool ok = query_sensor_pressure(found_fd);
        if (ok) {
            *automatic = true;
            sensor_probe_publish(notify, true, true);
            close(found_fd);
            return true;
        }
        close(found_fd);
        return false;
    }
    *automatic = false;
    sensor_probe_publish(notify, true, false);
    return true;
}

/* ---- JSON formatting & atomic exclusive calibration publication ---- */

struct json_buf {
    char *data;
    size_t len;
    size_t cap;
    bool overflow;
};

static void jb_append_raw(struct json_buf *jb, const char *s, size_t n) {
    if (jb->overflow || n > jb->cap - jb->len) {
        jb->overflow = true;
        return;
    }
    memcpy(jb->data + jb->len, s, n);
    jb->len += n;
}

static void jb_append_str(struct json_buf *jb, const char *s) {
    jb_append_raw(jb, s, strlen(s));
}

static void jb_append_u64(struct json_buf *jb, uint64_t v) {
    char tmp[32];
    int n = snprintf(tmp, sizeof(tmp), "%" PRIu64, v);
    if (n <= 0 || (size_t)n >= sizeof(tmp)) {
        jb->overflow = true;
        return;
    }
    jb_append_raw(jb, tmp, (size_t)n);
}

static void jb_append_json_string(struct json_buf *jb, const char *s, size_t n) {
    jb_append_raw(jb, "\"", 1);
    for (size_t i = 0; i < n; ++i) {
        unsigned char c = (unsigned char)s[i];
        if (c == '"') {
            jb_append_raw(jb, "\\\"", 2);
        } else if (c == '\\') {
            jb_append_raw(jb, "\\\\", 2);
        } else if (c < 0x20) {
            char esc[8];
            int k = snprintf(esc, sizeof(esc), "\\u%04x", (unsigned)c);
            if (k != 6) { jb->overflow = true; return; }
            jb_append_raw(jb, esc, 6);
        } else {
            jb_append_raw(jb, (const char *)&c, 1);
        }
    }
    jb_append_raw(jb, "\"", 1);
}

static void jb_append_exec(struct json_buf *jb, const struct exec_identity *ex) {
    jb_append_str(jb, "{\"path\":");
    jb_append_json_string(jb, ex->path, ex->path_len);
    jb_append_str(jb, ",\"device\":");
    jb_append_u64(jb, ex->device);
    jb_append_str(jb, ",\"inode\":");
    jb_append_u64(jb, ex->inode);
    jb_append_str(jb, "}");
}

static void jb_append_proc(struct json_buf *jb, const struct proc_identity *p) {
    jb_append_str(jb, "{\"pid\":");
    jb_append_u64(jb, p->pid);
    jb_append_str(jb, ",\"parent\":");
    jb_append_u64(jb, p->parent);
    jb_append_str(jb, ",\"group\":");
    jb_append_u64(jb, p->group);
    jb_append_str(jb, ",\"session\":");
    jb_append_u64(jb, p->session);
    jb_append_str(jb, ",\"birth\":");
    jb_append_u64(jb, p->birth);
    jb_append_str(jb, ",\"executable\":");
    jb_append_exec(jb, &p->executable);
    jb_append_str(jb, "}");
}

static bool format_startup_calibration(const struct lease_context *ctx,
                                       const struct lease_identity *lease,
                                       const char *profile, const char *mode,
                                       const char *direction,
                                       const struct fb_observation *fb,
                                       char out[MAX_MARKER_BYTES], size_t *out_len) {
    char layout[2064];
    if (!format_layout_token(fb, layout, sizeof(layout))) return false;
    struct json_buf jb = {.data = out, .len = 0, .cap = MAX_MARKER_BYTES, .overflow = false};
    jb_append_str(&jb, "{\"version\":1,\"generation\":");
    jb_append_u64(&jb, ctx->generation);
    jb_append_str(&jb, ",\"nonce\":");
    jb_append_json_string(&jb, ctx->nonce, strlen(ctx->nonce));
    jb_append_str(&jb, ",\"launcher\":");
    jb_append_proc(&jb, &lease->launcher);
    jb_append_str(&jb, ",\"publisher\":");
    jb_append_exec(&jb, &lease->self.executable);
    jb_append_str(&jb, ",\"profile\":");
    jb_append_json_string(&jb, profile, strlen(profile));
    jb_append_str(&jb, ",\"native_mode\":");
    jb_append_json_string(&jb, mode, strlen(mode));
    jb_append_str(&jb, ",\"native_direction\":");
    jb_append_json_string(&jb, direction, strlen(direction));
    jb_append_str(&jb, ",\"raw_rotation\":");
    jb_append_u64(&jb, fb->rotation);
    jb_append_str(&jb, ",\"layout\":");
    jb_append_json_string(&jb, layout, strlen(layout));
    jb_append_str(&jb, "}\n");
    if (jb.overflow || jb.len == 0 || jb.len > MAX_MARKER_BYTES) return false;
    *out_len = jb.len;
    return true;
}

static bool lease_still_valid(const struct lease_context *ctx,
                              const struct lease_identity *initial) {
    struct lease_identity current;
    return capture_lease(ctx, &current) && lease_equal(initial, &current);
}

static bool publish_calibration_record(const struct lease_context *ctx,
                                       const struct lease_identity *initial,
                                       const char *content, size_t content_len) {
    static const char *TARGET = "native-portrait-calibration";
    static const char *PENDING = "native-portrait-calibration.pending";

    if (content_len > MAX_MARKER_BYTES)
        return false;

    int fd = openat(ctx->dir.fd, PENDING,
                    O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0600);
    if (fd < 0) return false;

    bool ok = write_all_fd(fd, content, content_len) &&
              lease_still_valid(ctx, initial);
    if (close(fd) < 0 || !ok) return false;

    return syscall(SYS_renameat2, ctx->dir.fd, PENDING, ctx->dir.fd, TARGET,
                   (unsigned int)RENAME_NOREPLACE) == 0;
}

static bool publish_done(int dir_fd, const char *done) {
    int fd = openat(dir_fd, "native-read-done.pending",
                    O_WRONLY | O_CLOEXEC | O_CREAT | O_EXCL, 0600);
    if (fd < 0) return false;
    size_t length = strlen(done);
    bool wrote = write_all_fd(fd, done, length);
    if (close(fd) < 0 || !wrote) return false;
    return renameat(dir_fd, "native-read-done.pending", dir_fd, "native-read-done") == 0;
}

static void *sensor_probe_worker(void *arg) {
    struct sensor_probe_state *state = (struct sensor_probe_state *)arg;
    bool automatic = false;
    bool ok = observe_native_portrait_sensor(&automatic, state);
    sensor_probe_publish(state, ok, ok ? automatic : false);
    return NULL;
}

static bool run_calibration(const struct lease_context *ctx, const char *profile,
                            bool observe_sleep, char result[16], size_t *result_len) {
    struct lease_identity initial;
    if (!capture_lease(ctx, &initial)) return false;
    /* Startup calibration must precede application initialization and sleep. */
    if (initial.optionals[0].present || initial.optionals[2].present) return false;

    uint64_t started = monotonic_ms();
    if (started == UINT64_MAX) return false;
    uint64_t deadline = started + TRANSACTION_TIMEOUT_MS;

    /* Overlap the read-only evdev sensor scan and its Linux 4.9 evdev_release
     * synchronize_rcu() close wait across the entire LIPC session and record
     * publication. This runs only after launcher permission and lease checks succeed. */
    struct sensor_probe_state sensor_state = {
        .mu = PTHREAD_MUTEX_INITIALIZER,
        .cv = PTHREAD_COND_INITIALIZER,
        .ready = false,
        .ok = false,
        .automatic = false,
    };
    pthread_t sensor_thread;
    bool sensor_async =
        (pthread_create(&sensor_thread, NULL, sensor_probe_worker, &sensor_state) == 0);

    struct lipc_api api;
    if (!lipc_open_session(&api, deadline)) {
        if (sensor_async) (void)pthread_join(sensor_thread, NULL);
        pthread_cond_destroy(&sensor_state.cv);
        pthread_mutex_destroy(&sensor_state.mu);
        return false;
    }

    bool sleep_supported = false;
    const char *mode = NULL;
    const char *direction = NULL;
    struct fb_observation fb_before, fb_after;
    bool automatic = false;
    bool observed_ok = false;

    do {
        /* Pipeline initial sleep-capability + active-state + epdcMode queries
         * into one D-Bus socket round-trip before framebuffer sampling. */
        struct lipc_batch_item pre[3];
        size_t pre_count = 0;
        int idx_sleep = -1;
        if (observe_sleep) {
            uint64_t cap_now = monotonic_ms();
            uint64_t cap_deadline = (cap_now != UINT64_MAX && cap_now + CAPABILITY_TIMEOUT_MS < deadline)
                                        ? cap_now + CAPABILITY_TIMEOUT_MS
                                        : deadline;
            idx_sleep = (int)pre_count;
            pre[pre_count++] = (struct lipc_batch_item){
                .service = "com.lab126.blanket",
                .property = "load",
                .trim = false,
                .optional = true,
                .max_len = MAX_NATIVE_VALUE_BYTES - 1,
                .item_deadline_ms = cap_deadline,
            };
        }
        int idx_active = (int)pre_count;
        pre[pre_count++] = (struct lipc_batch_item){
            .service = "com.lab126.powerd",
            .property = "state",
            .trim = true,
            .optional = false,
            .max_len = MAX_NATIVE_VALUE_BYTES,
        };
        int idx_mode = (int)pre_count;
        pre[pre_count++] = (struct lipc_batch_item){
            .service = "com.lab126.winmgr",
            .property = "epdcMode",
            .trim = true,
            .optional = false,
            .max_len = MAX_NATIVE_VALUE_BYTES,
        };
        if (!lipc_query_batch(&api, pre, pre_count, deadline)) break;
        if (idx_sleep >= 0 && pre[idx_sleep].ok) {
            sleep_supported = stock_sleep_modules(pre[idx_sleep].val, pre[idx_sleep].val_len);
        }
        if (!pre[idx_active].ok || !parse_active_str(pre[idx_active].val, pre[idx_active].val_len))
            break;
        if (!pre[idx_mode].ok) break;
        mode = parse_mode_str(pre[idx_mode].val, pre[idx_mode].val_len);
        if (!mode) break;

        if (!probe_native_framebuffer(&fb_before)) break;
        if (sensor_async) {
            pthread_mutex_lock(&sensor_state.mu);
            while (!sensor_state.ready)
                pthread_cond_wait(&sensor_state.cv, &sensor_state.mu);
            bool sensor_ok = sensor_state.ok;
            automatic = sensor_state.automatic;
            pthread_mutex_unlock(&sensor_state.mu);
            if (!sensor_ok) break;
        } else {
            if (!observe_native_portrait_sensor(&automatic, NULL)) break;
        }
        if (automatic) {
            direction = lipc_read_direction(&api, profile, deadline);
            if (!direction) break;
        } else {
            direction = "FIXED";
        }
        if (!probe_native_framebuffer(&fb_after) || !fb_observation_equal(&fb_before, &fb_after))
            break;

        /* Pipeline post-framebuffer re-verification queries in one round-trip. */
        struct lipc_batch_item post[3];
        size_t post_count = 0;
        int idx_rdir = -1;
        if (automatic) {
            idx_rdir = (int)post_count;
            post[post_count++] = (struct lipc_batch_item){
                .service = "com.lab126.winmgr",
                .property = "accelerometer",
                .trim = true,
                .optional = false,
                .max_len = MAX_NATIVE_VALUE_BYTES,
            };
        }
        int idx_rmode = (int)post_count;
        post[post_count++] = (struct lipc_batch_item){
            .service = "com.lab126.winmgr",
            .property = "epdcMode",
            .trim = true,
            .optional = false,
            .max_len = MAX_NATIVE_VALUE_BYTES,
        };
        int idx_ractive = (int)post_count;
        post[post_count++] = (struct lipc_batch_item){
            .service = "com.lab126.powerd",
            .property = "state",
            .trim = true,
            .optional = false,
            .max_len = MAX_NATIVE_VALUE_BYTES,
        };
        if (!lipc_query_batch(&api, post, post_count, deadline)) break;
        if (idx_rdir >= 0) {
            const char *repeated_dir =
                parse_direction_str(post[idx_rdir].val, post[idx_rdir].val_len, profile);
            if (!repeated_dir || strcmp(repeated_dir, direction) != 0) break;
        }
        const char *repeated_mode =
            parse_mode_str(post[idx_rmode].val, post[idx_rmode].val_len);
        if (!repeated_mode || strcmp(repeated_mode, mode) != 0) break;
        if (!parse_active_str(post[idx_ractive].val, post[idx_ractive].val_len)) break;
        observed_ok = true;
    } while (0);

    lipc_close_session(&api);
    bool published = false;
    if (observed_ok && deadline_ok(deadline) && lease_still_valid(ctx, &initial)) {
        static char json[MAX_MARKER_BYTES];
        size_t json_len = 0;
        if (format_startup_calibration(ctx, &initial, profile, mode, direction,
                                       &fb_after, json, &json_len) &&
            publish_calibration_record(ctx, &initial, json, json_len)) {
            published = true;
        }
    }
    if (sensor_async) (void)pthread_join(sensor_thread, NULL);
    pthread_cond_destroy(&sensor_state.cv);
    pthread_mutex_destroy(&sensor_state.mu);
    if (!published) return false;

    if (observe_sleep) {
        int n = snprintf(result, 16, "PUBLISHED %d\n", sleep_supported ? 1 : 0);
        if (n <= 0 || n >= 16) return false;
        *result_len = (size_t)n;
    } else {
        memcpy(result, "PUBLISHED\n", 10);
        *result_len = 10;
    }
    return true;
}

int main(int argc, char **argv) {
    if ((argc != 4 && argc != 5) || !positive_decimal(argv[1]) || !positive_decimal(argv[2]) ||
        strlen(argv[2]) > 20 || !known_profile(argv[3]) ||
        (argc == 5 && strcmp(argv[4], "--capture-sleep-capability") != 0))
        return 64;

    uint32_t parent_pid = 0;
    uint64_t sequence = 0;
    if (!parse_u32_strict(argv[1], strlen(argv[1]), &parent_pid) ||
        parent_pid <= 1 || parent_pid > (uint32_t)INT_MAX ||
        (pid_t)parent_pid != getppid())
        return 1;
    if (!parse_u64_strict(argv[2], strlen(argv[2]), &sequence) || sequence == 0)
        return 64;

    const char *path = getenv("AIDOKU_LAUNCHER_DIR");
    const char *nonce = getenv("AIDOKU_LAUNCH_NONCE");
    const char *gen_text = getenv("AIDOKU_LAUNCH_GENERATION");
    uint64_t generation = 0;
    if (!path || path[0] != '/' || !valid_nonce(nonce) || !gen_text ||
        !parse_u64_strict(gen_text, strlen(gen_text), &generation) || generation == 0)
        return 1;

    group_id = getpid();
    if (getsid(0) != group_id && setsid() != group_id) return 1;
    if (getpgrp() != group_id || getsid(0) != group_id || arm_guard((pid_t)parent_pid) < 0)
        return 1;

    pid_t watchdog = fork();
    if (watchdog < 0) return 1;
    if (watchdog == 0) {
        if (arm_guard(group_id) < 0) stop_group(0);
        for (;;) pause();
    }

    struct lease_context ctx = {0};
    if (!private_dir_open(path, &ctx.dir)) stop_group(0);
    ctx.generation = generation;
    ctx.sequence = sequence;
    ctx.expected_launcher_pid = parent_pid;
    ctx.nonce = nonce;
    snprintf(ctx.expected_generation, sizeof(ctx.expected_generation),
             "%" PRIu64 ":%s\n", generation, nonce);
    snprintf(ctx.expected_nonce, sizeof(ctx.expected_nonce), "%s\n", nonce);
    snprintf(ctx.expected_pid, sizeof(ctx.expected_pid), "%" PRIu32 "\n", parent_pid);
    snprintf(ctx.expected_permission, sizeof(ctx.expected_permission),
             "%ld:%s:%s\n", (long)group_id, argv[2], nonce);

    /* Wait for launcher-gated permission before any firmware library load or IPC. */
    const struct timespec tick = {.tv_nsec = 250000};
    for (;;) {
        char perm_buf[160];
        size_t perm_len = 0;
        enum read_status st = private_dir_read(&ctx.dir, "native-read-go",
                                               perm_buf, sizeof(perm_buf), &perm_len);
        if (st == READ_MISSING) {
            nanosleep(&tick, NULL);
            continue;
        }
        if (st != READ_OK || perm_len != strlen(ctx.expected_permission) ||
            memcmp(perm_buf, ctx.expected_permission, perm_len) != 0)
            stop_group(0);
        break;
    }

    char result[16] = {0};
    size_t used = 0;
    bool ok = run_calibration(&ctx, argv[3], argc == 5, result, &used);

    /* Do not publish completion if launcher ownership or permission was revoked. */
    if (!exact_record_match(&ctx.dir, "pid", ctx.expected_pid, strlen(ctx.expected_pid)) ||
        !exact_record_match(&ctx.dir, "nonce", ctx.expected_nonce, strlen(ctx.expected_nonce)) ||
        !exact_record_match(&ctx.dir, "native-read-go", ctx.expected_permission,
                            strlen(ctx.expected_permission)))
        stop_group(0);

    if (ok) ok = write_all_fd(STDOUT_FILENO, result, used);
    char done[96];
    snprintf(done, sizeof(done), "%s:%s:%d\n", argv[2], nonce, ok ? 0 : 1);
    if (!publish_done(ctx.dir.fd, done)) stop_group(0);
    close(ctx.dir.fd);
    /* Keep the proven session leader alive through the launcher's group reap. */
    for (;;) pause();
}
