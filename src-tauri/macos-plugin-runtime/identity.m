#import "identity.h"
#import <Security/Security.h>
#ifdef UIPILOT_RUNTIME_LOCAL_QA
#import "product.h"
#include <sys/stat.h>
#include <unistd.h>
#include <libproc.h>

static NSURL *localHostURL(void) {
    NSURL *url = NSBundle.mainBundle.bundleURL;
    NSString *identifier = NSBundle.mainBundle.bundleIdentifier;
    if ([identifier isEqualToString:@UIPILOT_RUNTIME_SERVICE] ||
        [identifier isEqualToString:@"com.uipilot.launcher.plugin-renderer"]) {
        for (unsigned i = 0; i < 3; ++i) url = url.URLByDeletingLastPathComponent;
    }
    return url;
}

static BOOL ownedLocalBundle(NSURL *host) {
    if (!host.isFileURL || ![host.path isEqual:host.URLByResolvingSymlinksInPath.path]) return NO;
    struct stat root;
    if (lstat(host.fileSystemRepresentation, &root) || !S_ISDIR(root.st_mode) ||
        root.st_uid != geteuid() || (root.st_mode & 0022)) return NO;
    NSDictionary *info = [NSDictionary dictionaryWithContentsOfURL:[host URLByAppendingPathComponent:@"Contents/Info.plist"]];
    id marker = info[@"UiPilotLocalPluginQA"];
    if (!marker || CFGetTypeID((__bridge CFTypeRef)marker) != CFBooleanGetTypeID() ||
        (__bridge CFTypeRef)marker != kCFBooleanTrue) return NO;
    __block BOOL failed = NO;
    NSDirectoryEnumerator *files = [NSFileManager.defaultManager enumeratorAtURL:host
        includingPropertiesForKeys:nil options:0 errorHandler:^BOOL(NSURL *url, NSError *error) {
            (void)url; (void)error; failed = YES; return NO;
        }];
    if (!files) return NO;
    NSString *prefix = [host.path stringByAppendingString:@"/"];
    for (NSURL *file in files) {
        struct stat status;
        if (lstat(file.fileSystemRepresentation, &status) || status.st_uid != geteuid()) return NO;
        if (S_ISLNK(status.st_mode)) {
            if (![file.URLByResolvingSymlinksInPath.path hasPrefix:prefix]) return NO;
        } else if ((!S_ISREG(status.st_mode) && !S_ISDIR(status.st_mode)) || (status.st_mode & 0022)) {
            return NO;
        }
    }
    return !failed;
}

