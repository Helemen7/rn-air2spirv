// SPDX-License-Identifier: BSD-3-Clause
// Profile the real Metal encoder through its ABI boundary. The two sinks below
// replace the Rust entry points in this executable only. No Metal device or GPU.
#import "objects.h"
#include <assert.h>
#include <time.h>

static unsigned draws, updates;
static BOOL refuse;
int rn_m2v_render_set_vertex_bytes(rn_m2v_command *cmd, const void *bytes, uint64_t length,
                                   uint32_t index, char *error, size_t size) {
    assert(!cmd && length == 8 && bytes && index == 1);
    ++updates;
    return 0;
}
int rn_m2v_render_draw_ex(rn_m2v_command *cmd, uint32_t type, uint32_t start, uint32_t count,
                          uint32_t instances, uint32_t base, char *error, size_t size) {
    assert(!cmd && type == MTLPrimitiveTypeTriangleStrip && start == 4 * (draws % 256));
    assert(count == 4 && instances == 1 && !base);
    ++draws;
    if (refuse) snprintf(error, size, "deliberate refusal");
    return refuse;
}

static void frame(id<MTLRenderCommandEncoder> encoder) {
    float shift[2] = {0.1f, 0.2f};
    [encoder setVertexBytes:shift length:sizeof shift atIndex:1];
    for (unsigned i = 0; i < 256; i++)
        [encoder drawPrimitives:MTLPrimitiveTypeTriangleStrip vertexStart:i * 4 vertexCount:4];
}

int main(int argc, char **argv) {
    @autoreleasepool {
        unsigned frames = argc > 1 ? 8192 : 4;
        RedNaviM2VCommandBuffer *cmd = [RedNaviM2VCommandBuffer new];
        RedNaviM2VRenderEncoder *encoder = [RedNaviM2VRenderEncoder new];
        frame((id)encoder);
        assert(!draws && !updates);
        encoder.commands = cmd;
        frame((id)encoder);
        uint64_t begin = clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW);
        for (unsigned i = 0; i < frames; ++i) frame((id)encoder);
        uint64_t elapsed = clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW) - begin;
        assert(draws == (frames + 1) * 256 && updates == frames + 1 && !cmd.error);
        refuse = YES;
        frame((id)encoder);
        NSError *first = cmd.error;
        assert([first.localizedDescription isEqual:@"deliberate refusal"]);
        [cmd recordFailure:@"later failure"];
        frame((id)encoder);
        assert(draws == (frames + 1) * 256 + 1 && updates == frames + 2 && cmd.error == first);
        [(id<MTLRenderCommandEncoder>)encoder endEncoding];
        frame((id)encoder);
        assert(!encoder.commands && updates == frames + 2);
        RedNaviM2VCommandBuffer *other = [RedNaviM2VCommandBuffer new];
        other.queue = [RedNaviM2VQueue new];
        encoder.commands = other;
        [(id<MTLCommandBuffer>)other commit];
        frame((id)encoder);
        [(id<MTLCommandBuffer>)other waitUntilCompleted];
        assert(other.committed && updates == frames + 2 && draws == (frames + 1) * 256 + 1);
        printf("frames=%u calls_per_frame=257 ns_per_call=%.3f\n", frames, (double)elapsed / frames / 257);
    }
    return 0;
}
