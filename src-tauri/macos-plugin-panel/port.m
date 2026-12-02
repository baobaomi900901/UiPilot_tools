#import <WebKit/WebKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#import "port.h"

// Installed only by the trusted Tauri setup for its main webview.
static __weak WKWebView *launcherView;
void uipilot_panel_bind_main_webview(void *view) {
    if (NSThread.isMainThread) launcherView=(__bridge WKWebView *)view;
}

static NSString *const scheme = @"uipilot-panel";

static NSString *const policy = @"default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src data:; connect-src 'none'; media-src 'none'; object-src 'none'; frame-src 'none'; worker-src 'none'; base-uri 'none'; form-action 'none'";

@interface UIPanelReply : NSObject
@property(nonatomic, strong) NSData *data;
@property(nonatomic) uint32_t mime;
@property(nonatomic) NSUInteger limit;
@end
@implementation UIPanelReply
@end
static NSUInteger windowReplyLimit(uint32_t operation) {
    switch (operation) {
        // A legal control byte can expand to six ASCII bytes in JSON. Include
        // the macOS UTF-8 filename and the fixed success/error envelope.
        case UI_WINDOW_TIMER: return 4096;
        case UI_WINDOW_FILE: return 6 * (8192 + 1024) + 256;
        case UI_PANEL_STORAGE:
        case UI_WINDOW_STORAGE: return 5 * 1024 * 1024 + 8192;
        case UI_WINDOW_ACTION: return 65792 + 4096;
        default: return 0;
    }
}
static void receive(void *context, uint32_t mime, const uint8_t *bytes, size_t size) {
    UIPanelReply *reply = (__bridge UIPanelReply *)context;
    if (reply.data || !bytes || size > (reply.limit ?: 2 * 1024 * 1024)) return;
    reply.data = [NSData dataWithBytes:bytes length:size];
    reply.mime = mime;
}

