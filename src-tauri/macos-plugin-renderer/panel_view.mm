#import <AppKit/AppKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#import <QuartzCore/QuartzCore.h>
#import <WebKit/WebKit.h>
#include "panel_pixels.h"
#include <cmath>

// All AppKit entry points are main-thread only. A unique pixel mapping belongs
// to this view until it is detached. The renderer cannot choose the NSWindow.
typedef bool (*PanelInput)(const void*, const uint8_t*,size_t);
@class UiInstalledPanelView;
@interface UiPluginShell : NSWindow <NSWindowDelegate>
@property(copy) NSString* subject;
@property(weak) UiInstalledPanelView* active;
@property NSUInteger reservations;
@property BOOL retired;
@property BOOL pinned;
@property BOOL presented;
@property(strong) NSButton* pin;
- (void)togglePin:(id)sender;
@end
@interface UiInstalledPanelView : NSView <NSTextInputClient> {
@public
  ui_panel_pixels* slot;
  uint64_t lastFrame;
  uint64_t timingRequest;
  PanelInput input;
  void (*releaseOwner)(const void*);
  const void* owner;
}
@property(strong) UiPluginShell* shell;
@property(strong) id closingObserver;
@property(strong) id blurObserver;
@property(strong) id keyObserver;
@property(strong) NSTrackingArea* pointerArea;
@property BOOL draggingPointer;
@property BOOL shareHidden;
@property(copy) NSString* mark;
@property NSRange selection;
@property(strong) NSTimer* poller;
@property(strong) NSOpenPanel* filePicker;
@property(strong) NSURL* selectedScope;
@end
static NSMapTable<NSString*,UiPluginShell*>* shells() {
  static NSMapTable* table=[NSMapTable strongToWeakObjectsMapTable];return table;
}
@implementation UiPluginShell
- (void)togglePin:(id)sender {
  self.pinned=!self.pinned;
  self.pin.title=self.pinned?@"取消固定":@"固定窗口";
  self.pin.toolTip=self.pinned?@"失焦时隐藏窗口":@"失焦时保留窗口";
}
- (void)windowDidResignKey:(NSNotification*)notice {
  __weak UiPluginShell* weak=self;
  dispatch_async(dispatch_get_main_queue(), ^{
    UiPluginShell* shell=weak;
    if(shell.presented && !shell.retired && !shell.pinned && !shell.keyWindow && !shell.attachedSheet)
      [shell orderOut:nil];
  });
}
- (void)windowWillClose:(NSNotification*)notice {
  self.retired=YES;
  if([shells() objectForKey:self.subject]==self) [shells() removeObjectForKey:self.subject];
}
@end
#ifdef UIPILOT_RUNTIME_LOCAL_QA
extern "C" bool uipilot_cef_smoke_painted(void*,bool);
static int windowTraceFd = STDERR_FILENO;
extern "C" void uipilot_cef_trace_output(int fd) { windowTraceFd = fd; }
static void traceContentFrame(UiInstalledPanelView* view) {
  if (!view->timingRequest || view.shell.active!=view || !view.shell.visible ||
      !uipilot_cef_smoke_painted((__bridge void*)view,false)) return;
  dprintf(windowTraceFd,"{\"windowTrace\":\"firstContentFrame\",\"request\":%llu,\"uptimeUs\":%llu}\n",
      (unsigned long long)view->timingRequest,(unsigned long long)(clock_gettime_nsec_np(CLOCK_UPTIME_RAW)/1000));
  view->timingRequest=0;
}
extern "C" void uipilot_cef_trace_visible(void* handle,uint64_t request) {
  UiInstalledPanelView* view=(__bridge UiInstalledPanelView*)handle;
  if (!request || !view || !NSThread.isMainThread || view.shell.active!=view || !view.shell.visible) return;
  dprintf(windowTraceFd,"{\"windowTrace\":\"windowVisible\",\"request\":%llu,\"uptimeUs\":%llu}\n",
      (unsigned long long)request,(unsigned long long)(clock_gettime_nsec_np(CLOCK_UPTIME_RAW)/1000));
  view->timingRequest=request;
  traceContentFrame(view);
}
#endif
@implementation UiInstalledPanelView
- (BOOL)isFlipped {return YES;}
- (BOOL)acceptsFirstResponder {return YES;}
- (void)displayLatest {
  if(!slot || __atomic_exchange_n(&slot->busy,1,__ATOMIC_ACQUIRE)) return;
  uint64_t sequence=slot->sequence;
  uint32_t w=slot->width,h=slot->height;
  NSData* data=nil;
  if(sequence>lastFrame && !slot->reserved && ui_panel_dimensions(w,h) &&
     w==ceil(self.bounds.size.width) && h==ceil(self.bounds.size.height))
    data=[NSData dataWithBytes:slot->bytes length:(size_t)w*h*4];
  __atomic_store_n(&slot->busy,0,__ATOMIC_RELEASE);
  if(!data) return;
  CGDataProviderRef provider=CGDataProviderCreateWithCFData((__bridge CFDataRef)data);
  CGColorSpaceRef space=CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
  CGImageRef image=CGImageCreate(w,h,8,32,w*4,space,kCGBitmapByteOrder32Little|kCGImageAlphaPremultipliedFirst,provider,NULL,false,kCGRenderingIntentDefault);
  CGColorSpaceRelease(space);CGDataProviderRelease(provider);
  if(image) { self.layer.contents=(__bridge id)image; CGImageRelease(image);lastFrame=sequence;
#ifdef UIPILOT_RUNTIME_LOCAL_QA
    if(timingRequest) traceContentFrame(self);
#endif
 }
}
- (BOOL)sendPointer:(NSDictionary*)packet {
  if(!input || self.hidden || !self.window) return NO;
  NSData* bytes=[NSJSONSerialization dataWithJSONObject:packet options:0 error:nil];
  return bytes && bytes.length<=8192 && input(owner,(const uint8_t*)bytes.bytes,bytes.length);
}
- (BOOL)send:(NSDictionary*)packet {
  return self.window.firstResponder==self && [self sendPointer:packet];
}
- (void)updateTrackingAreas {
  [super updateTrackingAreas];
  if(self.pointerArea) [self removeTrackingArea:self.pointerArea];
  self.pointerArea=[[NSTrackingArea alloc] initWithRect:NSZeroRect
      options:NSTrackingMouseMoved|NSTrackingMouseEnteredAndExited|NSTrackingInVisibleRect|NSTrackingActiveInKeyWindow
      owner:self userInfo:nil];
  [self addTrackingArea:self.pointerArea];
}
- (BOOL)localPoint:(NSEvent*)event point:(NSPoint*)point {
  if(!self.window || self.window!=event.window || self.hidden || NSIsEmptyRect(self.bounds)) return NO;
  NSPoint p=[self convertPoint:event.locationInWindow fromView:nil];
  if(!std::isfinite(p.x) || !std::isfinite(p.y)) return NO;
  // One logical point beyond an edge preserves an outside release without
  // conveying screen coordinates or the position of another application's view.
  point->x=floor(fmax(-1,fmin(p.x,ceil(self.bounds.size.width))));
  point->y=floor(fmax(-1,fmin(p.y,ceil(self.bounds.size.height))));
  return YES;
}
- (void)mouseDown:(NSEvent*)e {
  NSPoint p;
  if(self.draggingPointer || ![self localPoint:e point:&p] || !NSPointInRect(p,self.bounds) ||
      ![self.window makeFirstResponder:self]) return;
  self.draggingPointer=[self sendPointer:@{@"op":@"mouse",@"x":@((int)p.x),@"y":@((int)p.y),@"down":@YES}];
}
- (void)mouseUp:(NSEvent*)e {
  NSPoint p;
  if(!self.draggingPointer || !self.window || self.window!=e.window) return;
  if(![self localPoint:e point:&p]) { [self cancelPointer];return; }
  self.draggingPointer=NO;
  [self sendPointer:@{@"op":@"mouse",@"x":@((int)p.x),@"y":@((int)p.y),@"down":@NO}];
}
- (void)movePointer:(NSEvent*)e dragging:(BOOL)drag leave:(BOOL)leave {
  NSPoint p;
  if(drag!=self.draggingPointer || ![self localPoint:e point:&p] ||
      (!drag && !leave && !NSPointInRect(p,self.bounds))) return;
  [self sendPointer:@{@"op":@"move",@"x":@((int)p.x),@"y":@((int)p.y),@"drag":@(drag),@"leave":@(leave)}];
}
- (void)mouseDragged:(NSEvent*)e {[self movePointer:e dragging:YES leave:NO];}
- (void)mouseMoved:(NSEvent*)e {[self movePointer:e dragging:NO leave:NO];}
- (void)mouseExited:(NSEvent*)e {[self movePointer:e dragging:NO leave:YES];}
- (void)cancelPointer {
  if(!self.draggingPointer) return;
  self.draggingPointer=NO;
  [self sendPointer:@{@"op":@"captureLost"}];
}
- (void)scrollWheel:(NSEvent*)event {
  NSPoint p=[self convertPoint:event.locationInWindow fromView:nil];
  if(event.window!=self.window || !NSPointInRect(p,self.bounds)) return;
  double scale=event.hasPreciseScrollingDeltas?1:40;
  double dx=event.scrollingDeltaX*scale,dy=event.scrollingDeltaY*scale;
  if(!std::isfinite(dx) || !std::isfinite(dy)) return;
  [self sendPointer:@{@"op":@"wheel",@"x":@((int)p.x),@"y":@((int)p.y),
      @"dx":@(lround(fmax(-4096,fmin(4096,dx)))),@"dy":@(lround(fmax(-4096,fmin(4096,dy))))}];
}
- (BOOL)routeShortcut:(NSEvent*)event {
  if(event.window!=self.window || self.window.firstResponder!=self || self.hasMarkedText) return NO;
  NSEventModifierFlags flags=event.modifierFlags;
  NSString* chars=event.charactersIgnoringModifiers.uppercaseString;
  if(chars.length!=1) return NO;
  unichar c=[chars characterAtIndex:0];
  int key=0;
  if((flags&(NSEventModifierFlagControl|NSEventModifierFlagCommand)) && c>='A' && c<='Z') key=c;
  else if(c==0x19 || c=='\t') key=9;
  else if(c==27) key=27;
  if (!self.shell && key==27) {
    if (!self.window.isKeyWindow || self.window.attachedSheet || NSApp.modalWindow) return NO;
    if (event.isARepeat) return YES;
  }
  if (!self.shell && (key=='F' || key=='K') && (flags&NSEventModifierFlagCommand) &&
      !(flags&(NSEventModifierFlagControl|NSEventModifierFlagShift|NSEventModifierFlagOption))) {
    if (!self.window.isKeyWindow || self.window.attachedSheet || NSApp.modalWindow) return NO;
    if (event.isARepeat) return YES;
  }
  if(self.shell && (flags&NSEventModifierFlagCommand) && key=='T' &&
     !(flags&(NSEventModifierFlagShift|NSEventModifierFlagOption|NSEventModifierFlagControl))) {
    if(!event.isARepeat) [self.shell togglePin:self];return YES;
  }
  if(!key) return NO;
  int mods=((flags&NSEventModifierFlagShift)?1:0)|((flags&NSEventModifierFlagControl)?2:0)|
           ((flags&NSEventModifierFlagOption)?4:0)|((flags&NSEventModifierFlagCommand)?8:0);
  return [self send:@{@"op":@"shortcut",@"key":@(key),@"native":@(event.keyCode),@"mods":@(mods)}];
}
- (BOOL)performKeyEquivalent:(NSEvent*)event {
  return [self routeShortcut:event] || [super performKeyEquivalent:event];
}
- (void)keyDown:(NSEvent*)event {
  if([self routeShortcut:event]) return;
  if (!self.hasMarkedText && self.window && event.window==self.window &&
      self.window.firstResponder==self && !self.window.attachedSheet) {
    int key=0;
    if (!self.shell && (event.keyCode==36 || event.keyCode==76) &&
        !(event.modifierFlags & (NSEventModifierFlagCommand|NSEventModifierFlagOption|NSEventModifierFlagControl|NSEventModifierFlagShift))) {
      [self send:@{@"op":@"key",@"key":@13,@"repeat":@(event.isARepeat),@"contentEnter":@(self.window.isKeyWindow && !event.isARepeat)}];
      return;
    }
    switch(event.keyCode) {
      case 123:key=37;break; case 126:key=38;break;
      case 124:key=39;break; case 125:key=40;break;
    }
    if(key) {
      NSEventModifierFlags flags=event.modifierFlags;
      int mods=((flags&NSEventModifierFlagShift)?1:0)|((flags&NSEventModifierFlagControl)?2:0)|
               ((flags&NSEventModifierFlagOption)?4:0)|((flags&NSEventModifierFlagCommand)?8:0);
      [self send:@{@"op":@"shortcut",@"key":@(key),@"native":@(event.keyCode),@"mods":@(mods)}];
      return;
    }
  }
  if(event.window==self.window && self.window.firstResponder==self)
    [self interpretKeyEvents:@[event]];
}
- (BOOL)hasMarkedText {return self.mark.length!=0;}
- (NSRange)markedRange {return self.mark?NSMakeRange(0,self.mark.length):NSMakeRange(NSNotFound,0);}
- (NSRange)selectedRange {return self.selection;}
- (NSArray*)validAttributesForMarkedText {return @[];}
- (void)setMarkedText:(id)value selectedRange:(NSRange)range replacementRange:(NSRange)replacement {
  NSString* text=[value isKindOfClass:NSAttributedString.class]?[value string]:value;
  if(![text isKindOfClass:NSString.class] || text.length>1024 || replacement.location!=NSNotFound ||
     range.location>text.length || range.length>text.length-range.location) return;
  if(!text.length) {[self cancelMark];return;}
  if([self send:@{@"op":@"mark",@"text":text,@"start":@(range.location),@"end":@(NSMaxRange(range))}]) {
    self.mark=text;self.selection=range;
  }
}
- (void)insertText:(id)value replacementRange:(NSRange)replacement {
  NSString* text=[value isKindOfClass:NSAttributedString.class]?[value string]:value;
  if(replacement.location==NSNotFound && [text isKindOfClass:NSString.class] && text.length<=1024 &&
     [self send:@{@"op":@"insert",@"text":text}]) {self.mark=nil;self.selection=NSMakeRange(NSNotFound,0);}
}
- (void)cancelMark {
  if(self.mark) [self send:@{@"op":@"cancel"}];
  self.mark=nil;self.selection=NSMakeRange(NSNotFound,0);
}
- (void)unmarkText {
  if(self.mark) [self send:@{@"op":@"unmark"}];
  self.mark=nil;self.selection=NSMakeRange(NSNotFound,0);
}
- (void)loseContentFocus {
  [self cancelPointer];
  [self cancelMark];
  [self sendPointer:@{@"op":@"blur"}];
}
- (BOOL)becomeFirstResponder {
  if (![super becomeFirstResponder]) return NO;
  if (self.window.isKeyWindow) [self sendPointer:@{@"op":@"focus"}];
  return YES;
}
- (BOOL)resignFirstResponder {
  if (![super resignFirstResponder]) return NO;
  [self loseContentFocus];
  return YES;
}
- (void)doCommandBySelector:(SEL)selector {
  NSDictionary* names=@{@"deleteBackward:":@8,@"insertNewline:":@13,@"insertTab:":@9,@"moveLeft:":@37,@"moveRight:":@39,@"moveUp:":@38,@"moveDown:":@40};
  NSNumber* key=names[NSStringFromSelector(selector)];
  if(key) [self send:@{@"op":@"key",@"key":key}];
}
- (NSAttributedString*)attributedSubstringForProposedRange:(NSRange)range actualRange:(NSRangePointer)actual {return nil;}
- (NSUInteger)characterIndexForPoint:(NSPoint)point {return NSNotFound;}
- (NSRect)firstRectForCharacterRange:(NSRange)range actualRange:(NSRangePointer)actual {
  return [self.window convertRectToScreen:[self convertRect:NSMakeRect(0,self.bounds.size.height,1,1) toView:nil]];
}
@end

