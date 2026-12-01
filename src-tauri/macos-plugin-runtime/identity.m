#import "identity.h"
#import <Security/Security.h>
#ifdef UIPILOT_RUNTIME_LOCAL_QA
#import "product.h"
#include <sys/stat.h>
#include <unistd.h>
#include <libproc.h>
#include <fts.h>
#include <fcntl.h>
#include <CommonCrypto/CommonDigest.h>
#include <sys/mount.h>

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

// A cache hit is eligible only on a local APFS volume. Walk physical entries,
// including directories and symlink spellings. Length-prefix every byte string.
static int entryOrder(const FTSENT **left, const FTSENT **right) {
    return strcmp((*left)->fts_name, (*right)->fts_name);
}
static void appendBytes(NSMutableData *out, const void *bytes, size_t length) {
    uint64_t size = length;
    [out appendBytes:&size length:sizeof(size)];
    [out appendBytes:bytes length:length];
}
// Large code files dominate the independently verified host and broker scans.
// Hash four ordered disjoint ranges on the same pinned fd. Each range
// consumes every byte even on a cache hit; the file size fixes its boundaries.
static BOOL hashRange(int fd, off_t start, off_t end, NSMutableData *scratch, unsigned char *digest) {
    if (!scratch.length) return NO;
    CC_SHA256_CTX hash;
    CC_SHA256_Init(&hash);
    while (start < end) {
        size_t size = MIN((uint64_t)(end - start), scratch.length);
        ssize_t n = pread(fd, scratch.mutableBytes, size, start);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return NO;
        CC_SHA256_Update(&hash, scratch.bytes, (CC_LONG)n);
        start += n;
    }
    CC_SHA256_Final(digest, &hash);
    return YES;
}
// A dirty, unflushed MAP_SHARED page can change bytes while APFS reports
// identical timestamps. Inspect the bytes through the exact opened object.
static BOOL appendFileDigest(NSMutableData *out, FTSENT *node, NSMutableData *scratch) {
    int fd=open(node->fts_path,O_RDONLY|O_CLOEXEC|O_NOFOLLOW|O_NONBLOCK);
    if (fd<0) return NO;
    struct stat st;
    const struct stat *expected=node->fts_statp;
    BOOL valid=fstat(fd,&st)==0 && S_ISREG(st.st_mode) && st.st_dev==expected->st_dev &&
        st.st_ino==expected->st_ino && st.st_size==expected->st_size;
    unsigned lanes = valid && st.st_size >= 16 * 1024 * 1024 ? 4 : 1;
    struct Lane { unsigned char digest[CC_SHA256_DIGEST_LENGTH]; BOOL valid; };
    struct Lane results[4] = {};
    struct Lane *lanesOut = results;
    if (valid && lanes == 1) {
        valid = hashRange(fd, 0, st.st_size, scratch, results[0].digest);
    } else if (valid) {
        off_t length = st.st_size;
        dispatch_apply(lanes, dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^(size_t i) {
            @autoreleasepool {
                NSMutableData *buffer = i == 0 ? scratch : [NSMutableData dataWithLength:scratch.length];
                lanesOut[i].valid = hashRange(fd, length * i / lanes, length * (i + 1) / lanes,
                                              buffer, lanesOut[i].digest);
            }
        });
        for (unsigned i = 0; i < lanes; ++i) valid = valid && results[i].valid;
    }
    if (valid) valid=fstat(fd,&st)==0 && st.st_size==expected->st_size &&
        st.st_ctimespec.tv_sec==expected->st_ctimespec.tv_sec &&
        st.st_ctimespec.tv_nsec==expected->st_ctimespec.tv_nsec;
    close(fd);
    if (!valid) return NO;
    if (lanes == 1) {
        [out appendBytes:results[0].digest length:sizeof(results[0].digest)];
    } else {
        CC_SHA256_CTX file;
        CC_SHA256_Init(&file);
        for (unsigned i = 0; i < lanes; ++i) {
            uint64_t start = (uint64_t)st.st_size * i / lanes;
            uint64_t end = (uint64_t)st.st_size * (i + 1) / lanes;
            uint64_t scope[] = {i, start, end - start};
            CC_SHA256_Update(&file, scope, sizeof(scope));
            CC_SHA256_Update(&file, results[i].digest, sizeof(results[i].digest));
        }
        unsigned char digest[CC_SHA256_DIGEST_LENGTH];
        CC_SHA256_Final(digest, &file);
        [out appendBytes:digest length:sizeof(digest)];
    }
    return YES;
}
static NSData *localTreeStamp(NSURL *host) {
    const char *root = host.fileSystemRepresentation;
    char resolved[PATH_MAX];
    if (!root || !realpath(root,resolved) || strcmp(root,resolved)) return nil;
    char *paths[] = {resolved, NULL};
    FTS *tree = fts_open(paths, FTS_PHYSICAL | FTS_NOCHDIR | FTS_XDEV, entryOrder);
    if (!tree) return nil;
    NSMutableData *out = [NSMutableData data];
    NSMutableData *scratch=[NSMutableData dataWithLength:256*1024];
    FTSENT *node;
    dev_t device = 0;
    uint64_t remainingBytes = 2ULL * 1024 * 1024 * 1024;
    BOOL valid = YES;
    for (;;) {
        errno=0;
        node=fts_read(tree);
        if (!node) { valid = errno==0; break; }
        if (node->fts_info==FTS_DP) continue;
        if ((node->fts_info!=FTS_D && node->fts_info!=FTS_F &&
             node->fts_info!=FTS_SL && node->fts_info!=FTS_SLNONE) ||
             !node->fts_statp || out.length>8*1024*1024) { valid=NO; break; }
        const struct stat *st=node->fts_statp;
        if (node->fts_level==0) device=st->st_dev;
        if (device!=st->st_dev) { valid=NO; break; }
        appendBytes(out,node->fts_path,node->fts_pathlen);
        uint64_t fields[]={st->st_dev,st->st_ino,st->st_gen,st->st_mode,st->st_uid,st->st_gid,
            st->st_size,st->st_flags,st->st_nlink,st->st_mtimespec.tv_sec,st->st_mtimespec.tv_nsec,
            st->st_ctimespec.tv_sec,st->st_ctimespec.tv_nsec,st->st_birthtimespec.tv_sec,st->st_birthtimespec.tv_nsec};
        [out appendBytes:fields length:sizeof(fields)];
        if (S_ISREG(st->st_mode)) {
            if (st->st_size < 0 || (uint64_t)st->st_size > remainingBytes ||
                !appendFileDigest(out,node,scratch)) { valid=NO; break; }
            remainingBytes -= (uint64_t)st->st_size;
        }
        if (S_ISLNK(st->st_mode)) {
            char target[PATH_MAX];
            ssize_t n=readlink(node->fts_path,target,sizeof(target));
            if (n<1 || n==(ssize_t)sizeof(target)) { valid=NO; break; }
            appendBytes(out,target,(size_t)n);
        }
    }
    if (fts_close(tree)) valid=NO;
    return valid ? [out copy] : nil;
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
BOOL uipilot_runtime_entitlements_valid(id value, BOOL service, BOOL productHost, NSString *signedTeam) {
    if (![value isKindOfClass:NSDictionary.class]) return NO;
    NSDictionary *d=value;
    if (!service && d.count==0) return YES;
    if (!service && !productHost) return NO;
    NSString *flagKey = service ? @"com.apple.security.app-sandbox" : @"com.apple.security.files.bookmarks.app-scope";
    id flag = d[flagKey];
    if (flag && (__bridge CFTypeRef)flag != kCFBooleanTrue) return NO;
    if (d.count == 1 && flag) return YES;
    if (service || ![signedTeam isKindOfClass:NSString.class] || signedTeam.length != 10) return NO;
    NSCharacterSet *alphabet = [NSCharacterSet characterSetWithCharactersInString:@"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"];
    if ([signedTeam rangeOfCharacterFromSet:alphabet.invertedSet].location != NSNotFound) return NO;
    NSString *appID = [signedTeam stringByAppendingString:@".com.uipilot.launcher"];
    return d.count == (flag ? 3u : 2u) &&
           [signedTeam isEqual:d[@"com.apple.developer.team-identifier"]] &&
           [appID isEqual:d[@"com.apple.application-identifier"]];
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
    BOOL profile = service ? localServiceEntitlements(entitlements) : uipilot_runtime_entitlements_valid(entitlements,NO,productHost,nil);
    if (![flags isKindOfClass:NSNumber.class] || !(flags.unsignedIntValue&kSecCodeSignatureAdhoc) ||
        (team && (![team isKindOfClass:NSString.class] || team.length != 0)) ||
        ![hash isKindOfClass:NSData.class] || hash.length == 0 || !profile) return nil;
#else
    if (![flags isKindOfClass:NSNumber.class] || (flags.unsignedIntValue&kSecCodeSignatureAdhoc) ||
        ![team isKindOfClass:NSString.class] || team.length==0 ||
        ![hash isKindOfClass:NSData.class] || hash.length==0 || !uipilot_runtime_entitlements_valid(entitlements,service,productHost,team)) return nil;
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
#ifdef UIPILOT_RUNTIME_LOCAL_QA
@interface UiLocalPairLock : NSObject @end
@implementation UiLocalPairLock @end
static NSArray *localStaticPair(NSURL *host, NSString *hostID, NSString *serviceID, NSString *relative) {
    // Each process caches only its own product profile. Service, host and renderer
    // cannot share this memory. Serialize concurrent validation and replacement.
    if (![hostID isEqual:@UIPILOT_RUNTIME_HOST] || ![serviceID isEqual:@UIPILOT_RUNTIME_SERVICE] ||
        ![relative isEqual:UIPILOT_RUNTIME_BUNDLE] || ![host.path isEqual:localHostURL().path]) return nil;
    static NSData *previous;
    static NSArray *pair;
    @synchronized ([UiLocalPairLock class]) {
        struct statfs volume;
        if (statfs(host.fileSystemRepresentation,&volume)) return nil;
        BOOL cacheable=(volume.f_flags & MNT_LOCAL) && !strcmp(volume.f_fstypename,"apfs");
        NSData *before=cacheable ? localTreeStamp(host) : nil;
        if (cacheable && !before) { previous=nil; pair=nil; return nil; }
        if (before && [before isEqualToData:previous]) return pair;
        previous=nil;
        pair=nil;
        if (!ownedLocalBundle(host)) return nil;
        NSDictionary *h=trusted(host,hostID,NO,YES);
        if (!h) return nil;
        NSDictionary *s=trusted([host URLByAppendingPathComponent:relative],serviceID,YES,YES);
        if (!s) return nil;
        if (!before) return @[h,s]; // On an unsupported filesystem always perform full validation.
        NSData *after=localTreeStamp(host);
        if (![before isEqualToData:after]) return nil;
        previous=after;
        pair=@[h,s];
        return pair;
    }
}
#endif
static NSArray *validatedPair(NSURL *host, NSString *hostID, NSString *serviceID, NSString *relativeService, BOOL runningService, BOOL productHost) {
#ifdef UIPILOT_RUNTIME_LOCAL_QA
    if (!productHost) return nil;
#endif
    NSDictionary *running=runningIdentity(runningService ? serviceID : hostID, runningService, productHost);
    if (!running) return nil;
#ifdef UIPILOT_RUNTIME_LOCAL_QA
    NSArray *pair=localStaticPair(host,hostID,serviceID,relativeService);
    if (!pair) return nil;
    NSDictionary *h=pair[0], *s=pair[1];
#else
    NSURL *service=[host URLByAppendingPathComponent:relativeService isDirectory:YES];
    NSDictionary *h=trusted(host,hostID,NO,productHost);
    if (!h) return nil;
    NSDictionary *s=trusted(service,serviceID,YES,productHost);
    if (!s) return nil;
#endif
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

static const char *liveMismatch(pid_t pid, NSURL *bundle, NSString *identifier, NSData *hash) {
    if (pid <= 0 || hash.length != 20) return "liveHashInput";
    NSMutableString *hex = [NSMutableString string];
    for (NSUInteger i=0; i<hash.length; ++i) [hex appendFormat:@"%02x",((const uint8_t *)hash.bytes)[i]];
    NSString *condition = [NSString stringWithFormat:@"identifier \"%@\" and cdhash H\"%@\"",identifier,hex];
    SecRequirementRef rule = NULL;
    SecCodeRef live = NULL;
    SecStaticCodeRef code = NULL;
    CFURLRef location = NULL;
    NSDictionary *attributes = @{(__bridge NSString *)kSecGuestAttributePid:@(pid)};
    const char *failure = NULL;
    if (SecRequirementCreateWithString((__bridge CFStringRef)condition,0,&rule) != errSecSuccess) failure = "liveRequirement";
    else if (SecCodeCopyGuestWithAttributes(NULL,(__bridge CFDictionaryRef)attributes,0,&live) != errSecSuccess) failure = "liveGuest";
    else if (SecCodeCheckValidity(live,kSecCSStrictValidate|kSecCSNoNetworkAccess,rule) != errSecSuccess) failure = "liveValidity";
    else if (SecCodeCopyStaticCode(live,0,&code) != errSecSuccess) failure = "liveStaticCode";
    else if (SecCodeCopyPath(code,0,&location) != errSecSuccess) failure = "liveCopyPath";
    else {
        NSURL *url = (__bridge NSURL *)location;
        NSURL *executable = [NSBundle bundleWithURL:url].executableURL ?: url;
        NSURL *expected = [NSBundle bundleWithURL:bundle].executableURL ?: bundle;
        if (!expected || ![executable.URLByResolvingSymlinksInPath.path isEqual:expected.URLByResolvingSymlinksInPath.path]) failure = "livePathMismatch";
    }
    if (location) CFRelease(location);
    if (code) CFRelease(code);
    if (live) CFRelease(live);
    if (rule) CFRelease(rule);
    return failure;
}

static BOOL liveMatches(pid_t pid, NSURL *bundle, NSString *identifier, NSData *hash) {
    return liveMismatch(pid, bundle, identifier, hash) == NULL;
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

const char *uipilot_runtime_local_renderer_mismatch(pid_t pid, const char *path) {
    @autoreleasepool {
        NSURL *host = localHostURL();
        if (!path || !uipilot_runtime_identity(host,@UIPILOT_RUNTIME_HOST,@UIPILOT_RUNTIME_SERVICE,UIPILOT_RUNTIME_BUNDLE,NO,YES)) return "hostPair";
        NSURL *renderer = [host URLByAppendingPathComponent:@"Contents/Helpers/UiPilot Plugin Renderer.app"];
        NSURL *expected = [NSBundle bundleWithURL:renderer].executableURL;
        NSString *actual = [NSString stringWithUTF8String:path];
        if (!expected || !actual || ![actual isEqual:expected.path]) return "expectedPath";
        NSString *identifier = @"com.uipilot.launcher.plugin-renderer";
        NSDictionary *r = trusted(renderer,identifier,NO,YES);
        if (!r) return "staticRenderer";
        if (!rendererProfile(r)) return "rendererProfile";
        return liveMismatch(pid,renderer,identifier,r[(__bridge NSString *)kSecCodeInfoUnique]);
    }
}

bool uipilot_runtime_local_renderer_attest(pid_t pid, const char *path) {
    return !uipilot_runtime_local_renderer_mismatch(pid, path);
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
