// Candidate browser role. Its documents are compiled in and the outer host
// launches it only for an explicitly requested signed smoke. Read-only preflight never executes it.
#import <Cocoa/Cocoa.h>
#import <Security/Security.h>
#include "include/cef_app.h"
#include "include/cef_client.h"
#include "include/wrapper/cef_library_loader.h"
#include "../../spikes/macos-media-probe/cef/probe_application.h"
#include <unistd.h>
#include <fcntl.h>
#include <sys/socket.h>
#include "smoke.h"

static bool signedHostParent() {
  SecCodeRef self=nullptr,parent=nullptr;SecStaticCodeRef own=nullptr;
  CFDictionaryRef info=nullptr;SecRequirementRef requirement=nullptr;
  pid_t pid=getppid();
  NSDictionary* attrs=@{(__bridge NSString*)kSecGuestAttributePid:@(pid)};
  bool valid=false;
  if(pid>1 && SecCodeCopySelf(kSecCSDefaultFlags,&self)==errSecSuccess &&
     SecCodeCopyStaticCode(self,kSecCSDefaultFlags,&own)==errSecSuccess &&
     SecCodeCopySigningInformation(own,kSecCSSigningInformation,&info)==errSecSuccess &&
     SecCodeCopyGuestWithAttributes(nullptr,(__bridge CFDictionaryRef)attrs,kSecCSDefaultFlags,&parent)==errSecSuccess) {
    NSString* team=((__bridge NSDictionary*)info)[(__bridge NSString*)kSecCodeInfoTeamIdentifier];
    NSCharacterSet* allowed=[NSCharacterSet characterSetWithCharactersInString:@"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"];
    if([team isKindOfClass:NSString.class] && team.length==10 &&
       [team rangeOfCharacterFromSet:allowed.invertedSet].location==NSNotFound) {
      NSString* expression=[NSString stringWithFormat:@"anchor apple generic and identifier \"com.uipilot.launcher\" and certificate leaf[subject.OU] = \"%@\"",team];
      valid=SecRequirementCreateWithString((__bridge CFStringRef)expression,kSecCSDefaultFlags,&requirement)==errSecSuccess &&
            SecCodeCheckValidity(parent,kSecCSDefaultFlags,requirement)==errSecSuccess && getppid()==pid;
    }
  }
  if(requirement)CFRelease(requirement);
  if(info)CFRelease(info);
  if(own)CFRelease(own);
  if(parent)CFRelease(parent);
  if(self)CFRelease(self);
  return valid;
}

#include "templates_live.h"

#ifdef UIPILOT_RUNTIME_LOCAL_QA
#include "installed_panel.h"
extern "C" bool uipilot_runtime_local_renderer_parent(void);
#endif

int main(int argc,char** argv) {
  if(argc!=2) return 2;
  bool installed=false,independent=false;
#ifdef UIPILOT_RUNTIME_LOCAL_QA
  independent=!strcmp(argv[1],"--uipilot-internal-installed-window");
  installed=independent || !strcmp(argv[1],"--uipilot-internal-installed-panel");
#endif
  bool media=!strcmp(argv[1],"--uipilot-internal-media");
  bool templates=!strcmp(argv[1],"--uipilot-internal-templates");
  bool live=!strcmp(argv[1],"--uipilot-internal-templates-runtime");
  if(!installed && !live && !media && !templates && strcmp(argv[1],"--uipilot-internal-blank")) return 2;
  @autoreleasepool {
#ifdef UIPILOT_RUNTIME_LOCAL_QA
    if(installed && !uipilot_runtime_local_renderer_parent()) return 3;
#endif
    if(!installed && !signedHostParent()) return 3;
#ifdef UIPILOT_RUNTIME_LOCAL_QA
    uint8_t profile[9]{};
    uint64_t imageEpoch = 0;
    if(installed) {
      if(recv(UIP_RENDER_FD,profile,sizeof(profile),MSG_WAITALL)!=sizeof(profile)) return 3;
      for(size_t i=1;i<sizeof(profile);++i) imageEpoch=(imageEpoch<<8)|profile[i];
      if(profile[0]>127 || bool(profile[0]&16)!=(imageEpoch!=0) || (independent && profile[0])) return 3;
    }
#endif
    // This endpoint is private to the authenticated browser process, including
    // during CefInitialize when Chromium creates helpers.
    if(fcntl(UIP_RENDER_FD,F_SETFD,FD_CLOEXEC)<0) return 3;
    uip_render_receipt receipt{};
    memcpy(receipt.tag,live?UIP_LIVE_RECEIPT:templates?UIP_TEMPLATES_RECEIPT:media?UIP_MEDIA_RECEIPT:UIP_RECEIPT,sizeof(receipt.tag));
    if(!installed && recv(UIP_RENDER_FD,receipt.nonce,sizeof(receipt.nonce),MSG_WAITALL)!=sizeof(receipt.nonce)) return 3;
    char extra;
    if(!installed && !live && recv(UIP_RENDER_FD,&extra,1,0)!=0) return 3;
    const char* home=getenv("HOME");
    if(!home || !getenv("TMPDIR") || strcmp(home,getenv("TMPDIR")) || !getenv("CFFIXED_USER_HOME") ||
       strcmp(home,getenv("CFFIXED_USER_HOME"))) return 3;
    std::string cache=std::string(home)+"/cache";
    CefScopedLibraryLoader loader;
    int result=3;
    if(loader.LoadInMain()) {
      [ProbeApplication sharedApplication];
      [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
      CefSettings s;s.command_line_args_disabled=true;s.windowless_rendering_enabled=true;
      // This authenticated browser is itself nested in the launcher. CEF's
      // default top-level bundle belongs to the launcher, not to this role.
      NSBundle* role=NSBundle.mainBundle;
      CefString(&s.main_bundle_path)=role.bundlePath.UTF8String;
      CefString(&s.framework_dir_path)=[role.privateFrameworksPath
          stringByAppendingPathComponent:@"Chromium Embedded Framework.framework"].UTF8String;
      s.log_severity=LOGSEVERITY_DISABLE;CefString(&s.root_cache_path)=cache;
      CefRefPtr<SmokeClient> blank;
#ifdef UIPILOT_RUNTIME_LOCAL_QA
      if(installed) blank=new InstalledPanel(cache,independent,profile[0],imageEpoch);
      else
#endif
      if(live) blank=new TemplatesClient(cache,std::make_unique<SignedTemplatesFirstUpdate>(receipt.nonce));
      else if(templates) blank=new TemplatesClient(cache); else blank=new SmokeClient(cache,media);
      if(CefInitialize(CefMainArgs(argc,argv),s,blank,nullptr)) {
        CefRunMessageLoop();
        result=blank->succeeded()?0:3;
        blank=nullptr;
        CefShutdown();
      }
    }
    if(!installed && !result && send(UIP_RENDER_FD,&receipt,sizeof(receipt),0)!=sizeof(receipt)) result=3;
    close(UIP_RENDER_FD);
    return result;
  }
}
