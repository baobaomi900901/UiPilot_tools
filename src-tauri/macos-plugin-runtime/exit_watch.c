#include "exit_watch.h"
#include <sys/event.h>
#include <sys/wait.h>
#include <unistd.h>
#include <errno.h>

int uipilot_watch_exit(pid_t pid) {
    if (pid <= 0) return -1;
    int watcher = kqueue();
    if (watcher < 0) return -1;
    struct kevent registration;
    EV_SET(&registration, pid, EVFILT_PROC, EV_ADD | EV_ONESHOT, NOTE_EXIT | NOTE_EXITSTATUS, 0, NULL);
    if (kevent(watcher, &registration, 1, NULL, 0, NULL) != 0) {
        close(watcher);
        return -1;
    }
    return watcher;
}

int uipilot_poll_exit(int watcher, pid_t pid) {
    struct kevent event;
    struct timespec interval = {0, 10*1000*1000};
    int received = kevent(watcher, NULL, 0, &event, 1, &interval);
    if (!received || (received == -1 && errno == EINTR)) return 0;
    if (received != 1 || event.filter != EVFILT_PROC || event.ident != (uintptr_t)pid ||
        (event.flags & EV_ERROR) || !(event.fflags & NOTE_EXITSTATUS) || !(event.fflags & NOTE_EXIT)) return -1;
    int status = (int)event.data;
    return WIFEXITED(status) && WEXITSTATUS(status) == 0 ? 1 : -1;
}
