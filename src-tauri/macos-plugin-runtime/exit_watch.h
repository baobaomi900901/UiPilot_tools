#pragma once
#include <sys/types.h>
// Pins the currently live PID, before the same connection acknowledges finish.
int uipilot_watch_exit(pid_t pid);
// 0 pending, 1 normal zero exit, -1 failed/unobservable.
int uipilot_poll_exit(int watcher, pid_t pid);
