#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

// Host-only transport. The context owner handles RESOURCE, READY, TAKE, ACK and CLOSE.
// Replies are copied synchronously by the receiver before the callback returns.
enum UiPanelOp { UI_PANEL_RESOURCE = 1, UI_PANEL_READY, UI_PANEL_TAKE, UI_PANEL_ACK, UI_PANEL_CLOSE, UI_PANEL_HISTORY_LIST, UI_PANEL_HISTORY_CURRENT, UI_PANEL_KEYS_REQUIRED, UI_PANEL_KEYS_READY, UI_PANEL_KEYS_TAKE, UI_PANEL_STATUS, UI_PANEL_HISTORY_COPY, UI_PANEL_SHARE_RECEIVER, UI_PANEL_SHARE_CLAIM, UI_PANEL_SHARE_RECEIVED, UI_PANEL_SHARE_SOURCE, UI_PANEL_SHARE_READY_FAILED, UI_PANEL_IMAGE_EPOCH, UI_PANEL_IMAGE_TAKE, UI_PANEL_IMAGE_CLEAR, UI_PANEL_ACTION_ENABLED, UI_PANEL_ACTION, UI_PANEL_ACTION_CURRENT, UI_PANEL_SHARE_CHOOSE, UI_PANEL_SHARE_MENU, UI_PANEL_KEY_FINISHED, UI_WINDOW_PROFILE, UI_WINDOW_STORAGE, UI_WINDOW_FILE, UI_WINDOW_ACTION, UI_WINDOW_CURRENT, UI_WINDOW_TIMER, UI_PANEL_CLIPBOARD_DECLARED, UI_PANEL_CLIPBOARD_WRITE, UI_PANEL_SPEECH_DECLARED, UI_PANEL_SPEECH, UI_PANEL_HISTORY_REMOVE, UI_PANEL_HISTORY_CLEAR, UI_PANEL_STORAGE, UI_PANEL_CURRENT, UI_PANEL_HOST_EPOCH, UI_PANEL_HISTORY_PASTE, UI_PANEL_HISTORY_PASTE_OBSERVED, UI_PANEL_HISTORY_PASTE_SELECTED, UI_PANEL_CONTENT_ENTER };
enum UiPanelMime { UI_PANEL_JSON = 1, UI_PANEL_HTML, UI_PANEL_JS, UI_PANEL_CSS };
typedef void (*UiPanelReceive)(void *, uint32_t, const uint8_t *, size_t);
typedef bool (*UiPanelDispatch)(void *, uint32_t, const uint8_t *, size_t, void *, UiPanelReceive);
typedef void (*UiPanelContextRef)(void *);
void *uipilot_window_create(const uint8_t *script, size_t bytes);
void *uipilot_panel_create(const uint8_t *script, size_t bytes);
void *uipilot_panel_view(void *port);
// Attach exactly once. The caller retains context through close. Main thread only.
bool uipilot_panel_open(void *port, void *context, UiPanelDispatch dispatch, UiPanelContextRef hold, UiPanelContextRef release, const uint8_t *entry, size_t bytes);
bool uipilot_panel_choose_receiver(void *port, const uint8_t *json, size_t len, void *context, void (*complete)(void *, int32_t));
bool uipilot_panel_share_snapshot(void *port, const uint8_t *request, size_t len, void *context, void (*complete)(void *, const uint8_t *, size_t));
void uipilot_panel_image_changed(void *port);
void uipilot_panel_wake(void *port);
bool uipilot_panel_wake_keys(void *port, bool focus);
void *uipilot_panel_history_signal(void *port);
void uipilot_panel_history_changed(void *signal);
void uipilot_panel_release_signal(void *signal);
void uipilot_panel_close(void *port);
bool uipilot_window_pick_text(void *signal,void *context,void (*complete)(void *,int32_t,const uint8_t *,size_t));
void uipilot_window_timer_changed(void *signal);
void uipilot_window_document_closed(void *signal);
void uipilot_window_finish_picker(void *signal,bool focus);

void uipilot_panel_bind_main_webview(void *view);
