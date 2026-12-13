#import <Foundation/Foundation.h>
#import <Security/Security.h>
#import <SystemConfiguration/SystemConfiguration.h>

// Return a bounded copy, never a pointer into a changing SystemConfiguration dictionary.
size_t uipilot_update_proxy(uint8_t *out, size_t capacity) {
    @autoreleasepool {
        NSDictionary *settings = CFBridgingRelease(SCDynamicStoreCopyProxies(NULL));
        if (![settings[@"HTTPSEnable"] boolValue]) return 0;
        NSDictionary *proxy = @{
            @"host": settings[@"HTTPSProxy"] ?: @"",
            @"port": settings[@"HTTPSPort"] ?: @0,
            @"exceptions": settings[@"ExceptionsList"] ?: @[]
        };
        NSData *data = [NSJSONSerialization dataWithJSONObject:proxy options:0 error:NULL];
        if (!data.length || data.length > capacity) return SIZE_MAX;
        [data getBytes:out length:data.length];
        return data.length;
    }
}

static NSDictionary *signingInfo(SecStaticCodeRef code) {
    CFDictionaryRef dict = NULL;
    if (SecCodeCopySigningInformation(code, kSecCSSigningInformation, &dict) != errSecSuccess) return nil;
    return CFBridgingRelease(dict);
}

#ifdef UIPILOT_UPDATE_ADHOC
// Integrity only. Publisher authentication comes from the version-bound
// Tauri signature over the complete archive before this check runs.
static bool adhocDistribution(NSDictionary *info) {
    NSDictionary *plist = info[(__bridge NSString *)kSecCodeInfoPList];
    unsigned flags = [info[(__bridge NSString *)kSecCodeInfoFlags] unsignedIntValue];
    return (flags & kSecCodeSignatureAdhoc) && (flags & kSecCodeSignatureRuntime) &&
        !info[(__bridge NSString *)kSecCodeInfoTeamIdentifier] &&
        [plist[@"UiPilotUpdateProfile"] isEqual:@"adhoc-v1"] &&
        [plist[@"CFBundleIdentifier"] isEqual:@"com.uipilot.launcher"] &&
        [plist[@"CFBundleExecutable"] isEqual:@"UiPilot_tools"];
}
#endif

// Match the *running* code, not merely another file found at its previous location.
// The production code requirement is evaluated offline. Staple before archiving.
bool uipilot_update_identity(const char *path, bool installed) {
    @autoreleasepool {
        NSURL *url = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:YES relativeToURL:nil];
        SecCodeRef live = NULL;
        SecStaticCodeRef disk = NULL;
        SecRequirementRef rule = NULL;
        bool ok = false;
        if (SecCodeCopySelf(kSecCSDefaultFlags, &live) != errSecSuccess) return false;
        NSString *identifier = NSBundle.mainBundle.bundleIdentifier;
        NSString *policy = nil;
#ifdef UIPILOT_UPDATE_FIXTURE
        if ([identifier isEqual:@"com.uipilot.updates.fixture"]) policy = @"identifier \"com.uipilot.updates.fixture\"";
#elif defined(UIPILOT_UPDATE_ADHOC)
        if ([identifier isEqual:@"com.uipilot.launcher"])
            policy = @"identifier \"com.uipilot.launcher\"";
#else
        if (identifier.length && [identifier rangeOfCharacterFromSet:
            [[NSCharacterSet characterSetWithCharactersInString:@"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789.-"] invertedSet]].location == NSNotFound) {
            policy = [NSString stringWithFormat:@"anchor apple generic and identifier \"%@\" and "
                "certificate 1[field.1.2.840.113635.100.6.2.6] exists and "
                "certificate leaf[field.1.2.840.113635.100.6.1.13] exists and notarized", identifier];
        }
#endif
        SecCSFlags flags = kSecCSStrictValidate | kSecCSNoNetworkAccess;
        if (policy && SecRequirementCreateWithString((__bridge CFStringRef)policy, 0, &rule) == errSecSuccess &&
            SecCodeCheckValidity(live, flags, rule) == errSecSuccess &&
            SecStaticCodeCreateWithPath((__bridge CFURLRef)url, 0, &disk) == errSecSuccess &&
            SecStaticCodeCheckValidity(disk, flags | kSecCSCheckAllArchitectures | kSecCSCheckNestedCode, rule) == errSecSuccess) {
            NSDictionary *running = signingInfo((SecStaticCodeRef)live);
            NSDictionary *file = signingInfo(disk);
            NSData *hash = file[(__bridge NSString *)kSecCodeInfoUnique];
#ifndef UIPILOT_UPDATE_ADHOC
            NSString *teamKey = (__bridge NSString *)kSecCodeInfoTeamIdentifier;
            NSNumber *codeFlags = file[(__bridge NSString *)kSecCodeInfoFlags];
#endif
            ok = hash.length && (!installed || [hash isEqual:running[(__bridge NSString *)kSecCodeInfoUnique]]);
#ifdef UIPILOT_UPDATE_FIXTURE
            ok = ok && (codeFlags.unsignedIntValue & kSecCodeSignatureAdhoc) &&
                 !file[teamKey] && !running[teamKey];
#elif defined(UIPILOT_UPDATE_ADHOC)
            ok = ok && adhocDistribution(running) && adhocDistribution(file);
#else
            ok = ok && (codeFlags.unsignedIntValue & kSecCodeSignatureRuntime) &&
                 [file[teamKey] length] && [file[teamKey] isEqual:running[teamKey]];
#endif
        }
        if (rule) CFRelease(rule);
        if (disk) CFRelease(disk);
        CFRelease(live);
        return ok;
    }
}
