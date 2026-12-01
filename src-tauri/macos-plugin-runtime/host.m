#import "product.h"
#include <stdbool.h>

// No connection is created, no service launched, and no plugin bytes are read.
bool uipilot_runtime_host_preflight(void) {
    @autoreleasepool {
        return uipilot_runtime_identity(NSBundle.mainBundle.bundleURL, @UIPILOT_RUNTIME_HOST,
                                        @UIPILOT_RUNTIME_SERVICE, UIPILOT_RUNTIME_BUNDLE, NO, YES);
    }
}

#ifdef UIPILOT_RUNTIME_LOCAL_QA
bool uipilot_runtime_local_qa_host_preflight(void) {
    return uipilot_runtime_host_preflight();
}
#endif

#ifdef UIPILOT_RUNTIME_ACCEPTANCE
#import "exit_watch.h"
#import "finish_protocol.h"
#include <unistd.h>
#include <time.h>
#include <string.h>
#import <xpc/connection.h>
#import <xpc/xpc.h>

#ifdef UIPILOT_RUNTIME_LOCAL_QA
// Only this fixed launcher smoke prints operation-independent timing; no request
// bytes, plugin identifiers, paths or host-call arguments are logged.
static int windowTraceFd = STDERR_FILENO;
void uipilot_window_trace_output(int fd) { windowTraceFd = fd; }
static _Thread_local uint64_t windowRequest;
void uipilot_window_trace_request(uint64_t id) { windowRequest = id; }
static void windowTiming(bool smoke, uint64_t request, const char *stage, uint64_t start) {
    if (!smoke && !request) return;
    const uint64_t now = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    if (smoke) fprintf(stderr,"{\"windowXpc\":\"%s\",\"elapsedUs\":%llu}\n",stage,(unsigned long long)((now-start)/1000));
    if (request) dprintf(windowTraceFd,"{\"windowTrace\":\"%s\",\"request\":%llu,\"uptimeUs\":%llu}\n",
        stage,(unsigned long long)request,(unsigned long long)(now/1000));
}
#define WINDOW_XPC_STAGE(stage) windowTiming(traceWindow, tracedRequest, stage, now)
#else
#define WINDOW_XPC_STAGE(stage) ((void)0)
#endif

typedef bool (*Cancelled)(const void *owner);

// Rust owns the non-forgeable installed request binding. Native work retains
// this object across queue hops, including a potentially blocking Keychain call.
extern size_t uipilot_port_data_limit(void);
extern void uipilot_port_retain(const void *port);
extern void uipilot_port_release(const void *port);
extern bool uipilot_port_call(const void *port, const uint8_t *bytes, size_t count,
                              bool (*send)(const void *, const uint8_t *, size_t), const void *sender);
@interface DataPortLease : NSObject {
@public const void *port;
}
@end
@implementation DataPortLease
- (void)dealloc { if (port) uipilot_port_release(port); }
@end

#ifdef UIPILOT_RUNTIME_LOCAL_QA
@interface LocalWorkerExit : NSObject {
@public int watcher;
@public pid_t pid;
}
@end
@implementation LocalWorkerExit
- (instancetype)init { self = [super init]; if (self) watcher = -1; return self; }
- (void)dealloc { if (watcher >= 0) close(watcher); }
@end
#endif

typedef bool (^SendBody)(const uint8_t *, size_t);
static bool sendBody(const void *raw, const uint8_t *bytes, size_t count) {
    if (!raw || !bytes || !count || count > uipilot_port_data_limit()) return false;
    SendBody send = (__bridge SendBody)raw;
    return send(bytes, count);
}

static bool isTimeoutStatus(const void *bytes, size_t length) {
    static const char status[] = "!plugin-timeout-v1";
    return bytes && length == sizeof(status) - 1 && !memcmp(bytes, status, length);
}