extern "C" void* uipilot_panel_view_open(void* handle,int fd,PanelInput input,const void* owner,void (*releaseOwner)(const void*)) {
  if(!NSThread.isMainThread || !handle || !input || !releaseOwner) return nullptr;
  NSWindow* window=(__bridge NSWindow*)handle;
  if(!window.contentView) return nullptr;
  ui_panel_pixels* slot=ui_panel_mapping(fd);
  if(!slot) return nullptr;
  UiInstalledPanelView* view=[[UiInstalledPanelView alloc] initWithFrame:NSZeroRect];
  view->releaseOwner=releaseOwner;view->slot=slot;view->input=input;view->owner=owner;view.wantsLayer=YES;view.hidden=YES;
  view.selection=NSMakeRange(NSNotFound,0);
  [window.contentView addSubview:view positioned:NSWindowAbove relativeTo:nil];
  __weak UiInstalledPanelView* weak=view;
  view.blurObserver=[NSNotificationCenter.defaultCenter addObserverForName:NSWindowDidResignKeyNotification
      object:window queue:nil usingBlock:^(NSNotification*){[weak loseContentFocus];}];
  view.keyObserver=[NSNotificationCenter.defaultCenter addObserverForName:NSWindowDidBecomeKeyNotification
      object:window queue:nil usingBlock:^(NSNotification*){
        UiInstalledPanelView* current=weak;
        if(current && current.window.firstResponder==current) [current sendPointer:@{@"op":@"focus"}];
      }];
  view.poller=[NSTimer timerWithTimeInterval:1.0/30 repeats:YES block:^(NSTimer*){[weak displayLatest];}];
  [NSRunLoop.mainRunLoop addTimer:view.poller forMode:NSRunLoopCommonModes];
  return (__bridge_retained void*)view;
}
extern "C" bool uipilot_panel_view_bounds(void* handle,double x,double y,double w,double h) {
  if(!NSThread.isMainThread || !handle || !std::isfinite(x+y+w+h) ||
     x<0 || y<0 || w<1 || h<1 || w>UIP_PANEL_MAX_W || h>UIP_PANEL_MAX_H) return false;
  UiInstalledPanelView* view=(__bridge UiInstalledPanelView*)handle;
  NSView* root=view.superview;
  if(!root) return false;
  NSRect r=NSMakeRect(x,root.isFlipped?y:root.bounds.size.height-y-h,w,h);
  if(!NSContainsRect(root.bounds,r)) return false;
  view.frame=r;view.hidden=view.shareHidden;return true;
}
extern "C" void uipilot_panel_view_share_hidden(void* handle,bool hidden) {
  if(!NSThread.isMainThread || !handle) return;
  UiInstalledPanelView* view=(__bridge UiInstalledPanelView*)handle;
  view.shareHidden=hidden;
  if(hidden) [view loseContentFocus];
  view.hidden=hidden || NSIsEmptyRect(view.frame);
}
// The plugin never receives a path. Only this view's attached system sheet
// can grant transient read access, which ends after the bounded native read.
extern "C" bool uipilot_cef_pick_text(void* handle,void* context,
    void (*complete)(void*,int32_t,const uint8_t*,size_t)) {
  if(!NSThread.isMainThread || !handle || !context || !complete) return false;
  UiInstalledPanelView* view=(__bridge UiInstalledPanelView*)handle;
  UiPluginShell* shell=view.shell;
  if(!shell || shell.active!=view || shell.retired || !shell.isVisible || !shell.isKeyWindow ||
     shell.attachedSheet || view.filePicker || !view->input) return false;
  NSOpenPanel* picker=[NSOpenPanel openPanel];
  picker.canChooseFiles=YES;picker.canChooseDirectories=NO;picker.allowsMultipleSelection=NO;
  picker.resolvesAliases=NO;picker.allowedContentTypes=@[UTTypePlainText,UTTypeJSON,UTTypeData];
  picker.prompt=@"导入";picker.title=@"选择文本文件";
  view.filePicker=picker;
  [picker beginSheetModalForWindow:shell completionHandler:^(NSModalResponse response) {
    view.filePicker=nil;
    if(view.shell!=shell || shell.active!=view || shell.retired || !view->input) {
      complete(context,-1,nullptr,0);return;
    }
    if(response==NSModalResponseCancel) { complete(context,0,nullptr,0);return; }
    NSURL* url=picker.URL;
    const char* path=response==NSModalResponseOK && url.isFileURL ? url.fileSystemRepresentation : nullptr;
    if(!path) { complete(context,-1,nullptr,0);return; }
    if([url startAccessingSecurityScopedResource]) view.selectedScope=url;
    complete(context,1,(const uint8_t*)path,strlen(path));
  }];
  return true;
}
#ifdef UIPILOT_RUNTIME_LOCAL_QA
extern "C" bool uipilot_cef_smoke_cancel_sheet(void* handle) {
  if(!NSThread.isMainThread || !handle) return false;
  UiInstalledPanelView* view=(__bridge UiInstalledPanelView*)handle;
  if(!view.filePicker || view.shell.active!=view || view.shell.attachedSheet!=view.filePicker) return false;
  [view.filePicker cancel:nil];return true;
}
#endif
extern "C" void uipilot_cef_finish_picker(void* handle,bool focus) {
  if(!NSThread.isMainThread || !handle) return;
  UiInstalledPanelView* view=(__bridge UiInstalledPanelView*)handle;
  [view.selectedScope stopAccessingSecurityScopedResource];view.selectedScope=nil;
  if(focus && view.shell.active==view && view.shell.visible && view->input)
    [view.shell makeFirstResponder:view];
}
extern "C" void uipilot_panel_view_close(void* handle) {
  if(!NSThread.isMainThread || !handle) return;
  UiInstalledPanelView* view=(__bridge_transfer UiInstalledPanelView*)handle;
  [view.filePicker cancel:nil];
  uipilot_cef_finish_picker(handle,false);
  [view cancelPointer];
  [NSNotificationCenter.defaultCenter removeObserver:view.blurObserver];
  view.blurObserver=nil;
  [NSNotificationCenter.defaultCenter removeObserver:view.keyObserver];
  view.keyObserver=nil;
  [view.poller invalidate];view.poller=nil;view->input=nullptr;
  if(view.closingObserver) { [NSNotificationCenter.defaultCenter removeObserver:view.closingObserver];view.closingObserver=nil; }
  UiPluginShell* shell=view.shell;view.shell=nil;
  if(view.window.firstResponder==view) [view.window makeFirstResponder:nil];
  view.layer.contents=nil;[view removeFromSuperview];
  if(shell.active==view) {
    shell.active=nil;
    if(!shell.retired && !shell.reservations) [shell close];
  }
  munmap(view->slot,sizeof(*view->slot));view->slot=nullptr;view->releaseOwner(view->owner);
}

