#pragma once
#if !defined(UIPILOT_RUNTIME_LOCAL_QA) || defined(UIPILOT_SIGNED_INSTALLED)
#error Local QA page diagnostics require the local identity profile
#endif
#include "notes_storage_smoke.h"
#include "workbench_smoke.h"

// Only a fixed command from the authenticated host's local QA driver reaches these actions.
inline bool runLocalPageDiagnostic(NSDictionary* packet, CefRefPtr<CefFrame> frame,
                                  const std::string& entry, bool window, uint8_t flags) {
    NSString* op=packet[@"op"];
    if (window && flags==3 && [op isEqual:@"smokeWorkbench"] && packet.count==3) {
      if ([packet[@"case"] isEqual:@"actions"]) frame->ExecuteJavaScript(kWorkbenchActions,entry,0);
      else if ([packet[@"case"] isEqual:@"import"]) frame->ExecuteJavaScript(kWorkbenchImport,entry,0);
      else return false;
      return true;
    }
    if ([op isEqual:@"smokeNotesStorage"] && packet.count==2) {
      frame->ExecuteJavaScript(window ? kWindowStorageCheck : kNotesStorageCheck,entry,0);return true;
    }
    if(!window && [op isEqual:@"smokeProviderDom"] && packet.count==3 &&
        packet[@"translate"] && CFGetTypeID((__bridge CFTypeRef)packet[@"translate"])==CFBooleanGetTypeID()) {
      const char* check=[packet[@"translate"] boolValue]
        ? "if(document.querySelector('#source-text')?.value==='QaShareEdited' && document.body.textContent.includes('有道翻译未授权')) window.uipilotPluginPanel.setStatus({message:'QaTranslateOriginalPrefillVisible'})"
        : "if(document.querySelector('#ocr-text')?.readOnly && document.querySelector('#ocr-status')?.textContent.includes('授权百度 OCR')) window.uipilotPluginPanel.setStatus({message:'QaOcrOriginalErrorVisible'})";
      frame->ExecuteJavaScript(check,entry,0);return true;
    }
    if(window && [op isEqual:@"smokeTimerButton"] && packet.count==3) {
      NSString* button=packet[@"button"];
      if([button isEqual:@"shortStart"]) {
        frame->ExecuteJavaScript("window.uipilotPluginWindow.timer.start({durationMs:3000,completionMessage:'QaPomodoro'})",entry,0);
        return true;
      }
      if(![button isEqual:@"start"] && ![button isEqual:@"pause"] && ![button isEqual:@"reset"]) return false;
      NSString* click=[NSString stringWithFormat:@"document.getElementById('%@')?.click()",button];
      frame->ExecuteJavaScript(click.UTF8String,entry,0); return true;
    }
    return false;
}
