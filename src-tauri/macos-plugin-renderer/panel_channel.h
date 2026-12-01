#pragma once
// Private host/browser stream. Each frame is one length-prefixed object. Keep
// blocking reads off the CEF UI thread, and reject back-pressure instead of
// waiting on a peer in a CEF callback.
#import <Foundation/Foundation.h>
#include <arpa/inet.h>
#include <sys/socket.h>
#include <unistd.h>
#include <mutex>
#include <vector>

class PanelChannel {
  int fd_;
  std::mutex output_;
 public:
  explicit PanelChannel(int fd):fd_(fd) {}
  void retire() { shutdown(fd_,SHUT_RDWR); }
  bool sendObject(NSDictionary* value) {
    NSData* bytes=[NSJSONSerialization dataWithJSONObject:value options:0 error:nil];
    if (!bytes || !bytes.length || bytes.length>256*1024) return false;
    uint32_t size=htonl(uint32_t(bytes.length));
    struct iovec parts[]={{&size,sizeof(size)},{const_cast<void*>(bytes.bytes),bytes.length}};
    struct msghdr message={};
    message.msg_iov=parts;message.msg_iovlen=2;
    std::lock_guard lock(output_);
    if (sendmsg(fd_,&message,MSG_DONTWAIT)!=ssize_t(sizeof(size)+bytes.length)) {
      retire();return false;
    }
    return true;
  }
  NSDictionary* readObject() {
    uint32_t size=0;
    if(recv(fd_,&size,sizeof(size),MSG_WAITALL)!=sizeof(size)) return nil;
    size=ntohl(size);
    if (!size || size>8*1024*1024) return nil;
    NSMutableData* data=[NSMutableData dataWithLength:size];
    if(recv(fd_,data.mutableBytes,size,MSG_WAITALL)!=ssize_t(size)) return nil;
    id object=[NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
    return [object isKindOfClass:NSDictionary.class]?object:nil;
  }
};