extern "C" size_t uipilot_panel_view_mapping_size() {return sizeof(ui_panel_pixels);}

extern "C" void* uipilot_cef_window_reserve(const char* plugin,uint64_t generation) {
  if(!NSThread.isMainThread || !plugin || !generation) return nullptr;
  NSString* identifier=[NSString stringWithUTF8String:plugin];
  if(!identifier.length) return nullptr;
  NSString* subject=[NSString stringWithFormat:@"%@/%llu",identifier,generation];
  UiPluginShell* shell=[shells() objectForKey:subject];
  if(!shell || shell.retired) {
    shell=[[UiPluginShell alloc] initWithContentRect:NSMakeRect(0,0,600,420)
        styleMask:NSWindowStyleMaskTitled|NSWindowStyleMaskClosable|NSWindowStyleMaskMiniaturizable
        backing:NSBackingStoreBuffered defer:YES];
    shell.releasedWhenClosed=NO;shell.delegate=shell;shell.subject=subject;
    shell.pin=[NSButton buttonWithTitle:@"固定窗口" target:shell action:@selector(togglePin:)];
    shell.pin.toolTip=@"失焦时保留窗口";[shell.pin sizeToFit];
    NSTitlebarAccessoryViewController* accessory=[NSTitlebarAccessoryViewController new];
    accessory.layoutAttribute=NSLayoutAttributeRight;accessory.view=shell.pin;
    [shell addTitlebarAccessoryViewController:accessory];[shells() setObject:shell forKey:subject];
  }
  shell.reservations++;
  return (__bridge_retained void*)shell;
}
extern "C" void uipilot_cef_window_release(void* handle) {
  if(!NSThread.isMainThread || !handle) return;
  UiPluginShell* shell=(__bridge_transfer UiPluginShell*)handle;
  shell.reservations--;
  if(!shell.reservations && !shell.active && !shell.retired) [shell close];
}
extern "C" void* uipilot_cef_window_open(void* reservation,const char* title,int fd,PanelInput input,const void* owner,void (*releaseOwner)(const void*)) {
  if(!NSThread.isMainThread || !reservation || !title) return nullptr;
  UiPluginShell* shell=(__bridge UiPluginShell*)reservation;
  NSString* name=[NSString stringWithUTF8String:title];
  if(shell.retired || !name.length) return nullptr;
  shell.title=name;
  void* handle=uipilot_panel_view_open((__bridge void*)shell,fd,input,owner,releaseOwner);
  if(!handle) return nullptr;
  UiInstalledPanelView* view=(__bridge UiInstalledPanelView*)handle;
  shell.active=view;view.shell=shell;view.frame=shell.contentView.bounds;view.hidden=NO;
  __weak UiInstalledPanelView* weak=view;
  view.closingObserver=[NSNotificationCenter.defaultCenter addObserverForName:NSWindowWillCloseNotification object:shell queue:nil usingBlock:^(NSNotification*){
    UiInstalledPanelView* active=weak;
    if(!active || active.shell.active!=active || !active->input) return;
    [active cancelPointer];
    static const char signal[]="{\"op\":\"shellClosed\"}";
    active->input(active->owner,(const uint8_t*)signal,sizeof(signal)-1);
  }];
  return handle;
}
extern "C" bool uipilot_cef_window_present(void* handle) {
  if(!NSThread.isMainThread || !handle) return false;
  UiInstalledPanelView* view=(__bridge UiInstalledPanelView*)handle;
  if(!view.shell || !view.superview || !view->input) return false;
  if(view.shell.retired || view.shell.active!=view) return false;
  if(!view.shell.presented) [view.shell center];
  view.shell.presented=YES;[view.shell makeKeyAndOrderFront:nil];return view.shell.isVisible;
}

