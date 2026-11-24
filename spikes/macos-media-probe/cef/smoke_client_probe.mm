// Standalone controller regression. Never linked into UiPilot or the signed browser.
#include "../../../src-tauri/macos-plugin-renderer/smoke_client.h"
#ifdef UIPILOT_SIGNED_TEMPLATES
#include "../../../src-tauri/macos-plugin-renderer/templates_client.h"
#endif
#include "include/wrapper/cef_library_loader.h"
#include "probe_application.h"

int main(int argc,char** argv) {
  @autoreleasepool {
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
      client=new TemplatesClient(root);
      receipt="templates-first-update-painted";
    }
#endif
    if(!client) client=new SmokeClient(root,!blank);
    if(!CefInitialize(CefMainArgs(argc,argv),settings,client,nullptr)) return 3;
    CefRunMessageLoop();
    bool ok=client->succeeded();
    client=nullptr;
    CefShutdown();
    if(ok) puts(receipt);
    return ok?0:3;
  }
}
