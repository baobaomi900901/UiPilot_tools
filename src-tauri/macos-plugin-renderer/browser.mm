// Candidate browser role. Its only document is about:blank and the outer host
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

class Blank final : public CefApp, public CefBrowserProcessHandler, public CefRequestContextHandler,
                    public CefClient, public CefLifeSpanHandler, public CefRequestHandler,
                    public CefLoadHandler, public CefRenderHandler {
  std::string cache_;
  CefRefPtr<CefRequestContext> context_;
  CefRefPtr<CefBrowser> browser_;
  bool documentReady_=false, closed_=false;
 public:
  explicit Blank(std::string cache):cache_(std::move(cache)){}
  bool succeeded() const { return documentReady_ && closed_; }
  CefRefPtr<CefBrowserProcessHandler> GetBrowserProcessHandler() override{return this;}
  CefRefPtr<CefLifeSpanHandler> GetLifeSpanHandler() override{return this;}
  CefRefPtr<CefRequestHandler> GetRequestHandler() override{return this;}
  CefRefPtr<CefLoadHandler> GetLoadHandler() override{return this;}
  CefRefPtr<CefRenderHandler> GetRenderHandler() override{return this;}
  void GetViewRect(CefRefPtr<CefBrowser>,CefRect& r) override{r=CefRect(0,0,480,320);}
  void OnPaint(CefRefPtr<CefBrowser>,PaintElementType,const RectList&,const void*,int,int) override{}
  void OnBeforeCommandLineProcessing(const CefString&,CefRefPtr<CefCommandLine> line) override {
    for(const char* flag:{"disable-audio-output","disable-audio-input","deny-permission-prompts","use-mock-keychain",
        "disable-background-networking","disable-extensions","disable-sync","disable-component-update",
        "disable-crashpad-for-testing","disable-breakpad"}) line->AppendSwitch(flag);
    line->AppendSwitchWithValue("disable-blink-features","ScriptedSpeechSynthesis");
    line->AppendSwitchWithValue("host-resolver-rules","MAP * ~NOTFOUND");
    line->AppendSwitchWithValue("proxy-server","127.0.0.1:0");
  }
  void OnContextInitialized() override {
    auto line=CefCommandLine::GetGlobalCommandLine();
    if(!line || !line->HasSwitch("disable-audio-output") || !line->HasSwitch("disable-audio-input") ||
       line->HasSwitch("no-sandbox") || line->HasSwitch("single-process") ||
       line->GetSwitchValue("disable-blink-features")!="ScriptedSpeechSynthesis") {
      CefQuitMessageLoop();return;
    }
    CefRequestContextSettings s;CefString(&s.cache_path)=cache_+"/blank";
    context_=CefRequestContext::CreateContext(s,this);
    if(!context_) CefQuitMessageLoop();
  }
  void OnRequestContextInitialized(CefRefPtr<CefRequestContext> ctx) override {
    if(!ctx->IsSame(context_)||ctx->IsSharingWith(CefRequestContext::GetGlobalContext())) {CefQuitMessageLoop();return;}
    ctx->SetContentSetting("","",CEF_CONTENT_SETTING_TYPE_SOUND,CEF_CONTENT_SETTING_VALUE_BLOCK);
    if(ctx->GetContentSetting("","",CEF_CONTENT_SETTING_TYPE_SOUND)!=CEF_CONTENT_SETTING_VALUE_BLOCK) {CefQuitMessageLoop();return;}
    CefWindowInfo info;info.SetAsWindowless(nullptr);
    if(!CefBrowserHost::CreateBrowser(info,this,"about:blank",CefBrowserSettings(),nullptr,ctx)) CefQuitMessageLoop();
  }
  void OnAfterCreated(CefRefPtr<CefBrowser> b) override {
    if(browser_ || !b->GetHost()->GetRequestContext()->IsSame(context_)) { b->GetHost()->CloseBrowser(true);return; }
    browser_=b;
    b->GetHost()->SetAudioMuted(true);
    if(!b->GetHost()->IsAudioMuted()) b->GetHost()->CloseBrowser(true);
  }
  bool OnBeforeBrowse(CefRefPtr<CefBrowser>,CefRefPtr<CefFrame> f,CefRefPtr<CefRequest> r,bool,bool) override {
    return !f->IsMain() || r->GetMethod()!="GET" || r->GetURL()!="about:blank";
  }
  void OnLoadEnd(CefRefPtr<CefBrowser> b,CefRefPtr<CefFrame> frame,int) override {
    documentReady_=browser_ && browser_->IsSame(b) && frame->IsMain() && frame->GetURL()=="about:blank" &&
        frame->GetIdentifier()==b->GetMainFrame()->GetIdentifier() && b->GetHost()->GetRequestContext()->IsSame(context_) &&
        context_->GetContentSetting("","",CEF_CONTENT_SETTING_TYPE_SOUND)==CEF_CONTENT_SETTING_VALUE_BLOCK &&
        b->GetHost()->IsAudioMuted();
    dispatch_async(dispatch_get_main_queue(),^{b->GetHost()->CloseBrowser(true);});
  }
  void OnBeforeClose(CefRefPtr<CefBrowser> b) override {
    closed_=browser_ && browser_->IsSame(b) && b->GetHost()->IsAudioMuted() &&
        b->GetHost()->GetRequestContext()->IsSame(context_) &&
        context_->GetContentSetting("","",CEF_CONTENT_SETTING_TYPE_SOUND)==CEF_CONTENT_SETTING_VALUE_BLOCK;
    browser_=nullptr;context_=nullptr;CefQuitMessageLoop();
  }
 private:
  IMPLEMENT_REFCOUNTING(Blank);
};

int main(int argc,char** argv) {
  if(argc!=2 || strcmp(argv[1],"--uipilot-internal-blank")) return 2;
  @autoreleasepool {
    if(!signedHostParent()) return 3;
    // This endpoint is private to the authenticated browser process, including
    // during CefInitialize when Chromium creates helpers.
    if(fcntl(UIP_RENDER_FD,F_SETFD,FD_CLOEXEC)<0) return 3;
    uip_render_receipt receipt{};
    memcpy(receipt.tag,UIP_RECEIPT,sizeof(receipt.tag));
    if(recv(UIP_RENDER_FD,receipt.nonce,sizeof(receipt.nonce),MSG_WAITALL)!=sizeof(receipt.nonce)) return 3;
    char extra;
    if(recv(UIP_RENDER_FD,&extra,1,0)!=0) return 3;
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
      s.log_severity=LOGSEVERITY_DISABLE;CefString(&s.root_cache_path)=cache;
      CefRefPtr<Blank> blank=new Blank(cache);
      if(CefInitialize(CefMainArgs(argc,argv),s,blank,nullptr)) {
        CefRunMessageLoop();
        result=blank->succeeded()?0:3;
        blank=nullptr;
        CefShutdown();
      }
    }
    if(!result && send(UIP_RENDER_FD,&receipt,sizeof(receipt),0)!=sizeof(receipt)) result=3;
    close(UIP_RENDER_FD);
    return result;
  }
}
