#pragma once
#ifndef UIPILOT_SIGNED_INSTALLED
#include "notes_storage_smoke.h"
#include "workbench_smoke.h"
#endif
#include "panel_channel.h"
#include "panel_pixels.h"

// One browser process, one authenticated socket, one local Panel document.
// The initial blank page owns no package resources or Runtime capability.
class InstalledPanel final : public TemplatesClient {
  PanelChannel channel_;
  ui_panel_pixels* pixels_;
  unsigned width_=480,height_=320;
  bool leftDown_=false;
  bool mounted_=false;
  bool windowMode_;
  uint8_t sdkFlags_;
  uint64_t imageEpoch_;
  CefRefPtr<CefDictionaryValue> browserInfo(CefRefPtr<CefRequestContext> ctx) override {
    auto info=TemplatesClient::browserInfo(ctx);
    if(info && windowMode_) info->SetInt("windowFlags",sdkFlags_);
    if(info && !windowMode_) {
      info->SetInt("panelFlags",sdkFlags_);
      info->SetString("imageEpoch",std::to_string(imageEpoch_));
    }
    return info;
  }
  bool nativeFocused_=false;
  bool retiring_=false;
  int lastCall_=0;
  std::map<int,size_t> calls_;
  static void arrowKey(CefKeyEvent& key, int code) {
    const int nativeArrows[]={123,126,124,125};
    const char16_t glyphs[]={NSLeftArrowFunctionKey,NSUpArrowFunctionKey,NSRightArrowFunctionKey,NSDownArrowFunctionKey};
    key.native_key_code=nativeArrows[code-37];
    key.character=key.unmodified_character=glyphs[code-37];
  }
  static void editingKey(CefKeyEvent& key, int code) {
    switch (code) {
      case 8: key.native_key_code=51; key.character=0x7f; break;
      case 9: key.native_key_code=48; key.character='\t'; break;
      case 13: key.native_key_code=36; key.character='\r'; break;
      case 27: key.native_key_code=53; key.character=27; break;
      default: return;
    }
    key.unmodified_character=key.character;
  }
  void retire() {
    if(retiring_) return;
    retiring_=true;
    channel_.retire();
    if(browser_) finish(browser_,false);
  }
  void checkMedia() {
    CefRefPtr<InstalledPanel> self=this;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW,100*NSEC_PER_MSEC),dispatch_get_main_queue(),^{
      if(self->retiring_) return;
      if(!self->browser_ || !self->current(self->browser_)) {self->retire();return;}
      self->checkMedia();
    });
  }
  void readNext() {
    CefRefPtr<InstalledPanel> self=this;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED,0),^{
      @autoreleasepool {
        NSDictionary* packet=self->channel_.readObject();
        dispatch_async(dispatch_get_main_queue(),^{
          if(self->retiring_) return;
          if(!packet || !self->receive(packet)) {self->retire();return;}
          self->readNext();
        });
      }
    });
  }
  bool receive(NSDictionary* packet) {
    if(!browser_ || !current(browser_) || ![packet[@"origin"] isEqual:@(host_.c_str())]) return false;
    auto frame=browser_->GetMainFrame();
    if(!mounted_) {
      if(![packet[@"op"] isEqual:@"mount"] || packet.count!=3 || frame->GetURL()!="about:blank") return false;
      NSArray* rows=packet[@"resources"];
      if(![rows isKindOfClass:NSArray.class] || !rows.count || rows.count>256) return false;
      Assets assets;
      size_t total=0;
      for(id row in rows) {
        if(![row isKindOfClass:NSDictionary.class] || [row count]!=6 ||
           ![row[@"policy"] isEqual:@(kPolicy)] || ![row[@"cache"] isEqual:@"no-store"] ||
           ![row[@"options"] isEqual:@"nosniff"]) return false;
        NSString *path=row[@"path"],*mime=row[@"mime"],*encoded=row[@"content"];
        if(![path isKindOfClass:NSString.class] || !path.length || path.length>512 ||
           ![mime isKindOfClass:NSString.class] || ![encoded isKindOfClass:NSString.class]) return false;
        for(NSString* part in [path componentsSeparatedByString:@"/"])
          if(!part.length || [part isEqual:@"."] || [part isEqual:@".."]) return false;
        if([path rangeOfCharacterFromSet:[NSCharacterSet characterSetWithCharactersInString:@"\\?#:%"]].location!=NSNotFound) return false;
        if(![mime isEqual:@"text/html"] && ![mime isEqual:@"text/javascript"] && ![mime isEqual:@"text/css"]) return false;
        NSData* data=[[NSData alloc] initWithBase64EncodedString:encoded options:0];
        if(!data || (total+=data.length)>5*1024*1024) return false;
        if(!assets.emplace(path.UTF8String,Asset{mime.UTF8String,
            std::string(data.length?static_cast<const char*>(data.bytes):"",data.length)}).second) return false;
      }
      auto entry=assets.find(doc_->entry.substr(doc_->origin.size()));
      if(entry==assets.end() || entry->second.mime!="text/html") return false;
      {std::lock_guard lock(doc_->gate);doc_->assets.swap(assets);doc_->entryTicket=true;}
      mounted_=true;navigationIssued_=true;browser_->GetHost()->SetFocus(false);frame->LoadURL(target());return true;
    }
    if ([packet[@"op"] isEqual:@"focus"] && packet.count==2) {
      nativeFocused_=true;
      browser_->GetHost()->SetFocus(true);
      return true;
    }
    if ([packet[@"op"] isEqual:@"blur"] && packet.count==2) {
      nativeFocused_=false;
      auto host=browser_->GetHost();
      host->ImeCancelComposition();
      if(leftDown_) host->SendCaptureLostEvent();
      leftDown_=false;
      host->SetFocus(false);
      return true;
    }
    if(!page(browser_,frame)) return false;
    if([packet[@"op"] isEqual:@"resize"] && packet.count==4) {
      NSNumber *width=packet[@"width"], *height=packet[@"height"];
      if(![width isKindOfClass:NSNumber.class] || ![height isKindOfClass:NSNumber.class] ||
         !ui_panel_dimensions(width.unsignedIntValue,height.unsignedIntValue)) return false;
      width_=width.unsignedIntValue;height_=height.unsignedIntValue;
      browser_->GetHost()->WasResized();return true;
    }
    NSString* op=packet[@"op"];
    if([op isEqual:@"captureLost"] && packet.count==2) {
      if(leftDown_) browser_->GetHost()->SendCaptureLostEvent();
      leftDown_=false;
      return true;
    }
    if([op isEqual:@"mouse"] || [op isEqual:@"move"]) {
      bool moving=[op isEqual:@"move"];
      auto boolean=[](id value) {return value && CFGetTypeID((__bridge CFTypeRef)value)==CFBooleanGetTypeID();};
      auto coordinate=[](id value,int limit,int& result) {
        if(![value isKindOfClass:NSNumber.class] || CFGetTypeID((__bridge CFTypeRef)value)==CFBooleanGetTypeID()) return false;
        double d=[value doubleValue];
        if(!std::isfinite(d) || d!=floor(d) || d < -1 || d>limit) return false;
        result=(int)d;return true;
      };
      CefMouseEvent event;
      if(!coordinate(packet[@"x"],width_,event.x) || !coordinate(packet[@"y"],height_,event.y)) return false;
      bool inside=event.x>=0 && event.y>=0 && unsigned(event.x)<width_ && unsigned(event.y)<height_;
      auto host=browser_->GetHost();
      if(moving) {
        if(packet.count!=6 || !boolean(packet[@"drag"]) || !boolean(packet[@"leave"])) return false;
        bool drag=[packet[@"drag"] boolValue],leave=[packet[@"leave"] boolValue];
        if(drag!=leftDown_ || (drag && leave) || (!drag && !leave && !inside)) return false;
        event.modifiers=drag ? EVENTFLAG_LEFT_MOUSE_BUTTON : 0;
        host->SendMouseMoveEvent(event,leave);
      } else {
        if(packet.count!=5 || !boolean(packet[@"down"])) return false;
        bool down=[packet[@"down"] boolValue];
        if(down==leftDown_ || (down && !inside)) return false;
        leftDown_=down;
        event.modifiers=down ? EVENTFLAG_LEFT_MOUSE_BUTTON : 0;
        host->SendMouseClickEvent(event,MBT_LEFT,!down,1);
      }
      return true;
    }
    if([op isEqual:@"wheel"] && packet.count==6) {
      int x=[packet[@"x"] intValue],y=[packet[@"y"] intValue];
      int dx=[packet[@"dx"] intValue],dy=[packet[@"dy"] intValue];
      if(x<0 || y<0 || unsigned(x)>=width_ || unsigned(y)>=height_ ||
         dx < -4096 || dx>4096 || dy < -4096 || dy>4096) return false;
      CefMouseEvent event;event.x=x;event.y=y;
      browser_->GetHost()->SendMouseWheelEvent(event,dx,dy);return true;
    }
    if([op isEqual:@"shortcut"] && packet.count==5) {
      int code=[packet[@"key"] intValue],mods=[packet[@"mods"] intValue],native=[packet[@"native"] intValue];
      if((code!=9 && code!=27 && (code<37 || code>40) && (code<65 || code>90)) || mods<0 || mods>15 || native<0 || native>127) return false;
      CefKeyEvent key;key.windows_key_code=code;key.native_key_code=native;
      if(code>=37 && code<=40) {
        arrowKey(key,code);
        if(native!=key.native_key_code) return false;
      }
      editingKey(key,code);
      if(code >= 'A' && code <= 'Z') {
        key.unmodified_character = code + ('a' - 'A');
        key.character = mods & 1 ? code : key.unmodified_character;
      }
      key.modifiers=(mods&1?EVENTFLAG_SHIFT_DOWN:0)|(mods&2?EVENTFLAG_CONTROL_DOWN:0)|
                    (mods&4?EVENTFLAG_ALT_DOWN:0)|(mods&8?EVENTFLAG_COMMAND_DOWN:0);
      key.type=KEYEVENT_RAWKEYDOWN;browser_->GetHost()->SendKeyEvent(key);
      key.type=KEYEVENT_KEYUP;browser_->GetHost()->SendKeyEvent(key);return true;
    }
    if([op isEqual:@"cancel"] || [op isEqual:@"unmark"]) {
      if(packet.count!=2) return false;
      if([op isEqual:@"unmark"]) browser_->GetHost()->ImeFinishComposingText(false);
      else browser_->GetHost()->ImeCancelComposition();
      return true;
    }
    if([op isEqual:@"mark"] || [op isEqual:@"insert"]) {
      NSString* text=packet[@"text"];
      if(![text isKindOfClass:NSString.class] || text.length>1024) return false;
      std::u16string units(text.length,0);
      [text getCharacters:reinterpret_cast<unichar*>(units.data()) range:NSMakeRange(0,text.length)];
      CefString value(units);
      if([op isEqual:@"insert"]) {
        if(packet.count!=3) return false;
        browser_->GetHost()->ImeCommitText(value,CefRange::InvalidRange(),0);
      } else {
        unsigned start=[packet[@"start"] unsignedIntValue],end=[packet[@"end"] unsignedIntValue];
        if(packet.count!=5 || start>end || end>units.size() ||
           (start<units.size() && units[start]>=0xdc00 && units[start]<=0xdfff) ||
           (end<units.size() && units[end]>=0xdc00 && units[end]<=0xdfff)) return false;
        CefCompositionUnderline underline;underline.range=CefRange(0,units.size());
        browser_->GetHost()->ImeSetComposition(value,{underline},CefRange::InvalidRange(),CefRange(start,end));
      }
      return true;
    }
    if([op isEqual:@"key"] && (packet.count==3 || (packet.count==4 && [packet[@"repeat"] isKindOfClass:NSNumber.class]))) {
      int code=[packet[@"key"] intValue];
      if(code!=8 && code!=9 && code!=13 && (code<37 || code>40)) return false;
      CefKeyEvent key;key.windows_key_code=code;key.type=KEYEVENT_RAWKEYDOWN;
      if(code>=37 && code<=40) arrowKey(key,code);
      editingKey(key,code);
      if ([packet[@"repeat"] boolValue]) key.modifiers|=EVENTFLAG_IS_REPEAT;
      browser_->GetHost()->SendKeyEvent(key);
      key.type=KEYEVENT_KEYUP;browser_->GetHost()->SendKeyEvent(key);return true;
    }
    if([op isEqual:@"actions"] && !windowMode_ && packet.count==5) {
      NSString* source=packet[@"source"], *ticket=packet[@"ticket"], *epoch=packet[@"sessionEpoch"];
      if(![epoch isKindOfClass:NSString.class] || ![ticket isKindOfClass:NSString.class] || ticket.length>64 ||
         !([source isEqual:@"hostInput"] || [source isEqual:@"content"])) return false;
      NSDictionary* payload=@{@"source":source,@"ticket":ticket,@"sessionEpoch":epoch};
      NSData* bytes=[NSJSONSerialization dataWithJSONObject:payload options:0 error:nil];
      NSString* json=[[NSString alloc] initWithData:bytes encoding:NSUTF8StringEncoding];
      if(!json) return false;
      NSString* script=[NSString stringWithFormat:@"window.__UIPILOT_PLUGIN_PANEL_ACTIONS__?.(%@)",json];
      frame->ExecuteJavaScript(script.UTF8String,target(),0);return true;
    }
    if([op isEqual:@"speechState"] && !windowMode_ && (sdkFlags_&8) && packet.count==3) {
      NSDictionary* state=packet[@"state"];
      if(![state isKindOfClass:NSDictionary.class]) return false;
      NSDictionary* event=@{@"sessionEpoch":@(key_.c_str()),@"state":state};
      NSData* bytes=[NSJSONSerialization dataWithJSONObject:event options:0 error:nil];
      if(!bytes || bytes.length>2048) return false;
      NSString* json=[[NSString alloc] initWithData:bytes encoding:NSUTF8StringEncoding];
      NSString* script=[NSString stringWithFormat:@"window.__UIPILOT_PLUGIN_PANEL_SPEECH_STATE__?.(%@)",json];
      frame->ExecuteJavaScript(script.UTF8String,target(),0);return true;
    }
    if([op isEqual:@"imageChanged"] && !windowMode_ && packet.count==2) {
      frame->ExecuteJavaScript("window.__UIPILOT_PANEL_IMAGE__?.()",target(),0);return true;
    }
    if([op isEqual:@"historyChanged"] && !windowMode_ && packet.count==2) {
      frame->ExecuteJavaScript("window.__UIPILOT_PANEL_HISTORY_CHANGED__?.()",target(),0);return true;
    }
    if([op isEqual:@"keys"] && packet.count==3) {
      // AppKit responder transitions own DOM focus. Key delivery never acquires it.
      frame->ExecuteJavaScript("window.__UIPILOT_PANEL_KEYS__?.()",target(),0);return true;
    }
#ifndef UIPILOT_SIGNED_INSTALLED
    if (windowMode_ && sdkFlags_==3 && [op isEqual:@"smokeWorkbench"] && packet.count==3) {
      if ([packet[@"case"] isEqual:@"actions"]) frame->ExecuteJavaScript(kWorkbenchActions,target(),0);
      else if ([packet[@"case"] isEqual:@"import"]) frame->ExecuteJavaScript(kWorkbenchImport,target(),0);
      else return false;
      return true;
    }
    if ([op isEqual:@"smokeNotesStorage"] && packet.count==2) {
      frame->ExecuteJavaScript(windowMode_ ? kWindowStorageCheck : kNotesStorageCheck,target(),0);return true;
    }
    if(!windowMode_ && [op isEqual:@"smokeProviderDom"] && packet.count==3 &&
        packet[@"translate"] && CFGetTypeID((__bridge CFTypeRef)packet[@"translate"])==CFBooleanGetTypeID()) {
      const char* check=[packet[@"translate"] boolValue]
        ? "if(document.querySelector('#source-text')?.value==='QaShareEdited' && document.body.textContent.includes('有道翻译未授权')) window.uipilotPluginPanel.setStatus({message:'QaTranslateOriginalPrefillVisible'})"
        : "if(document.querySelector('#ocr-text')?.readOnly && document.querySelector('#ocr-status')?.textContent.includes('授权百度 OCR')) window.uipilotPluginPanel.setStatus({message:'QaOcrOriginalErrorVisible'})";
      frame->ExecuteJavaScript(check,target(),0);return true;
    }
    if(windowMode_ && [op isEqual:@"smokeTimerButton"] && packet.count==3) {
      NSString* button=packet[@"button"];
      if([button isEqual:@"shortStart"]) {
        frame->ExecuteJavaScript("window.uipilotPluginWindow.timer.start({durationMs:3000,completionMessage:'QaPomodoro'})",target(),0);
        return true;
      }
      if(![button isEqual:@"start"] && ![button isEqual:@"pause"] && ![button isEqual:@"reset"]) return false;
      NSString* click=[NSString stringWithFormat:@"document.getElementById('%@')?.click()",button];
      frame->ExecuteJavaScript(click.UTF8String,target(),0); return true;
    }
#endif
    if(windowMode_ && [op isEqual:@"timerChanged"] && packet.count==2) {
      frame->ExecuteJavaScript("window.__UIPILOT_WINDOW_TIMER_CHANGED__?.()",target(),0);return true;
    }
    if([packet[@"op"] isEqual:@"wake"] && packet.count==2) {
      frame->ExecuteJavaScript("window.__UIPILOT_PANEL_TAKE__?.()",target(),0);return true;
    }
    if(![packet[@"op"] isEqual:@"reply"] || packet.count!=5) return false;
    NSNumber* number=packet[@"id"];
    NSString* value=packet[@"value"];
    if(![number isKindOfClass:NSNumber.class] || ![value isKindOfClass:NSString.class] ||
       !packet[@"ok"] || CFGetTypeID((__bridge CFTypeRef)packet[@"ok"])!=CFBooleanGetTypeID() ||
       !calls_.contains(number.intValue) ||
       [value lengthOfBytesUsingEncoding:NSUTF8StringEncoding]>calls_.at(number.intValue) ||
       !calls_.erase(number.intValue)) return false;
    auto reply=CefProcessMessage::Create("qa.sdk.reply");
    auto args=reply->GetArgumentList();
    args->SetString(0,target());args->SetInt(1,number.intValue);args->SetBool(2,[packet[@"ok"] boolValue]);
    args->SetString(3,value.UTF8String);
    frame->SendProcessMessage(PID_RENDERER,reply);
    return true;
  }
 public:
  explicit InstalledPanel(std::string cache,bool independent,uint8_t flags,uint64_t imageEpoch):TemplatesClient(std::move(cache),std::make_unique<TemplatesFirstUpdate>(),Assets{},independent),channel_(UIP_RENDER_FD),pixels_(ui_panel_mapping(UIP_PANEL_PIXEL_FD)),windowMode_(independent),sdkFlags_(flags),imageEpoch_(imageEpoch) { close(UIP_PANEL_PIXEL_FD); }
