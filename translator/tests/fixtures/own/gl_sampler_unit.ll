; SPDX-License-Identifier: LGPL-3.0-or-later
; Written by hand for the tests of this repository, not taken from an application.
; A GLSL function taking a sampler2D, the way Apple's GL passes it: every texture/sampler pair, and a pointer to the unit
; meant, a constant the caller stores. The callee picks the pair with a switch, so its phis are of pointer type.
target datalayout = "e-p:64:64:64-i1:8:8-i8:8:8-i16:16:16-i32:32:32-i64:64:64-f32:32:32-f64:64:64-v16:16:16-v24:32:32-v32:32:32-v48:64:64-v64:64:64-v96:128:128-v128:128:128-v192:256:256-v256:256:256-v512:512:512-v1024:1024:1024-n8:16:32"
target triple = "air64-apple-macosx"

declare { <4 x float>, i8 } @air.sample_texture_2d.v4f32(ptr addrspace(1), ptr addrspace(2), <2 x float>, i1, <2 x i32>, i1, float, float, i32) #1

define { <4 x float> } @entry_vertex(<2 x float> %uv, ptr addrspace(1) %t0, ptr addrspace(1) %t1, ptr addrspace(2) %s0, ptr addrspace(2) %s1) #0 {
entry:
  %unit = alloca i32, align 4
  %texel0 = alloca <4 x float>, align 16
  br label %body

body:
  store i32 0, ptr %unit, align 4
  call void @fetch_unit(ptr %texel0, ptr %unit, <2 x float> %uv, ptr addrspace(1) %t0, ptr addrspace(1) %t1, ptr addrspace(2) %s0, ptr addrspace(2) %s1)
  %c0 = load <4 x float>, ptr %texel0, align 16
  %out = insertvalue { <4 x float> } undef, <4 x float> %c0, 0
  ret { <4 x float> } %out
}

define internal void @fetch_unit(ptr %result, ptr %unit, <2 x float> %uv, ptr addrspace(1) %t0, ptr addrspace(1) %t1, ptr addrspace(2) %s0, ptr addrspace(2) %s1) #0 {
start:
  %u = load i32, ptr %unit, align 4
  switch i32 %u, label %picked [
    i32 1, label %unit1
  ]

unit1:
  br label %picked

picked:
  %texture = phi ptr addrspace(1) [ %t0, %start ], [ %t1, %unit1 ]
  %sampler = phi ptr addrspace(2) [ %s0, %start ], [ %s1, %unit1 ]
  %sampled = call { <4 x float>, i8 } @air.sample_texture_2d.v4f32(ptr addrspace(1) %texture, ptr addrspace(2) %sampler, <2 x float> %uv, i1 false, <2 x i32> zeroinitializer, i1 true, float 0.000000e+00, float 0.000000e+00, i32 0) #0
  %colour = extractvalue { <4 x float>, i8 } %sampled, 0
  store <4 x float> %colour, ptr %result, align 16
  ret void
}

attributes #0 = { nounwind }
attributes #1 = { nounwind memory(read) }

!air.vertex = !{!0}
!air.version = !{!1}
!air.language_version = !{!2}
!llvm.module.flags = !{}

!0 = !{ptr @entry_vertex, !3, !5}
!1 = !{i32 2, i32 3, i32 0}
!2 = !{!"OpenGL GLSL", i32 1, i32 0, i32 0}
!3 = !{!4}
!4 = !{!"air.position", !"air.arg_type_name", !"float4", !"air.arg_name", !"position"}
!5 = !{!10, !11, !12, !13, !14}
!10 = !{i32 0, !"air.vertex_input", !"air.location_index", i32 0, i32 1, !"uv", !"air.arg_type_name", !"float2", !"air.arg_name", !"uv"}
!11 = !{i32 1, !"air.texture", !"air.location_index", i32 0, i32 1, !"air.sample", !"air.arg_type_name", !"texture2d<float, sample>", !"air.arg_name", !"t0"}
!12 = !{i32 2, !"air.texture", !"air.location_index", i32 1, i32 1, !"air.sample", !"air.arg_type_name", !"texture2d<float, sample>", !"air.arg_name", !"t1"}
!13 = !{i32 3, !"air.sampler", !"air.location_index", i32 0, i32 1, !"air.arg_type_name", !"sampler", !"air.arg_name", !"s0"}
!14 = !{i32 4, !"air.sampler", !"air.location_index", i32 1, i32 1, !"air.arg_type_name", !"sampler", !"air.arg_name", !"s1"}