static BOOL localServiceEntitlements(id value) {
    if (![value isKindOfClass:NSDictionary.class]) return NO;
    NSDictionary *entitlements = value;
    id sandbox = entitlements[@"com.apple.security.app-sandbox"];
    NSArray *codeRead = entitlements[@"com.apple.security.temporary-exception.files.absolute-path.read-only"];
    NSString *expected = [localHostURL().path stringByAppendingString:@"/"];
    return entitlements.count == 2 && sandbox &&
        CFGetTypeID((__bridge CFTypeRef)sandbox) == CFBooleanGetTypeID() &&
        (__bridge CFTypeRef)sandbox == kCFBooleanTrue &&
        [codeRead isKindOfClass:NSArray.class] && [codeRead isEqualToArray:@[expected]];
}
#endif
BOOL uipilot_runtime_entitlements_valid(id value, BOOL service, BOOL productHost) {
    if (![value isKindOfClass:NSDictionary.class]) return NO;
    NSDictionary *d=value;
    if (!service && d.count==0) return YES;
    if (!service && !productHost) return NO;
    // Known host profiles: ordinary launcher or launcher with Find bookmarks.
    // The embedded service always requires precisely its sandbox entitlement.
    id flag=d[service ? @"com.apple.security.app-sandbox" : @"com.apple.security.files.bookmarks.app-scope"];
    return d.count==1 && flag && CFGetTypeID((__bridge CFTypeRef)flag)==CFBooleanGetTypeID() &&
           (__bridge CFTypeRef)flag==kCFBooleanTrue;
}
static SecRequirementRef requirement(NSString *identifier) {
    SecRequirementRef result=NULL;
#ifdef UIPILOT_RUNTIME_LOCAL_QA
    NSString *rule=[NSString stringWithFormat:@"identifier \"%@\"",identifier];
#else
    NSString *rule=[NSString stringWithFormat:@"anchor apple generic and identifier \"%@\"",identifier];
#endif
    if (SecRequirementCreateWithString((__bridge CFStringRef)rule,kSecCSDefaultFlags,&result)!=errSecSuccess) return NULL;
    return result;
}
static NSDictionary *checkedInfo(SecStaticCodeRef code, BOOL service, BOOL productHost) {
    CFDictionaryRef info=NULL;
    if (SecCodeCopySigningInformation(code,kSecCSSigningInformation,&info)!=errSecSuccess || !info) {
        if (info) CFRelease(info); return nil;
    }
    NSDictionary *d=CFBridgingRelease(info);
    NSNumber *flags=d[(__bridge NSString *)kSecCodeInfoFlags];
    NSString *team=d[(__bridge NSString *)kSecCodeInfoTeamIdentifier];
    NSData *hash=d[(__bridge NSString *)kSecCodeInfoUnique];
    id entitlements=d[(__bridge NSString *)kSecCodeInfoEntitlementsDict] ?: @{};
#ifdef UIPILOT_RUNTIME_LOCAL_QA
    BOOL profile = service ? localServiceEntitlements(entitlements) : uipilot_runtime_entitlements_valid(entitlements,NO,productHost);
    if (![flags isKindOfClass:NSNumber.class] || !(flags.unsignedIntValue&kSecCodeSignatureAdhoc) ||
        (team && (![team isKindOfClass:NSString.class] || team.length != 0)) ||
        ![hash isKindOfClass:NSData.class] || hash.length == 0 || !profile) return nil;
#else
    if (![flags isKindOfClass:NSNumber.class] || (flags.unsignedIntValue&kSecCodeSignatureAdhoc) ||
        ![team isKindOfClass:NSString.class] || team.length==0 ||
        ![hash isKindOfClass:NSData.class] || hash.length==0 || !uipilot_runtime_entitlements_valid(entitlements,service,productHost)) return nil;
#endif
    return d;
}
static NSDictionary *trusted(NSURL *url, NSString *identifier, BOOL service, BOOL productHost) {
    SecStaticCodeRef code=NULL;
    if (SecStaticCodeCreateWithPath((__bridge CFURLRef)url,kSecCSDefaultFlags,&code)!=errSecSuccess) return nil;
    SecRequirementRef rule=requirement(identifier);
    SecCSFlags checks = kSecCSStrictValidate|kSecCSCheckAllArchitectures|kSecCSNoNetworkAccess;
#ifdef UIPILOT_RUNTIME_LOCAL_QA
    checks |= kSecCSCheckNestedCode;
#endif
    OSStatus status=rule?SecStaticCodeCheckValidity(code,checks,rule):errSecParam;
    // Never trust TeamIdentifier or entitlements before validating the signature.
    NSDictionary *info=status==errSecSuccess?checkedInfo(code,service,productHost):nil;
    if (rule) CFRelease(rule); CFRelease(code); return info;
}
static NSDictionary *runningIdentity(NSString *identifier, BOOL service, BOOL productHost) {
    SecCodeRef selfCode=NULL;
    if (SecCodeCopySelf(kSecCSDefaultFlags,&selfCode)!=errSecSuccess) return nil;
    SecRequirementRef rule=requirement(identifier);
    OSStatus status=rule?SecCodeCheckValidity(selfCode,kSecCSStrictValidate|kSecCSNoNetworkAccess,rule):errSecParam;
    // Public Security API accepts dynamic code and resolves its corresponding
    // static information. Dynamic validity is checked first, not inferred from
    // whichever app bundle currently occupies the executable pathname.
    NSDictionary *info=status==errSecSuccess?checkedInfo((SecStaticCodeRef)selfCode,service,productHost):nil;
    if (rule) CFRelease(rule); CFRelease(selfCode); return info;
}
static NSArray *validatedPair(NSURL *host, NSString *hostID, NSString *serviceID, NSString *relativeService, BOOL runningService, BOOL productHost) {
#ifdef UIPILOT_RUNTIME_LOCAL_QA
    if (!productHost || ![host.path isEqual:localHostURL().path] || !ownedLocalBundle(host)) return nil;
#endif
    NSDictionary *running=runningIdentity(runningService ? serviceID : hostID, runningService, productHost);
    if (!running) return nil;
    NSURL *service=[host URLByAppendingPathComponent:relativeService isDirectory:YES];
    NSDictionary *h=trusted(host,hostID,NO,productHost);
    if (!h) return nil;
    NSDictionary *s=trusted(service,serviceID,YES,productHost);
    if (!s) return nil;
    NSString *teamKey=(__bridge NSString *)kSecCodeInfoTeamIdentifier;
    NSString *hashKey=(__bridge NSString *)kSecCodeInfoUnique;
    NSDictionary *onDisk=runningService?s:h;
#ifdef UIPILOT_RUNTIME_LOCAL_QA
    (void)teamKey;
    return [running[hashKey] isEqual:onDisk[hashKey]] ? @[h,s] : nil;
#else
    return [h[teamKey] isEqual:s[teamKey]] && [running[teamKey] isEqual:onDisk[teamKey]] &&
           [running[hashKey] isEqual:onDisk[hashKey]] ? @[h,s] : nil;
#endif
}

