#import <AVFAudio/AVFAudio.h>
#import <Foundation/Foundation.h>

// Only the host's single audio worker calls these functions. Bytes have already
// passed the fixed-path, digest, strict PCM and duration checks for this round.
static AVAudioPlayer *alarmPlayer;
bool uipilot_timer_audio_start(const uint8_t *bytes, size_t count) {
    if (!bytes || count < 44 || count > 2*1024*1024) return false;
    @autoreleasepool {
        [alarmPlayer stop];
        alarmPlayer=nil;
        NSData *wav=[NSData dataWithBytes:bytes length:count];
        AVAudioPlayer *player=[[AVAudioPlayer alloc] initWithData:wav error:NULL];
        player.numberOfLoops=-1;
        if (!player || ![player prepareToPlay] || ![player play]) return false;
        alarmPlayer=player;
        return true;
    }
}
void uipilot_timer_audio_stop(void) {
    @autoreleasepool { [alarmPlayer stop]; alarmPlayer=nil; }
}
