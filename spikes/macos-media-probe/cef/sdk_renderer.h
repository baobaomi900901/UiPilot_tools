#pragma once
#include "asset_scheme.h"
#include "include/cef_v8.h"
#include "sdk.inc"
#include <map>
#if defined(UIPILOT_RUNTIME_LOCAL_QA) || defined(UIPILOT_SIGNED_INSTALLED)
#include "sdk_storage.h"
#endif

class RendererPort final : public CefV8Handler {
 public:
  RendererPort(std::string entry, std::string key, bool panel)
      : entry_(std::move(entry)), key_(std::move(key)), panel_(panel) {}
#if defined(UIPILOT_RUNTIME_LOCAL_QA) || defined(UIPILOT_SIGNED_INSTALLED)
  bool configureWindow(int flags) {
    if (panel_ || flags < 0 || flags > 3) return false;
    windowArgs_ = std::string("',") + ((flags&1) ? "true" : "false") +
        "," + ((flags&2) ? "true)" : "false)");
    return true;
  }
#endif
#ifdef UIPILOT_RUNTIME_LOCAL_QA
  bool configurePanel(int flags, const std::string& epoch) {
    if(!panel_ || flags<0 || flags>127 || epoch.empty() || epoch.size()>20 ||
       epoch.find_first_not_of("0123456789")!=std::string::npos ||
       (epoch.size()>1 && epoch[0]=='0') || (bool(flags&16)!=(epoch!="0"))) return false;
    auto flag=[flags](int bit) { return (flags&bit) ? "true" : "false"; };
    panelArgs_ = std::string("',")+flag(1)+","+flag(64)+","+flag(32)+","+
        ((flags&16) ? "'"+epoch+"'" : "null")+","+flag(2)+","+flag(32)+","+flag(4)+","+flag(8)+",true)";
    return true;
  }
#endif
#ifdef UIPILOT_SIGNED_INSTALLED
  void configureBasicInstalledPanel(bool hostKeys) {
    panelArgs_ = std::string("',") + (hostKeys ? "true" : "false") + ",false,false,null,false,false,false,false)";
  }
#endif
  bool install(CefRefPtr<CefV8Context> ctx) {
    if (context_ || installed_ || !ctx->GetFrame()->IsMain() || ctx->GetFrame()->GetURL() != entry_)
      return false;
    installed_ = true;
    context_ = ctx;
    auto channel = CefV8Value::CreateObject(nullptr, nullptr),
         handlers = CefV8Value::CreateObject(nullptr, nullptr),
         webkit = CefV8Value::CreateObject(nullptr, nullptr);
    const auto prop = static_cast<cef_v8_propertyattribute_t>(V8_PROPERTY_ATTRIBUTE_READONLY |
                                                              V8_PROPERTY_ATTRIBUTE_DONTDELETE);
    CefRefPtr<CefV8Value> make;
    CefRefPtr<CefV8Exception> wrapError;

#if defined(UIPILOT_RUNTIME_LOCAL_QA) || defined(UIPILOT_SIGNED_INSTALLED)
    const char* makePost = kStoragePost;
#else
    const char* makePost = "(send => body => new Promise((resolve,reject) => send(body,resolve,reject)))";
#endif
    if (!ctx->Eval(makePost, "", 1,
                   make, wrapError))
      return false;
    auto post = make->ExecuteFunction(nullptr, {CefV8Value::CreateFunction("enqueue", this),
        CefV8Value::CreateInt(static_cast<int>(key_.size() + 1))});
    if (!post || !channel->SetValue("postMessage", post, prop) ||
        !handlers->SetValue(panel_ ? "uipilotPanel" : "uipilotWindow", channel, prop) ||
        !webkit->SetValue("messageHandlers", handlers, prop) || ctx->GetGlobal()->HasValue("webkit") ||
        !ctx->GetGlobal()->SetValue("webkit", webkit, V8_PROPERTY_ATTRIBUTE_READONLY))
      return false;
    // Eval only the repository bootstrap. The host UUID is never installed as a global property.
    const std::string program =
        "(" + std::string(panel_ ? kPanelBootstrap : kWindowBootstrap) + ")('" + key_ +
        (panel_ ? panelArgs_ : windowArgs_);
    CefRefPtr<CefV8Value> result;
    CefRefPtr<CefV8Exception> error;
    const bool success = ctx->Eval(program, "", 1, result, error);
    if (!ctx->GetGlobal()->DeleteValue("webkit") || ctx->GetGlobal()->HasValue("webkit") || !success)
      abort();
    return true;
  }
  bool Execute(const CefString&, CefRefPtr<CefV8Value>, const CefV8ValueList& args,
               CefRefPtr<CefV8Value>& result, CefString& exception) override {
    auto ctx = CefV8Context::GetCurrentContext();
    if (!context_ || !ctx || !ctx->IsSame(context_) || ctx->GetFrame()->GetURL() != entry_ ||
        args.size() != 3 || !args[1]->IsFunction() || !args[2]->IsFunction() || !args[0]->IsString() ||
        pending_.size() >= 8 || next_ >= SdkWire::maxSequence) {
      exception = "ExpiredDocument";
      return true;
    }
    const std::string text = args[0]->GetStringValue();
    if (!text.starts_with(key_+"\n") || text.size() > SdkWire::requestLimit(panel_,text,key_.size()+1)) {
      exception = "InvalidMessage";
      return true;
    }
    auto msg = CefProcessMessage::Create("qa.sdk.call");
    auto list = msg->GetArgumentList();
    const int id = ++next_;
    list->SetInt(0, id);
    list->SetString(1, text);
    result = CefV8Value::CreateUndefined();
    size_t limit = SdkWire::replyBytes;
    if (text.starts_with(key_ + "\n"))
      limit = SdkWire::replyLimit(panel_, text.substr(key_.size()+1));
    pending_.emplace(id, Pending{args[1], args[2], limit});
    ctx->GetFrame()->SendProcessMessage(PID_BROWSER, msg);
#ifdef UIPILOT_SIGNED_LIVE_PROBE
    // Only the separate QA renderer can inject an out-of-order frame.
    if(text==key_+"\ntake" && getenv("UIPILOT_QA_EARLY_ACK")) {
      auto early=CefProcessMessage::Create("qa.sdk.call");
      early->GetArgumentList()->SetInt(0,id+1);
      early->GetArgumentList()->SetString(1,key_+"\n{\"sessionEpoch\":\"1\",\"requestId\":\"public-request-0000000000000001\"}");
      ctx->GetFrame()->SendProcessMessage(PID_BROWSER,early);
    }
#endif
    return true;
  }
  bool released(CefRefPtr<CefV8Context> ctx) {
    if (context_ && context_->IsSame(ctx)) {
      pending_.clear();
      context_ = nullptr;
      return true;
    }
    return false;
  }
  void reply(CefRefPtr<CefFrame> frame, CefRefPtr<CefListValue> args) {
    if (args->GetSize() == 4 && args->GetType(0) == VTYPE_STRING && args->GetString(0) != entry_) {
      frame->SendProcessMessage(PID_BROWSER, CefProcessMessage::Create("qa.sdk.rejected-late"));
      return;
    }
    if (!context_ || !context_->IsValid() || !frame->IsMain() ||
        frame->GetIdentifier() != context_->GetFrame()->GetIdentifier() || frame->GetURL() != entry_ ||
        args->GetSize() != 4 || args->GetType(0) != VTYPE_STRING || args->GetString(0) != entry_ ||
        args->GetType(1) != VTYPE_INT || args->GetType(2) != VTYPE_BOOL || args->GetType(3) != VTYPE_STRING)
      return;
    auto it = pending_.find(args->GetInt(1));
    if (it == pending_.end()) return;
    const std::string value = args->GetString(3);
    if (value.size() > it->second.limit || !context_->Enter()) return;
    auto cb = args->GetBool(2) ? it->second.resolve : it->second.reject;
    pending_.erase(it);
    bool settled = !!cb->ExecuteFunctionWithContext(
        context_, nullptr, {CefV8Value::CreateString(args->GetBool(2) ? value : "ExpiredDocument")});
    if (!settled) abort();
    context_->Exit();
  }

