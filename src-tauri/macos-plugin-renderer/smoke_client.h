#pragma once
#import <Cocoa/Cocoa.h>
#include "include/cef_app.h"
#include "include/cef_client.h"
#ifdef UIPILOT_SIGNED_TEMPLATES
#include "../../spikes/macos-media-probe/cef/asset_scheme.h"
#endif
#include "media-url.inc"
#include <cmath>
#include <cstdio>

class SmokeClient : public CefApp, public CefBrowserProcessHandler, public CefRequestContextHandler,
                    public CefClient, public CefLifeSpanHandler, public CefRequestHandler,
                    public CefLoadHandler, public CefDisplayHandler, public CefRenderHandler {
 protected:
  std::string cache_;
  CefRefPtr<CefRequestContext> context_;
  CefRefPtr<CefBrowser> browser_;
  const bool media_;
  bool navigationIssued_=false, navigationConsumed_=false, mediaLoaded_=false, clocksReady_=false;
  bool closing_=false, verifiedBeforeClose_=false;
  std::string lastSample_;
  unsigned sample_=0;
  double firstElement_=0, firstContext_=0;
  virtual std::string target() const {return media_?kMediaUrl:"about:blank";}
  virtual CefRefPtr<CefDictionaryValue> browserInfo(CefRefPtr<CefRequestContext>) {return nullptr;}
  bool current(CefRefPtr<CefBrowser> b) const {
    return browser_ && browser_->IsSame(b) && context_ && b->GetHost()->GetRequestContext()->IsSame(context_) &&
        context_->GetContentSetting("","",CEF_CONTENT_SETTING_TYPE_SOUND)==CEF_CONTENT_SETTING_VALUE_BLOCK &&
        b->GetHost()->IsAudioMuted();
  }
  void finish(CefRefPtr<CefBrowser> b,bool passed) {
    if(closing_) {if(!passed) documentReady_=false;return;}
    closing_=true;
    documentReady_=passed;
    CefRefPtr<SmokeClient> self=this;
    dispatch_async(dispatch_get_main_queue(),^{
      auto main=b->GetMainFrame();
      self->verifiedBeforeClose_=self->documentReady_ && self->current(b) && main && main->IsMain() &&
          main->GetURL()==self->target();
      b->GetHost()->CloseBrowser(true);
    });
  }
  void acceptMedia(CefRefPtr<CefBrowser> b) {
    if(mediaLoaded_ && clocksReady_) finish(b,current(b) && b->GetMainFrame()->GetURL()==kMediaUrl);
  }
  bool documentReady_=false, closed_=false;
 public:
  SmokeClient(std::string cache,bool media):cache_(std::move(cache)),media_(media){}
#ifdef UIPILOT_SIGNED_TEMPLATES
  // The packaged helper uses this same registrar, including for blank/media.
  // Only TemplatesClient installs a factory in its private request context.
  void OnRegisterCustomSchemes(CefRawPtr<CefSchemeRegistrar> registrar) override {
    registerAssetSchemes(registrar);
  }
#endif
  bool succeeded() const { return documentReady_ && closed_; }
  CefRefPtr<CefBrowserProcessHandler> GetBrowserProcessHandler() override{return this;}
  CefRefPtr<CefLifeSpanHandler> GetLifeSpanHandler() override{return this;}
  CefRefPtr<CefRequestHandler> GetRequestHandler() override{return this;}
  CefRefPtr<CefDisplayHandler> GetDisplayHandler() override{return this;}
  CefRefPtr<CefLoadHandler> GetLoadHandler() override{return this;}
  CefRefPtr<CefRenderHandler> GetRenderHandler() override{return this;}
  void GetViewRect(CefRefPtr<CefBrowser>,CefRect& r) override{r=CefRect(0,0,480,320);}
  void OnPaint(CefRefPtr<CefBrowser>,PaintElementType,const RectList&,const void*,int,int) override{}
  void OnBeforeCommandLineProcessing(const CefString&,CefRefPtr<CefCommandLine> line) override {
    for(const char* flag:{"disable-audio-output","disable-audio-input","deny-permission-prompts","use-mock-keychain",
        "disable-background-networking","disable-extensions","disable-sync","disable-component-update",
        "disable-crashpad-for-testing","disable-breakpad"}) line->AppendSwitch(flag);
    if(media_) line->AppendSwitchWithValue("autoplay-policy","no-user-gesture-required");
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
    if(!CefBrowserHost::CreateBrowser(info,this,"about:blank",CefBrowserSettings(),browserInfo(ctx),ctx)) CefQuitMessageLoop();
  }
  void OnAfterCreated(CefRefPtr<CefBrowser> b) override {
    if(browser_ || !b->GetHost()->GetRequestContext()->IsSame(context_)) { b->GetHost()->CloseBrowser(true);return; }
    browser_=b;
    b->GetHost()->SetAudioMuted(true);
    if(!b->GetHost()->IsAudioMuted()) b->GetHost()->CloseBrowser(true);
  }
  bool OnBeforeBrowse(CefRefPtr<CefBrowser> b,CefRefPtr<CefFrame> frame,CefRefPtr<CefRequest> request,bool,bool) override {
    if(!frame->IsMain() || request->GetMethod()!="GET") return true;
    if(!navigationIssued_) return request->GetURL()!="about:blank";
    if(!media_ || navigationConsumed_ || request->GetURL()!=kMediaUrl || !current(b)) return true;
    navigationConsumed_=true;
    return false;
  }
  void OnLoadEnd(CefRefPtr<CefBrowser> b,CefRefPtr<CefFrame> frame,int) override {
    if(!current(b) || !frame->IsMain() || frame->GetIdentifier()!=b->GetMainFrame()->GetIdentifier()) {
      finish(b,false);return;
    }
    if(frame->GetURL()=="about:blank" && !navigationIssued_) {
      if(!media_) {finish(b,true);return;}
      navigationIssued_=true;
      frame->LoadURL(kMediaUrl);
    } else if(media_ && navigationConsumed_ && frame->GetURL()==kMediaUrl) {
      mediaLoaded_=true;
      acceptMedia(b);
    } else finish(b,false);
  }
  void OnTitleChange(CefRefPtr<CefBrowser> b,const CefString& title) override {
    if(closing_ || !media_ || !navigationConsumed_ || !current(b) || b->GetMainFrame()->GetURL()!=kMediaUrl) return;
    auto value=title.ToString();
    if(value=="active" && sample_==0) {
      sample_=1;
      b->GetMainFrame()->ExecuteJavaScript("sampleClocks(1)","",0);
      return;
    }
    if(value=="failed") {finish(b,false);return;}
    if(!value.starts_with("sample:") || value==lastSample_) return;
    unsigned sequence; double element,context; char extra;
    if(value.size()>96 || sscanf(value.c_str(),"sample:%u:%lf:%lf%c",&sequence,&element,&context,&extra)!=3 ||
       sequence!=sample_ || !std::isfinite(element) || !std::isfinite(context) || element<0 || context<0) {
      finish(b,false);return;
    }
    lastSample_=value;
    if(sequence==1) {
      firstElement_=element;firstContext_=context;sample_=2;
      b->GetMainFrame()->ExecuteJavaScript("setTimeout(()=>sampleClocks(2),500)","",0);
    } else if(sequence==2 && element-firstElement_>0.1 && context-firstContext_>0.1) {
      sample_=3;clocksReady_=true;acceptMedia(b);
    } else finish(b,false);
  }
  void OnRenderProcessTerminated(CefRefPtr<CefBrowser> b,TerminationStatus,int,const CefString&) override {
    if(browser_ && browser_->IsSame(b)) finish(b,false);
  }
  void OnBeforeClose(CefRefPtr<CefBrowser> b) override {
    // CEF has torn down the WebContents audio state by this callback.
    closed_=verifiedBeforeClose_ && closing_ && browser_ && browser_->IsSame(b);
    browser_=nullptr;context_=nullptr;CefQuitMessageLoop();
  }
 private:
  IMPLEMENT_REFCOUNTING(SmokeClient);
};
