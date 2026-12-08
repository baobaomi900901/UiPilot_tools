#import <AppKit/AppKit.h>
#import <Carbon/Carbon.h>
#import <ApplicationServices/ApplicationServices.h>

extern void *uipilot_paste_bind(NSString *__strong *reason);
extern bool uipilot_paste_requires_history(void *);
extern bool uipilot_paste_target_current(void *,bool);
extern NSRunningApplication *uipilot_paste_application(void *);

static NSString *const receiptType=@"org.uipilot.explicit-paste-receipt";
static id target;
static uint64_t targetShow,lastShow;
static NSString *captureFailure;

typedef bool (*UiPasteUse)(void *);
typedef bool (*UiHistoryAuthorize)(void *, UiPasteUse, void *);
@interface UiPasteReceipt : NSObject
@property(strong) id target;
@property NSInteger change;
@property(copy) NSString *nonce;
@property uint64_t show;
@property BOOL consumed;
@property BOOL requiresAuthority;
@property UiHistoryAuthorize authorize;
@property void *authorization;

@end
@implementation UiPasteReceipt
@end

// All ownership changes and paste effects run on the main thread. Key-release
// polling is the only function intended for a background worker.
void uipilot_paste_begin(uint64_t show,bool eligible) {
    if (!NSThread.isMainThread) return;
    lastShow=show;
    if (!eligible) { target=nil; targetShow=0; captureFailure=@"capture_ineligible"; return; }
    if (!targetShow || !NSRunningApplication.currentApplication.active) {
        target=nil;
        captureFailure=nil;
        if (!AXIsProcessTrusted()) captureFailure=@"accessibility_permission";
        else if (!CGPreflightPostEventAccess()) captureFailure=@"event_post_permission";
        else {
            NSString *reason=nil;
            target=CFBridgingRelease(uipilot_paste_bind(&reason));
            if (!target) captureFailure=reason ?: @"capture_focus_or_window";
            else if (!uipilot_paste_target_current((__bridge void *)target,true)) {
                target=nil; captureFailure=@"capture_recheck";
            }
        }
    }
    targetShow=show;
}
void uipilot_paste_end(void) {
    if (NSThread.isMainThread) { target=nil; targetShow=0; captureFailure=nil; }
}
bool uipilot_paste_keys_released(void) {
    CGEventFlags modifiers=kCGEventFlagMaskShift | kCGEventFlagMaskControl | kCGEventFlagMaskAlternate | kCGEventFlagMaskCommand;
    if (CGEventSourceFlagsState(kCGEventSourceStateCombinedSessionState)&modifiers) return false;
    for (NSNumber *key in @[@(kVK_Return),@(kVK_Space),@(kVK_ANSI_KeypadEnter)]) {
        if (CGEventSourceKeyState(kCGEventSourceStateCombinedSessionState,key.unsignedShortValue)) return false;
    }
    return true;
}
static bool pasteReady(uint64_t show,void *mainWindow,bool history) {
    if (!NSThread.isMainThread) return false;
    NSWindow *window=(__bridge NSWindow *)mainWindow;
    NSString *failure=nil;
    if (!target && captureFailure) failure=captureFailure;
    else if (!show || show!=targetShow || !target) failure=@"expired_target";
    else if (!history && uipilot_paste_requires_history((__bridge void *)target)) failure=@"missing_focused_field";
    else if (!CGPreflightPostEventAccess()) failure=@"event_post_permission";
    else if (!window.isKeyWindow || !window.isVisible || window.attachedSheet || !NSRunningApplication.currentApplication.active)
        failure=@"launcher_focus";
    else if (!uipilot_paste_target_current((__bridge void *)target,false)) failure=@"original_focus_recheck";
    if (failure) NSLog(@"UiPilot paste target unavailable: %@",failure);
    return failure==nil;
}
bool uipilot_paste_ready(uint64_t show,void *mainWindow) { return pasteReady(show,mainWindow,false); }
bool uipilot_history_paste_ready(uint64_t show,void *mainWindow) { return pasteReady(show,mainWindow,true); }
static NSInteger writeVerifiedNonce(NSPasteboard *board, NSString *text, NSString *nonce) {
    NSPasteboardItem *item=[NSPasteboardItem new];
    if (![item setString:nonce forType:receiptType] || ![item setString:text forType:NSPasteboardTypeString]) return -1;
    NSInteger cleared=[board clearContents];
    if (board.changeCount!=cleared || ![board writeObjects:@[item]]) return -1;
    NSInteger sequence=board.changeCount;
    NSArray<NSPasteboardItem *> *items=board.pasteboardItems;
    // Compare the unguessable marker before requesting any text. Never read,
    // back up or restore the previous contents, or read another owner's text.
    if (sequence<=0 || items.count!=1 || ![[items.firstObject stringForType:receiptType] isEqual:nonce] ||
        board.changeCount!=sequence || ![[[items.firstObject stringForType:NSPasteboardTypeString] dataUsingEncoding:NSUTF8StringEncoding]
            isEqualToData:[text dataUsingEncoding:NSUTF8StringEncoding]] ||
        board.changeCount!=sequence) return -1;
    return sequence;
}
static void *writeReceipt(uint64_t show,void *mainWindow,const uint8_t *bytes,size_t len,size_t limit,bool history) {
    if (!pasteReady(show,mainWindow,history) || !uipilot_paste_keys_released() || !bytes || !len || len>limit || memchr(bytes,0,len)) return NULL;
    NSString *text=[[NSString alloc] initWithBytes:bytes length:len encoding:NSUTF8StringEncoding];
    if (!text) return NULL;
    NSString *nonce=NSUUID.UUID.UUIDString;
    NSInteger sequence=writeVerifiedNonce(NSPasteboard.generalPasteboard,text,nonce);
    if (sequence<0) return NULL;
    UiPasteReceipt *receipt=[UiPasteReceipt new];
    receipt.target=target;receipt.change=sequence;receipt.show=show;receipt.nonce=nonce;
    return (__bridge_retained void *)receipt;
}
void *uipilot_paste_write(uint64_t show,void *mainWindow,const uint8_t *bytes,size_t len) {
    void *opaque=writeReceipt(show,mainWindow,bytes,len,8192,false);
    if (opaque) ((__bridge UiPasteReceipt *)opaque).requiresAuthority=YES;
    return opaque;
}
void *uipilot_history_paste_write(uint64_t show,void *mainWindow,const uint8_t *bytes,size_t len) {
    return writeReceipt(show,mainWindow,bytes,len,1024*1024,true);
}
// The typed writer has already proved every item carries its private per-write nonce.
void *uipilot_history_adopt_paste(uint64_t show,void *mainWindow,NSInteger sequence) {
    if (sequence<=0 || !uipilot_history_paste_ready(show,mainWindow) || !uipilot_paste_keys_released() ||
        NSPasteboard.generalPasteboard.changeCount!=sequence) return NULL;
    UiPasteReceipt *receipt=[UiPasteReceipt new];
    receipt.target=target;receipt.change=sequence;receipt.show=show;receipt.requiresAuthority=YES;
    return (__bridge_retained void *)receipt;
}
static bool admitted(UiPasteReceipt *receipt,UiPasteUse effect) {
    void *opaque=(__bridge void *)receipt;
    return receipt.authorize ? receipt.authorize(receipt.authorization,effect,opaque) : effect(opaque);
}
// Resolve the Command-layer 'v' using the active keyboard layout. No key code,
// modifier or destination is supplied by the plugin.
static bool pasteKey(CGKeyCode *result) {
    TISInputSourceRef source=TISCopyCurrentKeyboardLayoutInputSource();
    if (!source) return false;
    CFDataRef data=TISGetInputSourceProperty(source,kTISPropertyUnicodeKeyLayoutData);
    bool found=false;
    if (data && CFGetTypeID(data)==CFDataGetTypeID()) {
        const UCKeyboardLayout *layout=(const UCKeyboardLayout *)CFDataGetBytePtr(data);
        for (UInt16 key=0;layout && key<128;key++) {
            UniChar chars[4]; UniCharCount count=0; UInt32 dead=0;
            OSStatus status=UCKeyTranslate(layout,key,kUCKeyActionDown,cmdKey>>8,LMGetKbdType(),kUCKeyTranslateNoDeadKeysMask,&dead,4,&count,chars);
            if (status==noErr && count==1 && (chars[0]=='v' || chars[0]=='V')) {
                if (found) { found=false; break; }
                found=true; *result=key;
            }
        }
    }
    CFRelease(source);
    return found;
}
static bool boardMatches(UiPasteReceipt *receipt, NSPasteboard *board) {
    if (board.changeCount!=receipt.change) return false;
    // Typed history performs its item-marker checks inside its Rust authorization callback.
    if (!receipt.nonce) return true;
    NSArray<NSPasteboardItem *> *items=board.pasteboardItems;
    return items.count==1 && [[items.firstObject stringForType:receiptType] isEqual:receipt.nonce]
        && board.changeCount==receipt.change;
}
static bool submitReceipt(void *opaque) {
    UiPasteReceipt *receipt=(__bridge UiPasteReceipt *)opaque;
    if (!receipt || !NSThread.isMainThread || targetShow || lastShow!=receipt.show || !uipilot_paste_keys_released()) return false;
    void *owner=(__bridge void *)receipt.target;
    NSRunningApplication *app=uipilot_paste_application(owner);
    CGKeyCode key=0;
    if (!pasteKey(&key) || !CGPreflightPostEventAccess()) return false;
    CGEventRef down=CGEventCreateKeyboardEvent(NULL,key,true), up=CGEventCreateKeyboardEvent(NULL,key,false);
    bool submit=down && up && uipilot_paste_target_current(owner,true) && uipilot_paste_keys_released()
        && boardMatches(receipt,NSPasteboard.generalPasteboard)
        && [NSWorkspace.sharedWorkspace.frontmostApplication isEqual:app] && !IsSecureEventInputEnabled();
    if (submit) {
        CGEventSetFlags(down,kCGEventFlagMaskCommand); CGEventSetFlags(up,kCGEventFlagMaskCommand);
        CGEventPostToPid(app.processIdentifier,down); CGEventPostToPid(app.processIdentifier,up);
    }
    if (down) CFRelease(down);
    if (up) CFRelease(up);
    return submit;
}
static void awaitActivation(UiPasteReceipt *receipt,double deadline,void *ctx,void (*done)(void *,bool)) {
    void *owner=(__bridge void *)receipt.target;
    NSRunningApplication *original=uipilot_paste_application(owner);
    NSRunningApplication *front=NSWorkspace.sharedWorkspace.frontmostApplication;
    if (!receipt || targetShow || lastShow!=receipt.show || original.terminated ||
        !uipilot_paste_keys_released() || !boardMatches(receipt,NSPasteboard.generalPasteboard) ||
        NSProcessInfo.processInfo.systemUptime>deadline) {done(ctx,false);return;}
    if ([front isEqual:original]) {done(ctx,admitted(receipt,submitReceipt));return;}
    if (![front isEqual:NSRunningApplication.currentApplication]) {done(ctx,false);return;}
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW,8*NSEC_PER_MSEC),dispatch_get_main_queue(),^{
        awaitActivation(receipt,deadline,ctx,done);
    });
}
static bool activateOriginal(void *opaque) {
    UiPasteReceipt *receipt=(__bridge UiPasteReceipt *)opaque;
    void *owner=(__bridge void *)receipt.target;
    NSRunningApplication *app=uipilot_paste_application(owner);
    NSRunningApplication *front=NSWorkspace.sharedWorkspace.frontmostApplication;
    return !targetShow && lastShow==receipt.show && uipilot_paste_keys_released() && app && !app.terminated && uipilot_paste_target_current(owner,false) &&
        boardMatches(receipt,NSPasteboard.generalPasteboard) &&
        ([front isEqual:app] || ([front isEqual:NSRunningApplication.currentApplication] && [app activateWithOptions:0]));
}
static void finish(void *opaque,void *ctx,UiHistoryAuthorize authorize,void (*done)(void *,bool)) {
    UiPasteReceipt *receipt=(__bridge UiPasteReceipt *)opaque;
    if (!receipt || !NSThread.isMainThread || receipt.consumed) {done(ctx,false);return;}
    receipt.consumed=YES;
    if (receipt.requiresAuthority != (authorize != NULL)) {done(ctx,false);return;}
    receipt.authorize=authorize;
    receipt.authorization=ctx;
    double deadline=NSProcessInfo.processInfo.systemUptime+0.5;
    if (targetShow || lastShow!=receipt.show || !uipilot_paste_keys_released() || !admitted(receipt,activateOriginal)) {done(ctx,false);return;}
    awaitActivation(receipt,deadline,ctx,done);
}
void uipilot_paste_finish_async(void *opaque,void *ctx,void (*done)(void *,bool)) {finish(opaque,ctx,NULL,done);}
void uipilot_guarded_paste_finish(void *opaque,void *ctx,UiHistoryAuthorize authorize,void (*done)(void *,bool)) {
    finish(opaque,ctx,authorize,done);
}
void uipilot_paste_release(void *receipt) { if (receipt) CFRelease(receipt); }
