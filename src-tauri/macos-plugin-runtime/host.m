#import "product.h"
#include <stdbool.h>

// No connection is created, no service launched, and no plugin bytes are read.
bool uipilot_runtime_host_preflight(void) {
    @autoreleasepool {
        return uipilot_runtime_identity(NSBundle.mainBundle.bundleURL, @UIPILOT_RUNTIME_HOST,
                                        @UIPILOT_RUNTIME_SERVICE, UIPILOT_RUNTIME_BUNDLE, NO, YES);
    }
}