 private:
  const std::string entry_, key_;
  const bool panel_;
  bool installed_ = false;
  CefRefPtr<CefV8Context> context_;
  struct Pending { CefRefPtr<CefV8Value> resolve, reject; size_t limit; };
  std::map<int, Pending> pending_;
  std::string windowArgs_ = "',false,false)";
  std::string panelArgs_ = "',true,false,false,null,true,false,false,false)";
  int next_ = 0;
  IMPLEMENT_REFCOUNTING(RendererPort);
};

class SdkRenderer final : public AssetSchemes, public CefRenderProcessHandler {
 public:
  CefRefPtr<CefRenderProcessHandler> GetRenderProcessHandler() override { return this; }
  void OnBrowserCreated(CefRefPtr<CefBrowser> b, CefRefPtr<CefDictionaryValue> info) override {
    if (!info || !info->HasKey("key") || !info->HasKey("entry")) return;
    const std::string key = info->GetString("key"), entry = info->GetString("entry");
    if (key.size() != 36 || key.find_first_not_of("0123456789abcdef-") != std::string::npos) return;
#ifdef UIPILOT_SIGNED_TEMPLATES
    const bool panel=entry.starts_with("uipilot-panel://") && entry.ends_with("/dist/panel.html") && entry.size()==16+36+16;
    bool window=false;
#if defined(UIPILOT_RUNTIME_LOCAL_QA) || defined(UIPILOT_SIGNED_INSTALLED)
    window=entry.starts_with("uipilot-window://") && entry.ends_with("/dist/window.html") && entry.size()==17+36+17;
#endif
    if ((!panel && !window) || entry.substr(panel?16:17,36).find_first_not_of("0123456789abcdef-")!=std::string::npos) return;
#endif
    CefRefPtr<RendererPort> port=new RendererPort(entry,key,entry.starts_with("uipilot-panel://"));
#ifdef UIPILOT_RUNTIME_LOCAL_QA
    if(info->HasKey("windowFlags") && (info->GetType("windowFlags")!=VTYPE_INT ||
       !port->configureWindow(info->GetInt("windowFlags")))) return;
    if(info->HasKey("panelFlags") && (info->GetType("panelFlags")!=VTYPE_INT ||
       info->GetType("imageEpoch")!=VTYPE_STRING ||
       !port->configurePanel(info->GetInt("panelFlags"),info->GetString("imageEpoch").ToString()))) return;
#endif
#ifdef UIPILOT_SIGNED_INSTALLED
    if (info->HasKey("panelFlags")) {
      if (!panel || info->GetType("panelFlags")!=VTYPE_INT || (info->GetInt("panelFlags")!=0 && info->GetInt("panelFlags")!=1) ||
          info->GetType("imageEpoch")!=VTYPE_STRING || info->GetString("imageEpoch")!="0") return;
      port->configureBasicInstalledPanel(info->GetInt("panelFlags")==1);
    }
    if (info->HasKey("windowFlags") && (!window || info->GetType("windowFlags")!=VTYPE_INT ||
        (info->GetInt("windowFlags")!=0 && info->GetInt("windowFlags")!=3) ||
        !port->configureWindow(info->GetInt("windowFlags")))) return;
#endif
    ports_.emplace(b->GetIdentifier(),port);
  }
  // Destruction of the initial blank browser representation can share the active identifier.
  // Retire only on release of the exact installed V8 context.
  void OnContextCreated(CefRefPtr<CefBrowser> b, CefRefPtr<CefFrame> frame,
                        CefRefPtr<CefV8Context> ctx) override {
    auto it = ports_.find(b->GetIdentifier());
    if (it != ports_.end() && frame->IsMain()) it->second->install(ctx);
  }
  void OnContextReleased(CefRefPtr<CefBrowser> b, CefRefPtr<CefFrame>,
                         CefRefPtr<CefV8Context> ctx) override {
    auto it = ports_.find(b->GetIdentifier());
    if (it != ports_.end() && it->second->released(ctx)) ports_.erase(it);
  }
  bool OnProcessMessageReceived(CefRefPtr<CefBrowser> b, CefRefPtr<CefFrame> f, CefProcessId source,
                                CefRefPtr<CefProcessMessage> msg) override {
    if (source != PID_BROWSER || msg->GetName() != "qa.sdk.reply") return false;
    auto it = ports_.find(b->GetIdentifier());
    if (it != ports_.end()) it->second->reply(f, msg->GetArgumentList());
    return true;
  }

 private:
  std::map<int, CefRefPtr<RendererPort>> ports_;
  IMPLEMENT_REFCOUNTING(SdkRenderer);
};
