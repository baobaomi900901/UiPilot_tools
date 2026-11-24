#import <Cocoa/Cocoa.h>
#include "include/cef_app.h"
#include "include/cef_application_mac.h"
#include "include/cef_client.h"
#include "include/wrapper/cef_library_loader.h"
#include "fixture.inc"

@interface ProbeApplication : NSApplication <CefAppProtocol> {
  BOOL handling_;
}
@end
@implementation ProbeApplication
- (BOOL)isHandlingSendEvent { return handling_; }
- (void)setHandlingSendEvent:(BOOL)value { handling_ = value; }
- (void)sendEvent:(NSEvent*)event {
  CefScopedSendingEvent scope;
  [super sendEvent:event];
}
@end

static void receipt(const char* state) { puts(state); fflush(stdout); }
static bool passed = false, strictRefusal = false;
static bool diagnostic = false, contextBlock = false;
static void closeLater(CefRefPtr<CefBrowser> browser) {
  dispatch_async(dispatch_get_main_queue(), ^{ browser->GetHost()->CloseBrowser(true); });
}

class Probe final : public CefApp, public CefBrowserProcessHandler, public CefClient,
                    public CefLifeSpanHandler, public CefRequestHandler, public CefLoadHandler,
                    public CefRequestContextHandler, public CefDisplayHandler, public CefRenderHandler {
 public:
  CefRefPtr<CefBrowserProcessHandler> GetBrowserProcessHandler() override { return this; }
  CefRefPtr<CefLifeSpanHandler> GetLifeSpanHandler() override { return this; }
  CefRefPtr<CefRequestHandler> GetRequestHandler() override { return this; }
  CefRefPtr<CefLoadHandler> GetLoadHandler() override { return this; }
  CefRefPtr<CefDisplayHandler> GetDisplayHandler() override { return this; }
  CefRefPtr<CefRenderHandler> GetRenderHandler() override { return this; }
  void GetViewRect(CefRefPtr<CefBrowser>, CefRect& rect) override { rect = CefRect(0,0,320,180); }
  void OnPaint(CefRefPtr<CefBrowser>, PaintElementType, const RectList&, const void*, int, int) override {}
  void OnBeforeCommandLineProcessing(const CefString&, CefRefPtr<CefCommandLine> line) override {
    for (const char* flag : {"disable-audio-output","disable-audio-input","disable-background-networking",
         "use-fake-device-for-media-stream","deny-permission-prompts","disable-component-update","disable-sync",
         "disable-extensions","disable-breakpad","disable-crash-reporter","disable-crashpad-for-testing",
         "no-first-run","use-mock-keychain"}) line->AppendSwitch(flag);
    line->AppendSwitchWithValue("disable-blink-features","ScriptedSpeechSynthesis");
    line->AppendSwitchWithValue("autoplay-policy","no-user-gesture-required");
    line->AppendSwitchWithValue("host-resolver-rules","MAP * ~NOTFOUND");
    line->AppendSwitchWithValue("proxy-server","127.0.0.1:0");
  }
  void OnContextInitialized() override {
    auto line = CefCommandLine::GetGlobalCommandLine();
    if (!line || !line->HasSwitch("disable-audio-output") || line->HasSwitch("no-sandbox") ||
        line->HasSwitch("single-process") ||
        line->GetSwitchValue("disable-blink-features") != "ScriptedSpeechSynthesis") {
      CefQuitMessageLoop(); return;
    }
    if (!contextBlock) { createBrowser(nullptr); return; }
    CefRequestContextSettings settings;
    CefString(&settings.cache_path) = std::string(getenv("HOME")) + "/cache/media-only";
    context_ = CefRequestContext::CreateContext(settings, this);
    if (!context_) CefQuitMessageLoop();
  }
  void OnRequestContextInitialized(CefRefPtr<CefRequestContext> context) override {
    auto global = CefRequestContext::GetGlobalContext();
    if (!contextBlock || context->IsSharingWith(global) || context->GetCachePath().empty()) {
      CefQuitMessageLoop(); return;
    }
    const auto sound = CEF_CONTENT_SETTING_TYPE_SOUND;
    auto original = global->GetContentSetting("", "", sound);
    context->SetContentSetting("", "", sound, CEF_CONTENT_SETTING_VALUE_BLOCK);
    if (original == CEF_CONTENT_SETTING_VALUE_BLOCK ||
        global->GetContentSetting("", "", sound) != original ||
        context->GetContentSetting("", "", sound) != CEF_CONTENT_SETTING_VALUE_BLOCK) {
      receipt("contextDefaultNotIsolatedBlock");
      CefQuitMessageLoop(); return;
    }
    receipt("isolatedContextDefaultSoundBlocked");
    createBrowser(context);
  }
  void createBrowser(CefRefPtr<CefRequestContext> context) {
    CefWindowInfo window;
    window.SetAsWindowless(nullptr);
    if (!CefBrowserHost::CreateBrowser(window, this, "about:blank", CefBrowserSettings(), nullptr, context))
      CefQuitMessageLoop();
  }
  void OnAfterCreated(CefRefPtr<CefBrowser> browser) override {
    if (contextBlock && !browser->GetHost()->GetRequestContext()->IsSame(context_)) {
      closeLater(browser); return;
    }
    browser->GetHost()->SetAudioMuted(true);
    if (!browser->GetHost()->IsAudioMuted()) { closeLater(browser); return; }
    receipt("browserCreatedMuted");
  }
  bool OnBeforeBrowse(CefRefPtr<CefBrowser> browser, CefRefPtr<CefFrame> frame,
                      CefRefPtr<CefRequest> request, bool, bool) override {
    const auto url = request->GetURL().ToString();
    return !frame->IsMain() || !(url == "about:blank" ||
        (admitted_ && url == kFixture && browser->GetHost()->IsAudioMuted()));
  }
  void OnLoadEnd(CefRefPtr<CefBrowser> browser, CefRefPtr<CefFrame> frame, int) override {
    if (!frame->IsMain()) return;
    auto host = browser->GetHost();
    if (frame->GetURL() == kFixture && admitted_) {
      if (!host->IsAudioMuted()) {
        receipt("targetLostBrowserMute");
        if (!diagnostic) { strictRefusal = true; closeLater(browser); return; }
        host->SetAudioMuted(true);
      }
      if (!host->IsAudioMuted()) { closeLater(browser); return; }
      receipt("targetMutedBeforeFixedPlayback");
      frame->ExecuteJavaScript("runFixedMedia().catch(()=>document.title='cef-fixed-media-failed')",
                               frame->GetURL(),0);
      return;
    }
    if (frame->GetURL() != "about:blank" || admitted_) return;
    if (!host->IsAudioMuted()) {
      receipt("blankLostBrowserMute");
      if (!diagnostic) { strictRefusal = true; closeLater(browser); return; }
      host->SetAudioMuted(true);
      if (!host->IsAudioMuted()) { closeLater(browser); return; }
    }
    admitted_ = true;
    receipt("blankMutedBeforeLoad");
    frame->LoadURL(kFixture);
  }
  void OnTitleChange(CefRefPtr<CefBrowser> browser, const CefString& title) override {
    if (!admitted_ || browser->GetMainFrame()->GetURL() != kFixture) return;
    auto host = browser->GetHost();
    if (title != "cef-fixed-media-active" && title != "cef-fixed-media-ok" && title != "cef-fixed-media-failed") return;
    if (!host->IsAudioMuted() || title == "cef-fixed-media-failed") { receipt("fixtureGateFailed"); closeLater(browser); return; }
    if (title == "cef-fixed-media-active") receipt("mediaActiveMuted");
    if (title != "cef-fixed-media-ok") return;
    admitted_ = false;
    receipt("mediaClocksAdvancedSpeechAbsentMuted");
    if (!replaced_) {
      expecting_crash_ = true;
      if (!host->ExecuteDevToolsMethod(0, "Page.crash", nullptr)) closeLater(browser);
    } else {
      passed = true;
      closeLater(browser);
    }
  }
  void OnRenderProcessTerminated(CefRefPtr<CefBrowser> browser, TerminationStatus status,
                                 int, const CefString&) override {
    if (!expecting_crash_ || status != TS_PROCESS_CRASHED) {
      closeLater(browser); return;
    }
    expecting_crash_ = false;
    replaced_ = true;
    receipt(browser->GetHost()->IsAudioMuted() ? "rendererCrashedMuted" : "rendererCrashedUnmuted");
    browser->GetMainFrame()->LoadURL("about:blank");
  }
  void OnBeforeClose(CefRefPtr<CefBrowser>) override { context_ = nullptr; CefQuitMessageLoop(); }
 private:
  CefRefPtr<CefRequestContext> context_;
  bool admitted_ = false, expecting_crash_ = false, replaced_ = false;
  IMPLEMENT_REFCOUNTING(Probe);
};

int main(int argc, char** argv) {
  if (argc != 1) return 2;
  diagnostic = getenv("CEF_PROBE_DIAGNOSTIC") && !strcmp(getenv("CEF_PROBE_DIAGNOSTIC"),"1");
  contextBlock = getenv("CEF_PROBE_SOUND_BLOCK") && !strcmp(getenv("CEF_PROBE_SOUND_BLOCK"),"1");
  if (contextBlock && diagnostic) return 2;
  CefScopedLibraryLoader loader;
  if (!loader.LoadInMain()) return 3;
  @autoreleasepool {
    [ProbeApplication sharedApplication];
    if (![NSApp isKindOfClass:ProbeApplication.class]) return 4;
    [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
    CefSettings settings;
    settings.windowless_rendering_enabled = true;
    settings.command_line_args_disabled = true;
    settings.log_severity = LOGSEVERITY_DISABLE;
    CefString(&settings.root_cache_path) = std::string(getenv("HOME")) + "/cache";
    CefRefPtr<Probe> app(new Probe);
    if (!CefInitialize(CefMainArgs(argc,argv),settings,app,nullptr)) return 5;
    CefRunMessageLoop();
    CefShutdown();
  }
  return passed ? 0 : strictRefusal ? 7 : 6;
}
