; SPDX-License-Identifier: LGPL-3.0-or-later
; Written by hand for the tests of this repository, not taken from an application.
; As gl_sampler_unit.ll with four pairs, two calls that each store the same unit first, and switch cases that are neither
; in unit order nor in pair order: unit 5 is the third pair.
target datalayout = "e-p:64:64:64-i1:8:8-i8:8:8-i16:16:16-i32:32:32-i64:64:64-f32:32:32-f64:64:64-v16:16:16-v24:32:32-v32:32:32-v48:64:64-v64:64:64-v96:128:128-v128:128:128-v192:256:256-v256:256:256-v512:512:512-v1024:1024:1024-n8:16:32"
target triple = "air64-apple-macosx"

declare { <4 x float>, i8 } @air.sample_texture_2d.v4f32(ptr addrspace(1), ptr addrspace(2), <2 x float>, i1, <2 x i32>, i1, float, float, i32) #1

define { <4 x float> } @entry_fragment(<2 x float> %uv, ptr addrspace(1) %t0, ptr addrspace(1) %t1, ptr addrspace(1) %t2, ptr addrspace(1) %t3, ptr addrspace(2) %s0, ptr addrspace(2) %s1, ptr addrspace(2) %s2, ptr addrspace(2) %s3) #0 {
entry:
  %unit = alloca i32, align 4
  %texel0 = alloca <4 x float>, align 16
  %texel1 = alloca <4 x float>, align 16
  br label %body

body:
  store i32 5, ptr %unit, align 4
  call void @fetch_unit(ptr %texel0, ptr %unit, <2 x float> %uv, ptr addrspace(1) %t0, ptr addrspace(1) %t1, ptr addrspace(1) %t2, ptr addrspace(1) %t3, ptr addrspace(2) %s0, ptr addrspace(2) %s1, ptr addrspace(2) %s2, ptr addrspace(2) %s3)
  %uv1 = fadd <2 x float> %uv, <float 5.000000e-01, float 2.500000e-01>
  store i32 5, ptr %unit, align 4
  call void @fetch_unit(ptr %texel1, ptr %unit, <2 x float> %uv1, ptr addrspace(1) %t0, ptr addrspace(1) %t1, ptr addrspace(1) %t2, ptr addrspace(1) %t3, ptr addrspace(2) %s0, ptr addrspace(2) %s1, ptr addrspace(2) %s2, ptr addrspace(2) %s3)
  %c0 = load <4 x float>, ptr %texel0, align 16
  %c1 = load <4 x float>, ptr %texel1, align 16
  %sum = fadd <4 x float> %c0, %c1
  %out = insertvalue { <4 x float> } undef, <4 x float> %sum, 0
  ret { <4 x float> } %out
}

define internal void @fetch_unit(ptr %result, ptr %unit, <2 x float> %uv, ptr addrspace(1) %t0, ptr addrspace(1) %t1, ptr addrspace(1) %t2, ptr addrspace(1) %t3, ptr addrspace(2) %s0, ptr addrspace(2) %s1, ptr addrspace(2) %s2, ptr addrspace(2) %s3) #0 {
start:
  %u = load i32, ptr %unit, align 4
  switch i32 %u, label %picked [
    i32 2, label %unit2
    i32 5, label %unit5
    i32 3, label %unit3
  ]

unit2:
  br label %picked

unit5:
  br label %picked

unit3:
  br label %picked

picked:
  %texture = phi ptr addrspace(1) [ %t0, %start ], [ %t1, %unit2 ], [ %t2, %unit5 ], [ %t3, %unit3 ]
  %sampler = phi ptr addrspace(2) [ %s0, %start ], [ %s1, %unit2 ], [ %s2, %unit5 ], [ %s3, %unit3 ]
  %sampled = call { <4 x float>, i8 } @air.sample_texture_2d.v4f32(ptr addrspace(1) %texture, ptr addrspace(2) %sampler, <2 x float> %uv, i1 false, <2 x i32> zeroinitializer, i1 false, float 0.000000e+00, float 0.000000e+00, i32 0) #0
  %colour = extractvalue { <4 x float>, i8 } %sampled, 0
  store <4 x float> %colour, ptr %result, align 16
  ret void
}

attributes #0 = { nounwind }
attributes #1 = { nounwind memory(read) }

!air.fragment = !{!0}
!air.version = !{!1}
!air.language_version = !{!2}
!llvm.module.flags = !{}

!0 = !{ptr @entry_fragment, !3, !5}
!1 = !{i32 2, i32 3, i32 0}
!2 = !{!"OpenGL GLSL", i32 1, i32 0, i32 0}
!3 = !{!4}
!4 = !{!"air.render_target", i32 0, i32 0, !"air.arg_type_name", !"float4"}
!5 = !{!10, !11, !12, !13, !14, !15, !16, !17, !18}
!10 = !{i32 0, !"air.fragment_input", !"user(uv)", !"air.center", !"air.perspective", !"air.arg_type_name", !"float2", !"air.arg_name", !"uv"}
!11 = !{i32 1, !"air.texture", !"air.location_index", i32 0, i32 1, !"air.sample", !"air.arg_type_name", !"texture2d<float, sample>", !"air.arg_name", !"t0"}
!12 = !{i32 2, !"air.texture", !"air.location_index", i32 1, i32 1, !"air.sample", !"air.arg_type_name", !"texture2d<float, sample>", !"air.arg_name", !"t1"}
!13 = !{i32 3, !"air.texture", !"air.location_index", i32 2, i32 1, !"air.sample", !"air.arg_type_name", !"texture2d<float, sample>", !"air.arg_name", !"t2"}
!14 = !{i32 4, !"air.texture", !"air.location_index", i32 3, i32 1, !"air.sample", !"air.arg_type_name", !"texture2d<float, sample>", !"air.arg_name", !"t3"}
!15 = !{i32 5, !"air.sampler", !"air.location_index", i32 0, i32 1, !"air.arg_type_name", !"sampler", !"air.arg_name", !"s0"}
!16 = !{i32 6, !"air.sampler", !"air.location_index", i32 1, i32 1, !"air.arg_type_name", !"sampler", !"air.arg_name", !"s1"}
!17 = !{i32 7, !"air.sampler", !"air.location_index", i32 2, i32 1, !"air.arg_type_name", !"sampler", !"air.arg_name", !"s2"}
!18 = !{i32 8, !"air.sampler", !"air.location_index", i32 3, i32 1, !"air.arg_type_name", !"sampler", !"air.arg_name", !"s3"}