extern "C" bool uipilot_panel_view_focus(void* handle,void* target) {
  if(!NSThread.isMainThread || !handle) return false;
  UiInstalledPanelView* view=(__bridge UiInstalledPanelView*)handle;
  NSWindow* window=view.window;
  NSView* destination=target?(__bridge NSView*)target:view;
  return !view.hidden && window.isKeyWindow && !window.attachedSheet &&
         destination.window==window && [window makeFirstResponder:destination];
}

#ifdef UIPILOT_RUNTIME_LOCAL_QA
// Used only by the focused same-bundle LOCAL launcher smoke.
extern "C" bool uipilot_smoke_wk_key(void* target, unsigned short code) {
  if (!NSThread.isMainThread || !target) return false;
  WKWebView* web=(__bridge WKWebView*)target;
  NSWindow* window=web.window;
  NSResponder* responder=window.firstResponder;
  if (!window.keyWindow || window.attachedSheet || NSApp.modalWindow ||
      web.window!=window || ![responder isKindOfClass:NSView.class] ||
      ![(NSView*)responder isDescendantOf:web]) return false;
  unichar glyph;
  switch(code) {
    case 40:glyph='k';break;
    case 123:glyph=NSLeftArrowFunctionKey;break;
    case 124:glyph=NSRightArrowFunctionKey;break;
    case 125:glyph=NSDownArrowFunctionKey;break;
    case 126:glyph=NSUpArrowFunctionKey;break;
    default:return false;
  }
  NSString* characters=[NSString stringWithCharacters:&glyph length:1];
  const NSEventType types[] = {NSEventTypeKeyDown,NSEventTypeKeyUp};
  for (NSEventType type : types) {
    if (window.firstResponder!=responder) return false;
    NSEvent* event=[NSEvent keyEventWithType:type location:NSZeroPoint modifierFlags:(code==40?NSEventModifierFlagCommand:NSEventModifierFlagFunction)
        timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:window.windowNumber context:nil
        characters:characters charactersIgnoringModifiers:characters isARepeat:NO keyCode:code];
    if (type==NSEventTypeKeyDown) [responder keyDown:event]; else [responder keyUp:event];
  }
  return true;
}

