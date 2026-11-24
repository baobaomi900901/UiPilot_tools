// A pasteboard double exercises the real native receipt verifier. No system
// clipboard, Accessibility target or synthetic input is used.
#import "../paste.m"
void *uipilot_selection_bind(void) { return NULL; }
bool uipilot_paste_target_current(void *item,bool active) { return false; }
NSRunningApplication *uipilot_paste_application(void *item) { return nil; }

@interface ForeignItem : NSPasteboardItem
@property NSInteger textReads;
@end
@implementation ForeignItem
- (NSString *)stringForType:(NSPasteboardType)type {
    if ([type isEqual:NSPasteboardTypeString]) self.textReads++;
    return [super stringForType:type];
}
@end
@interface MemoryBoard : NSObject
@property NSInteger changeCount;
@property BOOL replace;
@property(strong) NSArray *pasteboardItems;
@property(strong) ForeignItem *foreign;
@end
@implementation MemoryBoard
- (NSInteger)clearContents { self.changeCount++; self.pasteboardItems=@[]; return self.changeCount; }
- (BOOL)writeObjects:(NSArray *)items {
    self.changeCount++;
    if (!self.replace) {self.pasteboardItems=items;return YES;}
    self.foreign=[ForeignItem new]; [self.foreign setString:@"another synthetic owner" forType:NSPasteboardTypeString];
    self.pasteboardItems=@[self.foreign];return YES;
}
@end
static void rejected(void *context,bool sent) {
    NSCAssert(!sent,@"a denied receipt cannot send");
    (*(int *)context)++;
}
static bool neverAuthorize(void *context,UiPasteUse effect,void *argument) {
    NSCAssert(NO,@"a consumed receipt cannot activate or submit");
    return false;
}
int main(void) {
    @autoreleasepool {
        // First finish rejects the missing history authorization, consuming the handle.
        // A later finish must stop before querying the target or any input/clipboard API.
        UiPasteReceipt *typed=[UiPasteReceipt new];
        typed.typedHistory=YES;
        int rejectedCalls=0;
        uipilot_paste_finish_async((__bridge void *)typed,&rejectedCalls,rejected);
        NSCAssert(typed.consumed,@"first finish consumes receipt");
        uipilot_history_finish_paste((__bridge void *)typed,&rejectedCalls,neverAuthorize,rejected);
        NSCAssert(rejectedCalls==2,@"one terminal result per finish attempt");
        MemoryBoard *board=[MemoryBoard new];
        NSCAssert(writeVerified((NSPasteboard *)board,@"  示例🙂\n")==board.changeCount,@"verified write");
        board.replace=YES;
        NSCAssert(writeVerified((NSPasteboard *)board,@"candidate")==-1,@"foreign owner");
        NSCAssert(board.foreign.textReads==0,@"must not read foreign text");
    }
}