// This worker owns one connection and a single outstanding reply. XPC blocks
// retain only Objective-C state. Only the synchronously waiting worker reads
// Rust-owned cancellation state or copies bytes to Rust-owned output.
size_t uipilot_runtime_submit_until(const uint8_t *bytes, size_t count, uint32_t budgetMs, uint64_t absoluteEnd,
                              Cancelled cancelled, const void *owner, const void *rustPort,
                              uint8_t *out, size_t capacity) {
    @autoreleasepool {
        const uint64_t now = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
        const uint64_t end = absoluteEnd ? absoluteEnd : now + budgetMs * (uint64_t)NSEC_PER_MSEC;
        if (end <= now || end - now > 30ULL * NSEC_PER_SEC || (absoluteEnd && !rustPort)) return 0;
        // A logical deadline never restarts at receipt, acknowledgement, or exit.
        const uint64_t proofEnd = end + (absoluteEnd ? 250ULL * NSEC_PER_MSEC : 0);
        if (!bytes || !count || count > 24*1024*1024 || !out || capacity != 65536 ||
            !cancelled || !budgetMs || budgetMs > 30000 || cancelled(owner))
            return 0;
#ifdef UIPILOT_RUNTIME_LOCAL_QA
        NSArray<NSString *> *args = NSProcessInfo.processInfo.arguments;
        const uint64_t tracedRequest = windowRequest;
        const bool traceWindow = args.count == 2 && [args[1] isEqual:@"--plugin-local-qa-launcher-smoke"];
        UiRuntimeAdmission *admission=uipilot_runtime_local_admission();
        WINDOW_XPC_STAGE(admission ? "hostAdmitted" : "hostRejected");
        if (!admission) return 0;
#else
        if (!uipilot_runtime_host_preflight()) return 0;
#endif
        if (clock_gettime_nsec_np(CLOCK_UPTIME_RAW) >= end)
            return 0;
        dispatch_queue_t queue = dispatch_queue_create("com.uipilot.launcher.plugin-runtime.request", DISPATCH_QUEUE_SERIAL);
        xpc_connection_t connection = xpc_connection_create(UIPILOT_RUNTIME_SERVICE, queue);
        if (!connection) return 0;
        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        __block NSData *completed = nil;
        __block BOOL terminal = NO;
        __block BOOL dataPending = NO;
        DataPortLease *lease = [DataPortLease new];
        if (rustPort) uipilot_port_retain(rustPort);
        lease->port = rustPort;
#ifdef UIPILOT_RUNTIME_LOCAL_QA
        LocalWorkerExit *worker = [LocalWorkerExit new];
#endif
        __weak xpc_connection_t weakPeer = connection;
        xpc_connection_set_event_handler(connection, ^(xpc_object_t event) {
            if (terminal || clock_gettime_nsec_np(CLOCK_UPTIME_RAW) >= end) return;
            xpc_connection_t peer = weakPeer;
#ifdef UIPILOT_RUNTIME_LOCAL_QA
            xpc_object_t workerPid = xpc_get_type(event) == XPC_TYPE_DICTIONARY ? xpc_dictionary_get_value(event,"workerPid") : NULL;
            if (peer && workerPid && xpc_dictionary_get_count(event) == 1 && xpc_get_type(workerPid) == XPC_TYPE_UINT64) {
                WINDOW_XPC_STAGE("brokerWorker");
                uint64_t child = xpc_dictionary_get_uint64(event,"workerPid");
                xpc_object_t reply = xpc_dictionary_create_reply(event);
                bool admitted = !worker->pid && child > 0 && child <= INT_MAX && reply &&
                    uipilot_runtime_local_worker_attest(admission,(pid_t)child,xpc_connection_get_pid(peer));
                if (admitted) {
                    worker->watcher = uipilot_watch_exit((pid_t)child);
                    admitted = worker->watcher >= 0;
                }
                WINDOW_XPC_STAGE(admitted ? "workerAdmitted" : "workerRejected");
                if (admitted) worker->pid = (pid_t)child;
                if (reply) {
                    xpc_dictionary_set_bool(reply,"workerAdmitted",admitted);
                    xpc_connection_send_message(peer,reply);
                }
                if (!admitted) { terminal = YES; dispatch_semaphore_signal(done); }
                return;
            }
#endif
            size_t length = 0;
            const void *data = NULL;
            bool dataAdmitted = lease->port && peer && !dataPending;
#ifdef UIPILOT_RUNTIME_LOCAL_QA
            dataAdmitted = dataAdmitted && worker->pid > 0 && worker->watcher >= 0;
#endif
            if (dataAdmitted && xpc_get_type(event) == XPC_TYPE_DICTIONARY &&
                xpc_dictionary_get_count(event) == 1) data = xpc_dictionary_get_data(event, "dataCall", &length);
            xpc_object_t response = data && length && length <= uipilot_port_data_limit() ? xpc_dictionary_create_reply(event) : NULL;
            if (!response) {
                terminal = YES;
                dispatch_semaphore_signal(done);
                return;
            }
            WINDOW_XPC_STAGE("dataCall");
            dataPending = YES;
            NSData *request = [NSData dataWithBytes:data length:length];
            dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
                @autoreleasepool {
                    SendBody send = ^bool(const uint8_t *body, size_t size) {
                        __block bool sent = false;
                        dispatch_sync(queue, ^{
                            if (!terminal && dataPending && clock_gettime_nsec_np(CLOCK_UPTIME_RAW) < end) {
                                xpc_dictionary_set_data(response, "dataReply", body, size);
                                xpc_connection_send_message(peer, response);
                                WINDOW_XPC_STAGE("dataReplied");
                                dataPending = NO;
                                sent = true;
                            }
                        });
                        return sent;
                    };
                    if (!uipilot_port_call(lease->port, request.bytes, request.length, sendBody, (__bridge void *)send)) {
                        dispatch_async(queue, ^{
                            if (!terminal) {
                                terminal = YES;
                                dispatch_semaphore_signal(done);
                            }
                        });
                    }
                }
            });
        });
