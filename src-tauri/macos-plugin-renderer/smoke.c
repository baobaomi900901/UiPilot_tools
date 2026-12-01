#include "smoke.h"
#include <errno.h>
#include <fcntl.h>
#include <libproc.h>
#include <limits.h>
#include <signal.h>
#include <pthread.h>
#include <arpa/inet.h>
#include <poll.h>
#include <stdatomic.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static uint64_t millis(void) { return clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW)/1000000; }

// Security.framework is read-only here. A slow system call cannot resume the child
// or delay cancellation: its independent result buffer outlives the caller if needed.
struct identity_job {
  atomic_uint references;
  atomic_int verdict;
  pid_t pid;
  char *executable,*team,*hash;
};
static void release_job(struct identity_job* job) {
  if(atomic_fetch_sub(&job->references,1)==1) {
    free(job->executable);free(job->team);free(job->hash);free(job);
  }
}
static void* evaluate_identity(void* pointer) {
  struct identity_job* job=pointer;
  bool ok=uipilot_renderer_attest(job->pid,job->executable,job->team,job->hash);
  atomic_store(&job->verdict,ok?1:-1);
  release_job(job);
  return NULL;
}
static int authorize_before(pid_t pid,const char* executable,const char* team,const char* hash,uint64_t deadline) {
  struct identity_job* job=calloc(1,sizeof(*job));
  if(!job)return 2;
  job->pid=pid;job->executable=strdup(executable);job->team=strdup(team);job->hash=strdup(hash);
  atomic_init(&job->references,1);atomic_init(&job->verdict,0);
  if(!job->executable||!job->team||!job->hash) {release_job(job);return 2;}
  pthread_t thread;
  atomic_fetch_add(&job->references,1);
  if(pthread_create(&thread,NULL,evaluate_identity,job)) {release_job(job);release_job(job);return 2;}
  pthread_detach(thread);
  int verdict;
  while(!(verdict=atomic_load(&job->verdict)) && millis()<deadline) usleep(2000);
  release_job(job);
  return millis()>=deadline?3:(verdict==1?0:2);
}

// Inspect this specific group only. Keep the leader unreaped until the final check
// so its numeric PID cannot be recycled into an unrelated process group.
static bool alone(pid_t leader) {
  pid_t members[64];
  int bytes=proc_listpids(PROC_PGRP_ONLY,(uint32_t)leader,members,sizeof(members));
  if(bytes<=0 || bytes==(int)sizeof(members) || bytes%(int)sizeof(pid_t)) return false;
  for(int i=0;i<bytes/(int)sizeof(pid_t);i++) if(members[i]!=leader) return false;
  return true;
}

static bool exited(pid_t pid) {
  siginfo_t info={0};
  return !waitid(P_PID,(id_t)pid,&info,WEXITED|WNOWAIT|WNOHANG) && info.si_pid==pid &&
         (info.si_code==CLD_EXITED || info.si_code==CLD_KILLED || info.si_code==CLD_DUMPED);
}

