// SPDX-License-Identifier: BSD-3-Clause
// Use the real Objective-C queue, command buffer, staging, blit encoder and
// callbacks. Only the runtime transfers and the FX dispatch itself are doubles.
#import "../plugin/fx314.m"
#include <assert.h>

struct rn_m2v_command {
    int count;
    struct { void *src, *dst; } copy[6];
};
static int live;
int rn_m2v_queue_with_limit(rn_m2v_device *dev, uint32_t limit, rn_m2v_queue **queue, char *err, size_t n) {
    assert(limit == 3);
    *queue = NULL;
    return 0;
}
static int prefixes, suffixes, failAt;
int rn_m2v_command_new(rn_m2v_queue *q, rn_m2v_command **out, char *err, size_t n) {
    assert(++live <= 3);
    *out = calloc(1, sizeof(**out));
    return !*out;
}
void rn_m2v_command_release(rn_m2v_command *c) { --live; free(c); }
int rn_m2v_blit_begin(rn_m2v_command *c, char *err, size_t n) { return !c; }
void rn_m2v_blit_end(rn_m2v_command *c) {}
static int record(rn_m2v_command *c, void *src, void *dst) {
    assert(c->count < 6 && src && dst);
    c->copy[c->count].src = src;
    c->copy[c->count++].dst = dst;
    return 0;
}
int rn_m2v_blit_copy_texture_to_buffer(rn_m2v_command *c, rn_m2v_texture *src, uint32_t s, uint32_t l,
    uint32_t x, uint32_t y, uint32_t z, uint32_t w, uint32_t h, uint32_t d,
    rn_m2v_buffer *dst, uint64_t offset, uint64_t row, uint64_t image, uint32_t flags, char *err, size_t n) {
    assert(w == 1 && h == 1 && d == 1 && row == 4 && image == 4 && !offset);
    return record(c, src, dst);
}
int rn_m2v_blit_copy_buffer_to_texture(rn_m2v_command *c, rn_m2v_buffer *src, uint64_t offset, uint64_t row,
    uint64_t image, uint32_t w, uint32_t h, uint32_t d, rn_m2v_texture *dst, uint32_t s, uint32_t l,
    uint32_t x, uint32_t y, uint32_t z, uint32_t flags, char *err, size_t n) {
    assert(w == 1 && h == 1 && d == 1 && row == 4 && image == 4 && !offset);
    return record(c, src, dst);
}
static void copyAll(rn_m2v_command *c) {
    for (int i = 0; i < c->count; ++i) memcpy(c->copy[i].dst, c->copy[i].src, 4);
}
int rn_m2v_command_commit(rn_m2v_command *c, char *err, size_t n) {
    if (++prefixes == failAt) { snprintf(err, n, "simulated transfer error"); return 1; }
    copyAll(c);
    return 0;
}
int rn_m2v_command_commit_async(rn_m2v_command *c, char *err, size_t n) {
    ++suffixes;
    copyAll(c);
    return 0;
}
int rn_m2v_command_wait(rn_m2v_command *c, char *err, size_t n) { return 0; }
int rn_m2v_command_wait_scheduled(const rn_m2v_command *c, char *err, size_t n) { return 0; }

@interface FXBuffer : RedNaviM2VBuffer { uint32_t word; }
@end
@implementation FXBuffer
- (rn_m2v_buffer *)handle { return (void *)&word; }
- (void *)contents { return &word; }
@end
@interface FXTexture : RedNaviM2VTexture { @public uint32_t word; }
@end
@implementation FXTexture
- (rn_m2v_texture *)handle { return (void *)&word; }
@end
@interface FXDevice : NSObject
@end
@implementation FXDevice
- (rn_m2v_device *)rnHandle { return NULL; }
- (id)newBufferWithLength:(NSUInteger)length options:(MTLResourceOptions)options {
    assert(length == 4 && options == MTLResourceStorageModeShared);
    FXBuffer *b = [FXBuffer new];
    b.length = length;
    b.device = self;
    return b;
}
@end
@interface FXDrawable : NSObject
@property(nonatomic) NSUInteger presentations;
@end
@implementation FXDrawable
- (void)present { self.presentations++; }
@end

static void check(int failure) {
    prefixes = suffixes = 0;
    failAt = failure;
    RNM2VFXQueue *q = RNM2VFXNewQueue([FXDevice new], 1);
    assert(q.maxCommandBufferCount == 1);
    RedNaviM2VCommandBuffer *cb = (id)[(id<MTLCommandQueue>)q commandBuffer];
    id<MTLCommandBuffer> commands = (id)cb;
    FXTexture *tex[5];
    for (int i = 0; i < 5; ++i) {
        tex[i] = [FXTexture new];
        tex[i].device = q.device;
        tex[i].width = tex[i].height = 1;
        tex[i]->word = i;
        [cb rnHold:tex[i]];
    }
    __block int calls = 0, completions = 0, scheduled = 0;
    uint32_t mapped[2][4] = {0};
    for (unsigned i=0; i<2; ++i) {
        RNFXTransfer t[4] = {0};
        int index[] = {i ? 4 : 0, i ? 0 : 1, 2, 3};
        uint32_t *words = mapped[i];
        for (int j=0; j<4; ++j) t[j] = (RNFXTransfer){(id)tex[index[j]], words+j, 4, 4};
        assert(encode(cb, t, 4, ^BOOL{
            assert(calls++ == i && words[1] == (i ? 6 : 1));
            words[0] = words[1] + words[2] + words[3];
            return failure != 3;
        }));
    }
    assert(!calls && !prefixes && !suffixes);
    FXDrawable *drawable = [FXDrawable new];
    [commands presentDrawable:(id)drawable];
    [commands addScheduledHandler:^(id ignored){ scheduled++; }];
    [commands addCompletedHandler:^(id ignored){ completions++; }];
    [commands commit];
    [commands waitUntilCompleted];
    assert(!dispatch_semaphore_wait(q.slots, DISPATCH_TIME_NOW));
    dispatch_semaphore_signal(q.slots);
    assert(completions == 1 && scheduled == !failure);
    assert(drawable.presentations == !failure && suffixes == !failure);
    if (!failure) {
        assert(calls == 2 && prefixes == 2 && tex[4]->word == 11 && !commands.error);
    } else {
        assert(commands.error && tex[4]->word == 4);
        assert(calls == (failure == 1 ? 0 : 1));
    }
}

int main(void) {
    for (int failure=0; failure<4; ++failure) @autoreleasepool { check(failure); }
    puts("M2V FX order, chained transfers, failed prefixes, failed FX and single presentation passed (no GPU)");
}
