// The XPC broker never evaluates plugin code. Each request gets a fresh process
// inheriting the broker's sandbox and one private, bounded socket protocol.
#include "local_worker.h"
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <spawn.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

enum { REQUEST = 1, DATA_CALL = 2, DATA_REPLY = 3, RESULT = 4 };
static const uint32_t magic = 0x55495057;
static const size_t request_limit = 24 * 1024 * 1024;
struct Header { uint32_t magic, kind, count, reserved; };
struct Channel {
    int fd;
    uint64_t deadline;
    LocalCancelled cancelled;
    const void *owner;
};
extern size_t uipilot_service_data_limit(void);
extern size_t uipilot_service_evaluate(const uint8_t *, size_t, uint8_t *, size_t,
                                     LocalCancelled, LocalData, const void *);

static bool stopped(const struct Channel *channel) {
    return clock_gettime_nsec_np(CLOCK_UPTIME_RAW) >= channel->deadline ||
        (channel->cancelled && channel->cancelled(channel->owner));
}

static bool transfer(struct Channel *channel, void *bytes, size_t count, bool writing) {
    size_t offset = 0;
    while (offset < count && !stopped(channel)) {
        struct pollfd watched = {channel->fd, writing ? POLLOUT : POLLIN, 0};
        int ready = poll(&watched, 1, 10);
        if (ready < 0 && errno == EINTR) continue;
        if (ready < 0 || (watched.revents & (POLLERR | POLLNVAL))) return false;
        if (!ready) continue;
        ssize_t used = writing ? send(channel->fd, (uint8_t *)bytes + offset, count - offset, 0)
                               : recv(channel->fd, (uint8_t *)bytes + offset, count - offset, 0);
        if (used < 0 && (errno == EINTR || errno == EAGAIN || errno == EWOULDBLOCK)) continue;
        if (used <= 0) return false;
        offset += (size_t)used;
    }
    return offset == count;
}

static bool send_frame(struct Channel *channel, uint32_t kind, const void *bytes, size_t count) {
    if (!count || count > UINT32_MAX) return false;
    struct Header header = {magic, kind, (uint32_t)count, 0};
    return transfer(channel, &header, sizeof(header), true) &&
        transfer(channel, (void *)bytes, count, true);
}

static bool header(struct Channel *channel, struct Header *value, size_t maximum) {
    return transfer(channel, value, sizeof(*value), false) && value->magic == magic &&
        !value->reserved && value->count > 0 && value->count <= maximum;
}

static bool channel_init(struct Channel *channel, int fd, LocalCancelled cancelled, const void *owner) {
    int flags = fcntl(fd, F_GETFL);
    int no_signal = 1;
    if (flags < 0 || fcntl(fd, F_SETFL, flags | O_NONBLOCK) ||
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &no_signal, sizeof(no_signal))) return false;
    *channel = (struct Channel){fd, clock_gettime_nsec_np(CLOCK_UPTIME_RAW) + 30ULL * 1000000000,
                                cancelled, owner};
    return true;
}

static int reap(pid_t pid, struct Channel *channel) {
    int status;
    while (!stopped(channel)) {
        pid_t result = waitpid(pid, &status, WNOHANG);
        if (result == pid) return WIFEXITED(status) && WEXITSTATUS(status) == 0 ? 1 : -1;
        if (result < 0 && errno != EINTR) return -1;
        struct timespec delay = {0, 1000000};
        nanosleep(&delay, NULL);
    }
    return 0;
}

