#pragma once
#include <stdint.h>
#include <stddef.h>
#include <stdbool.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <string.h>

enum { UIP_PANEL_MAX_W=2048, UIP_PANEL_MAX_H=1536, UIP_PANEL_PIXEL_FD=4 };
typedef struct {
  uint32_t busy, reserved;
  uint64_t sequence;
  uint32_t width,height;
  unsigned char bytes[UIP_PANEL_MAX_W*UIP_PANEL_MAX_H*4];
} ui_panel_pixels;
static_assert(__atomic_always_lock_free(sizeof(uint32_t),0),"shared frame lock must be lock-free");

static inline bool ui_panel_dimensions(uint32_t width,uint32_t height) {
  return width>0 && height>0 && width<=UIP_PANEL_MAX_W && height<=UIP_PANEL_MAX_H;
}
static inline ui_panel_pixels* ui_panel_mapping(int fd) {
  struct stat st;
  if(fstat(fd,&st) || !S_ISREG(st.st_mode) || st.st_size!=sizeof(ui_panel_pixels)) return 0;
  void* p=mmap(0,sizeof(ui_panel_pixels),PROT_READ|PROT_WRITE,MAP_SHARED,fd,0);
  return p==MAP_FAILED?0:(ui_panel_pixels*)p;
}
static inline bool ui_panel_paint(ui_panel_pixels* slot,uint32_t w,uint32_t h,const void* pixels) {
  if(!slot || !pixels || !ui_panel_dimensions(w,h) || __atomic_exchange_n(&slot->busy,1,__ATOMIC_ACQUIRE)) return false;
  bool valid=!slot->reserved && slot->sequence<UINT64_MAX;
  if(valid) {
    memcpy(slot->bytes,pixels,(size_t)w*h*4);
    slot->width=w;slot->height=h;++slot->sequence;
  }
  __atomic_store_n(&slot->busy,0,__ATOMIC_RELEASE);
  return valid;
}
