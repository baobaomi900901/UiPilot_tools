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

// Installed roles must also pin the running parent to the sealed enclosing app.
static bool enclosingHostMatches(SecCodeRef parent, SecRequirementRef requirement) {
  NSURL* role = NSBundle.mainBundle.bundleURL;
  NSURL* host = role.URLByDeletingLastPathComponent.URLByDeletingLastPathComponent.URLByDeletingLastPathComponent;
  NSURL* expectedRole = [host URLByAppendingPathComponent:@"Contents/Helpers/UiPilot Plugin Renderer.app"];
  if (![role.path.stringByResolvingSymlinksInPath isEqual:expectedRole.path.stringByResolvingSymlinksInPath]) return false;
  SecStaticCodeRef disk = nullptr, live = nullptr;
  CFDictionaryRef diskInfo = nullptr, liveInfo = nullptr;
  CFURLRef livePath = nullptr;
  bool ok = SecStaticCodeCreateWithPath((__bridge CFURLRef)host, 0, &disk) == errSecSuccess &&
      SecStaticCodeCheckValidity(disk, kSecCSStrictValidate | kSecCSCheckNestedCode | kSecCSNoNetworkAccess, requirement) == errSecSuccess &&
      SecCodeCopyStaticCode(parent, 0, &live) == errSecSuccess &&
      SecCodeCopyPath(live, 0, &livePath) == errSecSuccess &&
      SecCodeCopySigningInformation(live, kSecCSSigningInformation, &liveInfo) == errSecSuccess &&
      SecCodeCopySigningInformation(disk, kSecCSSigningInformation, &diskInfo) == errSecSuccess;
  if (ok) {
    NSURL* observed = (__bridge NSURL*)livePath;
    NSString* executable = [NSBundle bundleWithURL:observed].executablePath ?: observed.path;
    NSString* expected = [host.path stringByAppendingPathComponent:@"Contents/MacOS/UiPilot_tools"];
    NSData* a = ((__bridge NSDictionary*)diskInfo)[(__bridge NSString*)kSecCodeInfoUnique];
    NSData* b = ((__bridge NSDictionary*)liveInfo)[(__bridge NSString*)kSecCodeInfoUnique];
    ok = a.length == 20 && [a isEqualToData:b] &&
        [executable.stringByResolvingSymlinksInPath isEqual:expected.stringByResolvingSymlinksInPath];
  }
  if (livePath) CFRelease(livePath);
  if (diskInfo) CFRelease(diskInfo);
  if (liveInfo) CFRelease(liveInfo);
  if (disk) CFRelease(disk);
  if (live) CFRelease(live);
  return ok;
}

static bool signedHostParent(bool installed) {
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
            SecCodeCheckValidity(parent,kSecCSDefaultFlags,requirement)==errSecSuccess && (!installed || enclosingHostMatches(parent,requirement)) && getppid()==pid;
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

#if defined(UIPILOT_RUNTIME_LOCAL_QA) && defined(UIPILOT_SIGNED_INSTALLED)
#error Conflicting installed renderer authorities
#endif
#if defined(UIPILOT_RUNTIME_LOCAL_QA) || defined(UIPILOT_SIGNED_INSTALLED)
#include "installed_panel.h"
#endif
#ifdef UIPILOT_RUNTIME_LOCAL_QA
extern "C" bool uipilot_runtime_local_renderer_parent(void);
#endif

int main(int argc,char** argv) {
  if(argc!=2) return 2;
  bool installed=false,independent=false;
#if defined(UIPILOT_RUNTIME_LOCAL_QA) || defined(UIPILOT_SIGNED_INSTALLED)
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
    if(!installed && !signedHostParent(false)) return 3;
#else
    if(!signedHostParent(installed)) return 3;
#endif
#if defined(UIPILOT_RUNTIME_LOCAL_QA) || defined(UIPILOT_SIGNED_INSTALLED)
    std::string entryPath = independent ? "dist/window.html" : "dist/panel.html";
    uint8_t profile[9]{};
    uint64_t imageEpoch = 0;
    if(installed) {
      if(recv(UIP_RENDER_FD,profile,sizeof(profile),MSG_WAITALL)!=sizeof(profile)) return 3;
      for(size_t i=1;i<sizeof(profile);++i) imageEpoch=(imageEpoch<<8)|profile[i];
      if (profile[0] & 0x80) {
        profile[0] &= 0x7f;
        uint8_t size[2]{};
        if (recv(UIP_RENDER_FD,size,2,MSG_WAITALL) != 2) return 3;
        size_t count = (size[0] << 8) | size[1];
        if (count == 0 || count > 3 * 240) return 3;
        entryPath.resize(count);
        if (recv(UIP_RENDER_FD,entryPath.data(),count,MSG_WAITALL) != static_cast<ssize_t>(count)
            || !entryPath.ends_with(".html") || !installedAssetPath(entryPath)) return 3;
      }
#ifdef UIPILOT_SIGNED_INSTALLED
      if (independent) {
        if (imageEpoch || !signedWindowProfile(profile[0])) return 3;
      } else if (!signedPanelProfile(profile[0], imageEpoch != 0)) return 3;
#endif
      if(profile[0]>127 || bool(profile[0]&16)!=(imageEpoch!=0) || (independent && profile[0] > 3)) return 3;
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
#if defined(UIPILOT_RUNTIME_LOCAL_QA) || defined(UIPILOT_SIGNED_INSTALLED)
      if(installed) blank=new InstalledPanel(cache,independent,profile[0],imageEpoch,entryPath);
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
