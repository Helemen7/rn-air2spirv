// SPDX-License-Identifier: LGPL-3.0-or-later
#include "metal4_resources.inc"
#include "metal4_encoding.inc"
#include "metal4_queue.inc"

// Registered devices inherit these IMPs by copying them, not by subclassing
// RedNaviM2VDevice. Only the common -rnHandle getter identifies a live owner.
static BOOL rn4_ready(RedNaviM2VDevice *device) {
    if (!device.rnHandle) return NO;
#ifdef RN_M2V_FX314
    if (RNM2VFXActive(device)) return NO;
#endif
    if (@available(macOS 26.0, *)) return YES;
    return NO;
}

static id rn4_queue(RedNaviM2VDevice *device, MTL4CommandQueueDescriptor *desc, NSError **error) {
    if (!rn4_ready(device)) return rn_pipeline_error(error, @"Metal 4 requires a live non-FX device");
    id queue = [(id<MTLDevice>)device newCommandQueue];
    if (![queue isKindOfClass:RedNaviM2VQueue.class] || !((RedNaviM2VQueue *)queue).handle ||
        ((RedNaviM2VQueue *)queue).device != device)
        return rn_pipeline_error(error, @"Metal 4 runtime queue creation failed");
    return [[RNM2V4Queue alloc] initWithQueue:queue descriptor:desc];
}
