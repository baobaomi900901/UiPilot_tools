// Replace only suspended-peer authorization at link time in this isolated test executable.
#include "smoke.h"
#include <stdio.h>
#include <string.h>
#include <unistd.h>
static bool allow,slow;
static unsigned calls;
static size_t first(const void* owner,const char* id,int fd,uint32_t ms,unsigned char* out,size_t cap) {
  (void)owner;(void)fd;
  if(!ms || cap!=UIP_LIVE_LIMIT || memcmp(id,"0123456789abcdef",16)) return 0;
  ++calls;out[0]='x';return 1;
}
bool uipilot_renderer_attest(pid_t pid,const char* p,const char* team,const char* hash) {
  (void)p;(void)team;(void)hash;
  if(slow) sleep(3);
  return allow && pid>1 && getpgid(pid)==pid;
}
int main(int argc,char** argv) {
  if(argc!=4)return 2;
  slow=!strcmp(argv[3],"slowpeer");
  allow=strcmp(argv[3],"reject")!=0 && strcmp(argv[3],"live-reject")!=0;
  uint32_t starts=0;
  if(!strncmp(argv[3],"live",4)) {
    int code=uipilot_renderer_smoke_live(argv[1],argv[2],"","",3,400,&starts,first,NULL);
    printf("%d %u %u\n",code,starts,calls);return 0;
  }
  int code=uipilot_renderer_smoke(argv[1],argv[2],"","",!strncmp(argv[3],"templates",9)?2:!strncmp(argv[3],"media",5),400,&starts);
  printf("%d %u\n",code,starts);
}
