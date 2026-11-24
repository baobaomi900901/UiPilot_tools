// Standalone controller regression. Never linked into UiPilot or the signed browser.
#include "../../../src-tauri/macos-plugin-renderer/smoke_client.h"
#ifdef UIPILOT_SIGNED_TEMPLATES
#include "../../../src-tauri/macos-plugin-renderer/templates_client.h"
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
#else
      client=new TemplatesClient(root);
#endif
      receipt="templates-first-update-painted";
    }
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
    if(ok) puts(receipt);
    return ok?0:3;
  }
}
