// Compile with clang -fobjc-arc -framework AppKit -framework ApplicationServices.
// Synthetic AX objects are identities only. Every AX attribute and PID read is stubbed.
#import <AppKit/AppKit.h>
#import <Carbon/Carbon.h>
#import <ApplicationServices/ApplicationServices.h>
static AXError mockTimeout(AXUIElementRef element,float timeout) { return kAXErrorSuccess; }
static AXError mockAttribute(AXUIElementRef element,CFStringRef key,CFTypeRef *out);
static AXError mockPid(AXUIElementRef element,pid_t *pid);
static Boolean secureInput;
static Boolean mockSecure(void) { return secureInput; }
#define IsSecureEventInputEnabled mockSecure
static id systemRoot;
static unsigned systemReads;
static AXUIElementRef mockSystem(void) { systemReads++; return (AXUIElementRef)CFBridgingRetain(systemRoot); }
#define AXUIElementCreateSystemWide mockSystem
#define AXUIElementCopyAttributeValue mockAttribute
#define AXUIElementSetMessagingTimeout mockTimeout
#define AXUIElementGetPid mockPid
#import "../selection.m"

@interface PasteTestApp : NSObject
@end
@implementation PasteTestApp
- (pid_t)processIdentifier { return 100; }
- (BOOL)isTerminated { return NO; }
@end

static id app, input, group, win, other;
static NSMutableDictionary *attributes;
static id foreign;
static NSValue *keyFor(id node) { return [NSValue valueWithNonretainedObject:node]; }
static AXError mockPid(AXUIElementRef element,pid_t *pid) {
    *pid=[(__bridge id)element isEqual:foreign] ? 200 : 100;
    return kAXErrorSuccess;
}
static AXError mockAttribute(AXUIElementRef element,CFStringRef key,CFTypeRef *out) {
    id value=attributes[keyFor((__bridge id)element)][(__bridge NSString *)key];
    *out=NULL;
    if (!value) return kAXErrorAttributeUnsupported;
    if ([value isKindOfClass:NSNumber.class]) return (AXError)[value intValue];
    *out=CFBridgingRetain(value);
    return kAXErrorSuccess;
}
static id identity(pid_t pid) { return CFBridgingRelease(AXUIElementCreateApplication(pid)); }

