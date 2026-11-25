#pragma once
#include "templates_client.h"
#include "smoke.h"
#include <arpa/inet.h>
#include <sys/socket.h>

class SignedTemplatesFirstUpdate final : public TemplatesFirstUpdate {
  uip_live_ready ready_{};
 public:
  explicit SignedTemplatesFirstUpdate(const unsigned char* nonce) {
    memcpy(ready_.tag,"UIREADY1",8);
    memcpy(ready_.nonce,nonce,sizeof(ready_.nonce));
    std::string unique=NSUUID.UUID.UUIDString.lowercaseString.UTF8String;
    unique.erase(std::remove(unique.begin(),unique.end(),'-'),unique.end());
    memcpy(ready_.request,unique.data(),sizeof(ready_.request));
  }
  std::optional<std::string> begin() override {
    return "public-request-"+std::string(ready_.request,sizeof(ready_.request));
  }
  void revoke() override {shutdown(UIP_RENDER_FD,SHUT_RDWR);}
  void take(const std::string& origin,Deliver deliver) override {
    if(origin.size()!=sizeof(ready_.origin)) {deliver({});return;}
    memcpy(ready_.origin,origin.data(),origin.size());
    const auto ready=ready_;
    // Only the browser UI authorizes this edge. The blocking reply wait is off
    // that thread, so renderer termination can immediately invalidate the socket.
    if(send(UIP_RENDER_FD,&ready,sizeof(ready),MSG_DONTWAIT)!=sizeof(ready)) {deliver({});return;}
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED,0),^{
      uip_live_ready echoed{};
      uint32_t size=0;
      std::optional<std::string> result;
      if(recv(UIP_RENDER_FD,&echoed,sizeof(echoed),MSG_WAITALL)==sizeof(echoed) &&
         memcmp(&ready,&echoed,sizeof(ready))==0 &&
         recv(UIP_RENDER_FD,&size,sizeof(size),MSG_WAITALL)==sizeof(size) &&
         ntohl(size)>0 && ntohl(size)<=UIP_LIVE_LIMIT) {
        std::string value(ntohl(size),'\0');
        char extra;
        if(recv(UIP_RENDER_FD,value.data(),value.size(),MSG_WAITALL)==(ssize_t)value.size() &&
           recv(UIP_RENDER_FD,&extra,1,0)==0) result=std::move(value);
      }
      dispatch_async(dispatch_get_main_queue(),^{deliver(result);});
    });
  }
  std::string verifyScript() const override {
    return R"JS((()=>{const ok=!('webkit' in window) && !!window.uipilotPluginPanel &&
      document.documentElement.dataset.theme==='light' &&
      document.querySelector('#filter')?.textContent==='筛选：签名验收' &&
      document.querySelector('#list')?.textContent.includes('没有匹配模板') &&
      document.querySelectorAll('#list button').length===0;
      document.title=ok?'cef-sdk-checked':'cef-sdk-failed';})())JS";
  }
};
