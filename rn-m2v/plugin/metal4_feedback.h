// SPDX-License-Identifier: LGPL-3.0-or-later
#pragma once
#import <Metal/Metal.h>

// Optional rn-m2v extension for callers needing completion when the system
// commit options object has no handler accessor. No global Metal hooks.
@protocol RNM2V4QueueFeedback <NSObject>
- (void)rnCommit:(const id<MTL4CommandBuffer> [])buffers count:(NSUInteger)count
        feedback:(MTL4CommitFeedbackHandler)handler;
@end
