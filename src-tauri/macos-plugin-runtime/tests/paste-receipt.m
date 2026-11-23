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
int main(void) {
    @autoreleasepool {
        MemoryBoard *board=[MemoryBoard new];
        NSCAssert(writeVerified((NSPasteboard *)board,@"  示例🙂\n")==board.changeCount,@"verified write");
        board.replace=YES;
        NSCAssert(writeVerified((NSPasteboard *)board,@"candidate")==-1,@"foreign owner");
        NSCAssert(board.foreign.textReads==0,@"must not read foreign text");
    }
}