@interface UIPanelPort : NSObject <NSWindowDelegate, WKNavigationDelegate, WKURLSchemeHandler, WKScriptMessageHandlerWithReply>
@property(nonatomic, strong) WKWebView *view;
@property(nonatomic,strong) id enterMonitor;
@property(nonatomic, copy) NSString *channel;
@property(nonatomic, copy) NSString *urlScheme;
@property(nonatomic) BOOL independent;
@property(nonatomic, strong) NSOpenPanel *filePicker;
@property(nonatomic, strong) NSWindow *windowShell;
@property(nonatomic, copy) NSString *windowTitle;
@property(nonatomic, strong) NSURL *selectedScope;
@property(nonatomic, strong) WKUserContentController *controller;
@property(nonatomic, strong) NSURL *entry;
@property(nonatomic, copy) NSString *keyPrefix;
@property(nonatomic, copy) NSString *bootstrap;
@property(nonatomic, strong) WKNavigation *navigation;
@property(nonatomic) void *context;
@property(nonatomic) UiPanelDispatch dispatch;
@property(nonatomic) UiPanelContextRef hold;
@property(nonatomic) UiPanelContextRef releaseContext;
@property(nonatomic) BOOL started;
@property(nonatomic) BOOL closed;
@property(nonatomic) BOOL committed;
@property(nonatomic) BOOL firstAction;
@property(nonatomic) BOOL sharingSnapshot;
@property(nonatomic) uint64_t lastHideTicket;
@property(nonatomic,copy) NSString *hideTicket;
@property(nonatomic) BOOL hideObserved;
@property(nonatomic) BOOL actionPending;
@property(nonatomic) BOOL sharePending;
@property(nonatomic, strong) NSAlert *shareChooser;
- (void)close;
@end
@implementation UIPanelPort
- (UIPanelReply *)call:(uint32_t)operation data:(NSData *)data {
    if (self.closed || !self.dispatch || !self.context) return nil;
    UIPanelReply *reply = [UIPanelReply new];
    return self.dispatch(self.context, operation, data.bytes, data.length, (__bridge void *)reply, receive) ? reply : nil;
}
- (BOOL)ownsContentFocus {
    NSWindow *window = self.view.window;
    NSResponder *responder = window.firstResponder;
    return !self.closed && !self.independent && self.committed && !self.view.hiddenOrHasHiddenAncestor &&
        window.isKeyWindow && !window.attachedSheet && [responder isKindOfClass:NSView.class] &&
        [(NSView *)responder isDescendantOf:self.view];
}
- (BOOL)matches:(NSURL *)url {
    return self.entry && [url.scheme isEqualToString:self.urlScheme] && [url.host isEqualToString:self.entry.host]
        && !url.user && !url.password && !url.port && !url.query && !url.fragment;
}
- (void)close {
    if (self.closed) return;
    self.closed = YES;
    if (self.enterMonitor) { [NSEvent removeMonitor:self.enterMonitor]; self.enterMonitor=nil; }
    if (self.shareChooser.window.sheetParent) [self.shareChooser.window.sheetParent endSheet:self.shareChooser.window returnCode:NSModalResponseCancel];
    if (self.dispatch && self.context) self.dispatch(self.context, UI_PANEL_CLOSE, NULL, 0, NULL, NULL);
    if (self.filePicker.sheetParent) [self.filePicker.sheetParent endSheet:self.filePicker returnCode:NSModalResponseCancel];
    [self.selectedScope stopAccessingSecurityScopedResource]; self.selectedScope=nil;
    self.windowShell.delegate=nil;
    [self.windowShell close];
    self.windowShell=nil;
    self.keyPrefix = nil;
    self.dispatch = NULL;
    self.context = NULL;
    [self.controller removeScriptMessageHandlerForName:self.channel contentWorld:WKContentWorld.pageWorld];
    [self.controller removeAllUserScripts];
    self.view.navigationDelegate = nil;
    [self.view stopLoading];
    self.view = nil;
    self.controller = nil;
    self.navigation = nil;
}
- (void)windowWillClose:(NSNotification *)note {
    if (note.object == self.windowShell) { self.windowShell.delegate=nil; self.windowShell=nil; [self close]; }
}
- (void)presentIndependentWindow {
    if (!self.independent || self.closed || self.windowShell || ![self call:UI_WINDOW_CURRENT data:nil]) return;
    NSWindow *shell=[[NSWindow alloc] initWithContentRect:NSMakeRect(0,0,860,600)
        styleMask:NSWindowStyleMaskTitled|NSWindowStyleMaskClosable|NSWindowStyleMaskMiniaturizable|NSWindowStyleMaskResizable
        backing:NSBackingStoreBuffered defer:NO];
    shell.releasedWhenClosed=NO;
    shell.title=self.windowTitle;
    shell.contentView=self.view;
    shell.delegate=self;
    self.windowShell=shell;
    [shell center];
    [shell makeKeyAndOrderFront:nil];
}
- (void)hostControl:(NSString *)body answer:(void (^)(id,NSString *))reply {
    BOOL focus=[body isEqual:@"host.focus"], admit=[body isEqual:@"host.hide.admit"];
    BOOL observe=[body hasPrefix:@"host.hide.observed\n"], commit=[body hasPrefix:@"host.hide.commit\n"];
    if (!focus && !admit && !observe && !commit) { reply(nil,@"invalidMessage"); return; }
    UIPanelReply *scope=[self call:UI_PANEL_HOST_EPOCH data:nil];
    NSString *epoch=scope.data ? [[NSString alloc] initWithData:scope.data encoding:NSUTF8StringEncoding] : nil;
    if (!epoch) { reply(@"null",nil); return; }
    if (observe || commit) {
        NSString *ticket=[body substringFromIndex:(observe ? @"host.hide.observed\n" : @"host.hide.commit\n").length];
        if (![ticket isEqual:self.hideTicket]) { reply(@"null",nil); return; }
        if (observe) {
            if (!self.hideObserved) {
                self.hideObserved=YES;
                __weak UIPanelPort *owner=self;
                dispatch_after(dispatch_time(DISPATCH_TIME_NOW,500*NSEC_PER_MSEC),dispatch_get_main_queue(),^{
                    if ([owner.hideTicket isEqual:ticket]) [owner hostControl:[@"host.hide.commit\n" stringByAppendingString:ticket] answer:^(id v,NSString *e){}];
                });
            }
            reply(@"null",nil);return;
        }
        self.hideTicket=nil;
    }
    if (admit && self.hideTicket) { reply(@"null",nil);return; }
    WKWebView *main=launcherView;
    NSWindow *window=self.view.window;
    if (!main || main==self.view || !window.isKeyWindow || window.attachedSheet || main.window!=window) {
        reply(nil,@"windowFailed");return;
    }
    __block BOOL finished=NO;
    void (^answer)(id,NSString *)=^(id value,NSString *error){
        if (!finished) { finished=YES; reply(value,error); }
    };
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW,2*NSEC_PER_SEC),dispatch_get_main_queue(),^{
        if (![self call:UI_PANEL_HOST_EPOCH data:nil]) answer(@"null",nil); else answer(nil,@"windowFailed");
    });
    NSString *check=@"const input=document.querySelector('input[id^=launcher-panel-suffix-]');"
        "if (!input || input.disabled || input.dataset.panelEpoch!==epoch || !input.isConnected) return false;";
    [main callAsyncJavaScript:[check stringByAppendingString:@"return true;"] arguments:@{@"epoch":epoch} inFrame:nil inContentWorld:WKContentWorld.pageWorld completionHandler:^(id valid,NSError *err) {
        if (finished) return;
        if (![self call:UI_PANEL_HOST_EPOCH data:nil]) {answer(@"null",nil);return;}
        if (err || ![valid isEqual:@YES] || main.window!=window || self.view.window!=window || !window.isKeyWindow || window.attachedSheet) {
            answer(nil,@"windowFailed");return;
        }
        if (admit) {
            if (self.hideTicket) {answer(@"null",nil);return;}
            if (self.lastHideTicket==UINT64_MAX) {answer(nil,@"windowFailed");return;}
            self.lastHideTicket+=1;
            NSString *ticket=[@(self.lastHideTicket) stringValue];
            self.hideTicket=ticket;self.hideObserved=NO;
            __weak UIPanelPort *owner=self;
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW,30*NSEC_PER_SEC),dispatch_get_main_queue(),^{
                if (!owner.hideObserved && [owner.hideTicket isEqual:ticket]) owner.hideTicket=nil;
            });
            answer([NSString stringWithFormat:@"\"%@\"",ticket],nil);return;
        }
        if (focus && ![window makeFirstResponder:main]) {answer(nil,@"windowFailed");return;}
        NSString *effect=focus ? @"input.focus();return document.activeElement===input;"
            : @"return !input.dispatchEvent(new Event('uipilot-panel-hide',{cancelable:true}));";
        [main callAsyncJavaScript:[check stringByAppendingString:effect] arguments:@{@"epoch":epoch} inFrame:nil inContentWorld:WKContentWorld.pageWorld completionHandler:^(id done,NSError *error){
            if (![self call:UI_PANEL_HOST_EPOCH data:nil]) answer(@"null",nil);
            else if (!error && [done isEqual:@YES]) answer(@"true",nil); else answer(nil,@"windowFailed");
        }];
    }];
}
- (void)webView:(WKWebView *)view decidePolicyForNavigationAction:(WKNavigationAction *)action decisionHandler:(void (^)(WKNavigationActionPolicy))decide {
    BOOL allow = !self.closed && view == self.view && self.navigation && !self.firstAction
        && action.targetFrame.isMainFrame && [action.request.URL isEqual:self.entry]
        && [action.request.HTTPMethod isEqualToString:@"GET"];
    if (allow) self.firstAction = YES;
    decide(allow ? WKNavigationActionPolicyAllow : WKNavigationActionPolicyCancel);
}
- (void)webView:(WKWebView *)view didCommitNavigation:(WKNavigation *)navigation {
    if (self.closed || view != self.view || navigation != self.navigation || self.committed || ![view.URL isEqual:self.entry]) {
        [self close];
        return;
    }
    self.committed = YES;
}
- (void)webViewWebContentProcessDidTerminate:(WKWebView *)view { if (view == self.view) [self close]; }
- (void)webView:(WKWebView *)view didFailNavigation:(WKNavigation *)navigation withError:(NSError *)error {
    if (view == self.view && navigation == self.navigation) [self close];
}
- (void)webView:(WKWebView *)view didFailProvisionalNavigation:(WKNavigation *)navigation withError:(NSError *)error {
    if (view == self.view && navigation == self.navigation) [self close];
}
- (void)webView:(WKWebView *)view startURLSchemeTask:(id<WKURLSchemeTask>)task {
    NSURLRequest *request = task.request;
    UIPanelReply *reply = nil;
    if (view == self.view && [self matches:request.URL] && [request.HTTPMethod isEqualToString:@"GET"]) {
        NSString *path = [NSURLComponents componentsWithURL:request.URL resolvingAgainstBaseURL:NO].percentEncodedPath.stringByRemovingPercentEncoding;
        if ([path hasPrefix:@"/"] && path.length <= 241)
            reply = [self call:UI_PANEL_RESOURCE data:[[path substringFromIndex:1] dataUsingEncoding:NSUTF8StringEncoding]];
    }
    NSDictionary *types = @{@(UI_PANEL_HTML): @"text/html", @(UI_PANEL_JS): @"text/javascript", @(UI_PANEL_CSS): @"text/css"};
    NSString *type = types[@(reply.mime)];
    if (!type || !reply.data || (reply.mime == UI_PANEL_HTML && ![request.URL isEqual:self.entry])) {
        [task didFailWithError:[NSError errorWithDomain:NSURLErrorDomain code:NSURLErrorNoPermissionsToReadFile userInfo:nil]];
        return;
    }
    NSHTTPURLResponse *response = [[NSHTTPURLResponse alloc] initWithURL:request.URL statusCode:200 HTTPVersion:@"HTTP/1.1"
        headerFields:@{@"Content-Type":type, @"Content-Security-Policy":policy, @"Cache-Control":@"no-store", @"X-Content-Type-Options":@"nosniff"}];
    [task didReceiveResponse:response];
    [task didReceiveData:reply.data];
    [task didFinish];
}
- (void)webView:(WKWebView *)view stopURLSchemeTask:(id<WKURLSchemeTask>)task {}
- (void)userContentController:(WKUserContentController *)controller didReceiveScriptMessage:(WKScriptMessage *)message replyHandler:(void (^)(id, NSString *))answer {
    WKFrameInfo *frame = message.frameInfo;
    if (self.closed || !self.committed || !self.view || message.webView != self.view || controller != self.controller
        || message.world != WKContentWorld.pageWorld || !frame.isMainFrame || ![frame.request.URL isEqual:self.entry] || ![self.view.URL isEqual:self.entry]
        || ![message.name isEqualToString:self.channel] || ![message.body isKindOfClass:NSString.class] || [(NSString *)message.body length] > (5 * 1024 * 1024 + 4160) || !self.keyPrefix || ![message.body hasPrefix:self.keyPrefix]) {
        answer(nil, @"expiredDocument");
        return;
    }
    NSString *body = [message.body substringFromIndex:self.keyPrefix.length];
    bool panelStorage = !self.independent && [body hasPrefix:@"storage\n"];
    if (!self.independent && !panelStorage && body.length > 100256) { answer(nil,@"invalidMessage"); return; }
    if (self.independent && [body isEqual:@"close"]) {
        if (![self call:UI_WINDOW_CURRENT data:nil]) { answer(nil,@"ExpiredWindowSessionError"); return; }
        answer(@"true",nil);
        [self close];
        return;
    }
    if (self.independent || panelStorage) {
        if ([body isEqual:@"take"] || [body hasPrefix:@"ack\n"]) {
            BOOL take=[body isEqual:@"take"];
            NSData *data=take ? nil : [[body substringFromIndex:4] dataUsingEncoding:NSUTF8StringEncoding];
            UIPanelReply *reply= data.length <= 128 ? [self call:take?UI_PANEL_TAKE:UI_PANEL_ACK data:data] : nil;
            NSString *json=reply.data ? [[NSString alloc] initWithData:reply.data encoding:NSUTF8StringEncoding] : nil;
            if (json) {
                if (!take && [json isEqualToString:@"true"]) [self presentIndependentWindow];
                answer(json,nil);
            } else answer(nil,@"ExpiredWindowSessionError");
            return;
        }
        NSString *prefix=[body hasPrefix:@"storage\n"] ? @"storage\n" : [body hasPrefix:@"action\n"] ? @"action\n" : [body hasPrefix:@"timer\n"] ? @"timer\n" : [body hasPrefix:@"file\n"] ? @"file\n" : nil;
        if (!prefix) {answer(nil,@"ExpiredWindowSessionError");return;}
        uint32_t op=panelStorage ? UI_PANEL_STORAGE : [prefix isEqual:@"storage\n"]?UI_WINDOW_STORAGE:[prefix isEqual:@"action\n"]?UI_WINDOW_ACTION:[prefix isEqual:@"timer\n"]?UI_WINDOW_TIMER:UI_WINDOW_FILE;
        NSUInteger max=(panelStorage || op==UI_WINDOW_STORAGE) ? 5*1024*1024+4096 : op==UI_WINDOW_ACTION ? 65792 : op==UI_WINDOW_TIMER ? 4096 : 128;
        NSData *data=[[body substringFromIndex:prefix.length] dataUsingEncoding:NSUTF8StringEncoding];
        if (!data || data.length>max) {answer(nil,@"InvalidWindowRequestError");return;}
        // Content cannot start unbounded work while a previous operation is pending.
        static dispatch_semaphore_t workers;
        static dispatch_once_t once;
        dispatch_once(&once, ^{workers=dispatch_semaphore_create(8);});
        if (dispatch_semaphore_wait(workers,DISPATCH_TIME_NOW)) {answer(nil,op==UI_WINDOW_FILE?@"FileOpenBusyError":@"WindowRequestBusyError");return;}
        void *context=self.context;
        UiPanelDispatch call=self.dispatch;
        UiPanelContextRef release=self.releaseContext;
        self.hold(context);
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED,0), ^{
            UIPanelReply *result=[UIPanelReply new]; result.limit=windowReplyLimit(op);
            bool ok=call(context,op,data.bytes,data.length,(__bridge void *)result,receive);
            release(context);
            dispatch_async(dispatch_get_main_queue(), ^{
                dispatch_semaphore_signal(workers);
                if (self.closed || !self.committed || ![self.view.URL isEqual:self.entry] || ![self call:panelStorage ? UI_PANEL_CURRENT : UI_WINDOW_CURRENT data:nil]) {answer(nil,@"ExpiredWindowSessionError");return;}
                NSString *json=ok && result.data ? [[NSString alloc] initWithData:result.data encoding:NSUTF8StringEncoding] : nil;
                if(json)answer(json,nil);else answer(nil,@"WindowRequestUnavailableError");
            });
        });
        return;
    }
    if ([body hasPrefix:@"host."]) {
        [self hostControl:body answer:answer];
        return;
    }
    if ([body hasPrefix:@"share.choose\n"]) {
        NSData *request = [[body substringFromIndex:@"share.choose\n".length] dataUsingEncoding:NSUTF8StringEncoding];
        if (!request || request.length > 128 || self.sharePending) { answer(@"false",nil); return; }
        self.sharePending = YES;
        void *context = self.context;
        UiPanelDispatch call = self.dispatch;
        UiPanelContextRef release = self.releaseContext;
        self.hold(context);
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED,0), ^{
            UIPanelReply *result = [UIPanelReply new];
            bool handled = call(context,UI_PANEL_SHARE_CHOOSE,request.bytes,request.length,(__bridge void *)result,receive);
            release(context);
            dispatch_async(dispatch_get_main_queue(), ^{
                self.sharePending = NO;
                answer(handled && [result.data isEqualToData:[@"true" dataUsingEncoding:NSUTF8StringEncoding]] ? @"true" : @"false",nil);
            });
        });
        return;
    }
    if ([body hasPrefix:@"action\n"]) {
        NSData *data = [[body substringFromIndex:@"action\n".length] dataUsingEncoding:NSUTF8StringEncoding];
        if (!data || data.length > 65792) { answer(@"{\"error\":\"InvalidPanelRequestError\"}", nil); return; }
        if (self.actionPending) { answer(@"{\"error\":\"PanelRequestBusyError\"}", nil); return; }
        NSDictionary *input = [NSJSONSerialization JSONObjectWithData:data options:0 error:NULL];
        if (![input isKindOfClass:NSDictionary.class] || ![input[@"requestId"] isKindOfClass:NSString.class]) { answer(@"{\"error\":\"InvalidPanelRequestError\"}",nil); return; }
        NSData *scope = [NSJSONSerialization dataWithJSONObject:@{@"requestId":input[@"requestId"],@"imageId":input[@"imageId"] ?: NSNull.null} options:0 error:NULL];
        self.actionPending = YES;
        void *context = self.context;
        UiPanelDispatch call = self.dispatch;
        UiPanelContextRef release = self.releaseContext;
        self.hold(context);
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
            UIPanelReply *result = [UIPanelReply new];
            bool ok = call(context, UI_PANEL_ACTION, data.bytes, data.length, (__bridge void *)result, receive);
            release(context);
            dispatch_async(dispatch_get_main_queue(), ^{
                self.actionPending = NO;
                if (self.closed || !self.committed || ![self.view.URL isEqual:self.entry]) { answer(@"{\"error\":\"ExpiredPanelSession\"}",nil); return; }
                if ([result.data isEqualToData:[@"{\"error\":\"PanelRequestBusyError\"}" dataUsingEncoding:NSUTF8StringEncoding]]) {
                    answer(@"{\"error\":\"PanelRequestBusyError\"}",nil); return;
                }
                UIPanelReply *current = [self call:UI_PANEL_ACTION_CURRENT data:scope];
                if (![current.data isEqualToData:[@"true" dataUsingEncoding:NSUTF8StringEncoding]]) { answer(@"{\"error\":\"PanelRequestCancelledError\"}",nil); return; }
                NSString *json = ok && result.mime == UI_PANEL_JSON ? [[NSString alloc] initWithData:result.data encoding:NSUTF8StringEncoding] : nil;
                answer(json ?: @"{\"error\":\"PanelRequestUnavailableError\"}",nil);
            });
        });
        return;
    }
    if ([body hasPrefix:@"speech\n"]) {
        NSData *request=[[body substringFromIndex:@"speech\n".length] dataUsingEncoding:NSUTF8StringEncoding];
        if (!request.length || request.length>100000) {answer(@"{\"error\":\"InvalidPanelText\"}",nil);return;}
        static dispatch_semaphore_t slots;
        static dispatch_once_t once;
        dispatch_once(&once,^{slots=dispatch_semaphore_create(8);});
        if (dispatch_semaphore_wait(slots,DISPATCH_TIME_NOW)) {answer(@"{\"error\":\"SpeechBusy\"}",nil);return;}
        void *context=self.context;
        UiPanelDispatch call=self.dispatch;
        UiPanelContextRef release=self.releaseContext;
        self.hold(context);
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED,0),^{
            UIPanelReply *result=[UIPanelReply new];
            result.limit=2*1024*1024;
            bool ok=call(context,UI_PANEL_SPEECH,request.bytes,request.length,(__bridge void *)result,receive);
            release(context);
            dispatch_async(dispatch_get_main_queue(),^{
                dispatch_semaphore_signal(slots);
                if (self.closed || !self.committed || ![self.view.URL isEqual:self.entry] || ![self call:UI_PANEL_SPEECH_DECLARED data:nil]) {
                    answer(@"{\"error\":\"ExpiredPanelSession\"}",nil);return;
                }
                NSString *json=ok && result.mime==UI_PANEL_JSON && result.data ? [[NSString alloc] initWithData:result.data encoding:NSUTF8StringEncoding] : nil;
                answer(json ?: @"{\"error\":\"SpeechFailed\"}",nil);
            });
        });
        return;
    }
    bool writing = [body hasPrefix:@"clipboard.write\n"];
    if (!writing && body.length > 4096 + 16) { answer(nil,@"invalidMessage"); return; }
    bool selected = [body hasPrefix:@"history.pasteSelected\n"];
    if (selected && ![self ownsContentFocus]) { answer(@"{\"error\":\"ExpiredPanelSession\"}",nil); return; }
    bool pasting = [body hasPrefix:@"history.paste\n"];
    bool observed = [body hasPrefix:@"history.pasteObserved\n"];
    bool copying = [body hasPrefix:@"history.copy\n"];
    bool removing = [body hasPrefix:@"history.remove\n"];
    bool clearing = [body isEqual:@"history.clear"];
    if (selected || pasting || observed || writing || copying || removing || clearing || [body hasPrefix:@"history.list\n"]) {
        NSUInteger offset = selected ? @"history.pasteSelected\n".length : pasting ? @"history.paste\n".length : observed ? @"history.pasteObserved\n".length : clearing ? body.length : removing ? @"history.remove\n".length :
            writing ? @"clipboard.write\n".length : @"history.list\n".length;
        NSData *query = [[body substringFromIndex:offset] dataUsingEncoding:NSUTF8StringEncoding];
        if (!query || query.length > (writing ? 16384 : 2048) || (writing && !query.length)) {
            answer(writing ? @"{\"error\":\"InvalidPanelText\"}" : @"{\"error\":\"InvalidQuery\"}", nil); return;
        }
        static dispatch_semaphore_t reads;
        static dispatch_once_t once;
        dispatch_once(&once, ^{ reads = dispatch_semaphore_create(4); });
        if (dispatch_semaphore_wait(reads, DISPATCH_TIME_NOW)) {
            answer((copying || writing) ? @"{\"error\":\"ClipboardWriteFailed\"}" : @"{\"error\":\"ClipboardHistoryUnavailable\"}", nil); return;
        }
        void *context = self.context;
        UiPanelDispatch call = self.dispatch;
        UiPanelContextRef release = self.releaseContext;
        self.hold(context);
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
            UIPanelReply *result = [UIPanelReply new];
            bool ok = call(context, selected ? UI_PANEL_HISTORY_PASTE_SELECTED : pasting ? UI_PANEL_HISTORY_PASTE : observed ? UI_PANEL_HISTORY_PASTE_OBSERVED : writing ? UI_PANEL_CLIPBOARD_WRITE : copying ? UI_PANEL_HISTORY_COPY : removing ? UI_PANEL_HISTORY_REMOVE : clearing ? UI_PANEL_HISTORY_CLEAR : UI_PANEL_HISTORY_LIST, query.bytes, query.length, (__bridge void *)result, receive);
            release(context);
            dispatch_async(dispatch_get_main_queue(), ^{
                dispatch_semaphore_signal(reads);
                if (self.closed || !self.committed || ![self.view.URL isEqual:self.entry]) {
                    answer(@"{\"error\":\"ExpiredPanelSession\"}", nil); return;
                }
                UIPanelReply *scope = writing ? nil : [self call:UI_PANEL_HISTORY_CURRENT data:nil];
                NSString *error = [[NSString alloc] initWithData:scope.data ?: NSData.data encoding:NSUTF8StringEncoding];
                if (!writing && ![error isEqual:@"null"]) {
                    answer([error isEqual:@"\"PermissionDenied\""] ? @"{\"error\":\"PermissionDenied\"}" : @"{\"error\":\"ExpiredPanelSession\"}", nil); return;
                }
                NSString *json = ok && result.mime == UI_PANEL_JSON && result.data ? [[NSString alloc] initWithData:result.data encoding:NSUTF8StringEncoding] : nil;
                answer(json ?: ((writing || copying) ? @"{\"error\":\"ClipboardWriteFailed\"}" : @"{\"error\":\"ClipboardHistoryUnavailable\"}"), nil);
            });
        });
        return;
    }
    if ([body hasPrefix:@"status\n"]) {
        NSData *data = [[body substringFromIndex:@"status\n".length] dataUsingEncoding:NSUTF8StringEncoding];
        UIPanelReply *result = data && data.length <= 4096 ? [self call:UI_PANEL_STATUS data:data] : nil;
        if (result.mime == UI_PANEL_JSON) answer(@"true",nil); else answer(nil,@"ExpiredPanelSession");
        return;
    }
    if ([body hasPrefix:@"keys.done\n"]) {
        NSData *data=[[body substringFromIndex:@"keys.done\n".length] dataUsingEncoding:NSUTF8StringEncoding];
        UIPanelReply *result=data.length <= 512 ? [self call:UI_PANEL_KEY_FINISHED data:data] : nil;
        if (result.mime == UI_PANEL_JSON) answer(@"true",nil); else answer(nil,@"expiredDocument");
        return;
    }
    if ([body isEqual:@"keys.leave"]) { [self close]; answer(@"true",nil); return; }
    if (body.length > 512) { answer(nil, @"invalidMessage"); return; }
    NSString *sharePrefix = [body hasPrefix:@"share.claim\n"] ? @"share.claim\n" :
        [body hasPrefix:@"share.received\n"] ? @"share.received\n" :
        [body hasPrefix:@"share.failed\n"] ? @"share.failed\n" : nil;
    NSData *data = [(sharePrefix ? [body substringFromIndex:sharePrefix.length] : body) dataUsingEncoding:NSUTF8StringEncoding];
    uint32_t op = sharePrefix ? ([sharePrefix isEqual:@"share.claim\n"] ? UI_PANEL_SHARE_CLAIM : [sharePrefix isEqual:@"share.failed\n"] ? UI_PANEL_SHARE_READY_FAILED : UI_PANEL_SHARE_RECEIVED) : [body isEqual:@"ready"] ? UI_PANEL_READY : [body isEqual:@"take"] ? UI_PANEL_TAKE :
        [body isEqual:@"image.take"] ? UI_PANEL_IMAGE_TAKE : [body isEqual:@"image.clear"] ? UI_PANEL_IMAGE_CLEAR :
        [body isEqual:@"keys.ready"] ? UI_PANEL_KEYS_READY : [body isEqual:@"keys.take"] ? UI_PANEL_KEYS_TAKE : UI_PANEL_ACK;
    UIPanelReply *result = [self call:op data:data];
    if (!result || result.mime != UI_PANEL_JSON || !result.data) { answer(nil, @"expiredDocument"); return; }
    NSString *json = [[NSString alloc] initWithData:result.data encoding:NSUTF8StringEncoding];
    if (json) answer(json, nil); else answer(nil, @"invalidReply");
}
@end

