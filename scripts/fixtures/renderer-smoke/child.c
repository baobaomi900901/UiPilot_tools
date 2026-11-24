// Synthetic child only; this file is not part of Cargo or either signed bundle.
#include "smoke.h"
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

int main(int argc,char** argv) {
  if(argc!=2||(strcmp(argv[1],"--uipilot-internal-templates")&&strcmp(argv[1],"--uipilot-internal-media")&&strcmp(argv[1],"--uipilot-internal-blank"))||getpid()!=getpgrp()||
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
