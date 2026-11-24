#include "include/cef_app.h"
#include "include/cef_sandbox_mac.h"
#include "include/wrapper/cef_library_loader.h"

#ifdef UIPILOT_CEF_ASSETS
#include "asset_scheme.h"
#ifdef UIPILOT_CEF_SDK
#include "sdk_renderer.h"
#endif
#endif

int main(int argc, char** argv) {
  CefScopedSandboxContext sandbox;
  if (!sandbox.Initialize(argc, argv)) return 2;
  CefScopedLibraryLoader loader;
  if (!loader.LoadInHelper()) return 3;
#ifdef UIPILOT_CEF_SDK
  CefRefPtr<CefApp> app = new SdkRenderer;
#elif defined(UIPILOT_CEF_ASSETS)
  CefRefPtr<CefApp> app = new AssetSchemes;
#else
  CefRefPtr<CefApp> app;
#endif
  return CefExecuteProcess(CefMainArgs(argc, argv), app, nullptr);
}
