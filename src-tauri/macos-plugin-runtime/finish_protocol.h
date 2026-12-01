#pragma once
#include <xpc/xpc.h>

// Private to an authenticated, single-request connection. A v1 service
// exits after sending its ACK and cannot promise to wait for the receipt.
enum { UIPILOT_FINISH_VERSION = 2 };

static inline bool uipilot_finish_matches(xpc_object_t frame, const char *field) {
    return xpc_get_type(frame) == XPC_TYPE_DICTIONARY && xpc_dictionary_get_count(frame) == 1 &&
        xpc_dictionary_get_uint64(frame, field) == UIPILOT_FINISH_VERSION;
}

static inline void uipilot_send_finish_receipt(xpc_connection_t connection) {
    xpc_object_t frame = xpc_dictionary_create_empty();
    xpc_dictionary_set_uint64(frame, "finishReceived", UIPILOT_FINISH_VERSION);
    xpc_connection_send_message(connection, frame);
}
