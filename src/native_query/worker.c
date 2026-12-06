/* Static C11 LIPC session and lighting worker over the system D-Bus Unix socket.
 *
 * Uses `third_party/kindle-dev-kit/c/dbus_lipc` directly so `aidoku-native-query`
 * compiles as a static ARMv7 musl executable with zero firmware `liblipc.so` or
 * glibc dynamic-loader dependencies while preserving the exact AQ1/AQ2 binary
 * session protocol and `--apply-lighting` CLI contract.
 */
#define _GNU_SOURCE
#include "../../third_party/kindle-dev-kit/c/dbus_lipc/kindle_dbus.h"

#include <errno.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/prctl.h>
#include <unistd.h>

#define MAX_VALUE 128
#define MAX_REQUESTS 32
#define CONNECT_TIMEOUT_MS 2000ULL
#define REQUEST_TIMEOUT_MS 2000ULL

struct property {
    const char *service;
    const char *name;
    int integer;
};

/* Opcodes are shared with native_query.rs. Requests never contain names. */
static const struct property properties[] = {
    {"com.lab126.powerd", "state", 0},
    {"com.lab126.winmgr", "epdcMode", 0},
    {"com.lab126.winmgr", "accelerometer", 0},
    {"com.lab126.wifid", "cmState", 0},
    {"com.lab126.powerd", "battLevel", 1},
    {"com.lab126.powerd", "isCharging", 1},
    {"com.lab126.powerd", "flIntensity", 1},
    {"com.lab126.powerd", "currentAmberLevel", 1},
    {"com.lab126.blanket", "load", 0},
};

static int write_all(const void *buffer, size_t length) {
    const unsigned char *position = buffer;
    while (length != 0) {
        ssize_t written = write(STDOUT_FILENO, position, length);
        if (written < 0 && errno == EINTR) continue;
        if (written <= 0) return -1;
        position += written;
        length -= (size_t)written;
    }
    return 0;
}

static int reply(unsigned char opcode, unsigned char status,
                 const void *value, size_t length) {
    if (length > MAX_VALUE) return -1;
    unsigned char frame[4 + MAX_VALUE] = {
        opcode, status, (unsigned char)(length >> 8), (unsigned char)length
    };
    if (length != 0) memcpy(frame + 4, value, length);
    return write_all(frame, 4 + length);
}

static int lighting_value(const char *text, int *value) {
    if (strcmp(text, "-") == 0) { *value = -1; return 1; }
    size_t length = strlen(text);
    if (length == 0 || length > 2) return 0;
    int result = 0;
    for (size_t index = 0; index < length; index++) {
        if (text[index] < '0' || text[index] > '9') return 0;
        result = result * 10 + text[index] - '0';
    }
    if (result > 24) return 0;
    *value = result;
    return 1;
}

static uint64_t next_deadline(uint64_t budget_ms) {
    uint64_t now = kindle_dbus_monotonic_ms();
    if (now == UINT64_MAX) return 0;
    return now + budget_ms;
}

int main(int argc, char **argv) {
    int startup = argc == 2 && strcmp(argv[1], "--startup-session") == 0;
    int lighting = argc == 4 && strcmp(argv[1], "--apply-lighting") == 0;
    int brightness = -1, warmth = -1;
    if (!startup && !lighting && (argc != 2 || strcmp(argv[1], "--session") != 0)) return 64;
    if (lighting && (!lighting_value(argv[2], &brightness) || !lighting_value(argv[3], &warmth))) return 64;
    pid_t parent = getppid();
    if (parent <= 1 || prctl(PR_SET_PDEATHSIG, SIGKILL) != 0 || getppid() != parent)
        return 70;
    signal(SIGPIPE, SIG_IGN);
    /* A lost parent or abandoned session cannot leave a permanent helper. */
    alarm(5);

    struct kindle_dbus_client client;
    if (!kindle_dbus_connect(&client, NULL, next_deadline(CONNECT_TIMEOUT_MS))) {
        return 69;
    }

    if (lighting) {
        int ok = 1;
        uint64_t deadline = next_deadline(REQUEST_TIMEOUT_MS);
        if (brightness >= 0) {
            ok = kindle_dbus_lipc_set_int(
                &client, "com.lab126.powerd", "flIntensity", brightness, deadline) ? 1 : 0;
        }
        if (ok && warmth >= 0) {
            ok = kindle_dbus_lipc_set_int(
                &client, "com.lab126.powerd", "currentAmberLevel", warmth, deadline) ? 1 : 0;
        }
        if (ok) {
            ok = write_all("APPLIED\n", 8) == 0 ? 1 : 0;
        }
        kindle_dbus_close(&client);
        return ok ? 0 : 74;
    }

    int result = 0;
    /* The original command keeps AQ1 and its eight read-only opcodes. Only
     * the explicit extended command advertises the optional blanket read. */
    if (write_all(startup ? "AQ2\n" : "AQ1\n", 4) != 0) result = 74;
    unsigned int requests = 0;
    while (result == 0) {
        unsigned char opcode;
        ssize_t count = read(STDIN_FILENO, &opcode, 1);
        if (count < 0 && errno == EINTR) continue;
        if (count == 0) break;
        if (count != 1 || opcode == 0 || opcode > (startup ? 9 : 8)
            || requests++ >= MAX_REQUESTS) {
            result = 64;
            break;
        }
        const struct property *property = &properties[opcode - 1];
        uint64_t deadline = next_deadline(REQUEST_TIMEOUT_MS);
        if (property->integer) {
            int32_t value = 0;
            if (!kindle_dbus_lipc_get_int(
                    &client, property->service, property->name, deadline, &value)) {
                result = reply(opcode, 1, NULL, 0);
            } else {
                char text[32];
                int length = snprintf(text, sizeof(text), "%d", (int)value);
                if (length < 0 || (size_t)length >= sizeof(text))
                    result = reply(opcode, 2, NULL, 0);
                else
                    result = reply(opcode, 0, text, (size_t)length);
            }
        } else {
            char raw[KINDLE_DBUS_MAX_VALUE_BYTES + 1];
            size_t length = 0;
            if (!kindle_dbus_lipc_get_string(
                    &client, property->service, property->name, false, deadline,
                    raw, sizeof(raw), &length)) {
                result = reply(opcode, 1, NULL, 0);
            } else if (opcode == 9) {
                /* Preserve the legacy CLI's trailing newline and total
                 * byte budget for the strict module parser. */
                if (length >= MAX_VALUE) {
                    result = reply(opcode, 2, NULL, 0);
                } else {
                    char text[MAX_VALUE];
                    memcpy(text, raw, length);
                    text[length] = '\n';
                    result = reply(opcode, 0, text, length + 1);
                }
            } else if (length > MAX_VALUE) {
                result = reply(opcode, 2, NULL, 0);
            } else {
                result = reply(opcode, 0, raw, length);
            }
        }
    }
    kindle_dbus_close(&client);
    return result == 0 ? 0 : 74;
}
