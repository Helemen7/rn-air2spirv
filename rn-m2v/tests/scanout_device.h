#pragma once
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#ifdef __cplusplus
extern "C" {
#endif
#import "rn_m2v.h"

// Offscreen only. No display user client and no registration as a Metal driver.
@protocol RNScanoutTestDevice
- (id<MTLTexture>)newLinearTarget:(uint32_t)width height:(uint32_t)height pitch:(uint64_t)pitch;
- (BOOL)sampleAfterIdle:(rn_m2v_target_stats *)out;
@end
id<MTLDevice, RNScanoutTestDevice> rn_open_test_device(const char *loader, const char *icd);
#ifdef __cplusplus
}
#endif
