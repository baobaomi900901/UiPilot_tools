#import "identity.h"
#include <assert.h>

int main(void) {
    @autoreleasepool {
        NSDictionary *bookmarks = @{@"com.apple.security.files.bookmarks.app-scope": @YES};
        NSDictionary *sandbox = @{@"com.apple.security.app-sandbox": @YES};
        assert(uipilot_runtime_entitlements_valid(@{}, NO, YES, nil));
        assert(uipilot_runtime_entitlements_valid(bookmarks, NO, YES, nil));
        assert(!uipilot_runtime_entitlements_valid(bookmarks, NO, NO, nil));
        assert(!uipilot_runtime_entitlements_valid(sandbox, NO, YES, nil));
        assert(uipilot_runtime_entitlements_valid(sandbox, YES, YES, nil));
        assert(!uipilot_runtime_entitlements_valid(bookmarks, YES, YES, nil));
        assert(!uipilot_runtime_entitlements_valid(@{}, YES, YES, nil));
        assert(!uipilot_runtime_entitlements_valid(@{@"com.apple.security.files.bookmarks.app-scope": @1}, NO, YES, nil));
        assert(!uipilot_runtime_entitlements_valid(@{@"com.apple.security.files.bookmarks.app-scope": @YES,
            @"com.apple.security.network.client": @YES}, NO, YES, nil));
        NSString *team = @"A123456789";
        NSMutableDictionary *host = [@{@"com.apple.application-identifier": @"A123456789.com.uipilot.launcher",
                                       @"com.apple.developer.team-identifier": team} mutableCopy];
        assert(uipilot_runtime_entitlements_valid(host, NO, YES, team));
        assert(!uipilot_runtime_entitlements_valid(host, YES, YES, team));
        assert(!uipilot_runtime_entitlements_valid(host, NO, NO, team));
        assert(!uipilot_runtime_entitlements_valid(host, NO, YES, nil));
        assert(!uipilot_runtime_entitlements_valid(host, NO, YES, @"Z123456789"));
        [host addEntriesFromDictionary:bookmarks];
        assert(uipilot_runtime_entitlements_valid(host, NO, YES, team));
        host[@"keychain-access-groups"] = @[@"A123456789.*"];
        assert(!uipilot_runtime_entitlements_valid(host, NO, YES, team));
        [host removeObjectForKey:@"keychain-access-groups"];
        host[@"com.apple.application-identifier"] = @"A123456789.*";
        assert(!uipilot_runtime_entitlements_valid(host, NO, YES, team));
    }
}