extern "C" bool uipilot_cef_smoke_panel_key(void* handle, unsigned short code) {
  if (!NSThread.isMainThread || !handle || (code!=36 && code!=53)) return false;
  UiInstalledPanelView* panel=(__bridge UiInstalledPanelView*)handle;
  NSWindow* window=panel.window;
  if (!window.keyWindow || window.attachedSheet || NSApp.modalWindow || panel.hidden ||
      window.firstResponder!=panel || panel.hasMarkedText || panel.shell) return false;
  NSString* characters=code==36 ? @"\r" : @"\x1b";
  NSEvent* event=[NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint modifierFlags:0
      timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:window.windowNumber context:nil
      characters:characters charactersIgnoringModifiers:characters isARepeat:NO keyCode:code];
  [panel keyDown:event];
  return true;
}

extern "C" bool uipilot_cef_smoke_suffix_arrow(void* handle, void* target, bool right) {
  if (!NSThread.isMainThread || !handle || !target) return false;
  UiInstalledPanelView* panel=(__bridge UiInstalledPanelView*)handle;
  WKWebView* web=(__bridge WKWebView*)target;
  return !panel.hidden && panel.window==web.window && uipilot_smoke_wk_key(target,right?124:123);
}

#endif
// Only the trusted launcher WKWebView may deliver the host-owned hide event.
// The content process supplies neither script nor selector nor window identity.
extern "C" void uipilot_cef_panel_hide(void* handle,void* web,uint64_t epoch,bool commit,
    const void* replyContext,void (*reply)(const void*,bool)) {
  UiInstalledPanelView* view=(__bridge UiInstalledPanelView*)handle;
  WKWebView* launcher=(__bridge WKWebView*)web;
  if(!NSThread.isMainThread || !view || !view->input || view.hidden ||
     !view.window.isKeyWindow || view.window.attachedSheet || launcher.window!=view.window) {
    reply(replyContext,false);return;
  }
  NSString* check=@"const input=document.querySelector('input[id^=launcher-panel-suffix-]');"
      "if(!input || !input.isConnected || input.disabled || input.dataset.panelEpoch!==epoch)return false;";
  NSString* effect=commit?@"return !input.dispatchEvent(new Event('uipilot-panel-hide',{cancelable:true}));":@"return true;";
  [launcher callAsyncJavaScript:[check stringByAppendingString:effect] arguments:@{@"epoch":@(epoch).stringValue}
      inFrame:nil inContentWorld:WKContentWorld.pageWorld completionHandler:^(id result,NSError* error) {
    reply(replyContext,!error && [result isEqual:@YES]);
  }];
}

