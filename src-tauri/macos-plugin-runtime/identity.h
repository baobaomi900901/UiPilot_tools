#pragma once
#import <Foundation/Foundation.h>
BOOL uipilot_runtime_entitlements_valid(id value, BOOL service, BOOL productHost);
BOOL uipilot_runtime_identity(NSURL *host, NSString *hostID, NSString *serviceID,
                              NSString *relativeService, BOOL runningService, BOOL productHost);
