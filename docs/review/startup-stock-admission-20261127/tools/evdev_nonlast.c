/* Disposable firmware guest only. No input reads, events, or exclusive grabs. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <linux/input.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <sys/sysmacros.h>
#include <time.h>
#include <unistd.h>

#define WARMUPS 2
#define PAIRS 24
#define EVENT_FLAGS (O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW)

struct endpoint {
    const char *tag, *name, *guest;
};
static const struct endpoint endpoints[] = {
    {"scribe-power", "bd71828-pwrkey", "aidoku-scribe1-5201"},
    {"scribe-kx132", "kx132-accel", "aidoku-scribe1-5201"},
    {"pw6-power", "bd71828-pwrkey", "aidoku-pw6-5201"},
    {"pw6-touch", "fts_ts", "aidoku-pw6-5201"},
};

/* Bounded metadata read. This function never receives an evdev pathname. */
static int text_line(const char *path, char text[128]) {
    int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return -1;
    size_t used = 0;
    int fault = 0;
    while (used < 128) {
        ssize_t got = read(fd, text + used, 128 - used);
        if (got < 0) { fault = errno; break; }
        if (got == 0) break;
        used += (size_t)got;
    }
    if (close(fd) != 0 && !fault) fault = errno;
    if (!fault && (used < 2 || used == 128 || text[used - 1] != '\n' ||
                   memchr(text, '\0', used) || memchr(text, '\n', used - 1))) fault = EINVAL;
    if (fault) { errno = fault; return -1; }
    text[used - 1] = '\0';
    return 0;
}

static bool find_node(const char *name, char node[40], dev_t *expected) {
    bool found = false;
    for (unsigned index = 0; index < 32; ++index) {
        char path[80], text[128];
        snprintf(path, sizeof(path), "/sys/class/input/event%u/device/name", index);
        if (text_line(path, text) != 0) {
            if (errno == ENOENT) continue;
            return false;
        }
        if (strcmp(text, name) != 0) continue;
        if (found) return false;
        snprintf(path, sizeof(path), "/sys/class/input/event%u/dev", index);
        unsigned hi, lo;
        char extra;
        if (text_line(path, text) != 0 || sscanf(text, "%u:%u%c", &hi, &lo, &extra) != 2 || hi != 13 || lo > 4095)
            return false;
        *expected = makedev(hi, lo);
        snprintf(node, 40, "/dev/input/event%u", index);
        found = true;
    }
    return found;
}

static bool device_is(const struct stat *a, const struct stat *b) {
    return S_ISCHR(a->st_mode) && S_ISCHR(b->st_mode) && a->st_rdev == b->st_rdev &&
           a->st_dev == b->st_dev && a->st_ino == b->st_ino;
}

static bool endpoint_is(int fd, const char *name, const struct stat *identity) {
    struct stat actual;
    char text[128] = {0};
    if (fstat(fd, &actual) != 0 || !device_is(identity, &actual)) return false;
    if (ioctl(fd, EVIOCGNAME(sizeof(text)), text) < 0 || !memchr(text, 0, sizeof(text))) return false;
    return strcmp(text, name) == 0;
}

static bool clock_ns(clockid_t which, uint64_t *ns) {
    struct timespec time;
    if (clock_gettime(which, &time) != 0 || time.tv_sec < 0 || time.tv_nsec < 0 || time.tv_nsec >= 1000000000)
        return false;
    *ns = (uint64_t)time.tv_sec * UINT64_C(1000000000) + (uint64_t)time.tv_nsec;
    return true;
}

struct timing { uint64_t wall, cpu; };
struct pair { struct timing a, b; bool ba; };

static bool sample(const char *node, const char *name, const struct stat *identity,
                   int keeper, bool independent, struct timing *result) {
    int fd = independent ? open(node, EVENT_FLAGS) : fcntl(keeper, F_DUPFD_CLOEXEC, 3);
    if (fd < 0) return false;
    uint64_t wall_start = 0, wall_end, cpu_start = 0, cpu_end;
    bool ready = fd != keeper && endpoint_is(fd, name, identity) &&
                 clock_ns(CLOCK_THREAD_CPUTIME_ID, &cpu_start) && clock_ns(CLOCK_BOOTTIME, &wall_start);
    int stopped = close(fd); /* Never retry close, even on EINTR. */
    if (!clock_ns(CLOCK_BOOTTIME, &wall_end) || !clock_ns(CLOCK_THREAD_CPUTIME_ID, &cpu_end) ||
        !ready || stopped != 0 || wall_end < wall_start || cpu_end < cpu_start ||
        !endpoint_is(keeper, name, identity)) return false;
    result->wall = wall_end - wall_start;
    result->cpu = cpu_end - cpu_start;
    return true;
}

int main(int argc, char **argv) {
    const struct endpoint *e = NULL;
    if (argc != 2) return 64;
    for (size_t i = 0; i < sizeof(endpoints) / sizeof(*endpoints); ++i)
        if (strcmp(argv[1], endpoints[i].tag) == 0) e = &endpoints[i];
    char name[128], node[40];
    if (!e || text_line("/var/local/aidoku-emulator-id", name) != 0 || strcmp(name, e->guest) != 0) {
        fputs("Not the named disposable firmware guest\n", stderr);
        return 64;
    }
    dev_t device = 0;
    struct stat identity, live;
    if (!find_node(e->name, node, &device) || lstat(node, &identity) != 0 ||
        !S_ISCHR(identity.st_mode) || identity.st_rdev != device) {
        fputs("Missing, ambiguous, or replaced evdev endpoint\n", stderr);
        return 65;
    }
    int keeper = open(node, EVENT_FLAGS);
    if (keeper < 0) { perror("open keeper"); return 66; }
    struct pair measurements[WARMUPS + PAIRS];
    bool ok = endpoint_is(keeper, e->name, &identity);
    for (unsigned i = 0; ok && i < WARMUPS + PAIRS; ++i) {
        struct pair *pair = &measurements[i];
        unsigned step = i < WARMUPS ? i : (i - WARMUPS) % 4;
        pair->ba = step == 1 || step == 2;
        ok = sample(node, e->name, &identity, keeper, pair->ba, pair->ba ? &pair->b : &pair->a) &&
             sample(node, e->name, &identity, keeper, !pair->ba, pair->ba ? &pair->a : &pair->b);
        if (!ok) fprintf(stderr, "Invalid close at pair %u\n", i + 1);
    }
    ok = ok && lstat(node, &live) == 0 && device_is(&identity, &live);
    if (close(keeper) != 0) ok = false; /* Untimed final cleanup. */
    if (!ok) return 67;
    printf("evdev-close-v1 %s keeper-verified %u\n", e->tag, WARMUPS + PAIRS);
    for (unsigned i = 0; i < WARMUPS + PAIRS; ++i) {
        const struct pair *p = &measurements[i];
        printf("evdev-close-pair-v1 %02u %s %" PRIu64 " %" PRIu64 " %" PRIu64 " %" PRIu64 "\n",
               i + 1, p->ba ? "ba" : "ab", p->a.wall, p->a.cpu, p->b.wall, p->b.cpu);
    }
    return fflush(stdout) == 0 ? 0 : 68;
}
