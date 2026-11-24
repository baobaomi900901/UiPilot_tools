// Replace only suspended-peer authorization at link time in this isolated test executable.
#include "smoke.h"
#include <stdio.h>
#include <string.h>
#include <unistd.h>
static bool allow,slow;
bool uipilot_renderer_attest(pid_t pid,const char* p,const char* team,const char* hash) {
  (void)p;(void)team;(void)hash;
  if(slow) sleep(3);
  return allow && pid>1 && getpgid(pid)==pid;
}
int main(int argc,char** argv) {
  if(argc!=4)return 2;
  slow=!strcmp(argv[3],"slowpeer");
  allow=strcmp(argv[3],"reject")!=0;
  uint32_t starts=0;
  int code=uipilot_renderer_smoke(argv[1],argv[2],"","",!strncmp(argv[3],"templates",9)?2:!strncmp(argv[3],"media",5),400,&starts);
  printf("%d %u\n",code,starts);
}
