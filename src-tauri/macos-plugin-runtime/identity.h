#pragma once
#import <Foundation/Foundation.h>
#ifdef __cplusplus
extern "C" {
#endif
BOOL uipilot_runtime_entitlements_valid(id value, BOOL service, BOOL productHost, NSString *signedTeam);
BOOL uipilot_runtime_identity(NSURL *host, NSString *hostID, NSString *serviceID,
                              NSString *relativeService, BOOL runningService, BOOL productHost);
#ifdef UIPILOT_RUNTIME_LOCAL_QA
NSString *uipilot_runtime_local_peer_requirement(BOOL service);
bool uipilot_runtime_local_renderer_parent(void);
bool uipilot_runtime_local_renderer_attest(pid_t pid, const char *path);
@class UiRuntimeAdmission;
UiRuntimeAdmission *uipilot_runtime_local_admission(void);
NSString *uipilot_runtime_local_service_requirement(UiRuntimeAdmission *);
bool uipilot_runtime_local_worker_attest(UiRuntimeAdmission *, pid_t pid, pid_t broker);
#endif
#ifdef __cplusplus
}
#endif