static void *create_view(const uint8_t *bytes, size_t count, BOOL independent) {
    if (!NSThread.isMainThread || !bytes || count == 0 || count > 65536) return NULL;
    NSString *script = [[NSString alloc] initWithBytes:bytes length:count encoding:NSUTF8StringEncoding];
    if (!script) return NULL;
    UIPanelPort *port = [UIPanelPort new];
    NSString *key = NSUUID.UUID.UUIDString;
    port.keyPrefix = [key stringByAppendingString:@"\n"];
    // Only the host-created document-start closure gets the key. No fetchable asset contains it.
    port.bootstrap = script;
    port.independent=independent;
    port.channel=independent ? @"uipilotWindow" : @"uipilotPanel";
    port.urlScheme=independent ? @"uipilot-window" : scheme;
    WKWebViewConfiguration *config = [WKWebViewConfiguration new];
    config.websiteDataStore = WKWebsiteDataStore.nonPersistentDataStore;
    config.allowsAirPlayForMediaPlayback = NO;
    config.preferences.javaScriptCanOpenWindowsAutomatically = NO;
    config.mediaTypesRequiringUserActionForPlayback = WKAudiovisualMediaTypeAll;
    port.controller = [WKUserContentController new];
    config.userContentController = port.controller;
    [port.controller addScriptMessageHandlerWithReply:port contentWorld:WKContentWorld.pageWorld name:port.channel];

    [config setURLSchemeHandler:port forURLScheme:port.urlScheme];
    port.view = [[WKWebView alloc] initWithFrame:NSZeroRect configuration:config];
    port.view.navigationDelegate = port;
    return (__bridge_retained void *)port;
}
void *uipilot_panel_create(const uint8_t *bytes,size_t count){ return create_view(bytes,count,NO); }
void *uipilot_window_create(const uint8_t *bytes,size_t count){ return create_view(bytes,count,YES); }
void *uipilot_panel_view(void *opaque) {
    if (!NSThread.isMainThread || !opaque) return NULL;
    return (__bridge void *)[(__bridge UIPanelPort *)opaque view];
}
bool uipilot_panel_open(void *opaque, void *context, UiPanelDispatch dispatch, UiPanelContextRef hold, UiPanelContextRef release, const uint8_t *bytes, size_t count) {
    if (!NSThread.isMainThread || !opaque || !context || !dispatch || !hold || !release || !bytes || count == 0 || count > 240) return false;
    UIPanelPort *port = (__bridge UIPanelPort *)opaque;
    if (port.closed || port.started) return false;
    NSString *path = [[NSString alloc] initWithBytes:bytes length:count encoding:NSUTF8StringEncoding];
    if (!path || [path hasPrefix:@"/"]) return false;
    port.started = YES;
    port.context = context;
    port.dispatch = dispatch;
    port.hold = hold;
    port.releaseContext = release;
    UIPanelReply *allowed = [port call:UI_PANEL_RESOURCE data:[path dataUsingEncoding:NSUTF8StringEncoding]];
    if (allowed.mime != UI_PANEL_HTML) { [port close]; return false; }
    NSString *key = [port.keyPrefix substringToIndex:port.keyPrefix.length-1];
    NSString *script = nil;
    if (port.independent) {
        UIPanelReply *profile=[port call:UI_WINDOW_PROFILE data:nil];
        NSDictionary *flags=profile.data ? [NSJSONSerialization JSONObjectWithData:profile.data options:0 error:NULL] : nil;
        if (![flags isKindOfClass:NSDictionary.class] || ![flags[@"files"] isKindOfClass:NSNumber.class] || ![flags[@"actions"] isKindOfClass:NSNumber.class]) { [port close]; return false; }
        if (![flags[@"title"] isKindOfClass:NSString.class] || ![flags[@"title"] length]) { [port close]; return false; }
        port.windowTitle=flags[@"title"];
        script=[NSString stringWithFormat:@"(%@)('%@',%@,%@)",port.bootstrap,key,[flags[@"files"] boolValue]?@"true":@"false",[flags[@"actions"] boolValue]?@"true":@"false"];
    } else {
    __weak UIPanelPort *weakPort = port;
    port.enterMonitor = [NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskKeyDown handler:^NSEvent *(NSEvent *event) {
        UIPanelPort *current = weakPort;
        NSUInteger mods = NSEventModifierFlagCommand|NSEventModifierFlagShift|NSEventModifierFlagOption|NSEventModifierFlagControl;
        if ((event.keyCode==36 || event.keyCode==76) && !(event.modifierFlags & mods) && !event.isARepeat &&
            event.window && event.window==current.view.window && [current ownsContentFocus]) {
            id responder = event.window.firstResponder;
            if ([responder respondsToSelector:@selector(hasMarkedText)] && ![responder hasMarkedText])
                [current call:UI_PANEL_CONTENT_ENTER data:nil];
        }
        return event;
    }];
    UIPanelReply *keys = [port call:UI_PANEL_KEYS_REQUIRED data:nil];
    NSString *declared = keys.data ? [[NSString alloc] initWithData:keys.data encoding:NSUTF8StringEncoding] : nil;
    if (!([declared isEqual:@"true"] || [declared isEqual:@"false"])) { [port close]; return false; }
    UIPanelReply *receiver = [port call:UI_PANEL_SHARE_RECEIVER data:nil];
    NSString *receives = receiver.data ? [[NSString alloc] initWithData:receiver.data encoding:NSUTF8StringEncoding] : nil;
    if (!([receives isEqual:@"true"] || [receives isEqual:@"false"])) { [port close]; return false; }
    UIPanelReply *source = [port call:UI_PANEL_SHARE_SOURCE data:nil];
    NSString *offers = source.data ? [[NSString alloc] initWithData:source.data encoding:NSUTF8StringEncoding] : nil;
    if (!([offers isEqual:@"true"] || [offers isEqual:@"false"])) { [port close]; return false; }
    UIPanelReply *imageEpoch = [port call:UI_PANEL_IMAGE_EPOCH data:nil];
    NSString *epoch = imageEpoch.data ? [[NSString alloc] initWithData:imageEpoch.data encoding:NSUTF8StringEncoding] : nil;
    if (!epoch || (![epoch isEqual:@"null"] && [epoch rangeOfString:@"^\"[1-9][0-9]{0,19}\"$" options:NSRegularExpressionSearch].location == NSNotFound)) { [port close]; return false; }
    UIPanelReply *action = [port call:UI_PANEL_ACTION_ENABLED data:nil];
    NSString *runtimeActions = action.data ? [[NSString alloc] initWithData:action.data encoding:NSUTF8StringEncoding] : nil;
    if (!([runtimeActions isEqual:@"true"] || [runtimeActions isEqual:@"false"])) { [port close]; return false; }
    UIPanelReply *menu = [port call:UI_PANEL_SHARE_MENU data:nil];
    NSString *shareMenu = menu.data ? [[NSString alloc] initWithData:menu.data encoding:NSUTF8StringEncoding] : nil;
    if (!([shareMenu isEqual:@"true"] || [shareMenu isEqual:@"false"])) { [port close]; return false; }
    UIPanelReply *copy = [port call:UI_PANEL_CLIPBOARD_DECLARED data:nil];
    NSString *clipboard = copy.data ? [[NSString alloc] initWithData:copy.data encoding:NSUTF8StringEncoding] : nil;
    if (!([clipboard isEqual:@"true"] || [clipboard isEqual:@"false"])) { [port close]; return false; }
    UIPanelReply *speechFlag=[port call:UI_PANEL_SPEECH_DECLARED data:nil];
    NSString *speech=speechFlag.data ? [[NSString alloc] initWithData:speechFlag.data encoding:NSUTF8StringEncoding] : nil;
    if (!([speech isEqual:@"true"] || [speech isEqual:@"false"])) { [port close]; return false; }
    script = [NSString stringWithFormat:@"(%@)('%@',%@,%@,%@,%@,%@,%@,%@,%@)", port.bootstrap, key, declared, receives, offers, epoch, runtimeActions, shareMenu, clipboard,speech];
    }
    [port.controller addUserScript:[[WKUserScript alloc] initWithSource:script injectionTime:WKUserScriptInjectionTimeAtDocumentStart forMainFrameOnly:YES]];
    NSURLComponents *components = [NSURLComponents new];
    components.scheme = port.urlScheme;
    components.host = NSUUID.UUID.UUIDString.lowercaseString;
    components.path = [@"/" stringByAppendingString:path];
    port.entry = components.URL;
    port.navigation = [port.view loadRequest:[NSURLRequest requestWithURL:port.entry]];
    if (!port.navigation) { [port close]; return false; }
    return true;
}
// This holder can cross worker threads; only the main queue dereferences its UI owner.
@interface UIPanelSignal : NSObject
@property(nonatomic, weak) UIPanelPort *port;
@end
@implementation UIPanelSignal
@end
void *uipilot_panel_history_signal(void *opaque) {
    if (!opaque || !NSThread.isMainThread) return NULL;
    UIPanelSignal *signal = [UIPanelSignal new];
    signal.port = (__bridge UIPanelPort *)opaque;
    return (__bridge_retained void *)signal;
}
void uipilot_window_timer_changed(void *opaque) {
    if (!opaque) return;
    UIPanelSignal *signal=(__bridge UIPanelSignal *)opaque;
    dispatch_async(dispatch_get_main_queue(), ^{
        UIPanelPort *port=signal.port;
        if (!port.independent || port.closed || !port.committed || ![port.view.URL isEqual:port.entry] || ![port call:UI_WINDOW_CURRENT data:nil]) return;
        [port.view callAsyncJavaScript:@"return await window.__UIPILOT_WINDOW_TIMER_CHANGED__()" arguments:@{} inFrame:nil inContentWorld:WKContentWorld.pageWorld completionHandler:nil];
    });
}
void uipilot_window_document_closed(void *opaque) {
    if (!opaque) return;
    UIPanelSignal *signal=(__bridge UIPanelSignal *)opaque;
    dispatch_async(dispatch_get_main_queue(), ^{
        UIPanelPort *port=signal.port;
        if (port.independent) [port close];
    });
}
void uipilot_panel_release_signal(void *opaque) {
    if (opaque) CFRelease(opaque);
}
void uipilot_panel_speech_event(void *opaque,const uint8_t *bytes,size_t len) {
    if (!opaque || !bytes || !len || len>2048) return;
    UIPanelSignal *signal=(__bridge UIPanelSignal *)opaque;
    NSDictionary *state=[NSJSONSerialization JSONObjectWithData:[NSData dataWithBytes:bytes length:len] options:0 error:NULL];
    if (![state isKindOfClass:NSDictionary.class]) return;
    dispatch_async(dispatch_get_main_queue(),^{
        UIPanelPort *port=signal.port;
        if (!port || port.closed || !port.committed || ![port.view.URL isEqual:port.entry] || ![port call:UI_PANEL_SPEECH_DECLARED data:nil]) return;
        NSString *key=[port.keyPrefix substringToIndex:port.keyPrefix.length-1];
        [port.view callAsyncJavaScript:@"window.__UIPILOT_PLUGIN_PANEL_SPEECH_STATE__(event)" arguments:@{@"event":@{@"sessionEpoch":key,@"state":state}} inFrame:nil inContentWorld:WKContentWorld.pageWorld completionHandler:nil];
    });
}
void uipilot_panel_history_changed(void *opaque) {
    if (!opaque) return;
    UIPanelSignal *signal = (__bridge UIPanelSignal *)opaque;
    dispatch_async(dispatch_get_main_queue(), ^{
        UIPanelPort *port = signal.port;
        if (!port || port.closed || !port.committed || ![port.view.URL isEqual:port.entry]) return;
        UIPanelReply *scope = [port call:UI_PANEL_HISTORY_CURRENT data:nil];
        if (![scope.data isEqualToData:[@"null" dataUsingEncoding:NSUTF8StringEncoding]]) return;
        [port.view callAsyncJavaScript:@"return await window.__UIPILOT_PANEL_HISTORY_CHANGED__()" arguments:@{} inFrame:nil inContentWorld:WKContentWorld.pageWorld completionHandler:nil];
    });
}
bool uipilot_panel_wake_keys(void *opaque, bool focus) {
    if (!NSThread.isMainThread || !opaque) return false;
    UIPanelPort *port = (__bridge UIPanelPort *)opaque;
    if (port.closed || !port.committed || ![port.view.URL isEqual:port.entry] || !port.view.window) return false;
    if (focus && ![port.view.window makeFirstResponder:port.view]) return false;
    [port.view callAsyncJavaScript:@"return await window.__UIPILOT_PANEL_KEYS__()" arguments:@{} inFrame:nil inContentWorld:WKContentWorld.pageWorld completionHandler:nil];
    return true;
}
@interface UIPanelChoiceFilter : NSObject <NSSearchFieldDelegate>
@property(nonatomic, copy) NSArray<NSDictionary *> *rows;
@property(nonatomic, strong) NSPopUpButton *options;
@property(nonatomic, strong) NSButton *confirm;
- (void)filter:(NSString *)query;
@end
@implementation UIPanelChoiceFilter
- (void)filter:(NSString *)query {
    [self.options removeAllItems];
    [self.options addItemWithTitle:@"选择接收者…"];
    self.options.lastItem.tag = -1;
    [self.rows enumerateObjectsUsingBlock:^(NSDictionary *row, NSUInteger index, __unused BOOL *stop) {
        NSString *title = [NSString stringWithFormat:@"%@ — %@", row[@"title"], row[@"pluginName"]];
        if (query.length && [title rangeOfString:query options:NSCaseInsensitiveSearch].location == NSNotFound) return;
        NSString *reason = [row[@"disabledReason"] isKindOfClass:NSString.class] ? row[@"disabledReason"] : nil;
        NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:reason ? [NSString stringWithFormat:@"%@（%@）",title,reason] : title action:nil keyEquivalent:@""];
        item.tag = (NSInteger)index;
        item.enabled = reason == nil;
        [self.options.menu addItem:item];
    }];
    if (self.options.numberOfItems == 1) self.options.lastItem.title = @"没有兼容的接收者";
    [self.options selectItemAtIndex:0];
    self.confirm.enabled = NO;
}
- (void)controlTextDidChange:(NSNotification *)notification {
    [self filter:[notification.object stringValue]];
}
- (void)selected:(NSPopUpButton *)sender {
    self.confirm.enabled = sender.selectedItem.tag >= 0 && sender.selectedItem.enabled;
}
@end
static bool choose_receiver(void *opaque, const uint8_t *bytes, size_t len, void *context, void (*complete)(void *, int32_t)) {
    if (!NSThread.isMainThread || !opaque || !bytes || len == 0 || len > 65536 || !context || !complete) return false;
    UIPanelPort *port = (__bridge UIPanelPort *)opaque;
    NSWindow *parent = port.view.window;
    if (port.closed || !port.committed || ![port.view.URL isEqual:port.entry] || !parent.isVisible || parent.attachedSheet || port.shareChooser) return false;
    NSDictionary *choice = [NSJSONSerialization JSONObjectWithData:[NSData dataWithBytes:bytes length:len] options:0 error:NULL];
    if (![choice isKindOfClass:NSDictionary.class] || ![choice[@"receivers"] isKindOfClass:NSArray.class]) return false;
    NSAlert *alert = [NSAlert new];
    alert.messageText = @"分享文字";
    NSArray *rows = choice[@"receivers"];
    NSPopUpButton *options = [[NSPopUpButton alloc] initWithFrame:NSMakeRect(0,0,320,28) pullsDown:NO];
    options.autoenablesItems = NO;
    [options setAccessibilityLabel:@"分享接收者"];
    for (NSDictionary *row in rows) {
        if (![row isKindOfClass:NSDictionary.class] || ![row[@"pluginName"] isKindOfClass:NSString.class] ||
            ![row[@"title"] isKindOfClass:NSString.class]) return false;
    }
    UIPanelChoiceFilter *filter = [UIPanelChoiceFilter new];
    filter.rows = rows;
    filter.options = options;
    filter.confirm = [alert addButtonWithTitle:@"分享"];
    options.target = filter;
    options.action = @selector(selected:);
    [alert addButtonWithTitle:@"取消"].keyEquivalent = @"\033";
    NSSearchField *search = [[NSSearchField alloc] initWithFrame:NSMakeRect(0,38,320,24)];
    search.placeholderString = @"搜索接收者";
    [search setAccessibilityLabel:@"搜索分享接收者"];
    search.delegate = filter;
    [filter filter:@""];
    if (rows.count) {
        NSView *accessory = [[NSView alloc] initWithFrame:NSMakeRect(0,0,320,62)];
        [accessory addSubview:search]; [accessory addSubview:options];
        search.nextKeyView = options;
        alert.accessoryView = accessory;
        alert.window.initialFirstResponder = search;
    } else { alert.informativeText = @"没有兼容的接收者"; }
    port.shareChooser = alert;
    [alert beginSheetModalForWindow:parent completionHandler:^(NSModalResponse response) {
        search.delegate = nil;
        filter.options.target = nil;
        port.shareChooser = nil;
        NSInteger row = options.selectedItem.tag;
        BOOL valid = response == NSAlertFirstButtonReturn && !port.closed && parent.isVisible &&
            [port.view.URL isEqual:port.entry] && row >= 0 && row < (NSInteger)rows.count && options.selectedItem.enabled;
        complete(context, valid ? (int32_t)row : -1);
    }];
    return true;
}

