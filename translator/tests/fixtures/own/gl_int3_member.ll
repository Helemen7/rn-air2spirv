; SPDX-License-Identifier: LGPL-3.0-or-later
; Written by hand for the tests of this repository, not taken from an application.
; A uniform block is a byte buffer to Apple's GL: a member is a GEP over floats, loaded with the member's own type.
; Here an int3 at offset 0 (the GEP is the buffer itself) scales a triangle and an int3 at offset 32 moves it.
target datalayout = "e-p:64:64:64-i1:8:8-i8:8:8-i16:16:16-i32:32:32-i64:64:64-f32:32:32-f64:64:64-v16:16:16-v24:32:32-v32:32:32-v48:64:64-v64:64:64-v96:128:128-v128:128:128-v192:256:256-v256:256:256-v512:512:512-v1024:1024:1024-n8:16:32"
target triple = "air64-apple-macosx"

declare <3 x float> @air.convert.f.v3f32.s.v3i32(<3 x i32>) #0

define { <4 x float> } @place(<3 x float> %corner, ptr addrspace(2) %block) #1 {
entry:
  %scale.ptr = getelementptr float, ptr addrspace(2) %block, i32 0
  %scale.int = load <3 x i32>, ptr addrspace(2) %scale.ptr, align 16
  %move.ptr = getelementptr float, ptr addrspace(2) %block, i32 8
  %move.int = load <3 x i32>, ptr addrspace(2) %move.ptr, align 16
  %scale = call <3 x float> @air.convert.f.v3f32.s.v3i32(<3 x i32> %scale.int)
  %move = call <3 x float> @air.convert.f.v3f32.s.v3i32(<3 x i32> %move.int)
  %scaled = fmul <3 x float> %corner, %scale
  %moved = fadd <3 x float> %scaled, %move
  %wide = shufflevector <3 x float> %moved, <3 x float> undef, <4 x i32> <i32 0, i32 1, i32 2, i32 2>
  %position = insertelement <4 x float> %wide, float 1.000000e+00, i64 3
  %out = insertvalue { <4 x float> } undef, <4 x float> %position, 0
  ret { <4 x float> } %out
}

attributes #0 = { nounwind memory(none) }
attributes #1 = { nounwind }

!air.vertex = !{!0}
!air.version = !{!6}
!air.language_version = !{!7}
!llvm.module.flags = !{}

!0 = !{ptr @place, !1, !3}
!1 = !{!2}
!2 = !{!"air.position", !"air.arg_type_name", !"float4", !"air.arg_name", !"position"}
!3 = !{!4, !5}
!4 = !{i32 0, !"air.vertex_input", !"air.location_index", i32 0, i32 1, !"corner", !"air.arg_type_name", !"float3", !"air.arg_name", !"corner"}
!5 = !{i32 1, !"air.buffer", !"air.buffer_size", i32 48, !"air.location_index", i32 5, i32 1, !"air.read", !"air.arg_type_name", !"uchar", !"air.arg_name", !"block"}
!6 = !{i32 2, i32 3, i32 0}
!7 = !{!"OpenGL GLSL", i32 1, i32 0, i32 0}
