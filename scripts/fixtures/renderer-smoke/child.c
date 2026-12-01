// Synthetic child only; this file is not part of Cargo or either signed bundle.
#include "smoke.h"
#include <errno.h>
#include <arpa/inet.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

int main(int argc,char** argv) {
  if(argc!=2||(strcmp(argv[1],"--uipilot-internal-templates-runtime")&&strcmp(argv[1],"--uipilot-internal-templates")&&strcmp(argv[1],"--uipilot-internal-media")&&strcmp(argv[1],"--uipilot-internal-blank"))||getpid()!=getpgrp()||
     getenv("UIP_TEST_PARENT_ONLY")||strcmp(getenv("HOME"),getenv("TMPDIR"))||
     strcmp(getenv("HOME"),getenv("CFFIXED_USER_HOME"))) return 8;
  FILE* ran=fopen("executed","wx");
  if(!ran) return 8;
  fclose(ran);
  FILE* control=fopen("scenario","r");char mode[24]={0};
  if(!control || !fgets(mode,sizeof(mode),control)) return 8;
  fclose(control);
  struct uip_render_receipt receipt={.tag=UIP_RECEIPT};
  if(!strcmp(mode,"templates")&&!strcmp(argv[1],"--uipilot-internal-templates")) memcpy(receipt.tag,UIP_TEMPLATES_RECEIPT,sizeof(receipt.tag));
  if(!strcmp(mode,"media")&&!strcmp(argv[1],"--uipilot-internal-media")) memcpy(receipt.tag,UIP_MEDIA_RECEIPT,sizeof(receipt.tag));
  if(recv(UIP_RENDER_FD,receipt.nonce,sizeof(receipt.nonce),MSG_WAITALL)!=sizeof(receipt.nonce)) return 8;
  if(!strncmp(mode,"live",4)) {
    if(strcmp(argv[1],"--uipilot-internal-templates-runtime")) return 8;
    struct uip_live_ready ready={.tag="UIREADY1",.origin="00000000-0000-0000-0000-000000000001",.request="0123456789abcdef"};
    memcpy(ready.nonce,receipt.nonce,sizeof(ready.nonce));
    if(!strcmp(mode,"live-wrong")) ready.nonce[1]^=1;
    if(!strcmp(mode,"live-origin")) ready.origin[1]='/';
    if(!strcmp(mode,"live-no-ready")) {for(;;) pause();}
    if(!strcmp(mode,"live-extra")) {
      unsigned char excess[sizeof(ready)+1]={0};
      memcpy(excess,&ready,sizeof(ready));
      write(UIP_RENDER_FD,excess,sizeof(excess));
    } else write(UIP_RENDER_FD,&ready,sizeof(ready));
    struct uip_live_ready echoed;
    uint32_t length;
    char output;
    if(recv(UIP_RENDER_FD,&echoed,sizeof(echoed),MSG_WAITALL)!=sizeof(echoed) || memcmp(&ready,&echoed,sizeof(ready)) ||
       recv(UIP_RENDER_FD,&length,sizeof(length),MSG_WAITALL)!=sizeof(length) || ntohl(length)!=1 ||
       recv(UIP_RENDER_FD,&output,1,MSG_WAITALL)!=1 || output!='x') return 8;
    memcpy(receipt.tag,UIP_LIVE_RECEIPT,sizeof(receipt.tag));
  }
  char extra;
  if(recv(UIP_RENDER_FD,&extra,1,0)) return 8;
  if(!strcmp(mode,"stall")) {for(;;) pause();}
  if(!strcmp(mode,"crash")) {raise(SIGKILL);return 8;}
  if(!strcmp(mode,"wrong")) receipt.nonce[0]^=1;
  if(!strcmp(mode,"partial")) {write(UIP_RENDER_FD,&receipt,5);return 0;}
  if(!strcmp(mode,"descendant")) {
    pid_t child=fork();
    if(child==0) {close(UIP_RENDER_FD);for(;;) pause();}
    FILE* marker=fopen("descendant","w");
    if(child<0||!marker)return 8;
    fprintf(marker,"%d",child);fclose(marker);
  }
  if(write(UIP_RENDER_FD,&receipt,4)!=4) return 8;
  usleep(10000);
  if(write(UIP_RENDER_FD,((char*)&receipt)+4,sizeof(receipt)-4)!=sizeof(receipt)-4)return 8;
  if(!strcmp(mode,"oversize")) write(UIP_RENDER_FD,"x",1);
  close(UIP_RENDER_FD);
  return !strcmp(mode,"nonzero")?4:0;
}
