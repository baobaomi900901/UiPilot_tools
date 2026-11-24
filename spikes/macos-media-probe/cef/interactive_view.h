#pragma once
#include "interactive_wire.h"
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
  auto deadline=steady_clock::now()+seconds(20);
  while(steady_clock::now()<deadline) {
    unsigned char retire=0;
    ssize_t n=recv(fd,&retire,1,MSG_DONTWAIT);
    if(!n) {clean=epoch==3;break;}
    if(n==1) {
      if(retire!=epoch || !previousStage) break;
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
               f.length==f.stride*f.height && f.length<=maxBytes && f.stage>=initial && f.stage<=blurred &&
               (epoch==1 || (epoch==2 && f.width==480 && f.stage==initial));
    std::vector<unsigned char> bytes;
    if(valid) bytes.assign(slot->data,slot->data+f.length);
    slot->release();
    if(!same) continue;
    if(!valid) break;
    [view setFrameSize:NSMakeSize(f.width,f.height)];
    bool painted;
    @autoreleasepool { painted=presentBytes(view,0,bytes); }
    if(!painted) continue; // wait for the first nonempty document paint
    previous=f.sequence;
    ++count;
    Input command{owner,0,epoch,f.width,f.height,0,0,0};
    auto emit=[&](Input e) {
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
      command.event=testedBlur ? key : blur;
      if(!emit(command)) break;
    } else if(epoch==1 && f.stage==blurred && previousStage!=blurred) {
      command.event=key;
      if(!emit(command)) break;
      command.event=click;
      if(!emit(clickAt(view,command,f))) break;
      testedBlur=true;
    } else if((epoch==1 && f.stage==typed && previousStage!=typed) ||
              (epoch==2 && !previousStage)) {
      if(epoch==1) puts("interactive-original-focused-field-typed");
      command.event=finish;
      if(!emit(command)) break;
    }
    previousStage=f.stage;
  }
  view.layer.contents=nil;
  bool blank=raster(view,false);
  [CATransaction commit];
  if(blank) puts("interactive-closed-clear");
  return clean && count>=5 && blank ? 0 : 3;
}
