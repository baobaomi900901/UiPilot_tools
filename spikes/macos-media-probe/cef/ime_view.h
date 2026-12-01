#pragma once
#import <AppKit/AppKit.h>
#include "ime_wire.h"

// The fixture provides callbacks normally supplied by an input method. It never
// instantiates a system input method, posts an event, or orders its window.
@interface LocalCompositionView : NSView <NSTextInputClient> {
  NSString* _mark;
  NSRange _selection;
  uint64_t _generation;
}
@property(copy) void (^deliver)(uint32_t, Interactive::Composition);
@end
@implementation LocalCompositionView
- (BOOL)acceptsFirstResponder { return YES; }
- (BOOL)hasMarkedText { return _mark.length != 0; }
- (NSRange)markedRange { return _mark ? NSMakeRange(0,_mark.length) : NSMakeRange(NSNotFound,0); }
- (NSRange)selectedRange { return _selection; }
- (NSArray*)validAttributesForMarkedText { return @[]; }
- (BOOL)publish:(uint32_t)op generation:(uint64_t)generation string:(NSString*)s range:(NSRange)r {
  if (!self.deliver || self.window.firstResponder!=self || s.length>24 ||
      r.location>s.length || r.length>s.length-r.location) return NO;
  Interactive::Composition c;
  c.id=generation;c.length=s.length;c.start=r.location;c.end=NSMaxRange(r);
  if (s.length) [s getCharacters:reinterpret_cast<unichar*>(c.units) range:NSMakeRange(0,s.length)];
  if (!c.valid()) return NO;
  self.deliver(op,c);
  return YES;
}
- (void)setMarkedText:(id)value selectedRange:(NSRange)r replacementRange:(NSRange)replace {
  if (self.window.firstResponder!=self || replace.location!=NSNotFound) return;
  NSString* s=[value isKindOfClass:NSAttributedString.class] ? [value string] : value;
  if ([s isKindOfClass:NSString.class] && !s.length) { [self cancelMark];return; }
  if (![s isKindOfClass:NSString.class] || s.length>24 ||
      r.location>s.length || r.length>s.length-r.location) return;
  uint64_t next=_mark?_generation:_generation+1;
  if ([self publish:Interactive::mark generation:next string:s range:r]) {
    _generation=next;_mark=[s copy];_selection=r;
  }
}
- (void)insertText:(id)value replacementRange:(NSRange)replace {
  if (!_mark || replace.location!=NSNotFound) return;
  NSString* s=[value isKindOfClass:NSAttributedString.class] ? [value string] : value;
  if (![s isKindOfClass:NSString.class]) return;
  if (![self publish:Interactive::commit generation:_generation string:s range:NSMakeRange(s.length,0)]) return;
  _mark=nil;_selection=NSMakeRange(NSNotFound,0);
}
- (void)unmarkText {
  if (!_mark) return;
  if (![self publish:Interactive::finishComposition generation:_generation string:@"" range:NSMakeRange(0,0)]) return;
  _mark=nil;_selection=NSMakeRange(NSNotFound,0);
}
- (void)cancelMark {
  if (!_mark) return;
  [self publish:Interactive::cancel generation:_generation string:@"" range:NSMakeRange(0,0)];
  _mark=nil;_selection=NSMakeRange(NSNotFound,0);
}
- (void)keyDown:(NSEvent*)event {
  // Stand-in for the selected system input method interpreting this local event.
  if (self.window.firstResponder==self && [event.characters isEqualToString:@"n"]) {
    [self setMarkedText:@"中🙂文" selectedRange:NSMakeRange(1,2) replacementRange:NSMakeRange(NSNotFound,0)];
  }
}
- (BOOL)resignFirstResponder {
  [self cancelMark];
  return [super resignFirstResponder];
}
- (NSAttributedString*)attributedSubstringForProposedRange:(NSRange)range actualRange:(NSRangePointer)actual { return nil; }
- (NSUInteger)characterIndexForPoint:(NSPoint)p { return NSNotFound; }
- (NSRect)firstRectForCharacterRange:(NSRange)r actualRange:(NSRangePointer)actual { return NSZeroRect; }
- (void)doCommandBySelector:(SEL)selector {}
@end
