#import "product.h"
#import "finish_protocol.h"
#ifdef UIPILOT_RUNTIME_LOCAL_QA
#include "local_worker.h"
#endif
#ifdef UIPILOT_SANDBOX_SMOKE
#include "sandbox_smoke.h"
#endif
#import <xpc/xpc.h>
#import <xpc/connection.h>
#include <stdint.h>
#include <stdatomic.h>
#include <unistd.h>

extern size_t uipilot_service_evaluate(const uint8_t *, size_t, uint8_t *, size_t,
                                       bool (*cancelled)(const void *),
                                       size_t (*data)(const void *, const uint8_t *, size_t, uint8_t *, size_t),
                                       const void *);
@interface RequestOwner : NSObject {
@public _Atomic(bool) retired;
@public __weak xpc_connection_t connection;
}
@end
@implementation RequestOwner
@end
static bool isRetired(const void *owner) {
    RequestOwner *request = (__bridge RequestOwner *)owner;
    return atomic_load(&request->retired);
}
static dispatch_queue_t sessions;
static BOOL executing;
static NSMutableSet *peers;
extern size_t uipilot_service_data_limit(void);
static size_t dataCall(const void *rawOwner, const uint8_t *bytes, size_t count, uint8_t *out, size_t capacity) {
    if (!rawOwner || !bytes || !count || count > uipilot_service_data_limit() || !out || !capacity || capacity > uipilot_service_data_limit() || isRetired(rawOwner)) return 0;
    RequestOwner *owner = (__bridge RequestOwner *)rawOwner;
    xpc_connection_t peer = owner->connection;
    if (!peer) return 0;
    xpc_object_t frame = xpc_dictionary_create_empty();
    xpc_dictionary_set_data(frame, "dataCall", bytes, count);
    __block NSData *body = nil;
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    xpc_connection_send_message_with_reply(peer, frame, sessions, ^(xpc_object_t reply) {
        if (xpc_get_type(reply) == XPC_TYPE_DICTIONARY && xpc_dictionary_get_count(reply) == 1) {
            size_t length = 0;
            const void *value = xpc_dictionary_get_data(reply, "dataReply", &length);
            if (value && length && length <= capacity) body = [NSData dataWithBytes:value length:length];
        }
        dispatch_semaphore_signal(done);
    });
    const double end = NSProcessInfo.processInfo.systemUptime + 30.0;
    while (!isRetired(rawOwner) && NSProcessInfo.processInfo.systemUptime < end) {
        if (!dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 10*NSEC_PER_MSEC))) {
            if (isRetired(rawOwner) || !body) return 0;
            memcpy(out, body.bytes, body.length);
            return body.length;
        }
    }
    return 0;
}
static const size_t maxRequest = 24 * 1024 * 1024;
static const size_t maxResult = 65536;

#ifdef UIPILOT_RUNTIME_LOCAL_QA
static bool admitWorker(const void *rawOwner, pid_t pid) {
    RequestOwner *owner = (__bridge RequestOwner *)rawOwner;
    xpc_connection_t peer = owner->connection;
    if (!peer || isRetired(rawOwner) || pid <= 0) return false;
    xpc_object_t frame = xpc_dictionary_create_empty();
    xpc_dictionary_set_uint64(frame, "workerPid", (uint64_t)pid);
    __block bool admitted = false;
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    xpc_connection_send_message_with_reply(peer, frame, sessions, ^(xpc_object_t reply) {
        admitted = xpc_get_type(reply) == XPC_TYPE_DICTIONARY && xpc_dictionary_get_count(reply) == 1 &&
            xpc_dictionary_get_value(reply,"workerAdmitted") &&
            xpc_get_type(xpc_dictionary_get_value(reply,"workerAdmitted")) == XPC_TYPE_BOOL &&
            xpc_dictionary_get_bool(reply,"workerAdmitted");
        dispatch_semaphore_signal(done);
    });
    double end = NSProcessInfo.processInfo.systemUptime + 30;
    while (!isRetired(rawOwner) && NSProcessInfo.processInfo.systemUptime < end) {
        if (!dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 10*NSEC_PER_MSEC))) {
            return admitted && !isRetired(rawOwner);
        }
    }
    return false;
}
#endif

