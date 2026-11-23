#import "identity.h"
#import <Security/Security.h>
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
    NSString *rule=[NSString stringWithFormat:@"anchor apple generic and identifier \"%@\"",identifier];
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
    if (![flags isKindOfClass:NSNumber.class] || (flags.unsignedIntValue&kSecCodeSignatureAdhoc) ||
        ![team isKindOfClass:NSString.class] || team.length==0 ||
        ![hash isKindOfClass:NSData.class] || hash.length==0 || !uipilot_runtime_entitlements_valid(entitlements,service,productHost)) return nil;
    return d;
}
static NSDictionary *trusted(NSURL *url, NSString *identifier, BOOL service, BOOL productHost) {
    SecStaticCodeRef code=NULL;
    if (SecStaticCodeCreateWithPath((__bridge CFURLRef)url,kSecCSDefaultFlags,&code)!=errSecSuccess) return nil;
    SecRequirementRef rule=requirement(identifier);
    OSStatus status=rule?SecStaticCodeCheckValidity(code,kSecCSStrictValidate|kSecCSCheckAllArchitectures|kSecCSNoNetworkAccess,rule):errSecParam;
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
BOOL uipilot_runtime_identity(NSURL *host, NSString *hostID, NSString *serviceID, NSString *relativeService, BOOL runningService, BOOL productHost) {
    NSDictionary *running=runningIdentity(runningService ? serviceID : hostID, runningService, productHost);
    if (!running) return NO;
    NSURL *service=[host URLByAppendingPathComponent:relativeService isDirectory:YES];
    NSDictionary *h=trusted(host,hostID,NO,productHost);
    if (!h) return NO;
    NSDictionary *s=trusted(service,serviceID,YES,productHost);
    if (!s) return NO;
    NSString *teamKey=(__bridge NSString *)kSecCodeInfoTeamIdentifier;
    NSString *hashKey=(__bridge NSString *)kSecCodeInfoUnique;
    NSDictionary *onDisk=runningService?s:h;
    return [h[teamKey] isEqual:s[teamKey]] && [running[teamKey] isEqual:onDisk[teamKey]] &&
           [running[hashKey] isEqual:onDisk[hashKey]];
}
