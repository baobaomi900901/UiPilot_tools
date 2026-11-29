// Main-thread AppKit fixture. Both shells remain unordered for the whole test.
#import "../../../src-tauri/macos-plugin-renderer/panel_view.mm"
#include <cassert>
#include <unistd.h>
// Deferred hidden windows have no window server number. Bind the synthetic
// event directly to its owner, as AppKit does for an actual delivered key.
@interface LocalKey : NSEvent
@property(weak) NSWindow* destination;
@end
@implementation LocalKey
- (NSWindow*)window {return self.destination;}
- (NSEventModifierFlags)modifierFlags {return NSEventModifierFlagCommand;}
- (NSString*)charactersIgnoringModifiers {return @"f";}
- (unsigned short)keyCode {return 3;}
@end
struct Receipt { int closes=0; int shortcuts=0; int mods=0; };
static bool observe(const void* owner,const uint8_t* bytes,size_t count) {
  auto& r=*static_cast<Receipt*>(const_cast<void*>(owner));
  NSDictionary* packet=[NSJSONSerialization JSONObjectWithData:[NSData dataWithBytes:bytes length:count] options:0 error:nil];
  if([packet[@"op"] isEqual:@"shellClosed"]) ++r.closes;
  if([packet[@"op"] isEqual:@"shortcut"]) {++r.shortcuts;r.mods=[packet[@"mods"] intValue];}
  return true;
}
static void release(const void*) {}
int main() { @autoreleasepool {
  [NSApplication.sharedApplication setActivationPolicy:NSApplicationActivationPolicyProhibited];
  FILE* temp=tmpfile();assert(temp && !ftruncate(fileno(temp),sizeof(ui_panel_pixels)));
  auto reserve=[](const char* plugin){return uipilot_cef_window_reserve(plugin,1);};
  auto mount=[&](void* shell,Receipt& r) {
    void* handle=uipilot_cef_window_open(shell,"测试",fileno(temp),observe,&r,release);
    assert(handle);return handle;
  };
  Receipt a,b,other;
  void* first=reserve("demo.one"),*second=reserve("demo.two");
  assert(first!=second);
  void* old=mount(first,a),*unrelated=mount(second,other);
  UiPluginShell* shell=(__bridge UiPluginShell*)first;
  assert(!shell.visible && !shell.pinned);
  [shell.pin performClick:nil];assert(shell.pinned && shell.level==NSNormalWindowLevel);
  uipilot_cef_window_release(first);
  void* next=reserve("demo.one");assert(first==next);
  uipilot_panel_view_close(old);assert(!shell.retired && !shell.active);
  void* replacement=mount(next,b);
  assert(shell.pinned && !shell.visible && !shell.retired);
  UiInstalledPanelView* view=(__bridge UiInstalledPanelView*)replacement;
  assert([shell makeFirstResponder:view]);
  LocalKey* key=[LocalKey new];key.destination=shell;
  assert([view performKeyEquivalent:key] && b.shortcuts==1 && b.mods==8);
  [shell close];assert(shell.retired && b.closes==1 && a.closes==0 && other.closes==0);
  assert(!((__bridge UiPluginShell*)second).retired);
  uipilot_panel_view_close(replacement);uipilot_cef_window_release(next);
  uipilot_panel_view_close(unrelated);uipilot_cef_window_release(second);fclose(temp);
  puts("twoHiddenShells samePluginReused pinPreserved scopedShortcut explicitClose");
} }
