#pragma once
#include "ime_wire.h"
#include <array>
#include <cerrno>
#include <chrono>
#include <optional>

class InteractiveBrowser {
 public:
  Interactive::Slot* slot=nullptr;
  int fd=-1, width=480, height=320, x=0,y=0;
  bool ime=false; uint64_t activeComposition=0,lastComposition=0; Interactive::Composition received{};
  unsigned stage=0, wrongOwner=0, wrongEpoch=0, unfocusedKeys=0;
  uint64_t owner=0,published=0,inputSequence=0;
  bool focused=false, clicked=false, disconnected=false;
  void start() {
    const char* arg=getenv("UIPILOT_QA_CONTROL");
    if(!arg) return;
    ime=getenv("UIPILOT_QA_IME")!=nullptr; unsetenv("UIPILOT_QA_IME");
    slot=Interactive::mapping();
    fd=atoi(arg);
    owner=strtoull(getenv("UIPILOT_QA_FRAME_OWNER"),nullptr,16);
    if(fd<3 || !owner || fcntl(fd,F_SETFD,FD_CLOEXEC)<0 || fcntl(fd,F_SETFL,O_NONBLOCK)<0) abort();
    int yes=1;
    if(setsockopt(fd,SOL_SOCKET,SO_NOSIGPIPE,&yes,sizeof(yes))) abort();
    unsetenv("UIPILOT_QA_CONTROL"); unsetenv("UIPILOT_QA_FRAME_OWNER");
  }
  void publish(unsigned epoch,int w,int h,const void* data) {
    if(!stage || w!=width || h!=height || !Interactive::dimensions(w,h) || !slot->acquire()) return;
    unsigned stride=w*4, length=stride*h;
    slot->frame={owner,++published,epoch,unsigned(w),unsigned(h),stride,length,stage,x,y};
    memcpy(slot->data,data,length);
    slot->release();
  }
  std::optional<Interactive::Input> read() {
    size_t expected=ime?sizeof(Interactive::ImeInput):sizeof(Interactive::Input);
    auto n=recv(fd,partial.data()+used,expected-used,MSG_DONTWAIT);
    if(n<0 && (errno==EAGAIN||errno==EWOULDBLOCK||errno==EINTR)) return {};
    if(n<=0) {disconnected=true;return {};}
    used+=size_t(n);
    if(used!=expected)return {};
    Interactive::Input out;
    memcpy(&out,partial.data(),sizeof(out));
    if(ime) memcpy(&received,partial.data()+sizeof(out),sizeof(received));
    used=0;
    return out;
  }
  void retire(unsigned epoch) {
    stage=0; focused=false; clicked=false; width=480;height=320;
    unsigned char marker=epoch;
    if(send(fd,&marker,1,MSG_DONTWAIT)!=1) abort();
  }
 private:
  std::array<unsigned char,sizeof(Interactive::ImeInput)> partial{};
  size_t used=0;
};
