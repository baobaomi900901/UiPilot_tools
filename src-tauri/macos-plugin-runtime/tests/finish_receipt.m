// Fixed, empty workload in a private embedded test service. No plugin,
// credentials, desktop interaction, or product signing-policy substitution.
#import <Foundation/Foundation.h>
#import "../finish_protocol.h"
#import "../exit_watch.h"
#include <assert.h>
#include <unistd.h>

#ifdef FIXTURE_SERVICE
static xpc_connection_t retained;
static void acceptPeer(xpc_connection_t peer) {
    retained = peer;
    __block bool waitingForReceipt = false;
    xpc_connection_set_event_handler(peer, ^(xpc_object_t frame) {
        if (waitingForReceipt) _exit(uipilot_finish_matches(frame, "finishReceived") ? 0 : 1);
        if (xpc_get_type(frame) != XPC_TYPE_DICTIONARY) _exit(1);
        xpc_object_t reply = xpc_dictionary_create_reply(frame);
        if (!reply) _exit(1);
        if (uipilot_finish_matches(frame, "finish")) {
            waitingForReceipt = true;
            xpc_dictionary_set_uint64(reply, "ending", UIPILOT_FINISH_VERSION);
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC),
                           dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{ _exit(1); });
        } else if (xpc_dictionary_get_bool(frame, "identify")) {
            xpc_dictionary_set_uint64(reply, "pid", getpid());
        } else {
            _exit(1);
        }
        xpc_connection_send_message(retained, reply);
    });
    xpc_connection_activate(peer);
}
int main(void) { xpc_main(acceptPeer); }
#else
int main(int argc, char **argv) { @autoreleasepool {
    assert(argc == 2);
    NSString *mode = [NSString stringWithUTF8String:argv[1]];
    dispatch_queue_t queue = dispatch_queue_create("finish.fixture.host", DISPATCH_QUEUE_SERIAL);
    xpc_connection_t peer = xpc_connection_create("org.uipilot.test.finish-receipt.service", queue);
    xpc_connection_set_event_handler(peer, ^(xpc_object_t event) { (void)event; });
    xpc_connection_activate(peer);
    xpc_object_t identify = xpc_dictionary_create_empty();
    xpc_dictionary_set_bool(identify, "identify", true);
    xpc_object_t identity = xpc_connection_send_message_with_reply_sync(peer, identify);
    assert(xpc_get_type(identity) == XPC_TYPE_DICTIONARY);
    pid_t pid = (pid_t)xpc_dictionary_get_uint64(identity, "pid");
    assert(pid > 0 && pid == xpc_connection_get_pid(peer));
    int watcher = uipilot_watch_exit(pid);
    assert(watcher >= 0);
    xpc_object_t finish = xpc_dictionary_create_empty();
    xpc_dictionary_set_uint64(finish, "finish", UIPILOT_FINISH_VERSION);
    xpc_object_t ack = xpc_connection_send_message_with_reply_sync(peer, finish);
    assert(uipilot_finish_matches(ack, "ending"));
    // The one-shot service must wait for this host, even after sending its ACK.
    assert(uipilot_poll_exit(watcher, pid) == 0);
    bool success = [mode isEqualToString:@"confirm"];
    if (success) {
        uipilot_send_finish_receipt(peer);
    } else if ([mode isEqualToString:@"disconnect"]) {
        xpc_connection_cancel(peer);
    } else if ([mode isEqualToString:@"legacy"]) {
        xpc_object_t legacy = xpc_dictionary_create_empty();
        xpc_dictionary_set_uint64(legacy, "finishReceived", 1);
        xpc_connection_send_message(peer, legacy);
    } else if ([mode isEqualToString:@"extra"]) {
        xpc_object_t extra = xpc_dictionary_create_empty();
        xpc_dictionary_set_uint64(extra, "finishReceived", UIPILOT_FINISH_VERSION);
        xpc_dictionary_set_bool(extra, "extra", true);
        xpc_connection_send_message(peer, extra);
    } else {
        assert([mode isEqualToString:@"timeout"]);
    }
    int result = 0;
    while (!result) result = uipilot_poll_exit(watcher, pid);
    close(watcher);
    xpc_connection_cancel(peer);
    assert(result == (success ? 1 : -1));
    printf("%s kernelExit=%d\n", argv[1], result);
    return 0;
} }
#endif
