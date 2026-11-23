#import "product.h"
#include <stdbool.h>

// No connection is created, no service launched, and no plugin bytes are read.
bool uipilot_runtime_host_preflight(void) {
    @autoreleasepool {
        return uipilot_runtime_identity(NSBundle.mainBundle.bundleURL, @UIPILOT_RUNTIME_HOST,
                                        @UIPILOT_RUNTIME_SERVICE, UIPILOT_RUNTIME_BUNDLE, NO, YES);
    }
}

#ifdef UIPILOT_RUNTIME_ACCEPTANCE
#import "exit_watch.h"
#include <unistd.h>
#import <xpc/connection.h>
#import <xpc/xpc.h>

typedef bool (*Cancelled)(const void *owner);

// This worker owns one connection and a single outstanding reply. XPC blocks
// retain only Objective-C state. Only the synchronously waiting worker reads
// Rust-owned cancellation state or copies bytes to Rust-owned output.
size_t uipilot_runtime_submit(const uint8_t *bytes, size_t count, uint32_t budgetMs,
                              Cancelled cancelled, const void *owner,
                              uint8_t *out, size_t capacity) {
    @autoreleasepool {
        double end = NSProcessInfo.processInfo.systemUptime + budgetMs / 1000.0;
        if (!bytes || !count || count > 24*1024*1024 || !out || capacity != 65536 ||
            !cancelled || !budgetMs || budgetMs > 30000 || cancelled(owner) ||
            !uipilot_runtime_host_preflight() || NSProcessInfo.processInfo.systemUptime >= end)
            return 0;
        dispatch_queue_t queue = dispatch_queue_create("com.uipilot.launcher.plugin-runtime.request", DISPATCH_QUEUE_SERIAL);
        xpc_connection_t connection = xpc_connection_create(UIPILOT_RUNTIME_SERVICE, queue);
        if (!connection) return 0;
        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        __block NSData *completed = nil;
        __block BOOL terminal = NO;
        xpc_connection_set_event_handler(connection, ^(xpc_object_t event) {
            (void)event;
            if (terminal) return;
            terminal = YES;
            dispatch_semaphore_signal(done);
        });
        if (xpc_connection_set_peer_team_identity_requirement(connection, UIPILOT_RUNTIME_SERVICE) != 0) {
            xpc_connection_cancel(connection);
            xpc_connection_activate(connection); // Dispose the owned inactive connection.
            return 0;
        }
        if (cancelled(owner) || NSProcessInfo.processInfo.systemUptime >= end) {
            xpc_connection_cancel(connection);
            xpc_connection_activate(connection);
            return 0;
        }
        xpc_connection_activate(connection);
        xpc_object_t frame = xpc_dictionary_create_empty();
        xpc_dictionary_set_uint64(frame, "version", 1);
        xpc_dictionary_set_data(frame, "request", bytes, count);
        xpc_connection_send_message_with_reply(connection, frame, queue, ^(xpc_object_t reply) {
            if (terminal) return;
            terminal = YES;
            if (xpc_get_type(reply) == XPC_TYPE_DICTIONARY && xpc_dictionary_get_count(reply) == 2 &&
                xpc_dictionary_get_uint64(reply, "version") == 1) {
                size_t length = 0;
                const void *result = xpc_dictionary_get_data(reply, "result", &length);
                if (result && length && length <= capacity)
                    completed = [NSData dataWithBytes:result length:length];
            }
            dispatch_semaphore_signal(done);
        });
        while (!cancelled(owner) && NSProcessInfo.processInfo.systemUptime < end) {
            if (!dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 10*NSEC_PER_MSEC))) {
                break;
            }
        }
        if (cancelled(owner) || NSProcessInfo.processInfo.systemUptime >= end || !completed) {
            xpc_connection_cancel(connection);
            return 0;
        }
        // A reply, disconnect, or PID alone cannot establish normal termination.
        // Pin an OS exit watch before requesting (and authenticating) the last
        // reply. If exit-status access is unavailable, publish nothing.
        const pid_t pid = xpc_connection_get_pid(connection);
        int watcher = uipilot_watch_exit(pid);
        if (watcher < 0) {
            xpc_connection_cancel(connection);
            return 0;
        }
        dispatch_semaphore_t ending = dispatch_semaphore_create(0);
        __block BOOL acknowledged = NO;
        xpc_object_t finish = xpc_dictionary_create_empty();
        xpc_dictionary_set_uint64(finish, "finish", 1);
        xpc_connection_send_message_with_reply(connection, finish, queue, ^(xpc_object_t reply) {
            acknowledged = xpc_get_type(reply) == XPC_TYPE_DICTIONARY &&
                xpc_dictionary_get_count(reply) == 1 && xpc_dictionary_get_uint64(reply, "ending") == 1;
            dispatch_semaphore_signal(ending);
        });
        BOOL valid = NO;
        while (!cancelled(owner) && NSProcessInfo.processInfo.systemUptime < end) {
            if (!dispatch_semaphore_wait(ending, dispatch_time(DISPATCH_TIME_NOW, 10*NSEC_PER_MSEC))) {
                if (!acknowledged) break;
                while (!cancelled(owner) && NSProcessInfo.processInfo.systemUptime < end) {
                    int result = uipilot_poll_exit(watcher, pid);
                    if (result == 0) continue;
                    valid = result == 1;
                    break;
                }
                break;
            }
        }
        close(watcher);
        xpc_connection_cancel(connection);
        if (!valid || cancelled(owner) || NSProcessInfo.processInfo.systemUptime >= end) return 0;
        memcpy(out, completed.bytes, completed.length);
        return completed.length;
    }
}
#endif