static bool share_snapshot(void *opaque, const uint8_t *request, size_t len, void *context, void (*complete)(void *, const uint8_t *, size_t)) {
    if (!NSThread.isMainThread || !opaque || !request || len == 0 || len > 128 || !context || !complete) return false;
    UIPanelPort *port = (__bridge UIPanelPort *)opaque;
    if (port.closed || !port.committed || ![port.view.URL isEqual:port.entry]) return false;
    NSString *requestID = [[NSString alloc] initWithBytes:request length:len encoding:NSUTF8StringEncoding];
    if (!requestID || port.sharingSnapshot) return false;
    port.sharingSnapshot = YES;
    [port.view callAsyncJavaScript:@"return window.__UIPILOT_PANEL_SHARE_SNAPSHOT__(requestID)" arguments:@{@"requestID":requestID} inFrame:nil inContentWorld:WKContentWorld.pageWorld completionHandler:^(id value, NSError *error) {
        port.sharingSnapshot = NO;
        NSData *data = nil;
        if (!error && !port.closed && [port.view.URL isEqual:port.entry] && [value isKindOfClass:NSString.class] && [value length] <= 65536) {
            data = [value dataUsingEncoding:NSUTF8StringEncoding];
        }
        if (data.length > 65536) data = nil;
        complete(context, data.bytes, data.length);
    }];
    return true;
}

