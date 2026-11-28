/* Scratch probe for the AQ2 opener. It never writes to the query protocol. */
#include <fcntl.h>
#include <sys/stat.h>
#include <time.h>

#define PREREAD_STAMPS 7
struct preread_trace {
    int enabled;
    unsigned used;
    struct {
        const char *name;
        unsigned long long us;
    } stamps[PREREAD_STAMPS];
};

static void preread_mark(struct preread_trace *trace, const char *name) {
    if (!trace->enabled) return;
    struct timespec time;
    if (trace->used == PREREAD_STAMPS || clock_gettime(CLOCK_BOOTTIME, &time) != 0) {
        trace->enabled = 0;
        return;
    }
    trace->stamps[trace->used].name = name;
    trace->stamps[trace->used++].us = (unsigned long long)time.tv_sec * 1000000 + time.tv_nsec / 1000;
}

static void preread_flush(const struct preread_trace *trace, pid_t parent) {
    if (!trace->enabled || trace->used != PREREAD_STAMPS || getppid() != parent) return;
    // Rust keeps FD 5 close-on-exec. Borrow its live log only after the session
    // is done, so opening the log cannot inflate the AQ2 handshake interval.
    char path[64];
    int n = snprintf(path, sizeof(path), "/proc/%ld/fd/5", (long)parent);
    if (n <= 0 || (size_t)n >= sizeof(path)) return;
    int fd = open(path, O_WRONLY | O_APPEND | O_CLOEXEC | O_NONBLOCK);
    if (fd < 0) return;
    struct stat status;
    if (getppid() == parent && fstat(fd, &status) == 0 && S_ISREG(status.st_mode)) {
        char rows[PREREAD_STAMPS * 120];
        size_t used = 0;
        for (unsigned i = 0; i < trace->used; ++i) {
            n = snprintf(rows + used, sizeof(rows) - used,
                         "aidoku: portrait-preread v1 query %s %llu %ld %ld\n",
                         trace->stamps[i].name, trace->stamps[i].us, (long)parent, (long)getpid());
            if (n <= 0 || (size_t)n >= sizeof(rows) - used) break;
            used += (size_t)n;
            if (i + 1 == trace->used) (void)write(fd, rows, used);
        }
    }
    close(fd);
}
