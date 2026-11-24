#pragma once
#include <array>
#include <cmath>
#include <sys/event.h>
#include <chrono>
#include <cerrno>
#include <fcntl.h>
#include <optional>

class Concurrent final : public CefApp, public CefBrowserProcessHandler, public CefRequestContextHandler,
                         public CefClient, public CefLifeSpanHandler, public CefRequestHandler,
                         public CefDisplayHandler, public CefLoadHandler, public CefRenderHandler {
  struct View {
    CefRefPtr<CefRequestContext> context;
    CefRefPtr<CefBrowser> browser;
    CefString document;
    bool blank=false, admitted=false, active=false, retired=false;
    int pid=0, sample=0, confirmed=0, challenged=0;
    std::string lastReceipt;
    double media=-1, audio=-1;
  };
  [[noreturn]] static void failed(int line) {printf("concurrent-check-failed %d\n",line);fflush(stdout);abort();}
  std::array<View,3> views;
  int phase=0;
  bool closing=false;
  bool crashMode=false, expectingCrash=false;
  int exitQueue=-1;
  std::chrono::steady_clock::time_point exitDeadline;
  struct Attestation {
    int browserId;
    CefString frame;
    int pid, round;
  };
  std::optional<Attestation> oldReply;
  bool currentReply(const View& view, const Attestation& reply) const {
    return !view.retired && view.browser && view.browser->GetIdentifier()==reply.browserId &&
           view.browser->GetMainFrame()->GetIdentifier()==reply.frame && view.document==reply.frame &&
           reply.pid==view.pid && reply.round==view.challenged && reply.round>view.confirmed;
  }
  void crashFirst() {
    const auto& a=views[0];
    if(!oldReply || !a.browser || a.document!=a.browser->GetMainFrame()->GetIdentifier() ||
       a.pid!=oldReply->pid || a.pid==views[1].pid || phase!=2) failed(__LINE__);
    exitQueue=kqueue();
    struct kevent event;
    EV_SET(&event,a.pid,EVFILT_PROC,EV_ADD|EV_ONESHOT,NOTE_EXIT,0,nullptr);
    if(exitQueue<0 || fcntl(exitQueue,F_SETFD,FD_CLOEXEC)<0 ||
       kevent(exitQueue,&event,1,nullptr,0,nullptr)<0) failed(__LINE__);
    receipt("first-renderer-exit-watch-armed");
    expectingCrash=true;
    receipt("first-renderer-crash-requested");
    if(!a.browser->GetHost()->ExecuteDevToolsMethod(0,"Page.crash",nullptr)) failed(__LINE__);
  }
  void awaitFirstExit() {
    struct kevent ev{};
    timespec noWait{};
    int count=kevent(exitQueue,nullptr,0,&ev,1,&noWait);
    if(count<0 && errno!=EINTR) failed(__LINE__);
    if(count==1) {
      if(ev.ident!=static_cast<uintptr_t>(views[0].pid) || ev.filter!=EVFILT_PROC ||
         (ev.flags&EV_ERROR) || !(ev.fflags&NOTE_EXIT)) failed(__LINE__);
      close(exitQueue);exitQueue=-1;
      receipt("first-renderer-exit-observed");
      closeLater(views[0].browser);
      return;
    }
    if(std::chrono::steady_clock::now()>=exitDeadline) failed(__LINE__);
    CefRefPtr<Concurrent> self=this;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW,10*NSEC_PER_MSEC),dispatch_get_main_queue(),^{
      self->awaitFirstExit();
    });
  }
  static constexpr auto sound=CEF_CONTENT_SETTING_TYPE_SOUND;
  static constexpr auto block=CEF_CONTENT_SETTING_VALUE_BLOCK;
  int index(CefRefPtr<CefRequestContext> ctx) {
    for(int i=0;i<3;i++) if(views[i].context && ctx->IsSame(views[i].context)) return i;
    failed(__LINE__);
  }
  View& owner(CefRefPtr<CefBrowser> b) {
    auto& v=views[index(b->GetHost()->GetRequestContext())];
    if(!v.browser || !v.browser->IsSame(b)) failed(__LINE__);
    return v;
  }
  void guard(View& v) {
    if(!v.browser->GetHost()->IsAudioMuted() || v.context->GetContentSetting("","",sound)!=block) failed(__LINE__);
  }
  void challenge(View& v,int round) {
    v.challenged=round;
    if(crashMode && &v==&views[2] && round==4) {
      if(!oldReply || oldReply->round!=v.challenged || oldReply->round<=v.confirmed ||
         !v.browser || v.retired || currentReply(v,*oldReply)) failed(__LINE__);
      receipt("old-renderer-reply-denied-at-replacement");
    }
    auto request=CefProcessMessage::Create("concurrent.challenge");
    request->GetArgumentList()->SetInt(0,round);
    v.browser->GetMainFrame()->SendProcessMessage(PID_RENDERER,request);
  }
  void sample(int round) {
    phase=round;
    for(auto& v:views) if(v.browser) {
      guard(v);
      auto frame=v.browser->GetMainFrame();
      if(!frame || frame->GetURL()!=kConcurrent || frame->GetIdentifier()!=v.document) failed(__LINE__);
      challenge(v,round);
    }
  }
  void startIfReady() {
    if(phase==3 && views[2].active && views[2].pid) {
      if(views[2].pid==views[0].pid || views[2].pid==views[1].pid ||
         views[2].browser->IsSame(views[1].browser)) failed(__LINE__);
      printf("replacement-active rendererA2=%d rendererB=%d\n",views[2].pid,views[1].pid);
      fflush(stdout);
      sample(4);
      return;
    }
    if(phase || !views[0].active || !views[1].active || !views[0].pid || !views[1].pid) return;
    if(views[0].pid==views[1].pid || views[0].browser->IsSame(views[1].browser)) failed(__LINE__);
    printf("concurrent-active host=%d rendererA=%d rendererB=%d\n",getpid(),views[0].pid,views[1].pid);
    fflush(stdout);
    sample(1);
  }
  void delayedSample(int round) {
    CefRefPtr<Concurrent> self=this;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW,1500*NSEC_PER_MSEC),dispatch_get_main_queue(),^{
      self->sample(round);
    });
  }
 public:
  CefRefPtr<CefBrowserProcessHandler> GetBrowserProcessHandler() override {return this;}
  CefRefPtr<CefLifeSpanHandler> GetLifeSpanHandler() override {return this;}
  CefRefPtr<CefRequestHandler> GetRequestHandler() override {return this;}
  CefRefPtr<CefLoadHandler> GetLoadHandler() override {return this;}
  CefRefPtr<CefDisplayHandler> GetDisplayHandler() override {return this;}
  CefRefPtr<CefRenderHandler> GetRenderHandler() override {return this;}
  void GetViewRect(CefRefPtr<CefBrowser>,CefRect& r) override {r=CefRect(0,0,320,180);}
  void OnPaint(CefRefPtr<CefBrowser>,PaintElementType,const RectList&,const void*,int,int) override {}
  void OnBeforeCommandLineProcessing(const CefString&,CefRefPtr<CefCommandLine> line) override {mediaSwitches(line);}
  void OnContextInitialized() override {
    auto line=CefCommandLine::GetGlobalCommandLine();
    if(!line || !line->HasSwitch("disable-audio-output") || line->HasSwitch("no-sandbox") ||
       line->HasSwitch("single-process") || line->GetSwitchValue("disable-blink-features")!="ScriptedSpeechSynthesis") failed(__LINE__);
    const char* flag=getenv("CEF_PROBE_CRASH_FIRST");
    crashMode=flag && !strcmp(flag,"1");
    createContext(0);createContext(1);
  }
  void createContext(int i) {
    CefRequestContextSettings settings;
    CefString(&settings.cache_path)=std::string(getenv("HOME"))+"/cache/concurrent-"+std::to_string(i);
    views[i].context=CefRequestContext::CreateContext(settings,this);
    if(!views[i].context) failed(__LINE__);
  }
  void OnRequestContextInitialized(CefRefPtr<CefRequestContext> ctx) override {
    index(ctx);
    auto global=CefRequestContext::GetGlobalContext();
    if(ctx->GetCachePath().empty() || ctx->IsSharingWith(global) ||
       global->GetContentSetting("","",sound)==block) failed(__LINE__);
    for(auto& other:views) if(other.context && !ctx->IsSame(other.context) && ctx->IsSharingWith(other.context)) failed(__LINE__);
    ctx->SetContentSetting("","",sound,block);
    if(ctx->GetContentSetting("","",sound)!=block || global->GetContentSetting("","",sound)==block) failed(__LINE__);
    CefWindowInfo info;info.SetAsWindowless(nullptr);
    if(!CefBrowserHost::CreateBrowser(info,this,"about:blank",CefBrowserSettings(),nullptr,ctx)) failed(__LINE__);
  }
  void OnAfterCreated(CefRefPtr<CefBrowser> b) override {
    auto& v=views[index(b->GetHost()->GetRequestContext())];
    if(v.browser) failed(__LINE__);
    v.browser=b;b->GetHost()->SetAudioMuted(true);guard(v);
  }
  bool OnBeforeBrowse(CefRefPtr<CefBrowser> b,CefRefPtr<CefFrame> f,CefRefPtr<CefRequest> r,bool,bool) override {
    auto& v=owner(b);guard(v);
    if(v.retired || !f->IsMain() || r->GetMethod()!="GET") return true;
    if(!v.blank && r->GetURL()=="about:blank") {v.blank=true;return false;}
    if(v.blank && !v.admitted && r->GetURL()==kConcurrent) {v.admitted=true;return false;}
    return true;
  }
  void OnLoadEnd(CefRefPtr<CefBrowser> b,CefRefPtr<CefFrame> f,int) override {
    auto& v=owner(b);guard(v);
    if(!v.retired && f->IsMain() && f->GetURL()=="about:blank" && !v.admitted) {
      v.blank=true;f->LoadURL(kConcurrent);
    }
  }
  bool OnProcessMessageReceived(CefRefPtr<CefBrowser> b,CefRefPtr<CefFrame> f,CefProcessId from,
                                CefRefPtr<CefProcessMessage> m) override {
    if(from!=PID_RENDERER || m->GetName()!="concurrent.renderer") return false;
    auto& v=views[index(b->GetHost()->GetRequestContext())];
    if(v.retired) return true;
    if(!v.browser || !v.browser->IsSame(b)) failed(__LINE__);
    guard(v);
    if(!v.admitted || !f->IsMain() || f->GetIdentifier()!=b->GetMainFrame()->GetIdentifier() ||
       f->GetURL()!=kConcurrent || m->GetArgumentList()->GetSize()!=2) failed(__LINE__);
    int pid=m->GetArgumentList()->GetInt(0), round=m->GetArgumentList()->GetInt(1);
    if(round) {
      Attestation incoming{b->GetIdentifier(),f->GetIdentifier(),pid,round};
      if(!currentReply(v,incoming)) failed(__LINE__);
      if(crashMode && &v==&views[0] && round==4 && phase==2 && closing && !oldReply) {
        // Valid but deliberately unconsumed. No old JS callback is dispatched.
        oldReply=incoming;
        receipt("first-current-reply-held");
        crashFirst();
        return true;
      }
      v.confirmed=round;
      f->ExecuteJavaScript("sampleClocks("+std::to_string(round)+")",kConcurrent,0);
      return true;
    }
    if(v.pid) failed(__LINE__);
    v.pid=pid;v.document=f->GetIdentifier();
    if(v.pid<=1 || v.pid==getpid()) failed(__LINE__);
    startIfReady();return true;
  }
  void OnTitleChange(CefRefPtr<CefBrowser> b,const CefString& title) override {
    auto& v=owner(b);
    if(v.retired || !v.admitted || b->GetMainFrame()->GetURL()!=kConcurrent) return;
    guard(v);
    if(title=="failed") failed(__LINE__);
    if(title=="active") {if(v.active) return;v.active=true;startIfReady();return;}
    auto text=title.ToString();
    if(!text.starts_with("sample:")) return;
    int round;double media,audio;char tail;
    if(v.sample && text==v.lastReceipt) return;
    if(sscanf(text.c_str(),"sample:%d:%lf:%lf%c",&round,&media,&audio,&tail)!=3 || round!=phase || round!=v.confirmed ||
       round!=v.sample+1 || !std::isfinite(media) || !std::isfinite(audio) ||
       media<0 || audio<0 || media<v.media || audio<v.audio ||
       ((round==2 || round==3 || round==5) && (media-v.media<0.25 || audio-v.audio<0.25))) failed(__LINE__);
    v.media=media;v.audio=audio;v.sample=round;v.lastReceipt=text;
    printf("clock %s phase=%d media=%.3f audio=%.3f\n",&v==&views[0]?"A":&v==&views[1]?"B":"A2",round,media,audio);fflush(stdout);
    if(views[1].sample!=round || (round<=2 && views[0].sample!=round) || (round>=4 && views[2].sample!=round)) return;
    if(round==1) delayedSample(2);
    else if(round==2) {
      receipt("both-clocks-advanced-muted");closing=true;
      if(crashMode) challenge(views[0],4);
      else closeLater(views[0].browser);
    }
    else if(round==3) {
      receipt("survivor-clocks-advanced-muted");
      views[2].sample=3;createContext(2);
    } else if(round==4) delayedSample(5);
    else {receipt("replacement-and-survivor-clocks-advanced-muted");passed=true;closeLater(views[2].browser);}
  }
  void OnRenderProcessTerminated(CefRefPtr<CefBrowser> b,TerminationStatus status,int,const CefString&) override {
    auto& v=owner(b);
    if(!expectingCrash || status!=TS_PROCESS_CRASHED || &v!=&views[0] || v.retired ||
       !oldReply || b->GetIdentifier()!=oldReply->browserId || v.document!=oldReply->frame ||
       v.pid!=oldReply->pid) failed(__LINE__);
    expectingCrash=false;v.retired=true;
    if(currentReply(v,*oldReply)) failed(__LINE__);
    receipt("first-renderer-crashed-old-reply-denied");
    guard(views[1]);
    exitDeadline=std::chrono::steady_clock::now()+std::chrono::seconds(3);
    awaitFirstExit();
  }
  void OnBeforeClose(CefRefPtr<CefBrowser> b) override {
    auto& v=owner(b);
    if(!closing) failed(__LINE__);
    if(&v==&views[0]) {
      if(crashMode && (!v.retired || exitQueue!=-1)) failed(__LINE__);
      guard(views[1]);v.browser=nullptr;receipt("first-closed-second-still-active");delayedSample(3);
    } else if(&v==&views[2]) {
      if(!passed) failed(__LINE__);
      v.browser=nullptr;closeLater(views[1].browser);
    } else {
      if(!passed || views[0].browser || views[2].browser) failed(__LINE__);
      v.browser=nullptr;for(auto& entry:views) entry.context=nullptr;
      CefQuitMessageLoop();
    }
  }
 private:
  IMPLEMENT_REFCOUNTING(Concurrent);
};
