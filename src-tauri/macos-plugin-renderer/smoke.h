#pragma once
#include <stdbool.h>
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
