#include "asset_scheme.h"
#include "probe_application.h"
#ifdef UIPILOT_CEF_SDK
#include "sdk_browser.h"
#ifdef UIPILOT_CEF_TEMPLATES
#include "templates_port.h"
static TemplatesEndpoint templatesEndpoint;
#include "osr_wire.h"
#include "interactive_browser.h"
static InteractiveBrowser interaction;
static int frameFd = -1;
static uint64_t frameOwner;
static void sendFrame(int epoch, OSR::Kind kind, const void* buffer) {
  bool pixels = kind == OSR::pixels;
  OSR::Header h{frameOwner, OSR::magic, kind, uint32_t(epoch), pixels ? 1u : 2u,
                pixels ? OSR::width : 0, pixels ? OSR::height : 0, pixels ? OSR::bytes : 0, 0};
  if (!OSR::transfer(frameFd, &h, sizeof(h), true) ||
      (pixels && !OSR::transfer(frameFd, const_cast<void*>(buffer), h.length, true))) abort();
}
#endif
#endif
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
  void GetViewRect(CefRefPtr<CefBrowser>, CefRect& r) override { r = CefRect(0, 0, 480, 320);
#ifdef UIPILOT_CEF_TEMPLATES
    if(interaction.slot) r=CefRect(0,0,interaction.width,interaction.height);
#endif
 }
  void OnPaint(CefRefPtr<CefBrowser> browser, PaintElementType type, const RectList&, const void* buffer,
               int width, int height) override {
#ifdef UIPILOT_CEF_TEMPLATES
    if(interaction.slot && type==PET_VIEW && bound(browser)==session_ &&
        browser->GetMainFrame()->GetURL()==session_->entry && browser->GetHost()->IsAudioMuted())
      interaction.publish(epoch_,width,height,buffer);
    if (!paintPending_ || type != PET_VIEW || bound(browser) != session_) return;
    if (browser->GetMainFrame()->GetURL() != session_->entry || !browser->GetHost()->IsAudioMuted() ||
        width != OSR::width || height != OSR::height || !buffer) abort();
    paintPending_ = false;
    sendFrame(epoch_, OSR::pixels, buffer);
    paintDone_ = true;
    OnTitleChange(browser, "cef-sdk-checked");
#endif
  }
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
    CefRefPtr<CefDictionaryValue> extra;
#ifdef UIPILOT_CEF_SDK
    key_=NSUUID.UUID.UUIDString.lowercaseString.UTF8String;
    extra=CefDictionaryValue::Create();extra->SetString("entry",session_->entry);extra->SetString("key",key_);
    first_={}; lastId_=0; loaded_=false; verified_=false; testedReject_=false;
#endif
    CefWindowInfo info;
    info.SetAsWindowless(nullptr);
    if (!CefBrowserHost::CreateBrowser(info, this, "about:blank", CefBrowserSettings(), extra, ctx))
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
#ifdef UIPILOT_CEF_SDK
    loaded_=true;
    verifySdk(browser);
#else
    frame->ExecuteJavaScript(kVerify, frame->GetURL(), 0);
#endif
  }
  bool OnConsoleMessage(CefRefPtr<CefBrowser>, cef_log_severity_t, const CefString& message,
                        const CefString& source, int) override {
    const auto script = session_->origin + (window_ ? "dist/window.js" : "dist/panel.js");
    if (source == script &&
        message.ToString().find(window_ ? "onUpdate" : "onHostKey") != std::string::npos)
      sdkUnavailable_ = true;
    return true;
  }
#ifdef UIPILOT_CEF_SDK
  void OnRenderProcessTerminated(CefRefPtr<CefBrowser> browser, TerminationStatus, int,
                                 const CefString&) override {
    auto current = bound(browser);
    if (!current || current != session_) return;
    {
      std::lock_guard lock(current->gate);
      current->live = false;
    }
    rendererLost_ = true;
    report("sdk-renderer-terminated");
    browser->GetHost()->CloseBrowser(true);
  }
