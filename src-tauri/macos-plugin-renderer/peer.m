#import <Foundation/Foundation.h>
#import <Security/Security.h>
#import "smoke.h"

bool uipilot_renderer_attest(pid_t pid,const char* path,const char* team,const char* hash) {
  @autoreleasepool {
    SecCodeRef live=NULL;
    SecStaticCodeRef code=NULL;
    SecRequirementRef req=NULL;
    NSDictionary* attrs=@{(__bridge NSString*)kSecGuestAttributePid:@(pid)};
    NSString* condition=[NSString stringWithFormat:@"anchor apple generic and identifier \"com.uipilot.launcher.plugin-renderer\" and certificate leaf[subject.OU] = \"%s\" and cdhash H\"%s\"",team,hash];
    CFURLRef location=NULL;
    bool ok=SecCodeCopyGuestWithAttributes(NULL,(__bridge CFDictionaryRef)attrs,0,&live)==errSecSuccess &&
      SecRequirementCreateWithString((__bridge CFStringRef)condition,0,&req)==errSecSuccess &&
      SecCodeCheckValidity(live,kSecCSNoNetworkAccess,req)==errSecSuccess &&
      SecCodeCopyStaticCode(live,0,&code)==errSecSuccess &&
      SecCodeCopyPath(code,0,&location)==errSecSuccess;
    if(ok) {
      NSString* base=[(__bridge NSURL*)location path];
      NSString* actual=[[NSBundle bundleWithPath:base] executablePath] ?: base;
      ok=[actual isEqualToString:[[NSFileManager defaultManager] stringWithFileSystemRepresentation:path length:strlen(path)]];
    }
    if(location)CFRelease(location);
    if(code)CFRelease(code);
    if(req)CFRelease(req);
    if(live)CFRelease(live);
    return ok;
  }
}
