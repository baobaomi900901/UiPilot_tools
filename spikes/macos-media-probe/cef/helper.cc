#include "include/cef_app.h"
#include "include/cef_sandbox_mac.h"
#include "include/wrapper/cef_library_loader.h"

#ifdef UIPILOT_CEF_ASSETS
#include "asset_scheme.h"
#ifdef UIPILOT_CEF_SDK
#include "sdk_renderer.h"
#endif
#endif

#ifdef UIPILOT_CEF_CONCURRENT
#include <unistd.h>
#include "fixture.inc"
class MediaRenderer final : public CefApp, public CefRenderProcessHandler {
 public:
  CefRefPtr<CefRenderProcessHandler> GetRenderProcessHandler() override { return this; }
  void OnContextCreated(CefRefPtr<CefBrowser>, CefRefPtr<CefFrame> frame,CefRefPtr<CefV8Context>) override {
    if(frame->IsMain() && frame->GetURL()==kConcurrent) identity(frame,0);
  }
  bool OnProcessMessageReceived(CefRefPtr<CefBrowser>,CefRefPtr<CefFrame> frame,CefProcessId from,
                                CefRefPtr<CefProcessMessage> m) override {
    if(from!=PID_BROWSER || m->GetName()!="concurrent.challenge") return false;
    if(!frame->IsMain() || frame->GetURL()!=kConcurrent) return true;
    identity(frame,m->GetArgumentList()->GetInt(0));return true;
  }
 private:
  static void identity(CefRefPtr<CefFrame> frame,int round) {
    auto message=CefProcessMessage::Create("concurrent.renderer");
    message->GetArgumentList()->SetInt(0,getpid());
    message->GetArgumentList()->SetInt(1,round);
    frame->SendProcessMessage(PID_BROWSER,message);
  }
 private:
  IMPLEMENT_REFCOUNTING(MediaRenderer);
};
#endif

int main(int argc, char** argv) {
  CefScopedSandboxContext sandbox;
  if (!sandbox.Initialize(argc, argv)) return 2;
  CefScopedLibraryLoader loader;
  if (!loader.LoadInHelper()) return 3;
#if defined(UIPILOT_CEF_CONCURRENT)
  CefRefPtr<CefApp> app = new MediaRenderer;
#elif defined(UIPILOT_CEF_SDK)
  CefRefPtr<CefApp> app = new SdkRenderer;
#elif defined(UIPILOT_CEF_ASSETS)
  CefRefPtr<CefApp> app = new AssetSchemes;
#else
  CefRefPtr<CefApp> app;
#endif
  return CefExecuteProcess(CefMainArgs(argc, argv), app, nullptr);
}