BOOL uipilot_runtime_identity(NSURL *host, NSString *hostID, NSString *serviceID, NSString *relativeService, BOOL runningService, BOOL productHost) {
    return validatedPair(host,hostID,serviceID,relativeService,runningService,productHost)!=nil;
}
#ifdef UIPILOT_RUNTIME_LOCAL_QA
static NSString *hashRequirement(NSString *identifier,NSData *hash) {
    if (hash.length != 20) return nil;
    NSMutableString *hex = [NSMutableString string];
    for (NSUInteger i=0; i<hash.length; ++i) [hex appendFormat:@"%02x",((const uint8_t *)hash.bytes)[i]];
    return [NSString stringWithFormat:@"identifier \"%@\" and cdhash H\"%@\"",identifier,hex];
}

NSString *uipilot_runtime_local_peer_requirement(BOOL service) {
    BOOL inService=[NSBundle.mainBundle.bundleIdentifier isEqualToString:@UIPILOT_RUNTIME_SERVICE];
    NSArray *pair=validatedPair(localHostURL(),@UIPILOT_RUNTIME_HOST,@UIPILOT_RUNTIME_SERVICE,UIPILOT_RUNTIME_BUNDLE,inService,YES);
    NSDictionary *peer=pair[service ? 1 : 0];
    return hashRequirement(service ? @UIPILOT_RUNTIME_SERVICE : @UIPILOT_RUNTIME_HOST,peer[(__bridge NSString*)kSecCodeInfoUnique]);
}

@interface UiRuntimeAdmission : NSObject
@property(nonatomic,copy) NSString *peer;
@property(nonatomic,copy) NSData *workerHash;
@property(nonatomic,copy) NSURL *worker;
@end
@implementation UiRuntimeAdmission
@end

static BOOL liveMatches(pid_t pid, NSURL *bundle, NSString *identifier, NSData *hash) {
    if (pid <= 0 || hash.length != 20) return NO;
    NSMutableString *hex = [NSMutableString string];
    for (NSUInteger i=0; i<hash.length; ++i) [hex appendFormat:@"%02x",((const uint8_t *)hash.bytes)[i]];
    NSString *condition = [NSString stringWithFormat:@"identifier \"%@\" and cdhash H\"%@\"",identifier,hex];
    SecRequirementRef rule = NULL;
    SecCodeRef live = NULL;
    SecStaticCodeRef code = NULL;
    CFURLRef location = NULL;
    NSDictionary *attributes = @{(__bridge NSString *)kSecGuestAttributePid:@(pid)};
    BOOL valid = SecRequirementCreateWithString((__bridge CFStringRef)condition,0,&rule) == errSecSuccess &&
        SecCodeCopyGuestWithAttributes(NULL,(__bridge CFDictionaryRef)attributes,0,&live) == errSecSuccess &&
        SecCodeCheckValidity(live,kSecCSStrictValidate|kSecCSNoNetworkAccess,rule) == errSecSuccess &&
        SecCodeCopyStaticCode(live,0,&code) == errSecSuccess &&
        SecCodeCopyPath(code,0,&location) == errSecSuccess;
    if (valid) {
        NSURL *url = (__bridge NSURL *)location;
        NSURL *executable = [NSBundle bundleWithURL:url].executableURL ?: url;
        NSURL *expected = [NSBundle bundleWithURL:bundle].executableURL ?: bundle;
        valid = expected && [executable.URLByResolvingSymlinksInPath.path isEqual:expected.URLByResolvingSymlinksInPath.path];
    }
    if (location) CFRelease(location);
    if (code) CFRelease(code);
    if (live) CFRelease(live);
    if (rule) CFRelease(rule);
    return valid;
}

static BOOL rendererProfile(NSDictionary *info) {
    NSNumber *flags = info[(__bridge NSString *)kSecCodeInfoFlags];
    id rights = info[(__bridge NSString *)kSecCodeInfoEntitlementsDict] ?: @{};
    return [flags isKindOfClass:NSNumber.class] && (flags.unsignedIntValue & kSecCodeSignatureRuntime) &&
        [rights isKindOfClass:NSDictionary.class] && [rights count] == 0;
}

bool uipilot_runtime_local_renderer_parent(void) {
    @autoreleasepool {
        NSURL *host = localHostURL();
        if (!ownedLocalBundle(host)) return false;
        NSString *identifier = @"com.uipilot.launcher.plugin-renderer";
        NSURL *renderer = [host URLByAppendingPathComponent:@"Contents/Helpers/UiPilot Plugin Renderer.app"];
        if (![renderer.path isEqual:NSBundle.mainBundle.bundleURL.path]) return false;
        NSDictionary *h = trusted(host,@UIPILOT_RUNTIME_HOST,NO,YES);
        NSDictionary *s = trusted([host URLByAppendingPathComponent:UIPILOT_RUNTIME_BUNDLE],@UIPILOT_RUNTIME_SERVICE,YES,YES);
        NSDictionary *r = trusted(renderer,identifier,NO,YES);
        NSDictionary *running = runningIdentity(identifier,NO,YES);
        NSString *key = (__bridge NSString *)kSecCodeInfoUnique;
        pid_t parent = getppid();
        return h && s && r && running && rendererProfile(r) && rendererProfile(running) && [running[key] isEqual:r[key]] &&
            liveMatches(parent,host,@UIPILOT_RUNTIME_HOST,h[key]) && getppid() == parent;
    }
}

