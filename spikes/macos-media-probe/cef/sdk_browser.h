#pragma once
#include "sdk.inc"
#include <optional>

// This fixed QA port can only publish a pre-serialized first update. It has no effect operations.
struct FirstUpdatePort {
  int step = 0;
  bool settled = false;
  std::optional<std::string> dispatch(bool window, int epoch, const std::string& body) {
    if (epoch < 1 || epoch > 2 || settled) return {};
#ifdef UIPILOT_CEF_DEMO_PANEL
    if (!window) return {};
    const char* take = kWindowUpdate[epoch - 1];
    const char* ack = kWindowAck[epoch - 1];
#else
    const char* take = window ? kWindowUpdate[epoch - 1] : kPanelUpdate[epoch - 1];
    const char* ack = window ? kWindowAck[epoch - 1] : kPanelAck[epoch - 1];
#endif
    const std::string op = !window && step == 0       ? "keys.ready"
                           : !window && step == 1     ? "ready"
                           : step == (window ? 0 : 2) ? "take"
                                                      : ack;
    if (body != op) return {};
    ++step;
    if (op == ack) settled = true;
    if (op == "take") printf("CEF_TAKE %s\n", take);
    printf("CEF_OP %s %d %s\n", window ? "window" : "panel", epoch, settled ? "ack" : op.c_str());
    fflush(stdout);
    return op == "take" ? take : "true";
  }
};
