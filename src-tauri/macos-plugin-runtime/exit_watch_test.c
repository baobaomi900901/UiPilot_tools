#include "exit_watch.h"
#include <assert.h>
#include <signal.h>
#include <sys/wait.h>
#include <unistd.h>

static void verify(int exit_code, int expected) {
    int fds[2];
    assert(pipe(fds) == 0);
    pid_t child = fork();
    assert(child >= 0);
    if (child == 0) {
        close(fds[1]);
        char byte;
        if (read(fds[0], &byte, 1) != 1) _exit(3);
        if (exit_code < 0) raise(SIGTERM);
        _exit(exit_code);
    }
    close(fds[0]);
    int watcher = uipilot_watch_exit(child);
    assert(watcher >= 0 && uipilot_poll_exit(watcher, child) == 0);
    assert(write(fds[1], "x", 1) == 1);
    close(fds[1]);
    int result = 0;
    for (int i = 0; i < 100 && !result; ++i) result = uipilot_poll_exit(watcher, child);
    int status;
    assert(waitpid(child, &status, 0) == child);
    assert(result == expected);
    close(watcher);
}

int main(void) {
    verify(0, 1);
    verify(2, -1);
    verify(-1, -1);
}
