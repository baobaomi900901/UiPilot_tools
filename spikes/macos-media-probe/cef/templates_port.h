#pragma once
#import <Foundation/Foundation.h>
#include <cerrno>
#include <fcntl.h>
#include <unistd.h>
#include <optional>
#include <string>

// Anonymous parent-created descriptors. The renderer and Chromium children never inherit them.
class TemplatesEndpoint {
 public:
  void start() {
    input_ = inherited("UIPILOT_QA_RESPONSE_FD");
    output_ = inherited("UIPILOT_QA_REQUEST_FD");
    for (int n = 0; n < 32; ++n)
      if (line() == "CEF_ENDPOINT_READY") return;
    abort();
  }
  std::optional<std::string> call(int epoch, const std::string& op, const std::string& body) {
    @autoreleasepool {
      auto str = [](const std::string& s) {
        return [[NSString alloc] initWithBytes:s.data() length:s.size() encoding:NSUTF8StringEncoding];
      };
      NSDictionary* req =
          @{@"surface" : @"panel",
            @"epoch" : @(epoch),
            @"operation" : str(op),
            @"body" : str(body)};
      NSData* data = [NSJSONSerialization dataWithJSONObject:req options:0 error:nil];
      if (!data || data.length > 6 * SdkWire::requestBytes + 256) abort();
      std::string raw(static_cast<const char*>(data.bytes), data.length);
      raw.push_back('\n');
      for (size_t off = 0; off < raw.size();) {
        ssize_t n = write(output_, raw.data() + off, raw.size() - off);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) abort();
        off += n;
      }
      const std::string reply = line(), prefix = "CEF_ENDPOINT ";
      if (!reply.starts_with(prefix)) abort();
      NSData* json = [NSData dataWithBytes:reply.data() + prefix.size()
                                    length:reply.size() - prefix.size()];
      id obj = [NSJSONSerialization JSONObjectWithData:json options:0 error:nil];
      if (![obj isKindOfClass:NSDictionary.class] ||
          CFGetTypeID((__bridge CFTypeRef)(obj[@"ok"] ?: NSNull.null)) != CFBooleanGetTypeID())
        abort();
      if (![obj[@"ok"] boolValue]) return {};
      NSString* value = obj[@"value"];
      if (![value isKindOfClass:NSString.class]) abort();
      return std::string(value.UTF8String);
    }
  }

 private:
  int input_ = -1, output_ = -1;
  static int inherited(const char* name) {
    const char* v = getenv(name);
    char* end = nullptr;
    if (!v) abort();
    long fd = strtol(v, &end, 10);
    if (*end || fd < 3 || fd > INT_MAX || fcntl(fd, F_SETFD, FD_CLOEXEC) < 0) abort();
    unsetenv(name);
    return static_cast<int>(fd);
  }
  std::string line() {
    std::string s;
    while (s.size() < 6 * SdkWire::replyBytes + 256) {
      char c;
      auto n = read(input_, &c, 1);
      if (n < 0 && errno == EINTR) continue;
      if (n != 1) abort();
      if (c == '\n') return s;
      s.push_back(c);
    }
    abort();
  }
};

struct TemplatesPort {
  int step = 0;
  bool settled = false;

  std::optional<std::string> dispatch(TemplatesEndpoint& endpoint, int epoch, const std::string& body) {
    const char* operation;
    switch (step) {
      case 0:
        operation = "keys.ready";
        break;
      case 1:
        operation = "ready";
        break;
      case 2:
        operation = "take";
        break;
      case 3:
        operation = "ack";
        break;
      default:
        operation = "action";
        break;
    }
    if (step < 3 ? body != operation : step == 3 ? !body.starts_with("{") : !body.starts_with("action\n"))
      return {};
    if (step == 0 && endpoint.call(epoch, "open", "") != "true") abort();
    auto response = endpoint.call(epoch, operation, body);
    if (response) {
      ++step;
      if (step == 4) settled = true;
    }
    return response;
  }
};
