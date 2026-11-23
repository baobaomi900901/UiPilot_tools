#import <Foundation/Foundation.h>
#import <UserNotifications/UserNotifications.h>

// Best-effort attention after durable host publication. Checking an existing
// authorization never asks the user to grant notification access.
void uipilot_present_plugin_message(const uint8_t *name, size_t nameLen, const uint8_t *text, size_t textLen) {
    if (!name || !text || !nameLen || !textLen || nameLen > 1024 || textLen > 2000) return;
    @autoreleasepool {
        NSString *title=[[NSString alloc] initWithBytes:name length:nameLen encoding:NSUTF8StringEncoding];
        NSString *body=[[NSString alloc] initWithBytes:text length:textLen encoding:NSUTF8StringEncoding];
        if (!title || !body) return;
        UNUserNotificationCenter *center=UNUserNotificationCenter.currentNotificationCenter;
        [center getNotificationSettingsWithCompletionHandler:^(UNNotificationSettings *settings){
            if (settings.authorizationStatus != UNAuthorizationStatusAuthorized &&
                settings.authorizationStatus != UNAuthorizationStatusProvisional) return;
            UNMutableNotificationContent *content=[UNMutableNotificationContent new];
            content.title=title;
            content.body=body;
            UNNotificationRequest *request=[UNNotificationRequest requestWithIdentifier:NSUUID.UUID.UUIDString content:content trigger:nil];
            [center addNotificationRequest:request withCompletionHandler:nil];
        }];
    }
}