#ifndef UIPILOT_SIGNED_INSTALLED
  void OnBeforeCommandLineProcessing(const CefString& processType, CefRefPtr<CefCommandLine> line) override {
    TemplatesClient::OnBeforeCommandLineProcessing(processType, line);
    if (!processType.empty()) return;
    // The local QA host authenticates the installed executable in place.
    // Chromium's updater clone hard-links it, changing metadata in the sealed bundle.
    std::string disabled = line->GetSwitchValue("disable-features").ToString();
    if (!disabled.empty()) disabled += ",";
    line->AppendSwitchWithValue("disable-features", disabled + "MacAppCodeSignClone");
  }
#endif
  ~InstalledPanel() override {if(pixels_) munmap(pixels_,sizeof(*pixels_));}
  void OnLoadEnd(CefRefPtr<CefBrowser> b,CefRefPtr<CefFrame> f,int) override {
    if(!pixels_ || !current(b) || !f->IsMain() || b->GetMainFrame()->GetIdentifier()!=f->GetIdentifier()) {retire();return;}
    if(f->GetURL()=="about:blank" && !started_) {
      started_=true;
      if(!channel_.sendObject(@{@"op":@"blank",@"origin":@(host_.c_str())})) {retire();return;}
      checkMedia();readNext();return;
    }
    if(mounted_ && page(b,f)) b->GetHost()->SetFocus(nativeFocused_);
    if(!mounted_ || !page(b,f) ||
       !channel_.sendObject(@{@"op":@"loaded",@"origin":@(host_.c_str())})) retire();
  }
  void OnTitleChange(CefRefPtr<CefBrowser>,const CefString&) override {}
  void GetViewRect(CefRefPtr<CefBrowser>,CefRect& rect) override {rect=CefRect(0,0,width_,height_);}
  void OnPaint(CefRefPtr<CefBrowser> b,PaintElementType type,const RectList&,const void* pixels,int w,int h) override {
    if(retiring_ || !mounted_ || type!=PET_VIEW) return;
    if(!current(b)) { retire();return; }
    if(page(b,b->GetMainFrame()) && w==int(width_) && h==int(height_))
      ui_panel_paint(pixels_,width_,height_,pixels);
  }
  bool OnProcessMessageReceived(CefRefPtr<CefBrowser> b,CefRefPtr<CefFrame> f,CefProcessId sender,CefRefPtr<CefProcessMessage> message) override {
    if(sender!=PID_RENDERER || message->GetName()!="qa.sdk.call") return false;
    auto args=message->GetArgumentList();
    if(!page(b,f) || args->GetSize()!=2 || args->GetType(0)!=VTYPE_INT || args->GetType(1)!=VTYPE_STRING) {retire();return true;}
    int id=args->GetInt(0);std::string wire=args->GetString(1);
    if(lastCall_==INT_MAX || id!=lastCall_+1 || calls_.size()>=8 ||
       !wire.starts_with(key_+"\n") || wire.size()>SdkWire::requestLimit(!windowMode_,wire,key_.size()+1)) {retire();return true;}
    auto body=wire.substr(key_.size()+1);
    calls_.emplace(id, SdkWire::replyLimit(!windowMode_, body));lastCall_=id;
    NSString* text=[[NSString alloc] initWithBytes:body.data() length:body.size() encoding:NSUTF8StringEncoding];
    if(!text || !channel_.sendObject(@{@"op":@"call",@"origin":@(host_.c_str()),@"id":@(id),@"body":text})) retire();
    return true;
  }
  void OnBeforeClose(CefRefPtr<CefBrowser> b) override {
    retiring_=true;channel_.retire();TemplatesClient::OnBeforeClose(b);
  }
 private:
  bool started_=false;
  IMPLEMENT_REFCOUNTING(InstalledPanel);
};
