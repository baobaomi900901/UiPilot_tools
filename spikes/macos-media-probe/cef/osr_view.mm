#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>
#include "osr_wire.h"
#include <vector>
#include <algorithm>
#include <set>

// Offscreen, program-owned NSView. Neither a window nor a display link is needed.
static bool raster(NSView* view, bool occupied, unsigned epoch = 0) {
  size_t width=view.bounds.size.width,height=view.bounds.size.height;
  std::vector<uint32_t> output(width * height);
  CGColorSpaceRef rgb = CGColorSpaceCreateDeviceRGB();
  CGContextRef ctx = CGBitmapContextCreate(output.data(), width, height, 8, width * 4,
      rgb, kCGBitmapByteOrder32Little | kCGImageAlphaPremultipliedFirst);
  CGColorSpaceRelease(rgb);
  if (!ctx) return false;
  [view.layer renderInContext:ctx];
  CGContextRelease(ctx);
  if (!occupied) return std::all_of(output.begin(), output.end(), [](uint32_t p){ return p == 0; });
  std::set<uint32_t> colors;
  for (auto p : output) if (p >> 24) colors.insert(p);
  if (epoch) {
    // Validate the underlying themed surface over an appreciable area of the original page.
    uint32_t canvas = epoch == 1 ? 0xfff7f7f8 : 0xff07080a;
    uint32_t surface = epoch == 1 ? 0xffffffff : 0xff0d0d0d;
    size_t themed = std::count_if(output.begin(), output.end(),
        [=](uint32_t pixel){ return pixel == canvas || pixel == surface; });
    if (themed < output.size() / 8) return false;
  }
  return colors.size() >= 16;
}

static bool presentBytes(NSView* view, unsigned epoch, const std::vector<unsigned char>& raw) {
  size_t width=view.bounds.size.width,height=view.bounds.size.height;
  NSData* copy = [NSData dataWithBytes:raw.data() length:raw.size()];
  CGDataProviderRef provider = CGDataProviderCreateWithCFData((__bridge CFDataRef)copy);
  CGColorSpaceRef rgb = CGColorSpaceCreateDeviceRGB();
  CGImageRef img = CGImageCreate(width, height, 8, 32, width * 4, rgb,
      kCGBitmapByteOrder32Little | kCGImageAlphaPremultipliedFirst, provider, nullptr, false,
      kCGRenderingIntentDefault);
  CGColorSpaceRelease(rgb);
  CGDataProviderRelease(provider);
  if (!img) return false;
  view.layer.contents = (__bridge id)img;
  CGImageRelease(img);
  return raster(view, true, epoch);
}

static bool present(NSView* view, unsigned epoch) {
  std::vector<unsigned char> raw(OSR::bytes);
  return OSR::transfer(STDIN_FILENO, raw.data(), raw.size(), false) && presentBytes(view,epoch,raw);
}

#include "interactive_view.h"

int main() {
  @autoreleasepool {
    const char* token = getenv("UIPILOT_QA_FRAME_OWNER");
    if (!token) return 2;
    uint64_t owner = strtoull(token, nullptr, 16);
    if (!owner) return 2;
    NSView* view = [[NSView alloc] initWithFrame:NSMakeRect(0, 0, OSR::width, OSR::height)];
    view.wantsLayer = YES;
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    if (getenv("UIPILOT_QA_CONTROL")) return interactiveView(view, owner);
    uint32_t epoch = 1, sequence = 0;
    bool clean = false;
    for (;;) {
      OSR::Header h{};
      ssize_t first;
      do { first = read(STDIN_FILENO, &h, 1); } while (first < 0 && errno == EINTR);
      if (!first) { clean = epoch == 3 && sequence == 0; break; }
      if (first < 0 || !OSR::transfer(STDIN_FILENO, reinterpret_cast<char*>(&h)+1,sizeof(h)-1,false) ||
          h.magic != OSR::magic || h.owner != owner || h.epoch != epoch || epoch > 2 ||
          h.sequence != sequence+1 || h.reserved) break;
      if (!sequence && h.kind == OSR::pixels && h.width == OSR::width && h.height == OSR::height &&
          h.length == OSR::bytes && present(view, epoch)) {
        ++sequence;
        printf("offscreen-native-layer-painted %u\n", epoch);
      } else if (sequence == 1 && h.kind == OSR::retire && !h.width && !h.height && !h.length) {
        view.layer.contents = nil;
        if (!raster(view, false)) break;
        printf("retired-native-layer-cleared %u\n", epoch++);
        sequence = 0;
      } else break;
    }
    view.layer.contents = nil;
    bool blank = raster(view, false);
    [CATransaction commit];
    if (blank) puts("closed-native-layer-cleared");
    return clean && blank ? 0 : 3;
  }
}
