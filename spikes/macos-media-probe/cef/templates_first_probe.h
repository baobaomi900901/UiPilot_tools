#pragma once
#include "templates_port.h"

// This adapter is linked only into the stand-alone CEF test application.
// The Rust process owns the document, evaluates the original Runtime and binds
// its generated request ID before the bridge asks for the first update.
class FirstEndpointProbe final : public TemplatesFirstUpdate {
  TemplatesEndpoint& native_;
  std::string fault_;
 public:
  FirstEndpointProbe(TemplatesEndpoint& native,std::string fault):native_(native),fault_(std::move(fault)) {}
  std::optional<std::string> begin() override {return native_.call(1,"open",fault_=="filtered"?"filtered":"");}
  std::optional<std::string> dispatch(unsigned step,const std::string& body) override {
    const char* ops[]={"keys.ready","ready","take","ack"};
    if(step>=4) return {};
    auto reply=native_.call(1,ops[step],body);
    if(!reply || step!=2) return reply;
    if(fault_=="missing") return {};
    NSData* bytes=[NSData dataWithBytes:reply->data() length:reply->size()];
    id dto=[NSJSONSerialization JSONObjectWithData:bytes options:NSJSONReadingMutableContainers error:nil];
    if(![dto isKindOfClass:NSMutableDictionary.class]) abort();
    NSString* filter=fault_=="filtered"?@"晨间 QA":@"";
    if(![dto[@"input"] isEqual:filter] || ![dto[@"data"][@"filter"] isEqual:filter] ||
       ![dto[@"data"][@"ok"] isEqual:@YES] || ![dto[@"data"][@"templates"] isEqual:@[]]) abort();
    if(fault_=="filtered" || fault_=="valid") return reply;
    if(fault_=="wrong-session") dto[@"sessionEpoch"]=@"2";
    else if(fault_=="wrong-request") dto[@"requestId"]=@"public-request-0000000000000000";
    else abort();
    NSData* altered=[NSJSONSerialization dataWithJSONObject:dto options:0 error:nil];
    if(!altered) abort();
    return std::string(static_cast<const char*>(altered.bytes),altered.length);
  }
  std::string verifyScript() const override {
    std::string script=R"JS(((filtered)=>{
      const ok=!('webkit' in window) && !!window.uipilotPluginPanel &&
          document.documentElement.dataset.theme===(filtered?'dark':'light') &&
          document.querySelector('#filter')?.textContent===(filtered?'筛选：晨间 QA':'全部已保存模板') &&
          document.querySelectorAll('#list button').length===0 &&
          document.querySelector('#list')?.textContent.includes(filtered?'没有匹配模板':'暂无模板') &&
          document.querySelector('#status')?.textContent.includes('按 Enter 筛选模板名称');
      document.title=ok?'cef-sdk-checked':'cef-sdk-failed';
    }))JS";
    return script+(fault_=="filtered"?"(true)":"(false)");
  }
};