static pid_t launch(const char* executable,const char* dir,int socket,unsigned mode,int pixel_fd) {
  char home[PATH_MAX+24],tmp[PATH_MAX+24],cf[PATH_MAX+24];
  if(strlen(dir)>=PATH_MAX) return -1;
  snprintf(home,sizeof(home),"HOME=%s",dir);
  snprintf(tmp,sizeof(tmp),"TMPDIR=%s",dir);
  snprintf(cf,sizeof(cf),"CFFIXED_USER_HOME=%s",dir);
  char* env[]={home,tmp,cf,"PATH=/usr/bin:/bin",NULL};
  char* argv[]={(char*)executable,mode==5?"--uipilot-internal-installed-window":mode==4?"--uipilot-internal-installed-panel":mode==3?"--uipilot-internal-templates-runtime":mode==2?"--uipilot-internal-templates":mode==1?"--uipilot-internal-media":"--uipilot-internal-blank",NULL};
  posix_spawn_file_actions_t actions;
  posix_spawnattr_t attr;
  if(posix_spawn_file_actions_init(&actions)) return -1;
  if(posix_spawnattr_init(&attr)) {posix_spawn_file_actions_destroy(&actions);return -1;}
  pid_t pid=-1;
  if(!posix_spawnattr_setflags(&attr,POSIX_SPAWN_CLOEXEC_DEFAULT|POSIX_SPAWN_START_SUSPENDED|POSIX_SPAWN_SETPGROUP) &&
     !posix_spawnattr_setpgroup(&attr,0) &&
     !posix_spawn_file_actions_addchdir_np(&actions,dir) &&
     !posix_spawn_file_actions_adddup2(&actions,socket,UIP_RENDER_FD) &&
     (pixel_fd<0 || !posix_spawn_file_actions_adddup2(&actions,pixel_fd,4)) &&
     !posix_spawn_file_actions_addopen(&actions,0,"/dev/null",O_RDONLY,0) &&
     !posix_spawn_file_actions_addopen(&actions,1,"/dev/null",O_WRONLY,0) &&
     !posix_spawn_file_actions_addopen(&actions,2,"/dev/null",O_WRONLY,0)) {
    if(posix_spawn(&pid,executable,&actions,&attr,argv,env)) pid=-1;
  }
  posix_spawnattr_destroy(&attr);
  posix_spawn_file_actions_destroy(&actions);
  return pid;
}

static bool ready_for_runtime(int fd,uint64_t until,const unsigned char* nonce,struct uip_live_ready* ready) {
  size_t used=0;
  while(used<sizeof(*ready) && millis()<until) {
    ssize_t n=recv(fd,(unsigned char*)ready+used,sizeof(*ready)-used,MSG_DONTWAIT);
    if(n>0) {used+=(size_t)n;continue;}
    if(n<0 && (errno==EAGAIN||errno==EWOULDBLOCK||errno==EINTR)) {usleep(2000);continue;}
    return false;
  }
  if(used!=sizeof(*ready) || memcmp(ready->tag,"UIREADY1",8) || memcmp(ready->nonce,nonce,UIP_NONCE_BYTES)) return false;
  for(size_t i=0;i<36;i++) {
    char c=ready->origin[i];
    if(i==8||i==13||i==18||i==23) {if(c!='-')return false;}
    else if(!((c>='a'&&c<='f')||(c>='0'&&c<='9')))return false;
  }
  for(size_t i=0;i<16;i++) {
    char c=ready->request[i];
    if(!((c>='a'&&c<='f')||(c>='0'&&c<='9')))return false;
  }
  struct pollfd peer={fd,POLLIN,0};
  return millis()<until && poll(&peer,1,0)==0;
}

