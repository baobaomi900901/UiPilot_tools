#import "preflight.h"
#import "protocol.h"
#import "../../../src-tauri/macos-plugin-runtime/identity.m"
BOOL probe_entitlements_valid(id value, BOOL service) {
    return uipilot_runtime_entitlements_valid(value, service, NO, nil);
}
BOOL probe_preflight(NSURL *host, BOOL runningService) {
    return uipilot_runtime_identity(host, @PROBE_HOST_ID, @PROBE_SERVICE_ID,
                                    @"Contents/XPCServices/BoundaryService.xpc", runningService, NO);
}
