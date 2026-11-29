// Main-thread AppKit fixture. Both shells remain unordered for the whole test.
#import "../../../src-tauri/macos-plugin-renderer/panel_view.mm"
#include <cassert>
#include <unistd.h>
// Deferred hidden windows have no window server number. Bind the synthetic
// event directly to its owner, as AppKit does for an actual delivered key.
@interface LocalKey : NSEvent
@property(weak) NSWindow* destination;
@property BOOL repeated;
@property unsigned short physicalCode;
@end
@implementation LocalKey
- (NSWindow*)window {return self.destination;}
- (NSEventModifierFlags)modifierFlags {return self.physicalCode ? 0 : NSEventModifierFlagCommand;}
- (NSString*)charactersIgnoringModifiers {return self.physicalCode ? @"\uF703" : @"f";}
- (unsigned short)keyCode {return self.physicalCode ?: 3;}
- (BOOL)isARepeat {return self.repeated;}
@end
@interface LocalPointer : NSEvent
@property(weak) NSWindow* destination;
@property NSPoint point;
@end
@implementation LocalPointer
- (NSWindow*)window {return self.destination;}
- (NSPoint)locationInWindow {return self.point;}
- (CGFloat)scrollingDeltaY {return 2;}
- (CGFloat)scrollingDeltaX {return 0;}
- (BOOL)hasPreciseScrollingDeltas {return YES;}
@end
struct Receipt { int focuses=0; int blurs=0; int closes=0; int shortcuts=0; int mods=0; __strong NSMutableArray* pointer=[NSMutableArray new]; };
static bool observe(const void* owner,const uint8_t* bytes,size_t count) {
  auto& r=*static_cast<Receipt*>(const_cast<void*>(owner));
  NSDictionary* packet=[NSJSONSerialization JSONObjectWithData:[NSData dataWithBytes:bytes length:count] options:0 error:nil];
  if([packet[@"op"] isEqual:@"focus"]) ++r.focuses;
  if([packet[@"op"] isEqual:@"blur"]) ++r.blurs;
  if([packet[@"op"] isEqual:@"shellClosed"]) ++r.closes;
  if([packet[@"op"] isEqual:@"shortcut"]) {++r.shortcuts;r.mods=[packet[@"mods"] intValue];}
  if([@[@"mouse",@"move",@"wheel",@"captureLost"] containsObject:packet[@"op"]]) [r.pointer addObject:packet];
  return true;
}
static void release(const void*) {}
@interface UnorderedLauncher : NSWindow
@end
@implementation UnorderedLauncher
- (BOOL)isKeyWindow {return YES;} // fixture owns the window without showing it
@end
static void testHide(int fd) {
  NSWindow* window=[[UnorderedLauncher alloc] initWithContentRect:NSMakeRect(0,0,300,140)
      styleMask:NSWindowStyleMaskBorderless backing:NSBackingStoreBuffered defer:YES];
  window.releasedWhenClosed=NO;
  WKWebViewConfiguration* config=[WKWebViewConfiguration new];
  config.websiteDataStore=WKWebsiteDataStore.nonPersistentDataStore;
  WKWebView* web=[[WKWebView alloc] initWithFrame:window.contentView.bounds configuration:config];
  [window.contentView addSubview:web];
  [web loadHTMLString:@"<input id='launcher-panel-suffix-x' data-panel-epoch='7'><script>window.hides=0;document.querySelector('input').onfocus=()=>{};document.addEventListener('uipilot-panel-hide',()=>{});document.querySelector('input').addEventListener('uipilot-panel-hide',e=>{hides++;e.preventDefault()})</script>" baseURL:nil];
  NSDate* until=[NSDate dateWithTimeIntervalSinceNow:5];
  while(web.loading && until.timeIntervalSinceNow>0) [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.01]];
  Receipt receipt;void* handle=uipilot_panel_view_open((__bridge void*)window,fd,observe,&receipt,release);
  assert(handle && uipilot_panel_view_bounds(handle,0,0,100,100));
  auto view=(__bridge UiInstalledPanelView*)handle;
  assert(!receipt.focuses && [window makeFirstResponder:view] && receipt.focuses==1);
  LocalKey* cmdF=[LocalKey new];cmdF.destination=window;
  assert([view routeShortcut:cmdF] && receipt.shortcuts==1);
  cmdF.repeated=YES;
  assert([view routeShortcut:cmdF] && receipt.shortcuts==1);
  cmdF.repeated=NO;
  view.mark=@"中";
  assert(![view routeShortcut:cmdF] && receipt.shortcuts==1);
  view.mark=nil;
  cmdF.physicalCode=124;
  [view keyDown:cmdF];
  assert(receipt.shortcuts==2 && receipt.mods==0);
  [NSNotificationCenter.defaultCenter postNotificationName:NSWindowDidResignKeyNotification object:window];
  assert(receipt.blurs==1 && window.firstResponder==view);
  [NSNotificationCenter.defaultCenter postNotificationName:NSWindowDidBecomeKeyNotification object:window];
  assert(receipt.focuses==2);
  [window makeFirstResponder:web];
  assert(receipt.blurs==2);
  [NSNotificationCenter.defaultCenter postNotificationName:NSWindowDidBecomeKeyNotification object:window];
  assert(receipt.focuses==2);
  auto check=[&](uint64_t epoch,bool commit) {
    int value=-1;
    uipilot_cef_panel_hide(handle,(__bridge void*)web,epoch,commit,&value,[](const void* p,bool ok){*static_cast<int*>(const_cast<void*>(p))=ok;});
    NSDate* end=[NSDate dateWithTimeIntervalSinceNow:3];
    while(value<0 && end.timeIntervalSinceNow>0) [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.01]];
    assert(value>=0);return value;
  };
  assert(!check(8,true) && check(7,false) && check(7,true) && !window.visible);
  uipilot_panel_view_close(handle);[window close];
}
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
  LocalPointer* event=[LocalPointer new];event.destination=shell;
  event.point=[view convertPoint:NSMakePoint(30,10) toView:nil];
  [shell makeFirstResponder:nil];
  [view mouseMoved:event];[view scrollWheel:event];
  assert(shell.firstResponder!=view && [b.pointer[0][@"op"] isEqual:@"move"] &&
         [b.pointer[1][@"op"] isEqual:@"wheel"]);
  [view mouseDown:event];
  assert(shell.firstResponder==view);
  NSUInteger afterDown=b.pointer.count;
  event.destination=(__bridge NSWindow*)second;
  [view mouseDragged:event];[view mouseUp:event];
  assert(b.pointer.count==afterDown && view.draggingPointer);
  event.destination=shell;
  event.point=[view convertPoint:NSMakePoint(-1234,20000) toView:nil];
  [view mouseDragged:event];[view mouseUp:event];
  NSDictionary* drag=b.pointer[afterDown], *up=b.pointer.lastObject;
  assert([drag[@"drag"] boolValue] && [drag[@"x"] intValue]==-1 &&
         [drag[@"y"] intValue]==ceil(view.bounds.size.height));
  assert([up[@"op"] isEqual:@"mouse"] && ![up[@"down"] boolValue] && !view.draggingPointer);
  [view mouseDragged:event];assert(b.pointer.lastObject==up);
  event.point=[view convertPoint:NSMakePoint(30,10) toView:nil];
  [view mouseDown:event];
  [NSNotificationCenter.defaultCenter postNotificationName:NSWindowDidResignKeyNotification object:shell];
  assert([b.pointer.lastObject[@"op"] isEqual:@"captureLost"] && !view.draggingPointer);
  [view mouseDown:event];[shell makeFirstResponder:nil];
  assert([b.pointer.lastObject[@"op"] isEqual:@"captureLost"] && !view.draggingPointer);
  [shell makeFirstResponder:view];
  LocalKey* key=[LocalKey new];key.destination=shell;
  assert([view performKeyEquivalent:key] && b.shortcuts==1 && b.mods==8);
  [view mouseDown:event];
  [shell close];assert(!view.draggingPointer && [b.pointer.lastObject[@"op"] isEqual:@"captureLost"]);
  assert(shell.retired && b.closes==1 && a.closes==0 && other.closes==0);
  assert(!((__bridge UiPluginShell*)second).retired);
  uipilot_panel_view_close(replacement);uipilot_cef_window_release(next);
  uipilot_panel_view_close(unrelated);uipilot_cef_window_release(second);testHide(fileno(temp));fclose(temp);
  puts("twoHiddenShells samePluginReused pinPreserved scopedShortcut explicitClose pointerCaptureAndHover");
} }
