#pragma once
#include <cstdint>
#include <cstring>
#include <cstdlib>
#include <fcntl.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <unistd.h>

namespace Interactive {
constexpr uint32_t maxBytes = 640*400*4;
enum Stage : uint32_t { initial=1, target, keyboard, typed, blurred };
enum Event : uint32_t { resize=1, click, key, finish, blur };
struct Frame {
  uint64_t owner, sequence;
  uint32_t epoch, width, height, stride, length, stage;
  int32_t x,y;
};
struct Input {
  uint64_t owner, sequence;
  uint32_t epoch, width, height, event;
  int32_t x,y;
};
struct Slot {
  uint32_t locked, reserved;
  Frame frame;
  unsigned char data[maxBytes];
  bool acquire() { return !__atomic_exchange_n(&locked,1,__ATOMIC_ACQUIRE); }
  void release() { __atomic_store_n(&locked,0,__ATOMIC_RELEASE); }
};
static_assert(sizeof(Slot)==8+48+maxBytes);
static_assert(sizeof(Input)==40 && sizeof(Frame)==48 && __atomic_always_lock_free(sizeof(uint32_t),nullptr));
inline bool dimensions(unsigned w,unsigned h) {return (w==480&&h==320)||(w==640&&h==400);}
inline Slot* mapping() {
  const char* arg=getenv("UIPILOT_QA_SLOT");
  int fd=arg?atoi(arg):-1;
  struct stat st{};
  if(fd<3||fstat(fd,&st)||!S_ISREG(st.st_mode)||st.st_size!=sizeof(Slot)) abort();
  void* p=mmap(nullptr,sizeof(Slot),PROT_READ|PROT_WRITE,MAP_SHARED,fd,0);
  close(fd);
  unsetenv("UIPILOT_QA_SLOT");
  if(p==MAP_FAILED) abort();
  return static_cast<Slot*>(p);
}
}
