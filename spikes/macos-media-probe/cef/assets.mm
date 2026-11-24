#include "asset_scheme.h"
#include "probe_application.h"
#include "include/cef_client.h"
#include "include/wrapper/cef_library_loader.h"
#include <algorithm>
#include <map>
#include <mutex>
#include <set>
#include <string>

struct Asset {
  std::string mime, bytes;
};
using Assets = std::map<std::string, Asset>;
#include "assets.inc"  // generated solely from the two verified immutable package snapshots

static void report(const char* line) {
  puts(line);
  fflush(stdout);
}
static bool passed = false;

struct Session {
  std::mutex gate;
  const Assets& assets;
  const std::string origin, entry;
  int owner = -1;
  bool live = true, entryTicket = false, entryStarted = false, blankSeen = false, entryConsumed = false,
       unknownDenied = false, retiredDenied = false;
  std::set<std::string> headers;
  Session(const Assets& bytes, std::string prefix, std::string name)
      : assets(bytes), origin(std::move(prefix)), entry(origin + name) {}
  // Caller holds gate. All URLs are compared to precomputed, exact URLs. No request-derived file I/O.
  const Asset* lookup(int browser, bool main, const std::string& method, const std::string& url) const {
    if (!live || browser != owner || browser < 1 || !main || method != "GET" || !url.starts_with(origin))
      return nullptr;
    auto it = assets.find(url.substr(origin.size()));
    return it == assets.end() ? nullptr : &it->second;
  }
};

class Body final : public CefResourceHandler {
 public:
  Body(std::shared_ptr<Session> session, const Asset* asset)
      : session_(std::move(session)), asset_(asset) {}
  bool Open(CefRefPtr<CefRequest>, bool& handle, CefRefPtr<CefCallback>) override {
    std::lock_guard lock(session_->gate);
    handle = true;
    return session_->live;
  }
  void GetResponseHeaders(CefRefPtr<CefResponse> response, int64_t& size, CefString&) override {
    std::lock_guard lock(session_->gate);
    if (!session_->live) {
      size = 0;
      response->SetError(ERR_ACCESS_DENIED);
      return;
    }
    response->SetStatus(200);
    response->SetMimeType(asset_->mime);
    response->SetHeaderByName("Content-Type", asset_->mime, true);
    response->SetHeaderByName("Content-Security-Policy", kPolicy, true);
    response->SetHeaderByName("Cache-Control", "no-store", true);
    response->SetHeaderByName("X-Content-Type-Options", "nosniff", true);
    size = asset_->bytes.size();
  }
  bool Read(void* out, int capacity, int& used, CefRefPtr<CefResourceReadCallback>) override {
    std::lock_guard lock(session_->gate);
    if (!session_->live) {
      used = ERR_ACCESS_DENIED;
      return false;
    }
    used = std::min<size_t>(capacity, asset_->bytes.size() - offset_);
    memcpy(out, asset_->bytes.data() + offset_, used);
    offset_ += used;
    return used > 0;
  }
  void Cancel() override {}

 private:
  std::shared_ptr<Session> session_;
  const Asset* asset_;
  size_t offset_ = 0;
  IMPLEMENT_REFCOUNTING(Body);
};

class Factory final : public CefSchemeHandlerFactory {
 public:
  explicit Factory(std::shared_ptr<Session> session) : session_(std::move(session)) {}
  CefRefPtr<CefResourceHandler> Create(CefRefPtr<CefBrowser> browser, CefRefPtr<CefFrame> frame,
                                       const CefString&, CefRefPtr<CefRequest> request) override {
    if (!browser || !frame) return nullptr;
    std::lock_guard lock(session_->gate);
    auto asset = session_->lookup(browser->GetIdentifier(), frame->IsMain(), request->GetMethod(),
                                  request->GetURL());
    return asset ? new Body(session_, asset) : nullptr;
  }

 private:
  std::shared_ptr<Session> session_;
  IMPLEMENT_REFCOUNTING(Factory);
};

class Reject final : public CefResourceRequestHandler {
 public:
  ReturnValue OnBeforeResourceLoad(CefRefPtr<CefBrowser>, CefRefPtr<CefFrame>, CefRefPtr<CefRequest>,
                                   CefRefPtr<CefCallback>) override {
    return RV_CANCEL;
  }

 private:
  IMPLEMENT_REFCOUNTING(Reject);
};