size_t uipilot_local_worker_run(const char *executable, const uint8_t *request, size_t length,
                               uint8_t *output, size_t capacity, LocalCancelled cancelled,
                               LocalData data, LocalAdmit admit, const void *owner) {
    if (!executable || !request || !length || length > request_limit || !output || !capacity ||
        capacity > 65536 || !cancelled || !data || !admit || cancelled(owner)) return 0;
    int sockets[2];
    if (socketpair(AF_UNIX, SOCK_STREAM, 0, sockets)) return 0;
    posix_spawn_file_actions_t actions;
    posix_spawnattr_t attributes;
    bool actions_ready = posix_spawn_file_actions_init(&actions) == 0;
    bool attributes_ready = posix_spawnattr_init(&attributes) == 0;
    pid_t child = -1;
    int status = EINVAL;
    if (actions_ready && attributes_ready &&
        !posix_spawn_file_actions_addclose(&actions, sockets[0]) &&
        !posix_spawn_file_actions_adddup2(&actions, sockets[1], 3) &&
        (sockets[1] == 3 || !posix_spawn_file_actions_addclose(&actions, sockets[1])) &&
        !posix_spawnattr_setflags(&attributes, POSIX_SPAWN_START_SUSPENDED | POSIX_SPAWN_CLOEXEC_DEFAULT)) {
        char *arguments[] = {(char *)executable, NULL};
        char *environment[] = {"PATH=/usr/bin:/bin", NULL};
        status = posix_spawn(&child, executable, &actions, &attributes, arguments, environment);
    }
    if (attributes_ready) posix_spawnattr_destroy(&attributes);
    if (actions_ready) posix_spawn_file_actions_destroy(&actions);
    close(sockets[1]);
    if (status || child <= 0) { close(sockets[0]); return 0; }
    struct Channel channel;
    size_t completed = 0;
    bool valid = channel_init(&channel, sockets[0], cancelled, owner) &&
        admit(owner, child) && !cancelled(owner) && kill(child, SIGCONT) == 0 &&
        send_frame(&channel, REQUEST, request, length);
    while (valid) {
        struct Header incoming;
        if (!header(&channel, &incoming, uipilot_service_data_limit())) break;
        if (incoming.kind == RESULT) {
            if (incoming.count <= capacity && transfer(&channel, output, incoming.count, false)) {
                completed = incoming.count;
            }
            break;
        }
        if (incoming.kind != DATA_CALL) break;
        uint8_t *call = malloc(incoming.count);
        size_t limit = uipilot_service_data_limit();
        uint8_t *reply = malloc(limit);
        size_t received = 0;
        if (call && reply && transfer(&channel, call, incoming.count, false)) {
            received = data(owner, call, incoming.count, reply, limit);
        }
        valid = received > 0 && received <= limit && send_frame(&channel, DATA_REPLY, reply, received);
        free(call);
        free(reply);
    }
    shutdown(sockets[0], SHUT_RDWR);
    close(sockets[0]);
    if (completed) {
        int outcome = reap(child, &channel);
        if (outcome != 0) return outcome == 1 ? completed : 0;
    }
    kill(child, SIGKILL);
    while (waitpid(child, NULL, 0) < 0 && errno == EINTR) {}
    return 0;
}

#ifdef UIPILOT_ENGINE_WORKER_MAIN
static bool worker_cancelled(const void *raw) {
    const struct Channel *channel = raw;
    struct pollfd watched = {channel->fd, POLLIN, 0};
    int ready = poll(&watched, 1, 0);
    return stopped(channel) || ready < 0 ||
        (ready > 0 && (watched.revents & (POLLHUP | POLLERR | POLLNVAL)));
}

static size_t worker_data(const void *raw, const uint8_t *bytes, size_t count, uint8_t *output, size_t capacity) {
    struct Channel *channel = (struct Channel *)raw;
    struct Header incoming;
    if (count > uipilot_service_data_limit() || !send_frame(channel, DATA_CALL, bytes, count) ||
        !header(channel, &incoming, capacity) || incoming.kind != DATA_REPLY ||
        !transfer(channel, output, incoming.count, false)) return 0;
    return incoming.count;
}

int main(int argc, char **argv) {
    (void)argv;
    if (argc != 1 || fcntl(3, F_SETFD, FD_CLOEXEC)) return 2;
    struct Channel channel;
    if (!channel_init(&channel, 3, NULL, NULL)) return 2;
    struct Header incoming;
    if (!header(&channel, &incoming, request_limit) || incoming.kind != REQUEST) return 2;
    uint8_t *request = malloc(incoming.count);
    uint8_t output[65536];
    if (!request || !transfer(&channel, request, incoming.count, false)) { free(request); return 2; }
    size_t count;
#ifdef UIPILOT_SANDBOX_SMOKE
    extern bool uipilot_smoke_all_denied(const uint8_t *, size_t);
    if (request[0] == 0) {
        static const char receipt[] = "sandbox-denied-v1";
        count = uipilot_smoke_all_denied(request, incoming.count) ? sizeof(receipt) - 1 : 0;
        if (count) memcpy(output, receipt, count);
    } else
#endif
    count = uipilot_service_evaluate(request, incoming.count, output, sizeof(output), worker_cancelled, worker_data, &channel);
    free(request);
    bool sent = count > 0 && count <= sizeof(output) && send_frame(&channel, RESULT, output, count);
    close(3);
    return sent ? 0 : 3;
}
#endif
