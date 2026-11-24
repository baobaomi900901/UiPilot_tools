#pragma once
#include "smoke_client.h"
#include "../../spikes/macos-media-probe/cef/asset_scheme.h"
#include <algorithm>
#include <map>
#include <mutex>
#include <set>

struct Asset {std::string mime,bytes;};
using Assets=std::map<std::string,Asset>;
#include "templates-assets.inc"
#include "../../spikes/macos-media-probe/cef/asset_response.h"

class TemplatesClient final : public SmokeClient, public CefResourceRequestHandler {
  const std::string host_=NSUUID.UUID.UUIDString.lowercaseString.UTF8String;
  const std::string key_=NSUUID.UUID.UUIDString.lowercaseString.UTF8String;
  const std::shared_ptr<Session> doc_=std::make_shared<Session>(kPanel,"uipilot-panel://"+host_+"/","dist/panel.html");
  unsigned step_=0;
  bool loaded_=false,checking_=false,paint_=false;
  std::string target() const override {return doc_->entry;}
  CefRefPtr<CefDictionaryValue> browserInfo(CefRefPtr<CefRequestContext> ctx) override {
    if(!ctx->RegisterSchemeHandlerFactory("uipilot-panel",host_,new Factory(doc_))) return nullptr;
    auto info=CefDictionaryValue::Create();
    info->SetString("entry",target());info->SetString("key",key_);
    return info;
  }
  bool page(CefRefPtr<CefBrowser> b,CefRefPtr<CefFrame> f) const {
    return !closing_ && current(b) && f && f->IsMain() && f->GetURL()==target() &&
        b->GetMainFrame()->GetURL()==target() && f->GetIdentifier()==b->GetMainFrame()->GetIdentifier();
  }
  void verify(CefRefPtr<CefBrowser> b) {
    if(checking_ || !loaded_ || step_!=4 || !page(b,b->GetMainFrame())) return;
    checking_=true;
    b->GetMainFrame()->ExecuteJavaScript(std::string(kFixedVerify)+"("+kFixedUpdate+")",target(),0);
  }
 public:
  explicit TemplatesClient(std::string cache):SmokeClient(std::move(cache),false){}
  void OnRegisterCustomSchemes(CefRawPtr<CefSchemeRegistrar> registrar) override {
    registrar->AddCustomScheme("uipilot-panel",CEF_SCHEME_OPTION_STANDARD|CEF_SCHEME_OPTION_SECURE|CEF_SCHEME_OPTION_CORS_ENABLED);
  }
  void OnAfterCreated(CefRefPtr<CefBrowser> b) override {
    SmokeClient::OnAfterCreated(b);
    std::lock_guard lock(doc_->gate);
    if(current(b)) doc_->owner=b->GetIdentifier();
  }
  bool OnBeforePopup(CefRefPtr<CefBrowser>, CefRefPtr<CefFrame>, int, const CefString&, const CefString&,
                     WindowOpenDisposition,bool,const CefPopupFeatures&,CefWindowInfo&,CefRefPtr<CefClient>&,
                     CefBrowserSettings&,CefRefPtr<CefDictionaryValue>&,bool*) override {return true;}
  bool OnOpenURLFromTab(CefRefPtr<CefBrowser>,CefRefPtr<CefFrame>,const CefString&,
                        WindowOpenDisposition,bool) override {return true;}
  bool OnBeforeBrowse(CefRefPtr<CefBrowser> b,CefRefPtr<CefFrame> f,CefRefPtr<CefRequest> r,bool,bool) override {
    std::lock_guard lock(doc_->gate);
    if(!doc_->live || doc_->owner!=b->GetIdentifier() || !f->IsMain() || r->GetMethod()!="GET") return true;
    if(!doc_->blankSeen && !doc_->entryStarted && r->GetURL()=="about:blank") {doc_->blankSeen=true;return false;}
    if(doc_->entryTicket && r->GetURL()==target() && current(b)) {
      doc_->entryTicket=false;doc_->entryStarted=true;return false;
    }
    return true;
  }
  CefRefPtr<CefResourceRequestHandler> GetResourceRequestHandler(CefRefPtr<CefBrowser> b,CefRefPtr<CefFrame> f,
      CefRefPtr<CefRequest> r,bool nav,bool download,const CefString& initiator,bool& disableDefault) override {
    std::lock_guard lock(doc_->gate);
    if(b && f && !download && doc_->lookup(b->GetIdentifier(),f->IsMain(),r->GetMethod(),r->GetURL())) {
      if(nav && r->GetURL()==target() && (initiator.empty()||initiator=="null") && doc_->entryStarted && !doc_->entryConsumed) {
        doc_->entryConsumed=true;return this;
      }
      if(!nav && doc_->entryConsumed && r->GetURL()!=target() && initiator=="uipilot-panel://"+host_) return this;
    }
    disableDefault=true;return new Reject;
  }
  bool OnResourceResponse(CefRefPtr<CefBrowser> b,CefRefPtr<CefFrame> f,CefRefPtr<CefRequest> r,CefRefPtr<CefResponse> response) override {
    std::lock_guard lock(doc_->gate);
    auto asset=b&&f?doc_->lookup(b->GetIdentifier(),f->IsMain(),r->GetMethod(),r->GetURL()):nullptr;
    if(asset && response->GetStatus()==200 && response->GetMimeType()==asset->mime &&
       response->GetHeaderByName("Content-Security-Policy")==kPolicy && response->GetHeaderByName("Cache-Control")=="no-store" &&
       response->GetHeaderByName("X-Content-Type-Options")=="nosniff") doc_->headers.insert(r->GetURL().ToString().substr(doc_->origin.size()));
    return false;
  }
  void OnLoadEnd(CefRefPtr<CefBrowser> b,CefRefPtr<CefFrame> f,int) override {
    if(!current(b) || !f->IsMain() || f->GetIdentifier()!=b->GetMainFrame()->GetIdentifier()) {finish(b,false);return;}
    if(f->GetURL()=="about:blank" && !navigationIssued_) {
      {std::lock_guard lock(doc_->gate);doc_->entryTicket=true;}
      navigationIssued_=true;f->LoadURL(target());return;
    }
    if(!page(b,f)) {finish(b,false);return;}
    loaded_=true;verify(b);
  }
  bool OnProcessMessageReceived(CefRefPtr<CefBrowser> b,CefRefPtr<CefFrame> f,CefProcessId sender,CefRefPtr<CefProcessMessage> msg) override {
    if(sender!=PID_RENDERER || msg->GetName()!="qa.sdk.call") return false;
    auto args=msg->GetArgumentList();
    if(!page(b,f) || args->GetSize()!=2 || args->GetType(0)!=VTYPE_INT || args->GetType(1)!=VTYPE_STRING) return true;
    const int id=args->GetInt(0);
    const std::string wire=args->GetString(1);
    const char* operations[]={"keys.ready","ready","take",kFixedAck};
    if(step_>=4 || id!=int(step_+1) || wire.size()>SdkWire::requestBytes || wire!=key_+"\n"+operations[step_]) {
      finish(b,false);return true;
    }
    auto reply=CefProcessMessage::Create("qa.sdk.reply");
    auto data=reply->GetArgumentList();
    data->SetString(0,target());data->SetInt(1,id);data->SetBool(2,true);
    data->SetString(3,step_==2?kFixedUpdate:"true");
    ++step_;f->SendProcessMessage(PID_RENDERER,reply);verify(b);return true;
  }
  void OnTitleChange(CefRefPtr<CefBrowser> b,const CefString& title) override {
    if(!page(b,b->GetMainFrame()) || !checking_) return;
    if(title=="cef-sdk-failed") {finish(b,false);return;}
    if(!paint_ && title=="cef-sdk-checked") {paint_=true;b->GetHost()->Invalidate(PET_VIEW);}
  }
  void OnPaint(CefRefPtr<CefBrowser> b,PaintElementType type,const RectList&,const void* pixels,int w,int h) override {
    if(!paint_ || !page(b,b->GetMainFrame()) || type!=PET_VIEW || !pixels || w!=480 || h!=320) return;
    const auto* bytes=static_cast<const uint8_t*>(pixels);
    bool varied=false;
    for(int i=4;i<w*h*4;i+=4) if(bytes[i+3] && memcmp(bytes,bytes+i,4)) {varied=true;break;}
    bool complete;
    {std::lock_guard lock(doc_->gate);complete=doc_->headers.size()==kPanel.size();}
    finish(b,varied && complete);
  }
  void OnBeforeClose(CefRefPtr<CefBrowser> b) override {
    {std::lock_guard lock(doc_->gate);doc_->live=false;}
    SmokeClient::OnBeforeClose(b);
  }
 private:
  IMPLEMENT_REFCOUNTING(TemplatesClient);
};
