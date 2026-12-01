#pragma once
#include "include/cef_app.h"
#include "include/cef_scheme.h"

inline void registerAssetSchemes(CefRawPtr<CefSchemeRegistrar> registrar) {
  constexpr int options=CEF_SCHEME_OPTION_STANDARD | CEF_SCHEME_OPTION_SECURE | CEF_SCHEME_OPTION_CORS_ENABLED;
#if defined(UIPILOT_SIGNED_TEMPLATES) && !defined(UIPILOT_RUNTIME_LOCAL_QA)
  constexpr const char* schemes[]={"uipilot-panel"};
#else
  constexpr const char* schemes[]={"uipilot-panel","uipilot-window"};
#endif
  for(const char* scheme:schemes) if(!registrar->AddCustomScheme(scheme,options)) abort();
}

class AssetSchemes : public CefApp {
 public:
  void OnRegisterCustomSchemes(CefRawPtr<CefSchemeRegistrar> registrar) override {
    registerAssetSchemes(registrar);
  }

 private:
  IMPLEMENT_REFCOUNTING(AssetSchemes);
};

#ifdef UIPILOT_CEF_SDK
namespace SdkWire {
#ifdef UIPILOT_CEF_TEMPLATES
// port.m bounds the JSON after the private session key and action prefix.
constexpr size_t actionBody = 65792;
constexpr size_t requestBytes = 36 + 1 + sizeof("action\n") - 1 + actionBody;
// panel_action_json.js caps data at 64 KiB. Allow its host-owned response wrapper.
constexpr size_t replyBytes = 65536 + 4096;
#else
constexpr size_t requestBytes = 4096;
constexpr size_t replyBytes = 8192;
#endif
}
#endif
