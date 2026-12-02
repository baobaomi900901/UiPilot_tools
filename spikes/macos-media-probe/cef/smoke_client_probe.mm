// Standalone controller regression. Never linked into UiPilot or the signed browser.
#include "../../../src-tauri/macos-plugin-renderer/smoke_client.h"
#ifdef UIPILOT_SIGNED_TEMPLATES
#include "../../../src-tauri/macos-plugin-renderer/templates_client.h"
#endif
#ifdef UIPILOT_SIGNED_LIVE_PROBE
#include "../../../src-tauri/macos-plugin-renderer/templates_live.h"
#include <fcntl.h>
#endif
#ifdef UIPILOT_INSTALLED_PROBE
#include "../../../src-tauri/macos-plugin-renderer/smoke.h"
#include "../../../src-tauri/macos-plugin-renderer/installed_panel.h"
#include <fcntl.h>
#endif
#ifdef UIPILOT_FIRST_ENDPOINT_PROBE
#include "templates_first_probe.h"
#endif
#include "include/wrapper/cef_library_loader.h"
#include "probe_application.h"

int main(int argc,char** argv) {
  @autoreleasepool {
#ifdef UIPILOT_FIRST_ENDPOINT_PROBE
    TemplatesEndpoint native;
    native.start(); // CLOEXEC before CEF creates any subprocesses.
    const std::string sample=getenv("UIPILOT_QA_FIRST_SAMPLE")?:"";
#endif
#ifdef UIPILOT_SIGNED_LIVE_PROBE
    const char* fd=getenv("UIPILOT_QA_CHALLENGE_FD");
    if(!fd) return 3;
    int inherited=atoi(fd);
    if(inherited<3 || dup2(inherited,UIP_RENDER_FD)<0 || fcntl(UIP_RENDER_FD,F_SETFD,FD_CLOEXEC)<0) return 3;
    if(inherited!=UIP_RENDER_FD) close(inherited);
    unsetenv("UIPILOT_QA_CHALLENGE_FD");
    unsigned char nonce[UIP_NONCE_BYTES];
    if(recv(UIP_RENDER_FD,nonce,sizeof(nonce),MSG_WAITALL)!=sizeof(nonce)) return 3;
#endif
#ifdef UIPILOT_INSTALLED_PROBE
    const char* control=getenv("UIPILOT_QA_CTL");const char* pixels=getenv("UIPILOT_QA_PIXELS");
    if(!control || !pixels) return 4;
    int a=fcntl(atoi(control),F_DUPFD_CLOEXEC,16), b=fcntl(atoi(pixels),F_DUPFD_CLOEXEC,16);
    if(a<0 || b<0 || dup2(a,3)<0 || dup2(b,4)<0) return 4;
    close(a);close(b);fcntl(3,F_SETFD,FD_CLOEXEC);fcntl(4,F_SETFD,FD_CLOEXEC);
#endif
    CefScopedLibraryLoader loader;
    if(!loader.LoadInMain() || !getenv("HOME")) return 3;
    [ProbeApplication sharedApplication];
    [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
    std::string root=std::string(getenv("HOME"))+"/cache";
    CefSettings settings;
    settings.command_line_args_disabled=true;
    settings.windowless_rendering_enabled=true;
    settings.log_severity=LOGSEVERITY_DISABLE;
    CefString(&settings.root_cache_path)=root;
    CefRefPtr<SmokeClient> client;
    const bool blank=getenv("UIPILOT_QA_BLANK_CONTROL")!=nullptr;
    const char* receipt=blank?"blank-closed":"fixed-media-clocks-advanced-muted-speech-absent";
#ifdef UIPILOT_SIGNED_TEMPLATES
    if(getenv("UIPILOT_QA_TEMPLATES_CONTROL")) {
#ifdef UIPILOT_FIRST_ENDPOINT_PROBE
      client=new TemplatesClient(root,std::make_unique<FirstEndpointProbe>(native,sample));
#elif defined(UIPILOT_SIGNED_LIVE_PROBE)
      client=new TemplatesClient(root,std::make_unique<SignedTemplatesFirstUpdate>(nonce));
#else
      client=new TemplatesClient(root);
#endif
      receipt="templates-first-update-painted";
    }
#endif
#ifdef UIPILOT_INSTALLED_PROBE
    const bool window=getenv("UIPILOT_QA_WINDOW")!=nullptr;
    client=new InstalledPanel(root,window,window ? 0 : 1,0,window ? "dist/window.html" : "dist/panel.html");
#endif
    if(!client) client=new SmokeClient(root,!blank);
    if(!CefInitialize(CefMainArgs(argc,argv),settings,client,nullptr)) return 3;
    CefRunMessageLoop();
    bool ok=client->succeeded();
    client=nullptr;
    CefShutdown();
#ifdef UIPILOT_FIRST_ENDPOINT_PROBE
    if(native.call(1,"close",sample=="valid" || sample=="filtered"?"accepted":"rejected")!="true") return 3;
    if(sample!="valid" && sample!="filtered") {
      if(ok) return 3;
      puts("candidate-first-update-rejected");
      return 0;
    }
    receipt="candidate-runtime-first-update-painted";
#endif
#ifdef UIPILOT_INSTALLED_PROBE
    // The host verifies the ACK and image before requesting termination by EOF.
    return 0;
#endif
    if(ok) puts(receipt);
    return ok?0:3;
  }
}
