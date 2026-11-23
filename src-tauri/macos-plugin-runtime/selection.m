#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>

// A target retains the precise application instance, focused window and element.
// AXIsProcessTrusted never prompts. No synthetic copy or pasteboard read occurs.
@interface UiSelectionTarget : NSObject
@property(strong) NSRunningApplication *application;
@property(strong) id axApplication;
@property(strong) id windowElement;
@property(strong) id focusedElement;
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
static BOOL matchesTarget(UiSelectionTarget *target,double deadline) {
    if (now()>deadline || !target || target.application.terminated) return NO;
    id window=attribute(target.axApplication,kAXFocusedWindowAttribute,deadline);
    id focus=attribute(target.axApplication,kAXFocusedUIElementAttribute,deadline);
    if (!isElement(window)||!isElement(focus)||![window isEqual:target.windowElement]||![focus isEqual:target.focusedElement]) return NO;
    return [attribute(focus,kAXWindowAttribute,deadline) isEqual:window];
}
static BOOL current(UiSelectionTarget *target,double deadline) {
    return [NSWorkspace.sharedWorkspace.frontmostApplication isEqual:target.application] && matchesTarget(target,deadline);
}
bool uipilot_paste_target_current(void *opaque,bool foreground) {
    UiSelectionTarget *target=(__bridge UiSelectionTarget *)opaque;
    const double deadline=now()+0.15;
    return AXIsProcessTrusted() && target && (foreground ? current(target,deadline) : matchesTarget(target,deadline))
        && permitsText(target.focusedElement,deadline);
}
NSRunningApplication *uipilot_paste_application(void *opaque) {
    return ((__bridge UiSelectionTarget *)opaque).application;
}
void *uipilot_selection_bind(void) {
    @autoreleasepool {
        const double deadline=now()+0.15;
        if (!AXIsProcessTrusted()) return NULL;
        NSRunningApplication *app=NSWorkspace.sharedWorkspace.frontmostApplication;
        if (!app || app.terminated || app.processIdentifier<=0 || app.processIdentifier==NSProcessInfo.processInfo.processIdentifier) return NULL;
        id ax=CFBridgingRelease(AXUIElementCreateApplication(app.processIdentifier));
        if (!ax) return NULL;
        UiSelectionTarget *target=[UiSelectionTarget new];
        target.application=app;target.axApplication=ax;
        target.windowElement=attribute(ax,kAXFocusedWindowAttribute,deadline);
        target.focusedElement=attribute(ax,kAXFocusedUIElementAttribute,deadline);
        if (!isElement(target.windowElement)||!isElement(target.focusedElement)||!current(target,deadline)) return NULL;
        return (__bridge_retained void *)target;
    }
}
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
