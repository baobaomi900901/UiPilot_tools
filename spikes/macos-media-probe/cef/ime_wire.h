#pragma once
#include "interactive_wire.h"

namespace Interactive {
// All offsets count UTF-16 code units. No surrounding document text crosses the boundary.
enum ImeEvent : uint32_t { mark=7, commit, cancel, finishComposition };
constexpr uint32_t imeMarked=6, imeRetireReady=7;
struct Composition {
  uint64_t id=0;
  uint32_t length=0, start=0, end=0, reserved=0;
  char16_t units[24]{};
  bool valid() const {
    if (!id || reserved || length>24 || start>end || end>length) return false;
    for (unsigned i=0;i<length;i++) {
      if (units[i]>=0xdc00 && units[i]<=0xdfff) return false;
      if (units[i]>=0xd800 && units[i]<=0xdbff) {
        if (++i>=length || units[i]<0xdc00 || units[i]>0xdfff || start==i || end==i) return false;
      }
    }
    for (unsigned i=length;i<24;i++) if(units[i]) return false;
    return true;
  }
};
struct ImeInput { Input input; Composition composition; };
static_assert(sizeof(ImeInput)==112);
}