#ifdef UIPILOT_CEF_TEMPLATES
  void tick(CefRefPtr<CefBrowser> browser,int epoch) {
    auto& port=interaction;
    if(epoch_!=epoch || !port.stage || bound(browser)!=session_) return;
    if(!session_->live || !browser->GetHost()->IsAudioMuted() ||
       browser->GetMainFrame()->GetURL()!=session_->entry) abort();
    if(auto input=port.read()) {
      const auto& e=*input;
      if(port.ime && e.event==Interactive::commit && e.owner==port.owner) {
        if(e.epoch!=unsigned(epoch)) report("ime-retired-epoch-denied");
        else if(!port.received.valid()) report("ime-invalid-utf16-denied");
        else if(port.focused && port.activeComposition && port.received.id!=port.activeComposition)
          report("ime-old-composition-denied");
      }
      if(e.owner!=port.owner) ++port.wrongOwner;
      else if(e.epoch!=unsigned(epoch)) ++port.wrongEpoch;
      else if(e.event==Interactive::key && !port.focused) ++port.unfocusedKeys;
      if(e.owner==port.owner && e.epoch==unsigned(epoch) && e.sequence>port.inputSequence &&
         e.width==unsigned(port.width) && e.height==unsigned(port.height)) {
        port.inputSequence=e.sequence;
        auto host=browser->GetHost();
        if(e.event==Interactive::resize && epoch==1 && port.width==480 && !e.x && !e.y) {
          port.width=640; port.height=400; host->WasResized();
          browser->GetMainFrame()->ExecuteJavaScript(R"JS((async()=>{
            const btn=document.querySelector('#new');
            for(let i=0;i<100 && (innerWidth!==640||btn.disabled);i++)
              await new Promise(resolve=>setTimeout(resolve,16));
            if(innerWidth!==640||btn.disabled) throw Error();
            const r=btn.getBoundingClientRect(),x=Math.floor(r.x+r.width/2),y=Math.floor(r.y+r.height/2);
            if(document.elementFromPoint(x,y)!==btn) throw Error();
            const field=document.querySelector('#title');
            field.addEventListener('focus',()=>{document.title='osr-key'});
            field.addEventListener('blur',()=>{
              const r=field.getBoundingClientRect();
              if(field.value!=='') return;
              document.title='osr-blur:'+Math.floor(r.x+r.width/2)+':'+Math.floor(r.y+r.height/2);
            });
            field.addEventListener('compositionstart',e=>{if(e.isTrusted) field.dataset.started='1'});
            field.addEventListener('compositionupdate',e=>{
              if(e.isTrusted && field.dataset.started==='1' && e.data==='中🙂文') document.title='osr-ime-marked';
            });
            field.addEventListener('compositionend',e=>{
              if(e.isTrusted) field.dataset.ended=e.data;
            });
            field.addEventListener('input',e=>{
              if(!e.isTrusted || field!==document.activeElement) return;
              if(field.value==='Q') document.title='osr-typed';
              if(field.dataset.started==='1' && field.value==='晨间模板 🧪' && e.inputType) {
                const ended=field.dataset.ended===field.value;
                document.title=ended ? 'osr-ime-typed-ended' : 'osr-ime-typed-input';
              }
            });
            document.title='osr-target:'+x+':'+y;
          })())JS",session_->entry,0);
        } else if(e.event==Interactive::click && (port.stage==Interactive::target || port.stage==Interactive::blurred) && !port.clicked &&
                  e.x==port.x && e.y==port.y && e.x>=0 && e.y>=0 && e.x<port.width && e.y<port.height) {
          port.clicked=true;host->SetFocus(true); CefMouseEvent mouse;mouse.x=e.x;mouse.y=e.y;
          host->SendMouseClickEvent(mouse,MBT_LEFT,false,1);host->SendMouseClickEvent(mouse,MBT_LEFT,true,1);
        } else if(port.ime && port.focused && !e.x && !e.y && port.received.valid()) {
          const auto& c=port.received;
          auto none=CefRange::InvalidRange();
          if(e.event==Interactive::mark && c.length &&
             (c.id==port.activeComposition || (!port.activeComposition && c.id>port.lastComposition))) {
            port.activeComposition=c.id;port.lastComposition=c.id;
            host->ImeSetComposition(CefString(c.units,c.length),{},none,CefRange(c.start,c.end));
          } else if(c.id==port.activeComposition && e.event==Interactive::commit && c.length) {
            port.activeComposition=0;host->ImeCommitText(CefString(c.units,c.length),none,0);
          } else if(c.id==port.activeComposition && e.event==Interactive::cancel && !c.length) {
            port.activeComposition=0;host->ImeCancelComposition();
          } else if(c.id==port.activeComposition && e.event==Interactive::finishComposition && !c.length) {
            port.activeComposition=0;host->ImeFinishComposingText(false);
          }
        } else if(e.event==Interactive::blur && port.focused && !e.x && !e.y) {
          if(port.activeComposition) {port.activeComposition=0;host->ImeCancelComposition();}
          port.focused=false; host->SetFocus(false);
        } else if(e.event==Interactive::key && port.stage==Interactive::keyboard && port.focused && !e.x && !e.y) {
          port.focused=false; CefKeyEvent k;k.type=KEYEVENT_CHAR;k.character='Q';k.unmodified_character='Q';
          k.windows_key_code='Q';host->SendKeyEvent(k);
        } else if(e.event==Interactive::finish && !e.x && !e.y &&
                  ((epoch==1 && port.stage==Interactive::typed)||(epoch==2 && port.stage==Interactive::initial))) {
          host->SetFocus(false);
          browser->GetMainFrame()->ExecuteJavaScript(std::string(kTemplatesVerify)+"("+std::to_string(epoch)+")",session_->entry,0);
        }
      }
    }
    if(port.disconnected) {
      port.stage=0;
      {std::lock_guard lock(session_->gate);session_->live=false;}
      rendererLost_=true;
      browser->GetHost()->CloseBrowser(true);
      return;
    }
    browser->GetHost()->Invalidate(PET_VIEW);
    CefRefPtr<ContentProbe> self=this;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 16*NSEC_PER_MSEC),dispatch_get_main_queue(),^{self->tick(browser,epoch);});
  }
