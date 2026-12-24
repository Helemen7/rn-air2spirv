// SPDX-License-Identifier: LGPL-3.0-or-later
// Written for the tests of this repository: four shadow taps with depth2d::gather_compare at constant offsets.
// The IR next to it: xcrun metal -std=metal3.1 -O2 -c -target air64-apple-macos26.0 shadow_taps.metal -o shadow_taps.air, then llvm-dis.
#include <metal_stdlib>
using namespace metal;

struct Varyings { float4 position [[position]]; float3 shadow [[user(shadow)]]; };

fragment float4 shadow_taps(Varyings in [[stage_in]], depth2d<float> map [[texture(2)]], sampler cmp [[sampler(1)]]) {
    float lit = 0;
    lit += dot(map.gather_compare(cmp, in.shadow.xy, in.shadow.z, int2(-1, -1)), float4(0.25f));
    lit += dot(map.gather_compare(cmp, in.shadow.xy, in.shadow.z, int2(1, -1)), float4(0.25f));
    lit += dot(map.gather_compare(cmp, in.shadow.xy, in.shadow.z, int2(-1, 1)), float4(0.25f));
    lit += dot(map.gather_compare(cmp, in.shadow.xy, in.shadow.z, int2(1, 1)), float4(0.25f));
    return float4(lit * 0.25f);
}
