#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <sys/types.h>
#define UIP_RENDER_FD 3
#define UIP_NONCE_BYTES 16
#define UIP_TEMPLATES_RECEIPT "UIP-OSR-TEMPL01"
#define UIP_MEDIA_RECEIPT "UIP-OSR-MEDIA01"
#define UIP_RECEIPT "UIP-OSR-CLOSED1"
struct uip_render_receipt { char tag[sizeof(UIP_RECEIPT)-1]; unsigned char nonce[UIP_NONCE_BYTES]; };
#ifdef __cplusplus
extern "C" {
#endif
bool uipilot_renderer_attest(pid_t, const char*, const char*, const char*);
int uipilot_renderer_smoke(const char*,const char*,const char*,const char*,unsigned,uint32_t,uint32_t*);
#ifdef __cplusplus
}
#endif

#define UIP_LIVE_RECEIPT "UIP-OSR-RUNVM01"
#define UIP_LIVE_LIMIT 1024
struct uip_live_ready {
  char tag[8];
  unsigned char nonce[UIP_NONCE_BYTES];
  char origin[36];
  char request[16];
};
typedef size_t (*uip_live_call)(const void*, const char*, int, uint32_t, unsigned char*, size_t);
#ifdef __cplusplus
extern "C" {
#endif
int uipilot_renderer_smoke_live(const char*,const char*,const char*,const char*,unsigned,uint32_t,uint32_t*,uip_live_call,const void*);
#ifdef __cplusplus
}
#endif