bool uipilot_runtime_local_renderer_attest(pid_t pid, const char *path) {
    @autoreleasepool {
        NSURL *host = localHostURL();
        if (!path || !uipilot_runtime_identity(host,@UIPILOT_RUNTIME_HOST,@UIPILOT_RUNTIME_SERVICE,UIPILOT_RUNTIME_BUNDLE,NO,YES)) return false;
        NSURL *renderer = [host URLByAppendingPathComponent:@"Contents/Helpers/UiPilot Plugin Renderer.app"];
        NSURL *expected = [NSBundle bundleWithURL:renderer].executableURL;
        NSString *actual = [NSString stringWithUTF8String:path];
        if (!expected || !actual || ![actual isEqual:expected.path]) return false;
        NSString *identifier = @"com.uipilot.launcher.plugin-renderer";
        NSDictionary *r = trusted(renderer,identifier,NO,YES);
        return r && rendererProfile(r) && liveMatches(pid,renderer,identifier,r[(__bridge NSString *)kSecCodeInfoUnique]);
    }
}

UiRuntimeAdmission *uipilot_runtime_local_admission(void) {
    @autoreleasepool {
        NSURL *host = localHostURL();
        NSString *peer=uipilot_runtime_local_peer_requirement(YES);
        if (!peer) return nil;
        NSURL *worker = [host URLByAppendingPathComponent:@"Contents/XPCServices/PluginRuntime.xpc/Contents/MacOS/PluginEngine"];
        NSString *identifier = @"com.uipilot.launcher.plugin-engine";
        SecStaticCodeRef code = NULL;
        SecRequirementRef rule = requirement(identifier);
        CFDictionaryRef raw = NULL;
        BOOL valid = rule && SecStaticCodeCreateWithPath((__bridge CFURLRef)worker,0,&code) == errSecSuccess &&
            SecStaticCodeCheckValidity(code,kSecCSStrictValidate|kSecCSNoNetworkAccess,rule) == errSecSuccess &&
            SecCodeCopySigningInformation(code,kSecCSSigningInformation,&raw) == errSecSuccess;
        UiRuntimeAdmission *admission=nil;
        if (valid) {
            NSDictionary *info = (__bridge NSDictionary *)raw;
            NSDictionary *rights = info[(__bridge NSString *)kSecCodeInfoEntitlementsDict];
            NSNumber *flags = info[(__bridge NSString *)kSecCodeInfoFlags];
            NSString *team = info[(__bridge NSString *)kSecCodeInfoTeamIdentifier];
            valid = [flags isKindOfClass:NSNumber.class] && (flags.unsignedIntValue & kSecCodeSignatureAdhoc) &&
                !team && [rights isKindOfClass:NSDictionary.class] && rights.count == 2;
            if (valid) {
                for (NSString *key in @[@"com.apple.security.app-sandbox", @"com.apple.security.inherit"]) {
                    id flag = rights[key];
                    valid = valid && flag && CFGetTypeID((__bridge CFTypeRef)flag) == CFBooleanGetTypeID() &&
                        (__bridge CFTypeRef)flag == kCFBooleanTrue;
                }
            }
            NSData *hash=info[(__bridge NSString*)kSecCodeInfoUnique];
            if (valid && hash.length==20) {
                admission=[UiRuntimeAdmission new];admission.peer=peer;admission.worker=worker;admission.workerHash=hash;
            }
        }
        if (raw) CFRelease(raw);
        if (code) CFRelease(code);
        if (rule) CFRelease(rule);
        return admission;
    }
}
NSString *uipilot_runtime_local_service_requirement(UiRuntimeAdmission *admission) {
    return admission.peer;
}
bool uipilot_runtime_local_worker_attest(UiRuntimeAdmission *admission,pid_t pid,pid_t broker) {
    struct proc_bsdinfo process;
    return admission && broker>0 && pid>1 &&
        proc_pidinfo(pid,PROC_PIDTBSDINFO,0,&process,sizeof(process))==sizeof(process) &&
        process.pbi_ppid==(uint32_t)broker &&
        liveMatches(pid,admission.worker,@"com.uipilot.launcher.plugin-engine",admission.workerHash);
}
#endif
