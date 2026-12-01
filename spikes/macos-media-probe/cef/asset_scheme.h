#pragma once
#include "include/cef_app.h"
#include <climits>
#include <string_view>
#include "include/cef_scheme.h"

#ifdef UIPILOT_SIGNED_INSTALLED
// The parent supplies this profile over its authenticated private socket.
// OCR requires an image epoch, Translate is the text-only sharing profile.
constexpr bool signedWindowProfile(int flags) {
  return flags == 0 || flags == 2 || flags == 3; // basic, actions, actions with file selection
}
static_assert(signedWindowProfile(2) && !signedWindowProfile(1));
constexpr bool signedPanelProfile(int flags, bool hasImageEpoch) {
  constexpr int offlinePanel = 1 | 2 | 32 | 64; // host keys, Runtime actions, share source/receiver
  return hasImageEpoch ? flags == 55 : flags == 110 || (flags >= 0 && (flags & ~offlinePanel) == 0);
}
static_assert(signedPanelProfile(55, true) && !signedPanelProfile(55, false));
static_assert(signedPanelProfile(110, false) && !signedPanelProfile(111, false));
static_assert(signedPanelProfile(3, false) && signedPanelProfile(96, false));
static_assert(!signedPanelProfile(8, false) && !signedPanelProfile(32, true));
#endif

#if defined(UIPILOT_RUNTIME_LOCAL_QA) || defined(UIPILOT_SIGNED_INSTALLED)
// Relative URL path emitted by the host for an already validated package name.
// Keep the canonical spelling: decoding encoded separators would alias a different asset.
inline bool installedAssetPath(std::string_view path) {
  if (path.empty() || path.size() > 3 * 240 || path.starts_with('/') || path.ends_with('/')) return false;
  auto hex = [](char c) -> int {
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'A' && c <= 'F') return c - 'A' + 10;
    return -1;
  };
  size_t start = 0, depth = 0;
  while (start < path.size()) {
    const auto end = path.find('/', start);
    auto component = path.substr(start, end == path.npos ? path.npos : end - start);
    if (component.empty() || component == "." || component == ".." || ++depth > 8) return false;
    std::string decoded;
    for (size_t i = 0; i < component.size(); ++i) {
      unsigned char c = component[i];
      if (c == '%') {
        if (i + 2 >= component.size()) return false;
        int high = hex(component[i + 1]), low = hex(component[i + 2]);
        if (high < 0 || low < 0) return false;
        c = static_cast<unsigned char>((high << 4) | low);
        i += 2;
      } else if (c <= 32 || c >= 127 || c == '#') return false;
      if (c < 32 || c == 127 || c == '/' || c == '\\' || c == ':' || c == '?' || c == '*'
          || c == '"' || c == '<' || c == '>' || c == '|') return false;
      decoded += static_cast<char>(c);
    }
    if (decoded == "." || decoded == ".." || decoded.size() > 100 || decoded.ends_with('.') || decoded.ends_with(' ')) return false;
    if (end == path.npos) break;
    start = end + 1;
  }
  return true;
}
inline bool installedEntryURL(std::string_view url, std::string_view scheme) {
  if (!url.starts_with(scheme)) return false;
  url.remove_prefix(scheme.size());
  if (url.size() <= 37 || url[36] != '/') return false;
  for (size_t i = 0; i < 36; ++i) {
    if (i == 8 || i == 13 || i == 18 || i == 23) {
      if (url[i] != '-') return false;
    } else if (!((url[i] >= '0' && url[i] <= '9') || (url[i] >= 'a' && url[i] <= 'f'))) return false;
  }
  auto path = url.substr(37);
  return path.ends_with(".html") && installedAssetPath(path);
}
#endif

