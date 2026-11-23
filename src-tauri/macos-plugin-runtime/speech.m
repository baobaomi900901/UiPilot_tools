#import <AVFAudio/AVFAudio.h>
#import <Foundation/Foundation.h>

// Called only on the host speech worker. Select an installed Apple system
// voice by exact identifier. No personal voice authorization or voice download.
static BOOL allowed(AVSpeechSynthesisVoice *voice) {
    return [voice.identifier hasPrefix:@"com.apple."] &&
        !(voice.voiceTraits & AVSpeechSynthesisVoiceTraitIsPersonalVoice);
}
bool uipilot_speech_voices(void *ctx, void (*visit)(void *, const char *, const char *, const char *)) {
    @autoreleasepool {
        for (AVSpeechSynthesisVoice *voice in AVSpeechSynthesisVoice.speechVoices)
            if (allowed(voice)) visit(ctx, voice.identifier.UTF8String, voice.name.UTF8String, voice.language.UTF8String);
        return true;
    }
}

@interface UiSpeech : NSObject <AVSpeechSynthesizerDelegate>
@property(strong) AVSpeechSynthesizer *synth;
@property(strong) AVSpeechUtterance *utterance;
@property(atomic) BOOL finished;
@end
@implementation UiSpeech
- (void)speechSynthesizer:(AVSpeechSynthesizer *)synth didFinishSpeechUtterance:(AVSpeechUtterance *)utterance {
    if (utterance == self.utterance) self.finished=YES;
}
@end

void *uipilot_speech_start(const char *voiceId,const uint8_t *text,size_t length) {
    if (!voiceId || !text || !length || length>16384) return NULL;
    @autoreleasepool {
        NSString *idString=[NSString stringWithUTF8String:voiceId];
        AVSpeechSynthesisVoice *voice=[AVSpeechSynthesisVoice voiceWithIdentifier:idString];
        if (!voice || !allowed(voice)) return NULL;
        NSString *plain=[[NSString alloc] initWithBytes:text length:length encoding:NSUTF8StringEncoding];
        if (!plain) return NULL;
        UiSpeech *owner=[UiSpeech new];
        owner.synth=[AVSpeechSynthesizer new];
        owner.synth.delegate=owner;
        owner.utterance=[AVSpeechUtterance speechUtteranceWithString:plain];
        owner.utterance.voice=voice;
        [owner.synth speakUtterance:owner.utterance];
        return (__bridge_retained void *)owner;
    }
}
bool uipilot_speech_finished(void *handle) {
    @autoreleasepool {
        [[NSRunLoop currentRunLoop] runMode:NSDefaultRunLoopMode beforeDate:NSDate.date];
        return ((__bridge UiSpeech *)handle).finished;
    }
}
bool uipilot_speech_stop(void *handle) {
    @autoreleasepool {
        UiSpeech *owner=(__bridge UiSpeech *)handle;
        if (!owner.finished && ![owner.synth stopSpeakingAtBoundary:AVSpeechBoundaryImmediate] && owner.synth.isSpeaking) return false;
        owner.synth.delegate=nil;
        CFRelease(handle);
        return true;
    }
}