#endif
  void verifySdk(CefRefPtr<CefBrowser> browser) {
    if (!loaded_ || !first_.settled || verified_) return;
    verified_ = true;
#ifdef UIPILOT_CEF_TEMPLATES
    if(interaction.slot) { interaction.stage=Interactive::initial; tick(browser,epoch_);return; }
    browser->GetMainFrame()->ExecuteJavaScript(std::string(kTemplatesVerify) + "(" + std::to_string(epoch_) + ")", session_->entry, 0);
#else
    auto dto = window_ ? kWindowUpdate[epoch_ - 1] : kPanelUpdate[epoch_ - 1];
    browser->GetMainFrame()->ExecuteJavaScript(std::string(kSdkVerify) + "(" + dto + ")", session_->entry,
                                               0);
#endif
  }
  void sendReply(CefRefPtr<CefFrame> f, const std::string& entry, int id, bool ok,
                 const std::string& body) {
    auto reply = CefProcessMessage::Create("qa.sdk.reply");
    auto args = reply->GetArgumentList();
    args->SetString(0, entry);
    args->SetInt(1, id);
    args->SetBool(2, ok);
    args->SetString(3, body);
    f->SendProcessMessage(PID_RENDERER, reply);
  }
  bool OnProcessMessageReceived(CefRefPtr<CefBrowser> browser, CefRefPtr<CefFrame> frame,
                                CefProcessId source, CefRefPtr<CefProcessMessage> msg) override {
    if (source == PID_RENDERER && msg->GetName() == "qa.sdk.rejected-late" && bound(browser) == session_ &&
        frame->IsMain() && frame->GetURL() == session_->entry) {
      ++lateRejected_;
      report("late-reply-rejected");
      return true;
    }
    if (source != PID_RENDERER || !frame || msg->GetName() != "qa.sdk.call") return false;
    auto args = msg->GetArgumentList();
    if (args->GetSize() != 2 || args->GetType(0) != VTYPE_INT || args->GetType(1) != VTYPE_STRING)
      return true;
    const int id = args->GetInt(0);
    const std::string wire = args->GetString(1);
    auto s = bound(browser);
    if (!s || s != session_ || !frame->IsMain() ||
        frame->GetIdentifier() != browser->GetMainFrame()->GetIdentifier() || frame->GetURL() != s->entry ||
        browser->GetMainFrame()->GetURL() != s->entry ||
        !browser->GetHost()->GetRequestContext()->IsSame(context_) || !browser->GetHost()->IsAudioMuted())
      return true;
    bool accepted = false;
    std::string result;
    {
      std::lock_guard lock(s->gate);
      if (id <= 0 || id > 128 || wire.size() > SdkWire::requestBytes) return true;
      if (s->owner == browser->GetIdentifier() && s->entryConsumed && id > lastId_ &&
          wire.starts_with(key_ + "\n")) {
        auto op = wire.substr(key_.size() + 1);
        if (s->live) {
          lastId_ = id;
#ifdef UIPILOT_CEF_TEMPLATES
          if (window_) abort();
          auto response = first_.dispatch(templatesEndpoint, epoch_, op);
#else
          auto response = first_.dispatch(window_, epoch_, op);
#endif
          if (response) {
            accepted = true;
            result = *response;
          }
        } else if (
#ifdef UIPILOT_CEF_TEMPLATES
          op.starts_with("action\n") &&
#else
          op.starts_with("storage\n") &&
#endif
          first_.settled)
          testedReject_ = true;
      }
      // Replay a previously emitted, data-free success receipt against a real colliding pending ID.
      // The retired document identifier is public. No secret or previous document data crosses the
      // boundary.
      if (staleId_ == id && !staleEntry_.empty()) {
        sendReply(frame, staleEntry_, id, true, "true");
        staleEntry_.clear();
        report("late-reply-replayed-before-current");
      }
      sendReply(frame, s->entry, id, accepted, result);
      if (accepted && result == "true" && ((window_ && first_.settled) || (!window_ && first_.step == 1))) {
        savedEntry_ = s->entry;
        savedId_ = id;
      }
    }
    verifySdk(browser);
    return true;
  }
