#pragma once
#import "identity.h"
#ifdef UIPILOT_RUNTIME_LOCAL_QA
#define UIPILOT_RUNTIME_HOST "com.uipilot.launcher.local-qa"
#define UIPILOT_RUNTIME_SERVICE "com.uipilot.launcher.local-qa.plugin-runtime"
#else
#define UIPILOT_RUNTIME_HOST "com.uipilot.launcher"
#define UIPILOT_RUNTIME_SERVICE "com.uipilot.launcher.plugin-runtime"
#endif
#define UIPILOT_RUNTIME_BUNDLE @"Contents/XPCServices/PluginRuntime.xpc"