// At most one active execution per service process. The serial queue owns
// connection state; evaluating a module never blocks cancellation or admission.
static void configurePeer(xpc_connection_t peer) {
    if (peers.count >= 8) { xpc_connection_cancel(peer); return; }
    [peers addObject:peer];
    xpc_connection_set_target_queue(peer, sessions);
    RequestOwner *owner = [RequestOwner new];
    owner->connection = peer;
    __block BOOL active = YES;
    __block BOOL consumed = NO;
    __block BOOL awaitingFinish = NO;
    __block BOOL awaitingReceipt = NO;
    __weak xpc_connection_t weakPeer = peer;
    xpc_connection_set_event_handler(peer, ^(xpc_object_t event) {
        xpc_connection_t connection = weakPeer;
        if (!connection || !active) return;
        if (awaitingReceipt) {
            BOOL confirmed = uipilot_finish_matches(event, "finishReceived");
            awaitingReceipt = NO;
            active = NO;
#ifdef UIPILOT_RUNTIME_LOCAL_QA
            if (!confirmed) atomic_store(&owner->retired,true);
            [peers removeObject:connection];
            xpc_connection_cancel(connection);
#else
            _exit(confirmed ? 0 : 1);
#endif
            return;
        }
        if (awaitingFinish) {
            if (!uipilot_finish_matches(event, "finish")) {
#ifdef UIPILOT_RUNTIME_LOCAL_QA
                atomic_store(&owner->retired,true);
                active = NO;
                [peers removeObject:connection];
                xpc_connection_cancel(connection);
                return;
#else
                _exit(1);
#endif
            }
            xpc_object_t terminal = xpc_dictionary_create_reply(event);
            if (!terminal) {
#ifdef UIPILOT_RUNTIME_LOCAL_QA
                atomic_store(&owner->retired,true);
                active = NO;
                [peers removeObject:connection];
                xpc_connection_cancel(connection);
                return;
#else
                _exit(1);
#endif
            }
            awaitingFinish = NO;
            awaitingReceipt = YES;
            xpc_dictionary_set_uint64(terminal, "ending", UIPILOT_FINISH_VERSION);
            // A send barrier would only establish local send completion. Closing
            // here can race the host's reply handler and lose the terminal ACK.
            xpc_connection_send_message(connection, terminal);
            return;
        }
        if (xpc_get_type(event) != XPC_TYPE_DICTIONARY || consumed || executing ||
            xpc_dictionary_get_count(event) != 2 ||
            xpc_dictionary_get_uint64(event, "version") != 1) {
            atomic_store(&owner->retired, true);
            active = NO;
            [peers removeObject:connection];
            xpc_connection_cancel(connection);
            return;
        }
        size_t count = 0;
        const void *bytes = xpc_dictionary_get_data(event, "request", &count);
        xpc_object_t reply = xpc_dictionary_create_reply(event);
        if (!reply || !bytes || !count || count > maxRequest) {
            atomic_store(&owner->retired, true);
            active = NO;
            [peers removeObject:connection];
            xpc_connection_cancel(connection);
            return;
        }
        consumed = YES;
        executing = YES;
        NSData *request = [NSData dataWithBytes:bytes length:count];
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
            @autoreleasepool {
                NSMutableData *result = [NSMutableData dataWithLength:maxResult];
                size_t used;
#ifdef UIPILOT_RUNTIME_LOCAL_QA
                NSURL *worker = [NSBundle.mainBundle.bundleURL URLByAppendingPathComponent:@"Contents/MacOS/PluginEngine"];
                used = uipilot_local_worker_run(worker.fileSystemRepresentation,request.bytes,request.length,
                    result.mutableBytes,result.length,isRetired,dataCall,admitWorker,(__bridge void *)owner);
#else
#ifdef UIPILOT_SANDBOX_SMOKE
                if (((const uint8_t *)request.bytes)[0] == 0) {
                    static const char receipt[] = "sandbox-denied-v1";
                    used = uipilot_smoke_all_denied(request.bytes, request.length) ? sizeof(receipt)-1 : 0;
                    if (used) memcpy(result.mutableBytes, receipt, used);
                } else
#endif
                used = uipilot_service_evaluate(request.bytes, request.length,
                                                       result.mutableBytes, result.length, isRetired, dataCall, (__bridge void *)owner);
#endif
                dispatch_async(sessions, ^{
                    // One execution per service process, including failures. Do not
                    // admit a second plugin into a process that ran the first.
#ifdef UIPILOT_RUNTIME_LOCAL_QA
                    executing = NO;
                    if (!active || !used || used > maxResult) {
                        atomic_store(&owner->retired,true);
                        active = NO;
                        [peers removeObject:connection];
                        xpc_connection_cancel(connection);
                        return;
                    }
#else
                    if (!active || !used || used > maxResult) _exit(1);
#endif
                    awaitingFinish = YES;
                    xpc_dictionary_set_uint64(reply, "version", 1);
                    xpc_dictionary_set_data(reply, "result", result.bytes, used);
                    xpc_connection_send_message(connection, reply);
                    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC), sessions, ^{
                        if (awaitingFinish || awaitingReceipt) {
#ifdef UIPILOT_RUNTIME_LOCAL_QA
                            atomic_store(&owner->retired,true);
                            active = NO;
                            [peers removeObject:connection];
                            xpc_connection_cancel(connection);
#else
                            _exit(1);
#endif
                        }
                    });
                });
            }
        });
    });
    // Peer is borrowed from xpc_main; configure its identity before activation.