int uipilot_renderer_smoke_live(const char* executable,const char* dir,const char* team,const char* hash,
                          unsigned mode,uint32_t timeout_ms,uint32_t* starts,uip_live_call runtime,const void* owner) {
  *starts=0;
  if(mode>3 || (mode==3 && !runtime)) return 1;
  int sockets[2], yes=1;
  if(socketpair(AF_UNIX,SOCK_STREAM,0,sockets)) return 1;
  if(setsockopt(sockets[0],SOL_SOCKET,SO_NOSIGPIPE,&yes,sizeof(yes))) {
    close(sockets[0]);close(sockets[1]);return 1;
  }
  uint64_t deadline=millis()+timeout_ms;
  struct uip_render_receipt expected={.tag=UIP_RECEIPT};
  _Static_assert(sizeof(UIP_RECEIPT)==sizeof(UIP_MEDIA_RECEIPT),"fixed receipt size");
  _Static_assert(sizeof(UIP_RECEIPT)==sizeof(UIP_TEMPLATES_RECEIPT),"fixed receipt size");
  if(mode==3) memcpy(expected.tag,UIP_LIVE_RECEIPT,sizeof(expected.tag));
  if(mode==2) memcpy(expected.tag,UIP_TEMPLATES_RECEIPT,sizeof(expected.tag));
  if(mode==1) memcpy(expected.tag,UIP_MEDIA_RECEIPT,sizeof(expected.tag));
  arc4random_buf(expected.nonce,sizeof(expected.nonce));
  pid_t pid=launch(executable,dir,sockets[1],mode,-1);
  close(sockets[1]);
  if(pid<1) {close(sockets[0]);return 1;}
  int result=1;
  bool normal=false,eof=false;
  size_t used=0;
  unsigned char bytes[sizeof(expected)+1];
  if(getpgid(pid)!=pid) {result=2;goto cleanup;}
  int auth=authorize_before(pid,executable,team,hash,deadline);
  if(auth) {result=auth;goto cleanup;}
  if(millis()>=deadline) {result=3;goto cleanup;}
  if(send(sockets[0],expected.nonce,sizeof(expected.nonce),MSG_DONTWAIT)!=(ssize_t)sizeof(expected.nonce) ||
     (mode!=3 && shutdown(sockets[0],SHUT_WR)) || kill(pid,SIGCONT)) goto cleanup;
  *starts=1;
  if(mode==3) {
    struct uip_live_ready ready={0};
    if(!ready_for_runtime(sockets[0],deadline,expected.nonce,&ready)) {result=millis()>=deadline?3:1;goto cleanup;}
    uint64_t now=millis();
    if(now>=deadline) {result=3;goto cleanup;}
    unsigned char output[UIP_LIVE_LIMIT];
    size_t count=runtime(owner,ready.request,sockets[0],(uint32_t)(deadline-now),output,sizeof(output));
    struct pollfd peer={sockets[0],POLLIN,0};
    if(!count || count>sizeof(output) || millis()>=deadline || poll(&peer,1,0)!=0) goto cleanup;
    uint32_t length=htonl((uint32_t)count);
    if(send(sockets[0],&ready,sizeof(ready),MSG_DONTWAIT)!=sizeof(ready) ||
       send(sockets[0],&length,sizeof(length),MSG_DONTWAIT)!=sizeof(length) ||
       send(sockets[0],output,count,MSG_DONTWAIT)!=(ssize_t)count || shutdown(sockets[0],SHUT_WR)) goto cleanup;
  }
  while(millis()<deadline) {
    if(!eof) {
      ssize_t n=recv(sockets[0],bytes+used,sizeof(bytes)-used,MSG_DONTWAIT);
      if(n>0) {
        used+=(size_t)n;
        if(used>sizeof(expected) || memcmp(bytes,&expected,used)) goto cleanup;
      } else if(n==0) {
        eof=true;
        if(used!=sizeof(expected)) goto cleanup;
      } else if(errno!=EAGAIN && errno!=EWOULDBLOCK && errno!=EINTR) goto cleanup;
    }
    if(eof && exited(pid) && alone(pid)) {normal=millis()<deadline;break;}
    usleep(5000);
  }
  result=normal?0:3;
cleanup:
  close(sockets[0]);
  if(!normal) {
    // POSIX_SPAWN_SETPGROUP creates the new private group atomically.
    // Darwin may return EPERM for a group containing only a zombie. The
    // observable exit/drain, not a second signal, proves cleanup.
    if(kill(-pid,SIGKILL)<0 && !exited(pid)) (void)kill(pid,SIGKILL);
    uint64_t cleanup_deadline=millis()+1000;
    while(millis()<cleanup_deadline && !(exited(pid)&&alone(pid))) usleep(5000);
    if(!(exited(pid)&&alone(pid))) result=4;
  }
  int status;
  pid_t reaped;
  int flags=exited(pid)?0:WNOHANG;
  do {reaped=waitpid(pid,&status,flags);} while(reaped<0 && errno==EINTR);
  if(reaped!=pid) return 4;
  if(!result && !(WIFEXITED(status)&&WEXITSTATUS(status)==0)) return 1;
  return result;
}

