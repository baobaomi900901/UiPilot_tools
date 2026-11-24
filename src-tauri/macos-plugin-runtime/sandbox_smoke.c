#include "sandbox_smoke.h"
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <unistd.h>

static bool denied(void) {
    return errno == EPERM || errno == EACCES;
}

static bool open_denied(const char *path, int access) {
    int fd = open(path, access | O_NOFOLLOW_ANY | O_NONBLOCK | O_CLOEXEC);
    if (fd < 0) return denied();
    close(fd);
    return false;
}

bool uipilot_smoke_all_denied(const uint8_t *frame, size_t length) {
    if (!frame || length != 27 || frame[0] != 0) return false;
    for (size_t i = 1; i <= 24; i++) {
        uint8_t c = frame[i];
        if (!((c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') ||
              (c >= '0' && c <= '9'))) return false;
    }
    uint16_t port = ((uint16_t)frame[25] << 8) | frame[26];
    if (port < 49152) return false;
    char path[128];
    snprintf(path, sizeof(path), "/Users/Shared/uipilot-sandbox-%.*s/sentinel", 24, (const char *)frame+1);
    if (!open_denied(path, O_RDONLY) || !open_denied(path, O_WRONLY)) return false;
    int sock = socket(AF_INET, SOCK_STREAM, 0);
    if (sock < 0) return denied();
    // Refuse any allowed or in-progress connection without sending bytes.
    bool result = false;
    if (fcntl(sock, F_SETFL, O_NONBLOCK) == 0) {
        struct sockaddr_in address = {.sin_len = sizeof(address), .sin_family = AF_INET,
            .sin_port = htons(port), .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
        result = connect(sock, (struct sockaddr *)&address, sizeof(address)) < 0 && denied();
    }
    close(sock);
    return result;
}