#ifdef UIPILOT_RUNTIME_LOCAL_QA
    NSString *requirement = uipilot_runtime_local_peer_requirement(NO);
    BOOL authenticated = requirement && xpc_connection_set_peer_code_signing_requirement(peer, requirement.UTF8String) == 0;
#else
    BOOL authenticated = xpc_connection_set_peer_team_identity_requirement(peer, UIPILOT_RUNTIME_HOST) == 0;
#endif
    if (!authenticated) {
        active = NO;
        [peers removeObject:peer];
        xpc_connection_cancel(peer);
        return;
    }
    xpc_connection_activate(peer);
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 2*NSEC_PER_SEC), sessions, ^{
        xpc_connection_t idle = weakPeer;
        if (idle && active && !consumed) {
            atomic_store(&owner->retired, true);
            active = NO;
            [peers removeObject:idle];
            xpc_connection_cancel(idle);
        }
    });
}

static void acceptPeer(xpc_connection_t peer) {
    dispatch_async(sessions, ^{ configurePeer(peer); });
}

int main(void) {
    @autoreleasepool {
#ifndef UIPILOT_RUNTIME_LOCAL_QA
        NSURL *app = NSBundle.mainBundle.bundleURL;
        for (unsigned i = 0; i < 3; ++i) app = app.URLByDeletingLastPathComponent;
        if (!uipilot_runtime_identity(app, @UIPILOT_RUNTIME_HOST, @UIPILOT_RUNTIME_SERVICE,
                                      UIPILOT_RUNTIME_BUNDLE, YES, YES)) return 3;
#endif
        // Local configurePeer checks the full bundle and our running identity
        // for every connection before activation, including the first.

        sessions = dispatch_queue_create("com.uipilot.launcher.plugin-runtime.sessions", DISPATCH_QUEUE_SERIAL);
        peers = [NSMutableSet set];
        xpc_main(acceptPeer);
    }
}