#endif
  void OnTitleChange(CefRefPtr<CefBrowser> browser, const CefString& title) override {
#ifdef UIPILOT_CEF_SDK
#ifdef UIPILOT_CEF_TEMPLATES
    if(interaction.slot && interaction.stage && bound(browser)==session_ &&
       browser->GetMainFrame()->GetURL()==session_->entry) {
      auto& p=interaction;
      if(title.ToString().starts_with("osr-target:") && p.stage==Interactive::initial) {
        int x,y; char tail;
        if(sscanf(title.ToString().c_str(),"osr-target:%d:%d%c",&x,&y,&tail)!=2 ||
           x<0 || y<0 || x>=p.width || y>=p.height) abort();
        p.x=x;p.y=y;p.stage=Interactive::target;
      } else if(title.ToString().starts_with("osr-blur:") && (p.stage==Interactive::keyboard || p.stage==Interactive::imeMarked)) {
        int x,y;char tail;
        if(sscanf(title.ToString().c_str(),"osr-blur:%d:%d%c",&x,&y,&tail)!=2 ||
           x<0 || y<0 || x>=p.width || y>=p.height) abort();
        p.x=x;p.y=y;p.focused=false;p.clicked=false;p.stage=Interactive::blurred;
      } else if(title=="osr-key" && p.clicked && (p.stage==Interactive::target || p.stage==Interactive::blurred)) {
        p.focused=true;p.stage=Interactive::keyboard;
      } else if(p.ime && title=="osr-ime-marked" && p.focused && p.activeComposition) {
        if(p.stage==Interactive::imeRetireReady) {
          browser->GetHost()->ImeCancelComposition();
          p.activeComposition=0;retireCompositionSeen_=true;report("ime-retiring-composition-cancelled");
          OnTitleChange(browser,"cef-sdk-checked");
        } else p.stage=Interactive::imeMarked;
      } else if(p.ime && (title=="osr-ime-typed-ended" || title=="osr-ime-typed-input") && p.focused && !p.activeComposition) {
        report("ime-trusted-input-committed");
        p.stage=Interactive::typed;
      } else if(title=="osr-typed" && p.stage==Interactive::keyboard && !p.focused) p.stage=Interactive::typed;
    }
#endif
    if (title == "cef-sdk-failed" || title == "cef-sdk-stale-accepted") abort();
    if (title == "cef-sdk-checked") {
#ifdef UIPILOT_CEF_TEMPLATES
      if(interaction.ime && epoch_==1 && !retireCompositionSeen_) {
        interaction.focused=true;
        browser->GetHost()->SetFocus(true);
        browser->GetMainFrame()->ExecuteJavaScript("document.querySelector('#title').focus()",session_->entry,0);
        interaction.stage=Interactive::imeRetireReady;
        return;
      }
      if (frameFd >= 0 && !paintDone_) {
        if (!verified_ || !first_.settled || bound(browser) != session_ ||
            browser->GetMainFrame()->GetURL() != session_->entry) abort();
        paintPending_ = true;
        browser->GetHost()->Invalidate(PET_VIEW);
        return;
      }
#endif
      {
        std::lock_guard lock(session_->gate);
        if (!first_.settled || !session_->live || session_->headers.size() != session_->assets.size())
          abort();
        session_->live = false;
      }
#ifdef UIPILOT_CEF_TEMPLATES
      if(interaction.slot) {
        if(epoch_==1 && (interaction.wrongOwner!=1 || interaction.wrongEpoch!=1 ||
                        interaction.unfocusedKeys!=2)) abort();
        if(interaction.activeComposition) {browser->GetHost()->ImeCancelComposition();interaction.activeComposition=0;}
        interaction.retire(epoch_);
      }
      if (frameFd >= 0) {
        sendFrame(epoch_, OSR::retire, nullptr);
        paintDone_ = false;
      }
      report(epoch_==1 ? "template-previewed-and-saved" : "template-reopened-loaded-and-previewed");
      browser->GetMainFrame()->ExecuteJavaScript(
          "(()=>{const state=document.getElementById('draft-state');"
          "const observer=new MutationObserver(()=>{if(state.textContent.includes('保存状态待确认')){"
          "observer.disconnect();document.title='cef-sdk-stale-denied'}});"
          "observer.observe(state,{childList:true,subtree:true,characterData:true});"
          "document.getElementById('save').click()})()", session_->entry,0);
#else
      report(window_ ? "window-original-dom-updated" : "panel-original-dom-updated");
      browser->GetMainFrame()->ExecuteJavaScript(
          "(window.uipilotPluginPanel||window.uipilotPluginWindow).storage.get('qa').then("
          "()=>document.title='cef-sdk-stale-accepted',()=>document.title='cef-sdk-stale-denied')",
          session_->entry, 0);
#endif
      return;
    }
    if (title == "cef-sdk-stale-denied") {
      if (!testedReject_) abort();
      report("retired-sdk-call-denied");
      dispatch_async(dispatch_get_main_queue(), ^{
        browser->GetHost()->CloseBrowser(true);
      });
      return;
    }
#endif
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
#ifdef UIPILOT_CEF_SDK
    if (rendererLost_) { context_ = nullptr; CefQuitMessageLoop(); return; }
#ifdef UIPILOT_CEF_TEMPLATES
    if (templatesEndpoint.call(epoch_,"close","")!="true" || !staleEntry_.empty() || lateRejected_!=epoch_-1) abort();
    if (epoch_==1) {staleEntry_=savedEntry_;staleId_=savedId_;epoch_=2;next(context_);return;}
    passed=true;context_=nullptr;CefQuitMessageLoop();return;
#endif
    if(!staleEntry_.empty() || lateRejected_!=(epoch_-1)*2+int(window_)) abort();
    staleEntry_=savedEntry_;staleId_=savedId_;
    if (window_ && epoch_==1) { window_=false;epoch_=2;next(context_);return; }
#endif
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
#ifdef UIPILOT_CEF_SDK
#ifdef UIPILOT_CEF_TEMPLATES
  TemplatesPort first_;
  bool paintPending_ = false, paintDone_ = false, retireCompositionSeen_=false;
#else
  FirstUpdatePort first_;
#endif
  int lateRejected_=0,epoch_=1,lastId_=0,savedId_=0,staleId_=0;
  bool rendererLost_=false,loaded_=false,verified_=false,testedReject_=false;
  std::string key_,savedEntry_,staleEntry_;
#endif
  std::mutex mapGate_;
  std::map<int, std::shared_ptr<Session>> byBrowser_;
  bool sdkUnavailable_ = false, window_ = false;
  std::shared_ptr<Session> session_;
  CefRefPtr<CefRequestContext> context_;
  IMPLEMENT_REFCOUNTING(ContentProbe);
};

int main(int argc, char** argv) {
  if (argc != 1) return 2;
#ifdef UIPILOT_CEF_TEMPLATES
  if (const char* fd = getenv("UIPILOT_QA_FRAME_FD")) {
    frameFd = atoi(fd);
    auto owner = getenv("UIPILOT_QA_FRAME_OWNER");
    if (frameFd < 3 || !owner || !(frameOwner = strtoull(owner, nullptr, 16)) ||
        fcntl(frameFd, F_SETFD, FD_CLOEXEC) < 0) return 2;
    unsetenv("UIPILOT_QA_FRAME_OWNER");
    unsetenv("UIPILOT_QA_FRAME_FD");
  }
  interaction.start();
  templatesEndpoint.start();
#endif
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
