#pragma once
#include "smoke_client.h"
#include "../../spikes/macos-media-probe/cef/asset_scheme.h"
#include <algorithm>
#include <map>
#include <mutex>
#include <set>
#include <optional>
#include <functional>

struct Asset {std::string mime,bytes;};
using Assets=std::map<std::string,Asset>;
#include "templates-assets.inc"
#include "../../spikes/macos-media-probe/cef/asset_response.h"

// A document gets one invocation and four ordered, data-only messages.
// The signed browser instantiates only this immutable first-update implementation.
struct TemplatesFirstUpdate {
  virtual ~TemplatesFirstUpdate()=default;
  virtual std::optional<std::string> begin() {return "public-request-0000000000000011";}
  virtual std::optional<std::string> dispatch(unsigned step,const std::string&) {
    return step==2?kFixedUpdate:"true";
  }
  using Deliver=std::function<void(std::optional<std::string>)>;
  virtual void take(const std::string&,Deliver deliver) {deliver(dispatch(2,"take"));}
  virtual void revoke() {}
  virtual std::string verifyScript() const {
    return std::string(kFixedVerify)+"("+kFixedUpdate+")";
  }
};

class TemplatesClient : public SmokeClient, public CefResourceRequestHandler {
 protected:
  const std::string host_=NSUUID.UUID.UUIDString.lowercaseString.UTF8String;
  const std::string key_=NSUUID.UUID.UUIDString.lowercaseString.UTF8String;
  const std::shared_ptr<Session> doc_;
  std::unique_ptr<TemplatesFirstUpdate> endpoint_;
  std::string request_;
  unsigned step_=0;
  bool awaitingReply_=false;
  bool ownsUpdate(const std::string& wire,bool ack=false) const {
    if(wire.empty() || wire.size()>SdkWire::replyBytes || request_.empty()) return false;
    NSData* bytes=[NSData dataWithBytes:wire.data() length:wire.size()];
    id obj=[NSJSONSerialization JSONObjectWithData:bytes options:0 error:nil];
    if(![obj isKindOfClass:NSDictionary.class] || (ack && [obj count]!=2)) return false;
    NSString* request=[NSString stringWithUTF8String:request_.c_str()];
    return [obj[@"sessionEpoch"] isEqual:@"1"] && [obj[@"requestId"] isEqual:request];
  }
  bool loaded_=false,checking_=false,paint_=false;
  std::string target() const override {return doc_->entry;}
  CefRefPtr<CefDictionaryValue> browserInfo(CefRefPtr<CefRequestContext> ctx) override {
    if(!ctx->RegisterSchemeHandlerFactory(doc_->origin.substr(0,doc_->origin.find(':')),host_,new Factory(doc_))) return nullptr;
    auto info=CefDictionaryValue::Create();
    info->SetString("entry",target());info->SetString("key",key_);
    return info;
  }
  bool page(CefRefPtr<CefBrowser> b,CefRefPtr<CefFrame> f) const {
    return !closing_ && current(b) && f && f->IsMain() && f->GetURL()==target() &&
        b->GetMainFrame()->GetURL()==target() && f->GetIdentifier()==b->GetMainFrame()->GetIdentifier();
  }
  void finish(CefRefPtr<CefBrowser> browser,bool passed) {
    if(!passed) endpoint_->revoke();
    SmokeClient::finish(browser,passed);
  }
  void verify(CefRefPtr<CefBrowser> b) {
    if(checking_ || !loaded_ || step_!=4 || !page(b,b->GetMainFrame())) return;
    checking_=true;
    b->GetMainFrame()->ExecuteJavaScript(endpoint_->verifyScript(),target(),0);
  }
 public:
  explicit TemplatesClient(std::string cache,std::unique_ptr<TemplatesFirstUpdate> endpoint=std::make_unique<TemplatesFirstUpdate>(),const Assets& assets=kPanel,bool independent=false,std::string entry={})
      :SmokeClient(std::move(cache),false),doc_(std::make_shared<Session>(assets,(independent?"uipilot-window://":"uipilot-panel://")+host_+"/",entry.empty() ? (independent?"dist/window.html":"dist/panel.html") : std::move(entry))),endpoint_(std::move(endpoint)){}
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
      if(!nav && doc_->entryConsumed && r->GetURL()!=target() && initiator==doc_->origin.substr(0,doc_->origin.size()-1)) return this;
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
    if(awaitingReply_ || step_>=4 || id!=int(step_+1) || wire.size()>SdkWire::requestBytes || !wire.starts_with(key_+"\n")) {
      finish(b,false);return true;
    }
    const std::string body=wire.substr(key_.size()+1);
    const char* operations[]={"keys.ready","ready","take"};
    if(step_<3 ? body!=operations[step_] : !ownsUpdate(body,true)) {finish(b,false);return true;}
    if(step_==0) {
      auto request=endpoint_->begin();
      if(!request || request->size()!=31 || !request->starts_with("public-request-") ||
         request->find_first_not_of("0123456789abcdef",15)!=std::string::npos) {finish(b,false);return true;}
      request_=*request;
    }
    const unsigned step=step_;
    awaitingReply_=true;
    CefRefPtr<TemplatesClient> self=this;
    auto deliver=[self,b,f,id,step](std::optional<std::string> result) {
      if(self->closing_ || !self->browser_) return;
      if(!self->awaitingReply_ || !self->page(b,f) || self->step_!=step || !result ||
         (step==2 ? !self->ownsUpdate(*result) : *result!="true")) {self->finish(b,false);return;}
      auto reply=CefProcessMessage::Create("qa.sdk.reply");
      auto data=reply->GetArgumentList();
      data->SetString(0,self->target());data->SetInt(1,id);data->SetBool(2,true);data->SetString(3,*result);
      f->SendProcessMessage(PID_RENDERER,reply);
      self->awaitingReply_=false;
      ++self->step_;
      self->verify(b);
    };
    if(step==2) endpoint_->take(host_,std::move(deliver));
    else deliver(endpoint_->dispatch(step,body));
    return true;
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
  void OnRenderProcessTerminated(CefRefPtr<CefBrowser> b,TerminationStatus status,int code,const CefString& cause) override {
    endpoint_->revoke();
    SmokeClient::OnRenderProcessTerminated(b,status,code,cause);
  }
  void OnBeforeClose(CefRefPtr<CefBrowser> b) override {
    if(!documentReady_) endpoint_->revoke();
    {std::lock_guard lock(doc_->gate);doc_->live=false;}
    SmokeClient::OnBeforeClose(b);
  }
 private:
  IMPLEMENT_REFCOUNTING(TemplatesClient);
};