int main(void) {
    @autoreleasepool {
        app=identity(501); input=identity(502); group=identity(503); win=identity(504); other=identity(505);
        systemRoot=identity(506);
        attributes=[NSMutableDictionary dictionary];
        attributes[keyFor(app)]=[@{@"AXFocusedUIElement":input,@"AXFocusedWindow":win,@"AXWindows":@[win]} mutableCopy];
        attributes[keyFor(input)]=[@{@"AXParent":group,@"AXRole":@"AXTextArea"} mutableCopy];
        attributes[keyFor(group)]=[@{@"AXParent":win,@"AXRole":@"AXGroup"} mutableCopy];
        attributes[keyFor(win)]=[@{@"AXRole":@"AXWindow"} mutableCopy];
        attributes[keyFor(other)]=[@{@"AXRole":@"AXWindow"} mutableCopy];
        UiSelectionTarget *target=[UiSelectionTarget new];
        target.application=(NSRunningApplication *)[PasteTestApp new];
        target.axApplication=app; target.focusedElement=input; target.windowElement=win;
        NSCAssert(!matchesTarget(target,now()+1),@"selection contract unchanged");
        target.paste=YES;
        NSCAssert(matchesTarget(target,now()+1),@"missing shortcut, real parent window");
        attributes[keyFor(input)][@"AXWindow"]=other;
        NSCAssert(!matchesTarget(target,now()+1),@"a conflicting shortcut blocks paste");
        attributes[keyFor(input)][@"AXWindow"]=@(kAXErrorCannotComplete);
        NSCAssert(!matchesTarget(target,now()+1),@"a failed read cannot prove membership");
        [attributes[keyFor(input)] removeObjectForKey:@"AXWindow"];
        foreign=group;
        NSCAssert(!matchesTarget(target,now()+1),@"foreign parent");
        foreign=nil;
        attributes[keyFor(group)][@"AXParent"]=input;
        NSCAssert(!matchesTarget(target,now()+1),@"parent cycle");
        attributes[keyFor(group)][@"AXParent"]=other;
        NSCAssert(!matchesTarget(target,now()+1),@"wrong window");
        attributes[keyFor(group)][@"AXParent"]=win;
        attributes[keyFor(app)][@"AXFocusedUIElement"]=@(kAXErrorNoValue);
        attributes[keyFor(app)][@"AXFocusedWindow"]=@(kAXErrorNoValue);
        NSCAssert(pasteTargetWhileInactive(target,now()+1),@"retained inactive target");
        NSCAssert(!matchesTarget(target,now()+1),@"cannot send until original focus returns");
        attributes[keyFor(app)][@"AXWindows"]=@[other];
        NSCAssert(!pasteTargetWhileInactive(target,now()+1),@"closed window");
        attributes[keyFor(app)][@"AXWindows"]=@[win];
        attributes[keyFor(app)][@"AXFocusedUIElement"]=group;
        NSCAssert(!pasteTargetWhileInactive(target,now()+1),@"changed focus");
        attributes[keyFor(app)][@"AXFocusedUIElement"]=input;
        attributes[keyFor(app)][@"AXFocusedWindow"]=win;
        attributes[keyFor(input)][@"AXSubrole"]=@"AXSecureTextField";
        NSCAssert(!permitsText(input,now()+1),@"secure field");
        NSCAssert(matchesTarget(target,now()+1),@"restored original focus");
        attributes[keyFor(app)][@"AXFocusedUIElement"]=@(kAXErrorNoValue);
        attributes[keyFor(win)][@"AXFocusedUIElement"]=input;
        NSCAssert(matchesTarget(target,now()+1),@"window supplies the focused field");
        attributes[keyFor(win)][@"AXFocusedUIElement"]=other;
        NSCAssert(!matchesTarget(target,now()+1),@"window cannot substitute a different field");
        // The app exposes its window, the window does not implement AXFocusedUIElement.
        attributes[keyFor(app)][@"AXFocusedUIElement"]=win;
        [attributes[keyFor(win)] removeObjectForKey:@"AXFocusedUIElement"];
        attributes[keyFor(systemRoot)]=[@{@"AXFocusedUIElement":input} mutableCopy];
        NSCAssert(readPasteFocus(target,now()+1,YES,NULL) && [target.focusedElement isEqual:input],@"bind system keyboard focus");
        unsigned reads=systemReads;
        NSCAssert(pasteTargetWhileInactive(target,now()+1) && systemReads==reads,@"background check must not query launcher focus");
        NSCAssert(matchesTarget(target,now()+1),@"restored system field matches");
        attributes[keyFor(systemRoot)][@"AXFocusedUIElement"]=group;
        NSCAssert(!matchesTarget(target,now()+1),@"different field in same window");
        attributes[keyFor(systemRoot)][@"AXFocusedUIElement"]=input;
        foreign=input;
        NSCAssert(!readPasteFocus(target,now()+1,YES,NULL),@"another owner's field");
        foreign=nil;
        attributes[keyFor(input)][@"AXWindow"]=other;
        NSCAssert(!readPasteFocus(target,now()+1,YES,NULL),@"another window of the same app");
        [attributes[keyFor(input)] removeObjectForKey:@"AXWindow"];
        attributes[keyFor(win)][@"AXFocusedUIElement"]=@(kAXErrorCannotComplete);
        reads=systemReads;
        NSCAssert(!readPasteFocus(target,now()+1,YES,NULL) && systemReads==reads,@"transport failure is not a missing attribute");
        attributes[keyFor(app)][@"AXFocusedUIElement"]=input;
        attributes[keyFor(app)][@"AXFocusedWindow"]=@(kAXErrorAttributeUnsupported);
        NSCAssert(matchesTarget(target,now()+1),@"verified focused field and catalog supply its window");
        attributes[keyFor(app)][@"AXWindows"]=@[other];
        NSString *reason=nil;
        NSCAssert(!readPasteFocus(target,now()+1,YES,&reason) && [reason hasPrefix:@"focused_owner_catalog"],@"owner must be listed");
        // Reproduce the field-less path while keeping separate window and field bindings.
        attributes[keyFor(app)][@"AXFocusedWindow"]=win;
        attributes[keyFor(app)][@"AXFocusedUIElement"]=@(kAXErrorNoValue);
        [attributes[keyFor(win)] removeObjectForKey:@"AXFocusedUIElement"];
        attributes[keyFor(systemRoot)][@"AXFocusedUIElement"]=@(kAXErrorNoValue);
        attributes[keyFor(app)][@"AXWindows"]=@[win,other];
        NSCAssert(!matchesTarget(target,now()+1),@"an existing field binding cannot degrade to a window");
        UiSelectionTarget *windowOnly=[UiSelectionTarget new];
        windowOnly.paste=YES; windowOnly.application=target.application; windowOnly.axApplication=app;
        NSCAssert(readPasteFocus(windowOnly,now()+1,YES,NULL) && uipilot_paste_requires_history((__bridge void *)windowOnly),@"capture original window for history");
        NSCAssert(pasteTargetWhileInactive(windowOnly,now()+1) && matchesTarget(windowOnly,now()+1),@"same restored window, no exposed field");
        attributes[keyFor(app)][@"AXFocusedWindow"]=other;
        NSCAssert(!matchesTarget(windowOnly,now()+1) && !pasteTargetWhileInactive(windowOnly,now()+1),@"different focused window");
        attributes[keyFor(app)][@"AXFocusedWindow"]=win;
        attributes[keyFor(app)][@"AXWindows"]=@[other];
        NSCAssert(!matchesTarget(windowOnly,now()+1),@"closed window");
        attributes[keyFor(app)][@"AXWindows"]=@[win,other];
        secureInput=true;
        NSCAssert(!matchesTarget(windowOnly,now()+1) && !pasteTargetWhileInactive(windowOnly,now()+1),@"secure keyboard input");
        secureInput=false;
        attributes[keyFor(systemRoot)][@"AXFocusedUIElement"]=@(kAXErrorCannotComplete);
        NSCAssert(!matchesTarget(windowOnly,now()+1),@"transport error prohibits window fallback");
        attributes[keyFor(systemRoot)][@"AXFocusedUIElement"]=input;
        attributes[keyFor(input)][@"AXSubrole"]=@"AXSecureTextField";
        NSCAssert(!matchesTarget(windowOnly,now()+1),@"newly exposed secure field");
        [attributes[keyFor(input)] removeObjectForKey:@"AXSubrole"];
        NSCAssert(matchesTarget(windowOnly,now()+1),@"newly exposed ordinary field in the same window");
        // Finder Go to Folder: the field's AXWindow is the catalog window;
        // its AXTopLevelUIElement and the application's AXFocusedWindow are the sheet.
        id sheet=identity(508), replacement=identity(509);
        attributes[keyFor(sheet)]=[@{@"AXRole":@"AXSheet",@"AXParent":win} mutableCopy];
        attributes[keyFor(replacement)]=[@{@"AXRole":@"AXSheet",@"AXParent":win} mutableCopy];
        attributes[keyFor(input)][@"AXWindow"]=win;
        attributes[keyFor(input)][@"AXTopLevelUIElement"]=sheet;
        attributes[keyFor(app)][@"AXFocusedUIElement"]=input;
        attributes[keyFor(app)][@"AXFocusedWindow"]=sheet;
        NSCAssert(readPasteFocus(target,now()+1,YES,NULL) && [target.focusedSheet isEqual:sheet] &&
            [target.focusedElement isEqual:input] && !target.historyWindowOnly,@"bind the exact sheet field");
        NSCAssert(matchesTarget(target,now()+1) && pasteTargetWhileInactive(target,now()+1),@"the sheet remains live");
        NSCAssert(!matchesTarget(windowOnly,now()+1),@"an earlier window-only paste cannot enter a new sheet");
        attributes[keyFor(app)][@"AXFocusedUIElement"]=@(kAXErrorNoValue);
        NSCAssert(pasteTargetWhileInactive(target,now()+1),@"sheet still owns the retained inactive field");
        attributes[keyFor(app)][@"AXFocusedUIElement"]=input;
        attributes[keyFor(app)][@"AXFocusedWindow"]=win;
        NSCAssert(!matchesTarget(target,now()+1) && !pasteTargetWhileInactive(target,now()+1),@"sheet dismissed");
        attributes[keyFor(app)][@"AXFocusedWindow"]=replacement;
        attributes[keyFor(input)][@"AXTopLevelUIElement"]=replacement;
        NSCAssert(!matchesTarget(target,now()+1),@"a replacement sheet in the same window");
        attributes[keyFor(app)][@"AXFocusedWindow"]=sheet;
        attributes[keyFor(input)][@"AXTopLevelUIElement"]=sheet;
        attributes[keyFor(sheet)][@"AXParent"]=other;
        NSCAssert(!matchesTarget(target,now()+1) && !pasteTargetWhileInactive(target,now()+1),@"sheet reparented");
        attributes[keyFor(sheet)][@"AXParent"]=win;
        foreign=sheet;
        NSCAssert(!matchesTarget(target,now()+1),@"foreign sheet");
        foreign=nil;
        attributes[keyFor(app)][@"AXWindows"]=@[other];
        NSCAssert(!matchesTarget(target,now()+1),@"unlisted host window");
        NSCAssert(!pasteOwnerWindow(input,100,now()-1,NULL),@"deadline");
    }
    return 0;
}