int uipilot_renderer_smoke(const char* exe,const char* dir,const char* team,const char* hash,
                          unsigned mode,uint32_t budget,uint32_t* starts) {
  return uipilot_renderer_smoke_live(exe,dir,team,hash,mode,budget,starts,NULL,NULL);
}

#ifdef UIPILOT_RUNTIME_LOCAL_QA
extern const char *uipilot_runtime_local_renderer_mismatch(pid_t, const char*);

#endif
#if defined(UIPILOT_RUNTIME_LOCAL_QA) || defined(UIPILOT_SIGNED_INSTALLED)
// Called on a blocking host worker. A successful caller owns both the socket
// and the unreaped group leader. No plugin code runs before the host transmits
// the mounted document following the browser's isolated blank-page handshake.
#ifdef UIPILOT_SIGNED_INSTALLED
bool uipilot_renderer_signed_document_current(pid_t leader, const char* executable, const char* team, const char* hash) {
  return leader > 1 && getpgid(leader) == leader && !exited(leader) &&
      authorize_before(leader, executable, team, hash, millis()+5000) == 0 && !exited(leader);
}
int uipilot_renderer_signed_document_start(const char* executable, const char* dir,
    int pixels, bool independent, pid_t* leader, const char* team, const char* hash) {
  const char* unused = NULL;
  const char** detail = &unused;
  if (!team || !hash || strlen(team) != 10 || strlen(hash) != 40) return -4;
#else
int uipilot_renderer_panel_start(const char* executable, const char* dir, int pixels, bool independent, pid_t* leader, const char **detail) {
#endif
  if (!detail) return -1;
  *detail = NULL;
  if (!leader || pixels<5) return -1;
  *leader = -1;
  // Fit a fully JSON-escaped, bounded panel SDK request in one nonblocking send.
  int channel[2], yes = 1, frame_buffer = 512 * 1024;
  if (socketpair(AF_UNIX, SOCK_STREAM, 0, channel)) return -1;
  if (setsockopt(channel[1], SOL_SOCKET, SO_SNDBUF, &frame_buffer, sizeof(frame_buffer)) ||
      setsockopt(channel[0], SOL_SOCKET, SO_RCVBUF, &frame_buffer, sizeof(frame_buffer)) ||
      setsockopt(channel[0], SOL_SOCKET, SO_NOSIGPIPE, &yes, sizeof(yes)) ||
      fcntl(channel[0], F_SETFD, FD_CLOEXEC) < 0) {
    close(channel[0]); close(channel[1]); return -1;
  }
  pid_t child = launch(executable, dir, channel[1], independent ? 5 : 4, pixels);
  close(channel[1]);
  if (child < 1) { close(channel[0]); return -2; }
  int failure;
  if (getpgid(child) != child) failure = -3;
#ifdef UIPILOT_SIGNED_INSTALLED
  else if (authorize_before(child, executable, team, hash, millis()+5000) != 0) failure = -4;
#else
  else if ((*detail = uipilot_runtime_local_renderer_mismatch(child, executable))) failure = -4;
#endif
  else if (kill(child, SIGCONT) != 0) failure = -5;
  else {
    *leader = child;
    return channel[0];
  }
  close(channel[0]);
  (void)kill(child, SIGKILL);
  while (waitpid(child, NULL, 0) < 0 && errno == EINTR) {}
  return failure;
}

// This function is the sole reaper for an admitted group. Keep its PID pinned
// until all descendants have gone. Never signal a PID supplied by the page.
int uipilot_renderer_panel_stop(pid_t child) {
  if (child <= 1 || getpgid(child) != child) return -1;
  (void)kill(-child, SIGKILL);
  uint64_t deadline = millis() + 1000;
  while (!(exited(child) && alone(child)) && millis() < deadline) usleep(2000);
  bool didExit = exited(child);
  bool isAlone = didExit && alone(child);
  int status;
  pid_t reaped;
  do { reaped = waitpid(child, &status, WNOHANG); } while (reaped < 0 && errno == EINTR);
  if (!didExit) return -2;
  if (!isAlone) return -3;
  return reaped == child ? 0 : -4;
}
#endif