class ContentProbe final : public AssetSchemes,
                           public CefBrowserProcessHandler,
                           public CefRequestContextHandler,
                           public CefClient,
                           public CefRequestHandler,
                           public CefResourceRequestHandler,
                           public CefLifeSpanHandler,
                           public CefLoadHandler,
                           public CefDisplayHandler,
                           public CefRenderHandler {
 public:
  CefRefPtr<CefBrowserProcessHandler> GetBrowserProcessHandler() override { return this; }
  CefRefPtr<CefLifeSpanHandler> GetLifeSpanHandler() override { return this; }
  CefRefPtr<CefRequestHandler> GetRequestHandler() override { return this; }
  CefRefPtr<CefLoadHandler> GetLoadHandler() override { return this; }
  CefRefPtr<CefDisplayHandler> GetDisplayHandler() override { return this; }
  CefRefPtr<CefRenderHandler> GetRenderHandler() override { return this; }
  void GetViewRect(CefRefPtr<CefBrowser>, CefRect& r) override { r = CefRect(0, 0, 480, 320); }
  void OnPaint(CefRefPtr<CefBrowser>, PaintElementType, const RectList&, const void*, int, int) override {}
  void OnBeforeCommandLineProcessing(const CefString&, CefRefPtr<CefCommandLine> line) override {
    for (const char* flag :
         {"disable-audio-output", "disable-audio-input", "use-fake-device-for-media-stream",
          "deny-permission-prompts", "disable-background-networking", "disable-component-update",
          "disable-sync", "disable-extensions", "disable-breakpad", "disable-crashpad-for-testing",
          "use-mock-keychain"})
      line->AppendSwitch(flag);
    line->AppendSwitchWithValue("disable-blink-features", "ScriptedSpeechSynthesis");
    line->AppendSwitchWithValue("host-resolver-rules", "MAP * ~NOTFOUND");
    line->AppendSwitchWithValue("proxy-server", "127.0.0.1:0");
  }
  void OnContextInitialized() override {
    auto line = CefCommandLine::GetGlobalCommandLine();
    if (!line || !line->HasSwitch("disable-audio-output") || line->HasSwitch("no-sandbox") ||
        line->HasSwitch("single-process") ||
        line->GetSwitchValue("disable-blink-features") != "ScriptedSpeechSynthesis")
      abort();
    CefRequestContextSettings settings;
    CefString(&settings.cache_path) = std::string(getenv("HOME")) + "/cache/content";
    context_ = CefRequestContext::CreateContext(settings, this);
  }
  void OnRequestContextInitialized(CefRefPtr<CefRequestContext> ctx) override {
    if (ctx->GetCachePath().empty() || ctx->IsSharingWith(CefRequestContext::GetGlobalContext())) abort();
    ctx->SetContentSetting("", "", CEF_CONTENT_SETTING_TYPE_SOUND, CEF_CONTENT_SETTING_VALUE_BLOCK);
    if (ctx->GetContentSetting("", "", CEF_CONTENT_SETTING_TYPE_SOUND) != CEF_CONTENT_SETTING_VALUE_BLOCK)
      abort();
    next(ctx);
  }
  void next(CefRefPtr<CefRequestContext> ctx) {
    const std::string scheme = window_ ? "uipilot-window" : "uipilot-panel";
    std::string host = NSUUID.UUID.UUIDString.lowercaseString.UTF8String;
    session_ = std::make_shared<Session>(window_ ? kWindow : kPanel, scheme + "://" + host + "/",
                                         window_ ? "dist/window.html" : "dist/panel.html");
    if (!ctx->RegisterSchemeHandlerFactory(scheme, host, new Factory(session_))) abort();
    CefWindowInfo info;
    info.SetAsWindowless(nullptr);
    if (!CefBrowserHost::CreateBrowser(info, this, "about:blank", CefBrowserSettings(), nullptr, ctx))
      abort();
  }
  bool OnBeforePopup(CefRefPtr<CefBrowser>, CefRefPtr<CefFrame>, int, const CefString&, const CefString&,
                     WindowOpenDisposition, bool, const CefPopupFeatures&, CefWindowInfo&,
                     CefRefPtr<CefClient>&, CefBrowserSettings&, CefRefPtr<CefDictionaryValue>&,
                     bool*) override {
    return true;
  }
  bool OnOpenURLFromTab(CefRefPtr<CefBrowser>, CefRefPtr<CefFrame>, const CefString&,
                        WindowOpenDisposition, bool) override { return true; }
  void OnAfterCreated(CefRefPtr<CefBrowser> browser) override {
    auto host = browser->GetHost();
    if (!host->GetRequestContext()->IsSame(context_)) abort();
    host->SetAudioMuted(true);
    if (!host->IsAudioMuted()) abort();
    std::lock_guard lock(session_->gate);
    session_->owner = browser->GetIdentifier();
  }
  bool OnBeforeBrowse(CefRefPtr<CefBrowser> browser, CefRefPtr<CefFrame> frame, CefRefPtr<CefRequest> req,
                      bool, bool) override {
    std::lock_guard lock(session_->gate);
    if (!session_->live || !frame->IsMain() || session_->owner != browser->GetIdentifier() ||
        req->GetMethod() != "GET")
      return true;
    if (req->GetURL() == "about:blank" && !session_->blankSeen && !session_->entryStarted) {
      session_->blankSeen = true;
      return false;
    }
    if (req->GetURL() == session_->entry && session_->entryTicket && browser->GetHost()->IsAudioMuted()) {
      session_->entryTicket = false;
      session_->entryStarted = true;
      return false;
    }
    return true;
  }
  static bool windowPath(const Session& s) { return s.entry.ends_with("/dist/window.html"); }
  CefRefPtr<CefResourceRequestHandler> GetResourceRequestHandler(CefRefPtr<CefBrowser> browser,
                                                                 CefRefPtr<CefFrame> frame,
                                                                 CefRefPtr<CefRequest> req, bool navigation,
                                                                 bool download, const CefString& initiator,
                                                                 bool& disableDefault) override {
    auto s = browser ? bound(browser) : nullptr;
    if (s && frame && frame->IsMain() && !download) {
      std::lock_guard lock(s->gate);
      const auto url = req->GetURL().ToString();
      bool entry = navigation && url == s->entry && (initiator.empty() || initiator == "null") &&
                   s->entryStarted && !s->entryConsumed;
      bool local = !navigation && initiator == s->origin.substr(0, s->origin.size() - 1) && url != s->entry;
      if ((entry || local) && s->lookup(browser->GetIdentifier(), true, req->GetMethod(), url)) {
        if (entry) s->entryConsumed = true;
        return this;
      }
      if (url == s->origin + "dist/absent.css") s->unknownDenied = true;
      if (!s->live && local && url == s->origin + (windowPath(*s) ? "dist/window.css" : "dist/panel.css"))
        s->retiredDenied = true;
    }
    disableDefault = true;
    return new Reject;
  }
  bool OnResourceResponse(CefRefPtr<CefBrowser> browser, CefRefPtr<CefFrame> frame,
                          CefRefPtr<CefRequest> req, CefRefPtr<CefResponse> response) override {
    if (!browser || !frame) return false;
    auto session = bound(browser);
    if (!session) return false;
    std::lock_guard lock(session->gate);
    auto asset =
        session->lookup(browser->GetIdentifier(), frame->IsMain(), req->GetMethod(), req->GetURL());
    if (asset && response->GetStatus() == 200 && response->GetMimeType() == asset->mime &&
        response->GetHeaderByName("Content-Security-Policy") == kPolicy &&
        response->GetHeaderByName("Cache-Control") == "no-store" &&
        response->GetHeaderByName("X-Content-Type-Options") == "nosniff")
      session->headers.insert(req->GetURL().ToString().substr(session->origin.size()));
    return false;
  }
  void OnLoadError(CefRefPtr<CefBrowser>, CefRefPtr<CefFrame>, ErrorCode code, const CefString&,
                   const CefString&) override {
    printf("loadError %d\n", int(code));
    fflush(stdout);
  }
  void OnLoadEnd(CefRefPtr<CefBrowser> browser, CefRefPtr<CefFrame> frame, int) override {
    if (!frame->IsMain()) return;
    if (!browser->GetHost()->IsAudioMuted()) abort();
    if (frame->GetURL() == "about:blank") {
      {
        std::lock_guard lock(mapGate_);
        byBrowser_[browser->GetIdentifier()] = session_;
      }
      {
        std::lock_guard lock(session_->gate);
        session_->entryTicket = true;
        session_->blankSeen = true;
      }
      frame->LoadURL(session_->entry);
      return;
    }
    if (frame->GetURL() != session_->entry) return;
    frame->ExecuteJavaScript(kVerify, frame->GetURL(), 0);
  }
  bool OnConsoleMessage(CefRefPtr<CefBrowser>, cef_log_severity_t, const CefString& message,
                        const CefString& source, int) override {
    const auto script = session_->origin + (window_ ? "dist/window.js" : "dist/panel.js");
    if (source == script &&
        message.ToString().find(window_ ? "onUpdate" : "onHostKey") != std::string::npos)
      sdkUnavailable_ = true;
    return true;
  }
  void OnTitleChange(CefRefPtr<CefBrowser> browser, const CefString& title) override {
    for (const char* stage : {"document", "styles", "modules", "missing", "foreign", "csp"}) {
      if (title == std::string("cef-content-failed-") + stage) {
        report(stage);
        abort();
      }
    }
    if (title == "cef-retired-denied") {
      std::lock_guard lock(session_->gate);
      if (session_->live || !session_->retiredDenied) abort();
      report("retired-browser-request-host-rejected");
      dispatch_async(dispatch_get_main_queue(), ^{
        browser->GetHost()->CloseBrowser(true);
      });
      return;
    }
    if (title != "cef-content-checked" || browser->GetMainFrame()->GetURL() != session_->entry) return;
    {
      std::lock_guard lock(session_->gate);
      if (!sdkUnavailable_) {
        report("missing-reference-script-boundary");
        abort();
      }
      if (!session_->unknownDenied) {
        report("missing-not-host-denied");
        abort();
      }
      if (session_->headers.size() != session_->assets.size()) {
        report("response-headers-missing");
        abort();
      }
      if (session_->lookup(session_->owner + 1, true, "GET", session_->entry) ||
          session_->lookup(session_->owner, false, "GET", session_->entry) ||
          session_->lookup(session_->owner, true, "POST", session_->entry) ||
          session_->lookup(session_->owner, true, "GET", session_->entry + "?unknown") ||
          session_->lookup(session_->owner, true, "GET", session_->origin + "dist/runtime.js"))
        abort();
      for (const auto& [name, asset] : session_->assets)
        printf("%s %s %zu\n", name.c_str(), asset.mime.c_str(), asset.bytes.size());
      report("unknown-path-host-rejected;foreign-stylesheet-blocked;connect-src-enforced");
      session_->live = false;
      if (session_->lookup(session_->owner, true, "GET", session_->entry)) abort();
      report(window_ ? "window-response-csp-dom-retired" : "panel-response-csp-dom-esm-retired");
    }
    browser->GetMainFrame()->ExecuteJavaScript(
        "(()=>{const s=document.createElement('script'); "
        "s.src=document.querySelector('link[rel=stylesheet]').href;"
        "s.onerror=()=>document.title='cef-retired-denied';document.head.append(s)})()",
        session_->entry, 0);
  }
  void OnBeforeClose(CefRefPtr<CefBrowser> browser) override {
    {
      std::lock_guard lock(mapGate_);
      byBrowser_.erase(browser->GetIdentifier());
    }
    {
      std::lock_guard lock(session_->gate);
      if (session_->live) abort();
    }
    const std::string scheme = window_ ? "uipilot-window" : "uipilot-panel";
    const std::string hostname = session_->origin.substr(scheme.size() + 3, 36);
    if (!context_->RegisterSchemeHandlerFactory(scheme, hostname, nullptr)) abort();
    if (!window_) {
      window_ = true;
      sdkUnavailable_ = false;
      next(context_);
    } else {
      passed = true;
      context_ = nullptr;
      CefQuitMessageLoop();
    }
  }

 private:
  std::shared_ptr<Session> bound(CefRefPtr<CefBrowser> browser) {
    std::lock_guard lock(mapGate_);
    auto i = byBrowser_.find(browser->GetIdentifier());
    return i == byBrowser_.end() ? nullptr : i->second;
  }
  std::mutex mapGate_;
  std::map<int, std::shared_ptr<Session>> byBrowser_;
  bool sdkUnavailable_ = false, window_ = false;
  std::shared_ptr<Session> session_;
  CefRefPtr<CefRequestContext> context_;
  IMPLEMENT_REFCOUNTING(ContentProbe);
};

int main(int argc, char** argv) {
  if (argc != 1) return 2;
  CefScopedLibraryLoader loader;
  if (!loader.LoadInMain()) return 3;
  @autoreleasepool {
    [ProbeApplication sharedApplication];
    [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
    CefSettings settings;
    settings.windowless_rendering_enabled = true;
    settings.command_line_args_disabled = true;
    settings.log_severity = LOGSEVERITY_DISABLE;
    CefString(&settings.root_cache_path) = std::string(getenv("HOME")) + "/cache";
    CefRefPtr<ContentProbe> probe = new ContentProbe;
    if (!CefInitialize(CefMainArgs(argc, argv), settings, probe, nullptr)) return 4;
    CefRunMessageLoop();
    CefShutdown();
  }
  return passed ? 0 : 5;
}