#ifdef UIPILOT_RUNTIME_LOCAL_QA
        NSString *requirement = uipilot_runtime_local_service_requirement(admission);
        bool authenticated = requirement && xpc_connection_set_peer_code_signing_requirement(connection, requirement.UTF8String) == 0;
#else
        bool authenticated = xpc_connection_set_peer_team_identity_requirement(connection, UIPILOT_RUNTIME_SERVICE) == 0;
#endif
        if (!authenticated) {
            xpc_connection_cancel(connection);
            xpc_connection_activate(connection); // Dispose the owned inactive connection.
            return 0;
        }
        if (cancelled(owner) || clock_gettime_nsec_np(CLOCK_UPTIME_RAW) >= end) {
            xpc_connection_cancel(connection);
            xpc_connection_activate(connection);
            return 0;
        }
        xpc_connection_activate(connection);
        xpc_object_t frame = xpc_dictionary_create_empty();
        xpc_dictionary_set_uint64(frame, "version", 1);
        xpc_dictionary_set_data(frame, "request", bytes, count);
        WINDOW_XPC_STAGE("sendRequest");
        xpc_connection_send_message_with_reply(connection, frame, queue, ^(xpc_object_t reply) {
            if (terminal) return;
            WINDOW_XPC_STAGE("resultReply");
            terminal = YES;
            if (!dataPending && xpc_get_type(reply) == XPC_TYPE_DICTIONARY && xpc_dictionary_get_count(reply) == 2 &&
                xpc_dictionary_get_uint64(reply, "version") == 1) {
                size_t length = 0;
                const void *result = xpc_dictionary_get_data(reply, "result", &length);
                if (result && length && length <= capacity &&
                    (clock_gettime_nsec_np(CLOCK_UPTIME_RAW) < end || (absoluteEnd && isTimeoutStatus(result, length))))
                    completed = [NSData dataWithBytes:result length:length];
            }
            dispatch_semaphore_signal(done);
        });
        while (!cancelled(owner) && clock_gettime_nsec_np(CLOCK_UPTIME_RAW) < proofEnd) {
            if (!dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 10*NSEC_PER_MSEC))) {
                break;
            }
        }
        if (cancelled(owner) || clock_gettime_nsec_np(CLOCK_UPTIME_RAW) >= proofEnd || !completed) {
            xpc_connection_cancel(connection);
            return 0;
        }
        const BOOL timeoutProof = absoluteEnd && isTimeoutStatus(completed.bytes, completed.length);
        const uint64_t finishEnd = timeoutProof ? proofEnd : end;
        if (clock_gettime_nsec_np(CLOCK_UPTIME_RAW) >= finishEnd) {
            xpc_connection_cancel(connection);
            return 0;
        }
        // A reply, disconnect, or PID alone cannot establish normal termination.
        // Pin an OS exit watch before requesting (and authenticating) the last
        // reply. If exit-status access is unavailable, publish nothing.
