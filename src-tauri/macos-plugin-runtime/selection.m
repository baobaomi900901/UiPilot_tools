#import <AppKit/AppKit.h>
#import <Carbon/Carbon.h>
#import <ApplicationServices/ApplicationServices.h>

// A target retains the original app instance and window, plus the focused element when exposed.
// AXIsProcessTrusted never prompts. No synthetic copy or pasteboard read occurs.
@interface UiSelectionTarget : NSObject
@property(strong) NSRunningApplication *application;
@property(strong) id axApplication;
@property(strong) id windowElement;
@property(strong) id focusedElement;
@property(strong) id focusedSheet;
@property BOOL paste;
@property BOOL historyWindowOnly;
@end
@implementation UiSelectionTarget
@end

// AX timeouts belong to the receiving AX object. Share one monotonic deadline
// across all cross-process reads in each focus/capture check.
static double now(void) { return NSProcessInfo.processInfo.systemUptime; }
static id checkedAttribute(id element,CFStringRef key,double deadline,AXError *status) {
    if (status) *status=kAXErrorCannotComplete;
    double remaining=deadline-now();
    if (remaining<=0 || AXUIElementSetMessagingTimeout((__bridge AXUIElementRef)element,(float)remaining)!=kAXErrorSuccess) return nil;
    CFTypeRef value=NULL;
    AXError read=AXUIElementCopyAttributeValue((__bridge AXUIElementRef)element,key,&value);
    if (status) *status=read;
    if (read!=kAXErrorSuccess) return nil;
    id result=CFBridgingRelease(value);
    return now()<=deadline ? result : nil;
}
static id attribute(id element,CFStringRef key,double deadline) {
    return checkedAttribute(element,key,deadline,NULL);
}
static BOOL permitsText(id focus,double deadline) {
    AXError status;
    id subrole=checkedAttribute(focus,kAXSubroleAttribute,deadline,&status);
    if (now()>deadline) return NO;
    if (status==kAXErrorAttributeUnsupported || status==kAXErrorNoValue) return YES;
    return status==kAXErrorSuccess && [subrole isKindOfClass:NSString.class] &&
        ![subrole isEqual:(__bridge NSString *)kAXSecureTextFieldSubrole];
}
static BOOL isElement(id value) {
    return value && CFGetTypeID((__bridge CFTypeRef)value)==AXUIElementGetTypeID();
}
// Some accessibility clients expose the owning window only through AXParent.
// Stop at the first window boundary and retain the original time budget.
static BOOL missing(AXError status) {
    return status==kAXErrorAttributeUnsupported || status==kAXErrorNoValue;
}
static BOOL ownedElement(id node,pid_t expected) {
    pid_t pid=0;
    return isElement(node) && AXUIElementGetPid((__bridge AXUIElementRef)node,&pid)==kAXErrorSuccess && pid==expected;
}
// Reasons have fixed labels and numeric API status only. Publish on explicit paste failure.
static id failure(NSString *__strong *reason,NSString *stage,AXError status) {
    if (reason) *reason=[NSString stringWithFormat:@"%@(%d)",stage,(int)status];
    return nil;
}
static id pasteOwnerWindow(id focus,pid_t pid,double deadline,NSString *__strong *reason) {
    AXError status;
    if (!ownedElement(focus,pid)) return failure(reason,@"focus_owner",kAXErrorInvalidUIElement);
    id window=checkedAttribute(focus,kAXWindowAttribute,deadline,&status);
    if (status==kAXErrorSuccess) {
        if (ownedElement(window,pid) && ![focus isEqual:window]) return window;
        return failure(reason,@"window_shortcut_identity",status);
    }
    if (!missing(status)) return failure(reason,@"window_shortcut_read",status);
    NSMutableSet *seen=[NSMutableSet set];
    id node=focus;
    for (NSUInteger depth=0;depth<32 && now()<deadline;depth++) {
        if (!ownedElement(node,pid) || [seen containsObject:node])
            return failure(reason,@"parent_identity",kAXErrorInvalidUIElement);
        [seen addObject:node];
        id role=checkedAttribute(node,kAXRoleAttribute,deadline,&status);
        if (![role isKindOfClass:NSString.class]) return failure(reason,@"parent_role",status);
        if ([role isEqual:(__bridge NSString *)kAXWindowRole])
            return depth>0 ? node : failure(reason,@"focus_is_window",status);
        if ([role isEqual:(__bridge NSString *)kAXSheetRole] || [role isEqual:(__bridge NSString *)kAXApplicationRole])
            return failure(reason,@"parent_boundary",status);
        node=checkedAttribute(node,kAXParentAttribute,deadline,&status);
        if (!isElement(node)) return failure(reason,@"parent_read",status);
    }
    return failure(reason,@"parent_limit",kAXErrorCannotComplete);
}

