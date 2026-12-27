// Private final-pass contract. Call only on the final output of the compositor.
// A plain IOSurface, a familiar size or a previous flip never opts in.
#pragma once
#import <Metal/Metal.h>
#import "rn_m2v.h"
#import <IOSurface/IOSurface.h>

typedef struct {
    BOOL displayOnly;        // complete redraw for every subsequent use
    BOOL noOtherReaders;     // includes CPU, capture, mirrors and GPU aliases
    BOOL unmodifiedOutput;   // no FX, interpolation, scaling or conversion
} RNM2VOutputContract;

@protocol RNM2VFinalOutput
// One call covers one pass. It is still encoded normally if the display
// service, the format or the lease does not qualify. Do not reuse the old
// host bytes for LOAD after a display-only publication.
- (id<MTLRenderCommandEncoder>)rnFinalEncoder:(MTLRenderPassDescriptor *)descriptor
                                    contract:(RNM2VOutputContract)contract;
@end

// Explicit compositor contract: retain this wrapper through its last GPU
// reader. No drawable, external reader or CPU access until a normal write
// on the queue has completed and published the whole surface.
@protocol RNM2VQueueHandoff
- (void)rnKeepOutputOnQueue:(id<MTLTexture>)texture;
- (BOOL)rnOutputUsage:(rn_m2v_output_usage *)usage;
@end

#ifdef RN_M2V_DCN_TARGETS
extern void RNM2VEnableTargets(id device);
#endif