#ifdef UIPILOT_RUNTIME_LOCAL_QA
        const pid_t pid = worker->pid;
        int watcher = worker->watcher;
        worker->watcher = -1;
#else
        const pid_t pid = xpc_connection_get_pid(connection);
        int watcher = uipilot_watch_exit(pid);
#endif
        if (watcher < 0) {
            xpc_connection_cancel(connection);
            return 0;
        }
        dispatch_semaphore_t ending = dispatch_semaphore_create(0);
        __block BOOL acknowledged = NO;
        xpc_object_t finish = xpc_dictionary_create_empty();
        xpc_dictionary_set_uint64(finish, "finish", UIPILOT_FINISH_VERSION);
        xpc_connection_send_message_with_reply(connection, finish, queue, ^(xpc_object_t reply) {
            WINDOW_XPC_STAGE("finishReply");
            acknowledged = uipilot_finish_matches(reply, "ending");
            dispatch_semaphore_signal(ending);
        });
        BOOL valid = NO;
        while (!cancelled(owner) && clock_gettime_nsec_np(CLOCK_UPTIME_RAW) < finishEnd) {
            if (!dispatch_semaphore_wait(ending, dispatch_time(DISPATCH_TIME_NOW, 10*NSEC_PER_MSEC))) {
                if (!acknowledged || cancelled(owner) || clock_gettime_nsec_np(CLOCK_UPTIME_RAW) >= finishEnd) break;
                // Only this authenticated request can release its service. This
                // receipt has no data port and does not prove the watched exit.
                uipilot_send_finish_receipt(connection);
                while (!cancelled(owner) && clock_gettime_nsec_np(CLOCK_UPTIME_RAW) < finishEnd) {
                    int result = uipilot_poll_exit(watcher, pid);
                    if (result == 0) continue;
                    valid = result == 1;
                    break;
                }
                break;
            }
        }
        WINDOW_XPC_STAGE(valid ? "normalExit" : "exitUnproved");
        close(watcher);
        xpc_connection_cancel(connection);
        if (!valid || cancelled(owner) || clock_gettime_nsec_np(CLOCK_UPTIME_RAW) >= finishEnd) return 0;
        memcpy(out, completed.bytes, completed.length);
        return completed.length;
    }
}

// Keep the original strict-budget entry for existing diagnostics/readiness.
size_t uipilot_runtime_submit(const uint8_t *bytes, size_t count, uint32_t budgetMs,
                              Cancelled cancelled, const void *owner, const void *rustPort,
                              uint8_t *out, size_t capacity) {
    return uipilot_runtime_submit_until(bytes, count, budgetMs, 0, cancelled, owner, rustPort, out, capacity);
}
#endif
