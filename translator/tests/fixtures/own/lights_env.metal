// SPDX-License-Identifier: LGPL-3.0-or-later
// Written for the tests of this repository: two shadow maps whose texture and sampler reach a helper that is not inlined
// through one local object of pointers, the way WebGL2 shaders arrive after ANGLE.
// The IR next to it: xcrun metal -std=metal3.1 -O2 -c -target air64-apple-macos26.0 lights_env.metal -o lights_env.air, then llvm-dis.
// lights_env_after_field.ll is the same with -DLEADING_FIELD: the pointers no longer start at the object's own address.
#include <metal_stdlib>
using namespace metal;

struct PairEnv { thread const depth2d<float> *map; thread const sampler *cmp; };
struct AllEnvs {
#ifdef LEADING_FIELD
    float2 bias;
#endif
    PairEnv lights[2];
};
struct Varyings { float4 position [[position]]; float3 a [[user(a)]]; float3 b [[user(b)]]; };

__attribute__((noinline)) static float tap(thread const PairEnv &env, float3 where) {
    return env.map->sample_compare(*env.cmp, where.xy, where.z, level(0));
}

fragment float4 lights_env(Varyings in [[stage_in]], array<depth2d<float>, 2> maps [[texture(0)]], array<sampler, 2> cmps [[sampler(0)]]) {
    AllEnvs envs;
#ifdef LEADING_FIELD
    envs.bias = in.position.xy;
#endif
    for (uint i = 0; i < 2; i++) { envs.lights[i].map = &maps[i]; envs.lights[i].cmp = &cmps[i]; }
    return float4(tap(envs.lights[0], in.a), tap(envs.lights[1], in.b), 0, 1);
}
