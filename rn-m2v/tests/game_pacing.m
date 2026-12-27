// SPDX-License-Identifier: BSD-3-Clause
#import "../plugin/game_pacing.h"
#include <assert.h>

static unsigned options;
unsigned rn_player_options(void) { return options; }

@interface TestLayer : NSObject
@property BOOL displaySyncEnabled;
@property BOOL presentsWithTransaction;
@property NSUInteger maximumDrawableCount;
@end
@implementation TestLayer
@end

int main(void) {
    @autoreleasepool {
        RNPlayerInterval s = {0};
        for (double t = 1; t < 1.1; t += .02) rn_player_sample(&s, t);
        assert(s.callbacks && s.callbacks == s.shown && !s.late);
        unsigned good = s.shown;
        rn_player_sample(&s, NAN);
        rn_player_sample(&s, 0);
        rn_player_sample(&s, s.last);
        rn_player_sample(&s, s.last - .002);
        rn_player_sample(&s, s.last + .030);
        assert(s.shown == good+1 && s.callbacks == good+5 && s.late == 1);

        TestLayer *layer = [TestLayer new];
        layer.displaySyncEnabled = YES;
        RNM2VPlayerPacing *p = [RNM2VPlayerPacing new];
        [p prepare:(id)layer timed:NO];
        assert(!layer.displaySyncEnabled);
        [p prepare:(id)layer timed:YES];
        assert(layer.displaySyncEnabled);
        [p prepare:(id)layer timed:NO];
        assert(layer.displaySyncEnabled);

        p = [RNM2VPlayerPacing new];
        [p prepare:(id)layer timed:YES];
        [p prepare:(id)layer timed:NO];
        assert(layer.displaySyncEnabled);
        p = [RNM2VPlayerPacing new];
        layer.presentsWithTransaction = YES;
        [p prepare:(id)layer timed:NO];
        assert(layer.displaySyncEnabled);

        layer.presentsWithTransaction = NO;
        layer.displaySyncEnabled = NO;
        p = [RNM2VPlayerPacing new];
        [p prepare:(id)layer timed:NO];
        [p prepare:(id)layer timed:YES];
        assert(!layer.displaySyncEnabled);

        layer.displaySyncEnabled = YES;
        p = [RNM2VPlayerPacing new];
        [p prepare:(id)layer timed:NO];
        assert(!layer.displaySyncEnabled);
        layer.displaySyncEnabled = YES;
        [p prepare:(id)layer timed:NO];
        assert(layer.displaySyncEnabled);
        puts("Player display policy and presentation counters passed");
    }
}