inline void registerAssetSchemes(CefRawPtr<CefSchemeRegistrar> registrar) {
  constexpr int options=CEF_SCHEME_OPTION_STANDARD | CEF_SCHEME_OPTION_SECURE | CEF_SCHEME_OPTION_CORS_ENABLED;
#if defined(UIPILOT_SIGNED_TEMPLATES) && !defined(UIPILOT_RUNTIME_LOCAL_QA) && !defined(UIPILOT_SIGNED_INSTALLED)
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
#if defined(UIPILOT_RUNTIME_LOCAL_QA) || defined(UIPILOT_SIGNED_INSTALLED)
constexpr int maxSequence = INT_MAX;
#else
constexpr int maxSequence = 128;
#endif
constexpr size_t requestLimit(bool panel, std::string_view wire, size_t prefix) {
#if defined(UIPILOT_RUNTIME_LOCAL_QA) || defined(UIPILOT_SIGNED_INSTALLED)
  constexpr std::string_view storageChunk = "storage.chunk\n";
  if (wire.substr(prefix).starts_with(storageChunk)) return prefix + storageChunk.size() + 48 + 32768;
#endif
#if defined(UIPILOT_RUNTIME_LOCAL_QA) || defined(UIPILOT_SIGNED_INSTALLED)
  if (wire.substr(prefix).starts_with("action\n")) return prefix+7+65792;
  if(panel) {
    if(wire.compare(prefix,12,"share.begin\n")==0) return prefix+12+65536;
    if(wire.compare(prefix,7,"speech\n")==0) return prefix+7+100000;
    if(wire.compare(prefix,16,"clipboard.write\n")==0) return prefix+16+16384;
  }
#endif
  return requestBytes;
}
constexpr size_t replyLimit(bool panel, std::string_view operation) {
#if defined(UIPILOT_RUNTIME_LOCAL_QA) || defined(UIPILOT_SIGNED_INSTALLED)
  if (operation.starts_with("storage.read\n")) return 32768;
  if (panel && operation.starts_with("history.list\n")) return 2 * 1024 * 1024;
#endif
#ifdef UIPILOT_SIGNED_INSTALLED
  // The SDK serializes a request-bound Runtime result plus the Window/Panel context.
  if (operation=="take") return 65536 + 4096;
#endif
#if defined(UIPILOT_RUNTIME_LOCAL_QA) || defined(UIPILOT_SIGNED_INSTALLED)
  if (!panel && operation.starts_with("file\n")) return 6 * 8192 + 4096; // Escaped JSON and basename.
  if (!panel && operation.starts_with("action\n")) return 65536 + 4096;

#endif
#if defined(UIPILOT_RUNTIME_LOCAL_QA) || defined(UIPILOT_SIGNED_INSTALLED)
  if (panel && operation == "speech\n{\"operation\":\"voices\"}") return 2 * 1024 * 1024; // Same bound as the native voice catalog.
  if (panel && operation == "image.take") return 65536; // 40 KiB encoded preview plus bounded descriptor.
  // Share and action payloads are independently bounded and can exceed the base SDK limit.
  if (panel && (operation.starts_with("share.claim\n") || operation.starts_with("action\n")))
    return 65536 + 4096;
#endif
  return replyBytes;
}
#if defined(UIPILOT_RUNTIME_LOCAL_QA) || defined(UIPILOT_SIGNED_INSTALLED)
static_assert(requestLimit(true, "status\n", 0) == requestBytes);
static_assert(requestLimit(false, "timer\n", 0) == requestBytes);
static_assert(requestLimit(true, "storage\n", 0) == requestBytes);
static_assert(requestLimit(true, "storage.read\n", 0) == requestBytes);
static_assert(replyLimit(true, "storage.chunk\n") == replyBytes);
static_assert(replyLimit(false, "storage.readAnything\n") == replyBytes);
static_assert(requestLimit(false, "storage.chunk\n", 0) >= 32768);
static_assert(replyLimit(true, "storage.read\n") == 32768);
#endif
#ifdef UIPILOT_SIGNED_INSTALLED
static_assert(requestLimit(true, "action\n", 0) == 7 + 65792);
static_assert(requestLimit(true, "actionX\n", 0) == requestBytes);
static_assert(replyLimit(true, "history.list\nneedle") == 2 * 1024 * 1024);
static_assert(replyLimit(false, "history.list\n") == replyBytes);
static_assert(replyLimit(true, "history.listAnything\n") == replyBytes);
static_assert(replyLimit(true, "history.copy\n1") == replyBytes);
static_assert(replyLimit(false, "file\n") == 6 * 8192 + 4096);
static_assert(requestLimit(false, "action\n", 0) == 7 + 65792);
static_assert(replyLimit(false, "action\n") == 65536 + 4096);
#endif
}
#endif