#ifdef UIPILOT_RUNTIME_LOCAL_QA
extern "C" uint32_t uipilot_cef_view_paint_state(void* handle) {
  if (!handle || !NSThread.isMainThread) return 0;
  UiInstalledPanelView* view=(__bridge UiInstalledPanelView*)handle;
  uint32_t bits=1 | (!view.hidden ? 2 : 0) | (view->lastFrame ? 4 : 0) | (view.layer.contents ? 8 : 0);
  auto* slot=view->slot;
  if (slot && !__atomic_exchange_n(&slot->busy,1,__ATOMIC_ACQUIRE)) {
    if (slot->sequence) bits |= 16;
    if (slot->width==ceil(view.bounds.size.width) && slot->height==ceil(view.bounds.size.height)) bits |= 32;
    __atomic_store_n(&slot->busy,0,__ATOMIC_RELEASE);
  }
  return bits;
}
extern "C" bool uipilot_cef_smoke_painted(void* handle, bool panelTheme) {
  if(!handle || !NSThread.isMainThread) return false;
  UiInstalledPanelView* view=(__bridge UiInstalledPanelView*)handle;
  if(view.hidden || !view->lastFrame || !view.layer.contents) return false;
  CGImageRef image=(__bridge CGImageRef)view.layer.contents;
  CFDataRef data=CGDataProviderCopyData(CGImageGetDataProvider(image));
  if(!data) return false;
  const UInt8* bytes=CFDataGetBytePtr(data);
  CFIndex length=CFDataGetLength(data);
  bool varied=false;
  for(CFIndex i=4;i+3<length;i+=4) {
    if(bytes[i+3] && memcmp(bytes,bytes+i,4)) {varied=true;break;}
  }
  if (panelTheme && varied) {
    const UInt8 light[] = {248,247,247,255};
    const UInt8 dark[] = {10,8,7,255};
    varied = !memcmp(bytes, light, 4) || !memcmp(bytes, dark, 4);
  }
  CFRelease(data);return varied;
}

extern "C" uintptr_t uipilot_cef_smoke_visible_window(void* handle, bool close) {
  if (!handle || !NSThread.isMainThread) return 0;
  UiInstalledPanelView* view=(__bridge UiInstalledPanelView*)handle;
  UiPluginShell* shell=view.shell;
  if (!shell.visible || !shell.presented || shell.retired || shell.active!=view) return 0;
  if (close) {
    [[shell standardWindowButton:NSWindowCloseButton] performClick:nil];
    if (!shell.retired) return 0;
  }
  return reinterpret_cast<uintptr_t>((__bridge void*)shell);
}
#endif
