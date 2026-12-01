#pragma once
#include "ime_view.h"
#include <poll.h>
#include <chrono>
#include <thread>

// NSView's unflipped Y axis is not an input coordinate. Convert an actual local
// NSPoint to the upper-left, 1x DIP coordinates reported by CEF.
static Interactive::Input clickAt(NSView* view, Interactive::Input event, const Interactive::Frame& frame) {
  NSPoint local = NSMakePoint(frame.x, view.bounds.size.height - frame.y);
  if (!NSPointInRect(local,view.bounds)) abort();
  event.x = int(local.x);
  event.y = int(view.bounds.size.height - local.y);
  return event;
}

static int interactiveView(NSView* view,uint64_t owner) {
  using namespace Interactive;
  using namespace std::chrono;
  Slot* slot=mapping();
  int fd=atoi(getenv("UIPILOT_QA_CONTROL"));
  int yes=1; if(setsockopt(fd,SOL_SOCKET,SO_NOSIGPIPE,&yes,sizeof(yes))) abort();
  uint32_t epoch=1, previousStage=0, count=0;
  uint64_t previous=0, input=0, first=0;
  bool slow=false, resized=false, clean=false, testedBlur=false;
  bool ime=getenv("UIPILOT_QA_IME")!=nullptr;
  NSWindow* nativeWindow=nil;
  LocalCompositionView* editor=nil;
  if (ime) {
    [NSApplication sharedApplication];
    [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
    nativeWindow=[[NSWindow alloc] initWithContentRect:view.bounds styleMask:NSWindowStyleMaskBorderless
                                               backing:NSBackingStoreBuffered defer:NO];
    nativeWindow.releasedWhenClosed=NO;
    nativeWindow.contentView=view;
    editor=[[LocalCompositionView alloc] initWithFrame:view.bounds];
    [view addSubview:editor];
    if(nativeWindow.visible || nativeWindow.keyWindow) abort();
  }
  auto deadline=steady_clock::now()+seconds(20);
  while(steady_clock::now()<deadline) {
    unsigned char retire=0;
    ssize_t n=recv(fd,&retire,1,MSG_DONTWAIT);
    if(!n) {clean=epoch==3;break;}
    if(n==1) {
      if(retire!=epoch || !previousStage) break;
      if(ime) {
        if(epoch==1 && (!editor.hasMarkedText || nativeWindow.firstResponder!=editor)) break;
        editor.deliver=nil;
        if(![nativeWindow makeFirstResponder:nil] || editor.hasMarkedText) break;
      }
      view.layer.contents=nil;
      if(!raster(view,false)) break;
      printf("interactive-retired-clear %u\n",epoch++);
      previousStage=0;
      continue;
    }
    if(errno!=EAGAIN && errno!=EWOULDBLOCK && errno!=EINTR) break;
    std::this_thread::sleep_for(milliseconds(6));
    if(!slot->acquire()) continue;
    Frame f=slot->frame;
    if(f.epoch>epoch || (f.epoch==epoch && f.sequence<previous)) {slot->release();break;}
    bool same=f.epoch==epoch && f.sequence>previous;
    bool valid=same && !slot->reserved && f.owner==owner && dimensions(f.width,f.height) && f.stride==4*f.width &&
               f.length==f.stride*f.height && f.length<=maxBytes && f.stage>=initial && f.stage<=(ime ? imeRetireReady : blurred) &&
               (epoch==1 || (epoch==2 && f.width==480 && f.stage==initial));
    std::vector<unsigned char> bytes;
    if(valid) bytes.assign(slot->data,slot->data+f.length);
    slot->release();
    if(!same) continue;
    if(!valid) break;
    if(ime && epoch==2 && !previousStage) {
      if(editor.deliver || nativeWindow.firstResponder==editor || editor.hasMarkedText ||
         editor.markedRange.location!=NSNotFound || editor.selectedRange.location!=NSNotFound) break;
    }
    [view setFrameSize:NSMakeSize(f.width,f.height)];
    bool painted;
    @autoreleasepool { painted=presentBytes(view,0,bytes); }
    if(!painted) continue; // wait for the first nonempty document paint
    if(ime && epoch==2 && !previousStage) puts("ime-next-view-without-prior-responder");
    previous=f.sequence;
    ++count;
    Input command{owner,0,epoch,f.width,f.height,0,0,0};
    auto emitPacket=[&](Input e, Composition c) {
      ImeInput packet{e,c};
      packet.input.sequence=++input;
      return send(fd,&packet,sizeof(packet),0)==sizeof(packet);
    };
    if(ime && epoch==1) {
      auto seq=&input;
      editor.deliver=^(uint32_t op,Composition c) {
        ImeInput packet{command,c};
        packet.input.event=op;packet.input.sequence=++*seq;
        if(send(fd,&packet,sizeof(packet),0)!=sizeof(packet)) abort();
      };
    }
    auto emit=[&](Input e) {
      if(ime) return emitPacket(e,{});
      e.sequence=++input;
      // A fragmented local IPC command must be reassembled by the sender.
      const char* data=reinterpret_cast<const char*>(&e);
      return send(fd,data,7,0)==7 && send(fd,data+7,sizeof(e)-7,0)==sizeof(e)-7;
    };
    if(epoch==1 && !slow) {
      puts("interactive-first-native-frame");fflush(stdout);
      first=f.sequence;slow=true;
      std::this_thread::sleep_for(milliseconds(260)); // do not read the mailbox
      continue;
    }
    if(epoch==1 && !resized) {
      if(f.sequence<=first+1) continue;
      printf("interactive-latest-frame-gap %llu\n",(unsigned long long)(f.sequence-first));
      auto wrong=command;wrong.owner^=1;wrong.event=resize;
      if(!emit(wrong)) break;
      wrong=command;wrong.epoch=2;wrong.event=resize;
      if(!emit(wrong)) break;
      command.event=resize;
      if(!emit(command)) break;
      resized=true;
    } else if(epoch==1 && f.stage==target && previousStage!=target) {
      if(f.width!=640 || f.height!=400) break;
      command.event=key; // no input focus yet
      if(!emit(command)) break;
      command.event=click;
      if(!emit(clickAt(view,command,f))) break;
      puts("interactive-local-click");
    } else if(epoch==1 && f.stage==keyboard && previousStage!=keyboard) {
      if(ime) {
        if(![nativeWindow makeFirstResponder:editor] || nativeWindow.firstResponder!=editor) break;
        [editor setMarkedText:@"中🙂文" selectedRange:NSMakeRange(2,0) replacementRange:NSMakeRange(NSNotFound,0)];
        if(editor.hasMarkedText) {fprintf(stderr,"bad-local-range\n");break;}
        NSEvent* event=[NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint modifierFlags:0
            timestamp:0 windowNumber:nativeWindow.windowNumber context:nil characters:@"n"
            charactersIgnoringModifiers:@"n" isARepeat:NO keyCode:45];
        [nativeWindow sendEvent:event];
        if(!editor.hasMarkedText || editor.markedRange.length!=4 || editor.selectedRange.length!=2) {fprintf(stderr,"missing-local-mark\n");break;}
      } else {
        command.event=testedBlur ? key : blur;
        if(!emit(command)) break;
      }
    } else if(ime && f.stage==imeRetireReady && previousStage!=imeRetireReady) {
      if(nativeWindow.firstResponder!=editor) break;
      [editor setMarkedText:@"中🙂文" selectedRange:NSMakeRange(4,0) replacementRange:NSMakeRange(NSNotFound,0)];
      if(!editor.hasMarkedText) break;
    } else if(ime && f.stage==imeMarked && previousStage!=imeMarked) {
      if(testedBlur) {
        auto old=command;old.event=commit;
        Composition stale;stale.id=1;stale.length=1;stale.units[0]=u'X';
        if(!emitPacket(old,stale)) break;
        Composition invalid;invalid.id=2;invalid.length=1;invalid.units[0]=0xd800;
        if(!emitPacket(old,invalid)) break;
        [editor insertText:[@"x" stringByPaddingToLength:25 withString:@"x" startingAtIndex:0] replacementRange:NSMakeRange(NSNotFound,0)];
        if(!editor.hasMarkedText) break;
        [editor insertText:@"晨间模板 🧪" replacementRange:NSMakeRange(NSNotFound,0)];
      } else {
        if(![nativeWindow makeFirstResponder:nil] || editor.hasMarkedText) break;
        command.event=blur;
        if(!emit(command)) break;
      }
    } else if(epoch==1 && f.stage==blurred && previousStage!=blurred) {
      command.event=key;
      if(!emit(command)) break;
      command.event=click;
      if(!emit(clickAt(view,command,f))) break;
      testedBlur=true;
    } else if((epoch==1 && f.stage==typed && previousStage!=typed) ||
              (epoch==2 && !previousStage)) {
      if(epoch==1) puts("interactive-original-focused-field-typed");
      if(ime && epoch==2) {
        auto stale=command;stale.epoch=1;stale.event=commit;
        Composition c;c.id=3;c.length=1;c.units[0]=u'X';
        if(!emitPacket(stale,c)) break;
      }
      command.event=finish;
      if(!emit(command)) break;
    }
    previousStage=f.stage;
  }
  editor.deliver=nil;
  [nativeWindow close];
  view.layer.contents=nil;
  bool blank=raster(view,false);
  [CATransaction commit];
  if(blank) puts("interactive-closed-clear");
  return clean && count>=5 && blank ? 0 : 3;
}
