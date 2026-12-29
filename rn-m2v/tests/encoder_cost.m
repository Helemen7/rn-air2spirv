// SPDX-License-Identifier: BSD-3-Clause
// Profile the real Metal encoder through its ABI boundary. The sinks below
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

static unsigned textures, buffers;
static char textureToken, bufferToken;

int rn_m2v_render_set_fragment_texture(rn_m2v_command *cmd, rn_m2v_texture *tex,
                                        uint32_t index, char *error, size_t size) {
    assert(!cmd && tex == (void *)&textureToken && index == textures % 8);
    ++textures;
    return 0;
}
int rn_m2v_render_set_vertex_buffer(rn_m2v_command *cmd, rn_m2v_buffer *buf,
                                     uint64_t offset, uint32_t index, char *error, size_t size) {
    assert(!cmd && buf == (void *)&bufferToken && index == 2 && offset == (buffers % 256) * 16);
    ++buffers;
    return 0;
}

static void checkBindings(id<MTLRenderCommandEncoder> encoder, unsigned frames) {
    RedNaviM2VTexture *texture = [RedNaviM2VTexture new];
    RedNaviM2VBuffer *buffer = [RedNaviM2VBuffer new];
    texture.handle = (void *)&textureToken;
    buffer.handle = (void *)&bufferToken;
    uint64_t start = clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW);
    for (unsigned i = 0; i < frames * 256; ++i) {
        [encoder setFragmentTexture:(id)texture atIndex:i % 8];
        [encoder setVertexBuffer:(id)buffer offset:(i % 256) * 16 atIndex:2];
    }
    uint64_t elapsed = clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW) - start;
    texture.handle = NULL;
    buffer.handle = NULL;
    assert(textures == frames * 256 && buffers == frames * 256);
    printf("bind_pairs=%u ns_per_pair=%.3f\n", textures, (double)elapsed / textures);
}

// Ordinary resources are owned by the runtime. The command also needs to
// keep heap placements and the owners of texture views alive.
static void checkHolds(void) {
    __attribute__((objc_precise_lifetime)) RedNaviM2VCommandBuffer *cmd = [RedNaviM2VCommandBuffer new];
    __weak id plainTex, plainBuf, placedTex, placedBuf, parentView, bufferView;
    @autoreleasepool {
        RedNaviM2VTexture *t = [RedNaviM2VTexture new];
        RedNaviM2VBuffer *b = [RedNaviM2VBuffer new];
        plainTex = t;
        plainBuf = b;
        rn_hold_texture(cmd, t);
        rn_hold_buffer(cmd, b);
        t = [RedNaviM2VTexture new];
        b = [RedNaviM2VBuffer new];
        t.heap = b.heap = [NSObject new];
        placedTex = t;
        placedBuf = b;
        rn_hold_texture(cmd, t);
        rn_hold_buffer(cmd, b);
        RedNaviM2VTexture *view = [RedNaviM2VTexture new];
        view.parentTexture = [RedNaviM2VTexture new];
        parentView = view;
        rn_hold_texture(cmd, view);
        view = [RedNaviM2VTexture new];
        view.buffer = [RedNaviM2VBuffer new];
        bufferView = view;
        rn_hold_texture(cmd, view);
        assert(!rn_hold_buffer(cmd, nil) && !rn_hold_texture(cmd, nil));
    }
    @autoreleasepool {
        assert(!plainTex && !plainBuf && placedTex && placedBuf && parentView && bufferView);
    }
    cmd = nil;
    assert(!placedTex && !placedBuf && !parentView && !bufferView);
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
        checkHolds();
        encoder.commands = cmd;
        checkBindings((id)encoder, frames);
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
