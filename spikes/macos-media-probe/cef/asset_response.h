#pragma once
struct Session {
  std::mutex gate;
  const Assets& assets;
  const std::string origin, entry;
  int owner = -1;
  bool live = true, entryTicket = false, entryStarted = false, blankSeen = false, entryConsumed = false,
       unknownDenied = false, retiredDenied = false;
  std::set<std::string> headers;
  Session(const Assets& bytes, std::string prefix, std::string name)
      : assets(bytes), origin(std::move(prefix)), entry(origin + name) {}
  // Caller holds gate. All URLs are compared to precomputed, exact URLs. No request-derived file I/O.
  const Asset* lookup(int browser, bool main, const std::string& method, const std::string& url) const {
    if (!live || browser != owner || browser < 1 || !main || method != "GET" || !url.starts_with(origin))
      return nullptr;
    auto it = assets.find(url.substr(origin.size()));
    return it == assets.end() ? nullptr : &it->second;
  }
};

class Body final : public CefResourceHandler {
 public:
  Body(std::shared_ptr<Session> session, const Asset* asset)
      : session_(std::move(session)), asset_(asset) {}
  bool Open(CefRefPtr<CefRequest>, bool& handle, CefRefPtr<CefCallback>) override {
    std::lock_guard lock(session_->gate);
    handle = true;
    return session_->live;
  }
  void GetResponseHeaders(CefRefPtr<CefResponse> response, int64_t& size, CefString&) override {
    std::lock_guard lock(session_->gate);
    if (!session_->live) {
      size = 0;
      response->SetError(ERR_ACCESS_DENIED);
      return;
    }
    response->SetStatus(200);
    response->SetMimeType(asset_->mime);
    response->SetHeaderByName("Content-Type", asset_->mime, true);
    response->SetHeaderByName("Content-Security-Policy", kPolicy, true);
    response->SetHeaderByName("Cache-Control", "no-store", true);
    response->SetHeaderByName("X-Content-Type-Options", "nosniff", true);
    size = asset_->bytes.size();
  }
  bool Read(void* out, int capacity, int& used, CefRefPtr<CefResourceReadCallback>) override {
    std::lock_guard lock(session_->gate);
    if (!session_->live) {
      used = ERR_ACCESS_DENIED;
      return false;
    }
    used = std::min<size_t>(capacity, asset_->bytes.size() - offset_);
    memcpy(out, asset_->bytes.data() + offset_, used);
    offset_ += used;
    return used > 0;
  }
  void Cancel() override {}

 private:
  std::shared_ptr<Session> session_;
  const Asset* asset_;
  size_t offset_ = 0;
  IMPLEMENT_REFCOUNTING(Body);
};

class Factory final : public CefSchemeHandlerFactory {
 public:
  explicit Factory(std::shared_ptr<Session> session) : session_(std::move(session)) {}
  CefRefPtr<CefResourceHandler> Create(CefRefPtr<CefBrowser> browser, CefRefPtr<CefFrame> frame,
                                       const CefString&, CefRefPtr<CefRequest> request) override {
    if (!browser || !frame) return nullptr;
    std::lock_guard lock(session_->gate);
    auto asset = session_->lookup(browser->GetIdentifier(), frame->IsMain(), request->GetMethod(),
                                  request->GetURL());
    return asset ? new Body(session_, asset) : nullptr;
  }

 private:
  std::shared_ptr<Session> session_;
  IMPLEMENT_REFCOUNTING(Factory);
};

class Reject final : public CefResourceRequestHandler {
 public:
  ReturnValue OnBeforeResourceLoad(CefRefPtr<CefBrowser>, CefRefPtr<CefFrame>, CefRefPtr<CefRequest>,
                                   CefRefPtr<CefCallback>) override {
    return RV_CANCEL;
  }

 private:
  IMPLEMENT_REFCOUNTING(Reject);
};
