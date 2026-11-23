// Offline delegate/ownership check. No synthesizer or voice is created.
#import "../speech.m"
#include <assert.h>
int main(void) {
    @autoreleasepool {
        UiSpeech *owner=[UiSpeech new];
        owner.utterance=[AVSpeechUtterance speechUtteranceWithString:@"fixture"];
        void *first=(__bridge_retained void *)owner;
        [owner speechSynthesizer:(id)owner didCancelSpeechUtterance:[AVSpeechUtterance speechUtteranceWithString:@"other"]];
        assert(uipilot_speech_finished(first)==0);
        [owner speechSynthesizer:(id)owner didCancelSpeechUtterance:owner.utterance];
        assert(uipilot_speech_finished(first)==2);
        assert(uipilot_speech_stop(first));
        UiSpeech *second=[UiSpeech new];
        second.utterance=[AVSpeechUtterance speechUtteranceWithString:@"next"];
        void *next=(__bridge_retained void *)second;
        [second speechSynthesizer:(id)owner didFinishSpeechUtterance:second.utterance];
        assert(uipilot_speech_finished(next)==1);
        assert(uipilot_speech_stop(next));
    }
}
