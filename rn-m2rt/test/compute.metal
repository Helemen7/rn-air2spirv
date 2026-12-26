// SPDX-License-Identifier: LGPL-3.0-or-later
#include <metal_stdlib>
using namespace metal;
constant uint factor [[function_constant(0)]];
constant bool negate [[function_constant(1)]];
constant bool has_negate = is_function_constant_defined(negate);

kernel void scale(device const int *in [[buffer(0)]], device int *out [[buffer(1)]], constant int &add [[buffer(2)]], uint i [[thread_position_in_grid]]) {
    int v = in[i] * int(factor) + add;
    out[i] = has_negate && negate ? -v : v;
}
kernel void sum_groups(device const uint *in [[buffer(0)]], device uint *out [[buffer(1)]], device atomic_uint &total [[buffer(2)]],
                       threadgroup atomic_uint *local [[threadgroup(0)]], uint i [[thread_position_in_grid]], uint l [[thread_index_in_threadgroup]],
                       uint g [[threadgroup_position_in_grid]]) {
    if (l == 0) atomic_store_explicit(local, 0, memory_order_relaxed);
    threadgroup_barrier(mem_flags::mem_threadgroup);
    atomic_fetch_add_explicit(local, in[i], memory_order_relaxed);
    threadgroup_barrier(mem_flags::mem_threadgroup);
    if (l == 0) {
        uint v = atomic_load_explicit(local, memory_order_relaxed);
        out[g] = v;
        atomic_fetch_add_explicit(&total, v, memory_order_relaxed);
    }
}
struct Args { device uint *data; uint n; };
kernel void through_pointer(device Args &a [[buffer(0)]], uint i [[thread_position_in_grid]]) {
    if (i < a.n) a.data[i] ^= 0xffu;
}