// Resolve the live focus and its owning window together, both before the launcher
// opens and again before sending. An app's main window alone does not identify a field.
static BOOL missingField(id focus,AXError status,id app,id window) {
    return missing(status) || (status==kAXErrorSuccess && ([focus isEqual:app] || [focus isEqual:window]));
}
// A window-only binding can be consumed solely by an explicit history paste.
static BOOL historyWindowAvailable(UiSelectionTarget *target,id window,double deadline) {
    if (IsSecureEventInputEnabled() || !ownedElement(window,target.application.processIdentifier)) return NO;
    if (![attribute(window,kAXRoleAttribute,deadline) isEqual:(__bridge NSString *)kAXWindowRole]) return NO;
    id windows=attribute(target.axApplication,kAXWindowsAttribute,deadline);
    return [windows isKindOfClass:NSArray.class] && [windows containsObject:window] && now()<=deadline;
}
// AXFocusedWindow can name the sheet while the field's AXWindow names its host.
static BOOL fieldInFocusedSheet(UiSelectionTarget *target,id field,id sheet,id owner,double deadline) {
    pid_t pid=target.application.processIdentifier;
    if (!ownedElement(sheet,pid) || !ownedElement(owner,pid)
        || ![attribute(sheet,kAXRoleAttribute,deadline) isEqual:(__bridge NSString *)kAXSheetRole]
        || ![attribute(owner,kAXRoleAttribute,deadline) isEqual:(__bridge NSString *)kAXWindowRole]
        || ![attribute(field,kAXTopLevelUIElementAttribute,deadline) isEqual:sheet]
        || ![attribute(sheet,kAXParentAttribute,deadline) isEqual:owner]) return NO;
    id windows=attribute(target.axApplication,kAXWindowsAttribute,deadline);
    return [windows isKindOfClass:NSArray.class] && [windows containsObject:owner];
}
static BOOL readPasteFocus(UiSelectionTarget *target,double deadline,BOOL bind,NSString *__strong *reason) {
    AXError ws,fs;
    id win=checkedAttribute(target.axApplication,kAXFocusedWindowAttribute,deadline,&ws);
    if (!isElement(win) && !missing(ws)) { failure(reason,@"app_focused_window",ws); return NO; }
    id focus=checkedAttribute(target.axApplication,kAXFocusedUIElementAttribute,deadline,&fs);
    if (win && missingField(focus,fs,target.axApplication,win)) {
        if (!ownedElement(win,target.application.processIdentifier)) { failure(reason,@"window_owner",ws); return NO; }
        focus=checkedAttribute(win,kAXFocusedUIElementAttribute,deadline,&fs);
        if (!isElement(focus) && !missing(fs)) { failure(reason,@"window_focused_element",fs); return NO; }
    }
    if (missingField(focus,fs,target.axApplication,win)) {
        // Use the system keyboard focus only during foreground capture or revalidation.
        // The caller checks the frontmost app; the candidate must also prove PID and window below.
        id system=CFBridgingRelease(AXUIElementCreateSystemWide());
        if (!system) { failure(reason,@"system_focus_root",kAXErrorCannotComplete); return NO; }
        focus=checkedAttribute(system,kAXFocusedUIElementAttribute,deadline,&fs);
        if (missingField(focus,fs,target.axApplication,win) && (bind || target.historyWindowOnly)) {
            if (!historyWindowAvailable(target,win,deadline) || (!bind && ![win isEqual:target.windowElement])) {
                failure(reason,@"history_window_unavailable",fs); return NO;
            }
            if (bind) { target.windowElement=win; target.focusedElement=nil; target.focusedSheet=nil; target.historyWindowOnly=YES; }
            return YES;
        }
        if (!ownedElement(focus,target.application.processIdentifier) || missingField(focus,fs,target.axApplication,win)) {
            failure(reason,@"system_focused_element",fs); return NO;
        }
    }
    if (!isElement(focus)) { failure(reason,@"app_focused_element",fs); return NO; }
    id owner=pasteOwnerWindow(focus,target.application.processIdentifier,deadline,reason);
    if (!owner) return NO;
    id sheet=nil;
    if (win && ![win isEqual:owner]) {
        if (!fieldInFocusedSheet(target,focus,win,owner,deadline)) {
            failure(reason,@"focus_window_conflict",ws); return NO;
        }
        sheet=win;
    }
    if (!win) {
        // A focused element from the foreground application also identifies its window
        // when AXFocusedWindow is absent. Require that exact window in the live catalog.
        id windows=checkedAttribute(target.axApplication,kAXWindowsAttribute,deadline,&ws);
        if (![windows isKindOfClass:NSArray.class] || ![windows containsObject:owner]) {
            failure(reason,@"focused_owner_catalog",ws); return NO;
        }
    }
    if (now()>deadline) { failure(reason,@"focus_deadline",kAXErrorCannotComplete); return NO; }
    if (bind) {
        target.windowElement=owner; target.focusedElement=focus; target.focusedSheet=sheet;
        target.historyWindowOnly=NO; return YES;
    }
    if (sheet!=target.focusedSheet && ![sheet isEqual:target.focusedSheet]) return NO;
    // A subsequently exposed field must belong to that same window and be safe.
    if (target.historyWindowOnly) return [owner isEqual:target.windowElement] && historyWindowAvailable(target,owner,deadline)
        && permitsText(focus,deadline);
    return [focus isEqual:target.focusedElement] && [owner isEqual:target.windowElement];
}
static BOOL matchesTarget(UiSelectionTarget *target,double deadline) {
    if (now()>deadline || !target || target.application.terminated) return NO;
    if (target.paste) return readPasteFocus(target,deadline,NO,NULL);
    id window=attribute(target.axApplication,kAXFocusedWindowAttribute,deadline);
    id focus=attribute(target.axApplication,kAXFocusedUIElementAttribute,deadline);
    if (!isElement(window)||!isElement(focus)||![window isEqual:target.windowElement]||![focus isEqual:target.focusedElement]) return NO;
    return [attribute(focus,kAXWindowAttribute,deadline) isEqual:window];
}
static BOOL current(UiSelectionTarget *target,double deadline) {
    return [NSWorkspace.sharedWorkspace.frontmostApplication isEqual:target.application] && matchesTarget(target,deadline);
}
// The launcher owns keyboard focus during selection. An inactive app can report
// no focused element. Only accept an absent focus before reactivation, while the
// captured window is still live and the captured element still belongs to it.
static BOOL pasteTargetWhileInactive(UiSelectionTarget *target,double deadline) {
    if (!target || target.application.terminated) return NO;
    AXError windowStatus, focusStatus;
    id window=checkedAttribute(target.axApplication,kAXFocusedWindowAttribute,deadline,&windowStatus);
    id focus=checkedAttribute(target.axApplication,kAXFocusedUIElementAttribute,deadline,&focusStatus);
    id originalSurface=target.focusedSheet ?: target.windowElement;
    if (missing(windowStatus)) {
        id windows=attribute(target.axApplication,kAXWindowsAttribute,deadline);
        if (![windows isKindOfClass:NSArray.class] || ![windows containsObject:target.windowElement]) return NO;
    } else if (windowStatus!=kAXErrorSuccess || ![window isEqual:originalSurface]) return NO;
    if ([focus isEqual:window] || [focus isEqual:target.axApplication]) {
        focus=checkedAttribute(originalSurface,kAXFocusedUIElementAttribute,deadline,&focusStatus);
    }
    if (target.focusedSheet && !fieldInFocusedSheet(target,target.focusedElement,target.focusedSheet,target.windowElement,deadline)) return NO;
    if (target.historyWindowOnly) {
        if (!historyWindowAvailable(target,target.windowElement,deadline)) return NO;
        if (missingField(focus,focusStatus,target.axApplication,target.windowElement)) return YES;
        return focusStatus==kAXErrorSuccess && [pasteOwnerWindow(focus,target.application.processIdentifier,deadline,NULL) isEqual:target.windowElement]
            && permitsText(focus,deadline);
    }
    if (!missingField(focus,focusStatus,target.axApplication,target.windowElement)
        && (focusStatus!=kAXErrorSuccess || ![focus isEqual:target.focusedElement])) return NO;
    return [pasteOwnerWindow(target.focusedElement,target.application.processIdentifier,deadline,NULL) isEqual:target.windowElement];
}
bool uipilot_paste_target_current(void *opaque,bool foreground) {
    UiSelectionTarget *target=(__bridge UiSelectionTarget *)opaque;
    const double deadline=now()+0.15;
    BOOL requireFocus=foreground || target.application.active;
    return AXIsProcessTrusted() && target && !IsSecureEventInputEnabled()
        && (requireFocus ? current(target,deadline) : pasteTargetWhileInactive(target,deadline))
        && (target.historyWindowOnly || permitsText(target.focusedElement,deadline))
        && !IsSecureEventInputEnabled();
}
bool uipilot_paste_requires_history(void *opaque) {
    return ((__bridge UiSelectionTarget *)opaque).historyWindowOnly;
}
NSRunningApplication *uipilot_paste_application(void *opaque) {
    return ((__bridge UiSelectionTarget *)opaque).application;
}
static void *bindTarget(BOOL paste,NSString *__strong *reason) {
    @autoreleasepool {
        const double deadline=now()+0.15;
        if (!AXIsProcessTrusted()) return NULL;
        NSRunningApplication *app=NSWorkspace.sharedWorkspace.frontmostApplication;
        if (!app || app.terminated || app.processIdentifier<=0 || app.processIdentifier==NSProcessInfo.processInfo.processIdentifier) {
            failure(reason,@"external_frontmost_app",kAXErrorInvalidUIElement); return NULL;
        }
        id ax=CFBridgingRelease(AXUIElementCreateApplication(app.processIdentifier));
        if (!ax) return NULL;
        UiSelectionTarget *target=[UiSelectionTarget new];
        target.paste=paste;target.application=app;target.axApplication=ax;
        if (paste) {
            if (!readPasteFocus(target,deadline,YES,reason)) return NULL;
            if (![NSWorkspace.sharedWorkspace.frontmostApplication isEqual:app]) {
                failure(reason,@"frontmost_changed",kAXErrorInvalidUIElement); return NULL;
            }
            // paste_begin immediately rechecks this bound pair before showing the launcher.
            return (__bridge_retained void *)target;
        }
        target.windowElement=attribute(ax,kAXFocusedWindowAttribute,deadline);
        target.focusedElement=attribute(ax,kAXFocusedUIElementAttribute,deadline);
        if (!isElement(target.windowElement)||!isElement(target.focusedElement)||!current(target,deadline)) return NULL;
        return (__bridge_retained void *)target;
    }
}
void *uipilot_selection_bind(void) { return bindTarget(NO,NULL); }
void *uipilot_paste_bind(NSString *__strong *reason) { return bindTarget(YES,reason); }
void uipilot_selection_release(void *target) { if (target) CFRelease(target); }
bool uipilot_selection_current(void *target) {
    @autoreleasepool { return target && current((__bridge UiSelectionTarget *)target,now()+0.15); }
}
int uipilot_selection_read(void *opaque,uint8_t *bytes,size_t capacity) {
    if (!opaque || !bytes || capacity!=8192) return -1;
    @autoreleasepool {
        const double deadline=now()+0.15;
        UiSelectionTarget *target=(__bridge UiSelectionTarget *)opaque;
        if (!current(target,deadline)) return now()>deadline ? -5 : -2;
        if (!permitsText(target.focusedElement,deadline)) return now()>deadline ? -5 : -1;
        id selection=attribute(target.focusedElement,kAXSelectedTextAttribute,deadline);
        if (now()>deadline) return -5;
        if (![selection isKindOfClass:NSString.class]) return -1;
        NSString *text=selection;
        if (text.length>8192 || [text lengthOfBytesUsingEncoding:NSUTF8StringEncoding]>8192) return -3;
        NSData *encoded=[text dataUsingEncoding:NSUTF8StringEncoding];
        if (!current(target,deadline)) return now()>deadline ? -5 : -2;
        if (!encoded) return -4;
        [encoded getBytes:bytes length:encoded.length];
        return (int)encoded.length;
    }
}
