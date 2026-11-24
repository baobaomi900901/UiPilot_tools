#pragma once
#include "include/cef_app.h"
#include "include/cef_scheme.h"

class AssetSchemes : public CefApp {
 public:
  void OnRegisterCustomSchemes(CefRawPtr<CefSchemeRegistrar> registrar) override {
    int options = CEF_SCHEME_OPTION_STANDARD | CEF_SCHEME_OPTION_SECURE | CEF_SCHEME_OPTION_CORS_ENABLED;
    for (const char* scheme : {"uipilot-panel", "uipilot-window"})
      if (!registrar->AddCustomScheme(scheme, options)) abort();
  }

 private:
  IMPLEMENT_REFCOUNTING(AssetSchemes);
};
