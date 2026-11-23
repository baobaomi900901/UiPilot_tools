#import "product.h"
#import <xpc/xpc.h>
#import <xpc/connection.h>
#include <stdint.h>

extern size_t uipilot_service_evaluate(const uint8_t *, size_t, uint8_t *, size_t);
static dispatch_queue_t sessions;
static BOOL executing;
static NSMutableSet *peers;
static const size_t maxRequest = 24 * 1024 * 1024;
static const size_t maxResult = 65536;

// At most one active execution per service process. The serial queue owns
// connection state; evaluating a module never blocks cancellation or admission.
static void configurePeer(xpc_connection_t peer) {
    if (peers.count >= 8) { xpc_connection_cancel(peer); return; }
    [peers addObject:peer];
    xpc_connection_set_target_queue(peer, sessions);
    __block BOOL active = YES;
    __block BOOL consumed = NO;
    __weak xpc_connection_t weakPeer = peer;
    xpc_connection_set_event_handler(peer, ^(xpc_object_t event) {
        xpc_connection_t connection = weakPeer;
        if (!connection || !active) return;
        if (xpc_get_type(event) != XPC_TYPE_DICTIONARY || consumed || executing ||
            xpc_dictionary_get_count(event) != 2 ||
            xpc_dictionary_get_uint64(event, "version") != 1) {
            active = NO;
            [peers removeObject:connection];
            xpc_connection_cancel(connection);
            return;
        }
        size_t count = 0;
        const void *bytes = xpc_dictionary_get_data(event, "request", &count);
        xpc_object_t reply = xpc_dictionary_create_reply(event);
        if (!reply || !bytes || !count || count > maxRequest) {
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
                size_t used = uipilot_service_evaluate(request.bytes, request.length,
                                                       result.mutableBytes, result.length);
                dispatch_async(sessions, ^{
                    executing = NO;
                    if (!active) return;
                    active = NO;
                    [peers removeObject:connection];
                    if (!used || used > maxResult) { xpc_connection_cancel(connection); return; }
                    xpc_dictionary_set_uint64(reply, "version", 1);
                    xpc_dictionary_set_data(reply, "result", result.bytes, used);
                    xpc_connection_send_message(connection, reply);
                    xpc_connection_send_barrier(connection, ^{ xpc_connection_cancel(connection); });
                });
            }
        });
    });
    // Peer is borrowed from xpc_main; configure its identity before activation.
    if (xpc_connection_set_peer_team_identity_requirement(peer, UIPILOT_RUNTIME_HOST) != 0) {
        active = NO;
        [peers removeObject:peer];
        xpc_connection_cancel(peer);
        return;
    }
    xpc_connection_activate(peer);
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 2*NSEC_PER_SEC), sessions, ^{
        xpc_connection_t idle = weakPeer;
        if (idle && active && !consumed) {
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
        NSURL *app = NSBundle.mainBundle.bundleURL;
        for (unsigned i = 0; i < 3; ++i) app = app.URLByDeletingLastPathComponent;
        if (!uipilot_runtime_identity(app, @UIPILOT_RUNTIME_HOST, @UIPILOT_RUNTIME_SERVICE,
                                      UIPILOT_RUNTIME_BUNDLE, YES, YES)) return 3;
        sessions = dispatch_queue_create("com.uipilot.launcher.plugin-runtime.sessions", DISPATCH_QUEUE_SERIAL);
        peers = [NSMutableSet set];
        xpc_main(acceptPeer);
    }
}
