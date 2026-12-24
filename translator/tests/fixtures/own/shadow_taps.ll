; ModuleID = 'own'
source_filename = "shadow_taps.metal"
target datalayout = "e-p:64:64:64-i1:8:8-i8:8:8-i16:16:16-i32:32:32-i64:64:64-f32:32:32-f64:64:64-v16:16:16-v24:32:32-v32:32:32-v48:64:64-v64:64:64-v96:128:128-v128:128:128-v192:256:256-v256:256:256-v512:512:512-v1024:1024:1024-n8:16:32"
target triple = "air64_v28-apple-macosx26.0.0"

; Function Attrs: mustprogress nofree nounwind willreturn memory(read)
define <4 x float> @shadow_taps(<4 x float> %0, <3 x float> %1, ptr addrspace(1) %2, ptr addrspace(2) readonly captures(none) %3) local_unnamed_addr #0 {
  %5 = shufflevector <3 x float> %1, <3 x float> poison, <2 x i32> <i32 0, i32 1>
  %6 = extractelement <3 x float> %1, i64 2
  %7 = tail call { <4 x float>, i8 } @air.gather_compare_depth_2d.f32(ptr addrspace(1) readonly captures(none) %2, ptr addrspace(2) readonly captures(none) %3, i32 1, <2 x float> %5, float %6, i1 true, <2 x i32> splat (i32 -1), i32 0) #3, !alias.scope !24
  %8 = extractvalue { <4 x float>, i8 } %7, 0
  %9 = tail call fast float @air.dot.v4f32(<4 x float> %8, <4 x float> splat (float 2.500000e-01)) #4
  %10 = tail call { <4 x float>, i8 } @air.gather_compare_depth_2d.f32(ptr addrspace(1) readonly captures(none) %2, ptr addrspace(2) readonly captures(none) %3, i32 1, <2 x float> %5, float %6, i1 true, <2 x i32> <i32 1, i32 -1>, i32 0) #3, !alias.scope !24
  %11 = extractvalue { <4 x float>, i8 } %10, 0
  %12 = tail call fast float @air.dot.v4f32(<4 x float> %11, <4 x float> splat (float 2.500000e-01)) #4
  %13 = fadd fast float %12, %9
  %14 = tail call { <4 x float>, i8 } @air.gather_compare_depth_2d.f32(ptr addrspace(1) readonly captures(none) %2, ptr addrspace(2) readonly captures(none) %3, i32 1, <2 x float> %5, float %6, i1 true, <2 x i32> <i32 -1, i32 1>, i32 0) #3, !alias.scope !24
  %15 = extractvalue { <4 x float>, i8 } %14, 0
  %16 = tail call fast float @air.dot.v4f32(<4 x float> %15, <4 x float> splat (float 2.500000e-01)) #4
  %17 = fadd fast float %13, %16
  %18 = tail call { <4 x float>, i8 } @air.gather_compare_depth_2d.f32(ptr addrspace(1) readonly captures(none) %2, ptr addrspace(2) readonly captures(none) %3, i32 1, <2 x float> %5, float %6, i1 true, <2 x i32> splat (i32 1), i32 0) #3, !alias.scope !24
  %19 = extractvalue { <4 x float>, i8 } %18, 0
  %20 = tail call fast float @air.dot.v4f32(<4 x float> %19, <4 x float> splat (float 2.500000e-01)) #4
  %21 = fadd fast float %17, %20
  %22 = fmul fast float %21, 2.500000e-01
  %23 = insertelement <4 x float> poison, float %22, i64 0
  %24 = shufflevector <4 x float> %23, <4 x float> poison, <4 x i32> zeroinitializer
  ret <4 x float> %24
}

; Function Attrs: mustprogress nofree nosync nounwind willreturn memory(none)
declare float @air.dot.v4f32(<4 x float>, <4 x float>) local_unnamed_addr #1

; Function Attrs: mustprogress nofree nounwind willreturn memory(argmem: read)
declare { <4 x float>, i8 } @air.gather_compare_depth_2d.f32(ptr addrspace(1) readonly captures(none), ptr addrspace(2) readonly captures(none), i32, <2 x float>, float, i1, <2 x i32>, i32) local_unnamed_addr #2

attributes #0 = { mustprogress nofree nounwind willreturn memory(read) "approx-func-fp-math"="true" "frame-pointer"="all" "min-legal-vector-width"="128" "no-builtins" "no-infs-fp-math"="true" "no-nans-fp-math"="true" "no-signed-zeros-fp-math"="true" "no-trapping-math"="true" "stack-protector-buffer-size"="8" "unsafe-fp-math"="true" }
attributes #1 = { mustprogress nofree nosync nounwind willreturn memory(none) }
attributes #2 = { mustprogress nofree nounwind willreturn memory(argmem: read) }
attributes #3 = { nounwind willreturn memory(argmem: read) }
attributes #4 = { nounwind willreturn memory(none) }

!llvm.module.flags = !{!0, !1, !2, !3, !4, !5, !6, !7, !8}
!air.fragment = !{!9}
!air.compile_options = !{!17, !18, !19}
!llvm.ident = !{!20}
!air.version = !{!21}
!air.language_version = !{!22}
!air.source_file_name = !{!23}

!0 = !{i32 2, !"SDK Version", [2 x i32] [i32 26, i32 2]}
!1 = !{i32 1, !"wchar_size", i32 4}
!2 = !{i32 7, !"frame-pointer", i32 2}
!3 = !{i32 7, !"air.max_device_buffers", i32 31}
!4 = !{i32 7, !"air.max_constant_buffers", i32 31}
!5 = !{i32 7, !"air.max_threadgroup_buffers", i32 31}
!6 = !{i32 7, !"air.max_textures", i32 128}
!7 = !{i32 7, !"air.max_read_write_textures", i32 8}
!8 = !{i32 7, !"air.max_samplers", i32 16}
!9 = !{ptr @shadow_taps, !10, !12}
!10 = !{!11}
!11 = !{!"air.render_target", i32 0, i32 0, !"air.arg_type_name", !"float4"}
!12 = !{!13, !14, !15, !16}
!13 = !{i32 0, !"air.position", !"air.center", !"air.no_perspective", !"air.arg_type_name", !"float4", !"air.arg_name", !"position", !"air.arg_unused"}
!14 = !{i32 1, !"air.fragment_input", !"user(shadow)", !"air.center", !"air.perspective", !"air.arg_type_name", !"float3", !"air.arg_name", !"shadow"}
!15 = !{i32 2, !"air.texture", !"air.location_index", i32 2, i32 1, !"air.sample", !"air.arg_type_name", !"depth2d<float, sample>", !"air.arg_name", !"map"}
!16 = !{i32 3, !"air.sampler", !"air.location_index", i32 1, i32 1, !"air.arg_type_name", !"sampler", !"air.arg_name", !"cmp"}
!17 = !{!"air.compile.denorms_disable"}
!18 = !{!"air.compile.fast_math_enable"}
!19 = !{!"air.compile.framebuffer_fetch_enable"}
!20 = !{!"Apple metal version 32023.864 (metalfe-32023.864)"}
!21 = !{i32 2, i32 8, i32 0}
!22 = !{!"Metal", i32 3, i32 1, i32 0}
!23 = !{!"shadow_taps.metal"}
!24 = !{!25, !27}
!25 = distinct !{!25, !26, !"air-alias-scope-textures"}
!26 = distinct !{!26, !"air-alias-scopes(shadow_taps)"}
!27 = distinct !{!27, !26, !"air-alias-scope-samplers"}
