#pragma once
#import <Cocoa/Cocoa.h>
#include "include/cef_application_mac.h"
@interface ProbeApplication : NSApplication <CefAppProtocol> {
  BOOL handling_;
}
@end
@implementation ProbeApplication
- (BOOL)isHandlingSendEvent {
  return handling_;
}
- (void)setHandlingSendEvent:(BOOL)value {
  handling_ = value;
}
- (void)sendEvent:(NSEvent*)event {
  CefScopedSendingEvent scope;
  [super sendEvent:event];
}
@end