bool uipilot_panel_choose_receiver(void *opaque, const uint8_t *bytes, size_t len, void *context, void (*complete)(void *,int32_t)) {
    if (!opaque || !bytes || !len || len > 65536 || !context || !complete) return false;
    UIPanelSignal *signal = (__bridge UIPanelSignal *)opaque;
    NSData *data = [NSData dataWithBytes:bytes length:len];
    dispatch_async(dispatch_get_main_queue(), ^{
        if (!choose_receiver((__bridge void *)signal.port,data.bytes,data.length,context,complete)) complete(context,-1);
    });
    return true;
}
bool uipilot_panel_share_snapshot(void *opaque, const uint8_t *bytes, size_t len, void *context, void (*complete)(void *,const uint8_t *,size_t)) {
    if (!opaque || !bytes || !len || len > 128 || !context || !complete) return false;
    UIPanelSignal *signal = (__bridge UIPanelSignal *)opaque;
    NSData *data = [NSData dataWithBytes:bytes length:len];
    dispatch_async(dispatch_get_main_queue(), ^{
        if (!share_snapshot((__bridge void *)signal.port,data.bytes,data.length,context,complete)) complete(context,NULL,0);
    });
    return true;
}
void uipilot_panel_image_changed(void *opaque) {
    if (!NSThread.isMainThread || !opaque) return;
    UIPanelPort *port = (__bridge UIPanelPort *)opaque;
    if (port.committed && !port.closed && [port.view.URL isEqual:port.entry]) {
        [port.view callAsyncJavaScript:@"return await window.__UIPILOT_PANEL_IMAGE__()" arguments:@{} inFrame:nil inContentWorld:WKContentWorld.pageWorld completionHandler:nil];
    }
}
void uipilot_panel_wake(void *opaque) {
    if (!NSThread.isMainThread || !opaque) return;
    UIPanelPort *port = (__bridge UIPanelPort *)opaque;
    if (port.committed && !port.closed && [port.view.URL isEqual:port.entry]) {
        [port.view callAsyncJavaScript:@"return await window.__UIPILOT_PANEL_TAKE__()" arguments:@{} inFrame:nil inContentWorld:WKContentWorld.pageWorld completionHandler:nil];
    }
}
void uipilot_panel_close(void *opaque) {
    if (!NSThread.isMainThread || !opaque) return;
    UIPanelPort *port = (__bridge_transfer UIPanelPort *)opaque;
    [port close];
}

