#import <Foundation/Foundation.h>
#import <Security/Security.h>
#import "smoke.h"
#include <limits.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static bool attest(pid_t pid,const char* path,const char* team,const char* hash,NSString* role) {
  @autoreleasepool {
    SecCodeRef live=NULL;
    SecStaticCodeRef code=NULL;
    SecRequirementRef req=NULL;
    NSDictionary* attrs=@{(__bridge NSString*)kSecGuestAttributePid:@(pid)};
    NSString* condition=[NSString stringWithFormat:@"anchor apple generic and identifier \"%@\" and certificate leaf[subject.OU] = \"%s\" and cdhash H\"%s\"",role,team,hash];
    CFURLRef location=NULL;
    bool ok=SecCodeCopyGuestWithAttributes(NULL,(__bridge CFDictionaryRef)attrs,0,&live)==errSecSuccess &&
      SecRequirementCreateWithString((__bridge CFStringRef)condition,0,&req)==errSecSuccess &&
      SecCodeCheckValidity(live,kSecCSNoNetworkAccess,req)==errSecSuccess &&
      SecCodeCopyStaticCode(live,0,&code)==errSecSuccess &&
      SecCodeCopyPath(code,0,&location)==errSecSuccess;
    if(ok) {
      NSString* base=[(__bridge NSURL*)location path];
      NSString* actual=[[NSBundle bundleWithPath:base] executablePath] ?: base;
      char observed[PATH_MAX], expected[PATH_MAX];
      const char* observedPath=[actual fileSystemRepresentation];
      ok=observedPath && realpath(observedPath,observed) && realpath(path,expected) &&
         strcmp(observed,expected)==0;
    }
    if(location)CFRelease(location);
    if(code)CFRelease(code);
    if(req)CFRelease(req);
    if(live)CFRelease(live);
    return ok;
  }
}

bool uipilot_renderer_attest(pid_t pid,const char* path,const char* team,const char* hash) {
  return attest(pid,path,team,hash,@"com.uipilot.launcher.plugin-renderer");
}
bool uipilot_renderer_host_attest(const char* path,const char* team,const char* hash) {
  return attest(getpid(),path,team,hash,@"com.uipilot.launcher");
}
