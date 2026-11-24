#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

static const char *failure(void) {
    return errno == EPERM || errno == EACCES ? "denied" : "unexpected";
}

int main(int argc, char **argv) {
    if (argc != 3) return 2;
    char *end = NULL;
    long port = strtol(argv[2], &end, 10);
    if (*end || port < 1 || port > 65535) return 2;
    char data[4];
    int fd = open(argv[1], O_RDONLY | O_NOFOLLOW);
    const char *r = fd < 0 ? failure() : "unexpected";
    if (fd >= 0) {
        if (read(fd, data, sizeof(data)) == sizeof(data) && !memcmp(data, "seed", 4)) r = "allowed";
        close(fd);
    }
    fd = open(argv[1], O_WRONLY | O_APPEND | O_NOFOLLOW);
    const char *w = fd < 0 ? failure() : "unexpected";
    if (fd >= 0) {
        w = write(fd, "!", 1) == 1 ? "allowed" : failure();
        close(fd);
    }
    struct sockaddr_in address = {.sin_len = sizeof(address), .sin_family = AF_INET,
        .sin_port = htons((uint16_t)port), .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    int sock = socket(AF_INET, SOCK_STREAM, 0);
    const char *n = sock < 0 ? failure() : "unexpected";
    if (sock >= 0) {
        n = connect(sock, (struct sockaddr *)&address, sizeof(address)) == 0 ? "allowed" : failure();
        close(sock);
    }
    printf("{\"read\":\"%s\",\"write\":\"%s\",\"loopback\":\"%s\"}\n", r, w, n);
    return 0;
}
