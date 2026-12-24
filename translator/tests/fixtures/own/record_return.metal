// SPDX-License-Identifier: LGPL-3.0-or-later
// Written for the tests of this repository: the vertex output has the same shape as a record nested in a constant buffer,
// and a helper that is not inlined fills it in a local variable.
// The IR next to it: xcrun metal -std=metal3.1 -O2 -c -target air64-apple-macos26.0 record_return.metal -o record_return.air, then llvm-dis.
#include <metal_stdlib>
using namespace metal;

struct Point { float4 position; float4 colour; };
struct Entry { Point point; uint group; uint pad[3]; };
struct Out { float4 position [[position]]; float4 colour [[user(locn0)]]; };

__attribute__((noinline)) static void fill(thread Point &p, uint vid, constant Entry &entry, device const float4 *offsets) {
    p.position = entry.point.position;
    p.colour = entry.point.colour;
    if (entry.group > vid) p.position += offsets[vid];
}

vertex Out record_return(uint vid [[vertex_id]], constant Entry &entry [[buffer(0)]], device const float4 *offsets [[buffer(1)]]) {
    Point p;
    fill(p, vid, entry, offsets);
    return { p.position, p.colour };
}
