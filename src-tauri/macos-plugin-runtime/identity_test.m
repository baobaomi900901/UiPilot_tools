#import "identity.h"
#include <assert.h>

int main(void) {
    @autoreleasepool {
        NSDictionary *bookmarks = @{@"com.apple.security.files.bookmarks.app-scope": @YES};
        NSDictionary *sandbox = @{@"com.apple.security.app-sandbox": @YES};
        assert(uipilot_runtime_entitlements_valid(@{}, NO, YES));
        assert(uipilot_runtime_entitlements_valid(bookmarks, NO, YES));
        assert(!uipilot_runtime_entitlements_valid(bookmarks, NO, NO));
        assert(!uipilot_runtime_entitlements_valid(sandbox, NO, YES));
        assert(uipilot_runtime_entitlements_valid(sandbox, YES, YES));
        assert(!uipilot_runtime_entitlements_valid(bookmarks, YES, YES));
        assert(!uipilot_runtime_entitlements_valid(@{}, YES, YES));
        assert(!uipilot_runtime_entitlements_valid(@{@"com.apple.security.files.bookmarks.app-scope": @1}, NO, YES));
        assert(!uipilot_runtime_entitlements_valid(@{@"com.apple.security.files.bookmarks.app-scope": @YES,
            @"com.apple.security.network.client": @YES}, NO, YES));
    }
}