bool uipilot_window_pick_text(void *opaque, void *context, void (*complete)(void *,int32_t,const uint8_t *,size_t)) {
    if (!opaque || !context || !complete) return false;
    UIPanelSignal *signal=(__bridge UIPanelSignal *)opaque;
    dispatch_async(dispatch_get_main_queue(), ^{
        UIPanelPort *port=signal.port;
        NSWindow *parent=port.view.window;
        if (!port || !port.independent || port.closed || !port.committed || !parent.isVisible ||
            ![port.view.URL isEqual:port.entry] || port.filePicker || parent.attachedSheet || ![port call:UI_WINDOW_CURRENT data:nil]) {
            complete(context,-1,NULL,0);return;
        }
        NSOpenPanel *picker=[NSOpenPanel openPanel];
        picker.canChooseFiles=YES; picker.canChooseDirectories=NO; picker.allowsMultipleSelection=NO;
        picker.resolvesAliases=NO;
        picker.allowedContentTypes=@[UTTypePlainText,UTTypeJSON,UTTypeData];
        picker.prompt=@"导入"; picker.title=@"选择文本文件";
        port.filePicker=picker;
        [picker beginSheetModalForWindow:parent completionHandler:^(NSModalResponse response) {
            port.filePicker=nil;
            if (port.closed || ![port call:UI_WINDOW_CURRENT data:nil]) {complete(context,-1,NULL,0);return;}
            if (response==NSModalResponseCancel) {complete(context,0,NULL,0);return;}
            NSURL *url=picker.URL;
            const char *path=url.isFileURL && response==NSModalResponseOK ? url.fileSystemRepresentation : NULL;
            if (!path) {complete(context,-1,NULL,0);return;}
            if ([url startAccessingSecurityScopedResource]) port.selectedScope=url;
            complete(context,1,(const uint8_t *)path,strlen(path));
        }];
    });
    return true;
}
void uipilot_window_finish_picker(void *opaque,bool focus) {
    if (!opaque) return;
    UIPanelSignal *signal=(__bridge UIPanelSignal *)opaque;
    void (^finish)(void)=^{
        UIPanelPort *port=signal.port;
        [port.selectedScope stopAccessingSecurityScopedResource]; port.selectedScope=nil;
        if (focus && port.independent && !port.closed && port.view.window.isVisible && [port call:UI_WINDOW_CURRENT data:nil]) {
            [port.view.window makeFirstResponder:port.view];
        }
    };
    if (NSThread.isMainThread) finish(); else dispatch_sync(dispatch_get_main_queue(),finish);
}
