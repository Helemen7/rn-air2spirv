; ModuleID = 'own'
source_filename = "lights_env.metal"
target datalayout = "e-p:64:64:64-i1:8:8-i8:8:8-i16:16:16-i32:32:32-i64:64:64-f32:32:32-f64:64:64-v16:16:16-v24:32:32-v32:32:32-v48:64:64-v64:64:64-v96:128:128-v128:128:128-v192:256:256-v256:256:256-v512:512:512-v1024:1024:1024-n8:16:32"
target triple = "air64_v28-apple-macosx26.0.0"

%struct.AllEnvs = type { <2 x float>, [2 x %struct.PairEnv] }
%struct.PairEnv = type { ptr, ptr }
%"struct.metal::sampler" = type { ptr addrspace(2) }
%"struct.metal::depth2d" = type { ptr addrspace(1) }

; Function Attrs: convergent mustprogress nofree nounwind willreturn memory(read)
define <4 x float> @lights_env(<4 x float> %0, <3 x float> %1, <3 x float> %2, ptr byval([2 x ptr addrspace(1)]) %3, ptr byval([2 x ptr addrspace(2)]) %4) local_unnamed_addr #0 {
  %6 = alloca %struct.AllEnvs, align 8
  %7 = bitcast ptr %6 to ptr
  call void @llvm.lifetime.start.p0(ptr %6)
  %8 = shufflevector <4 x float> %0, <4 x float> poison, <2 x i32> <i32 0, i32 1>
  %9 = getelementptr inbounds %struct.AllEnvs, ptr %6, i64 0, i32 0
  store <2 x float> %8, ptr %9, align 8, !tbaa !25
  %10 = getelementptr inbounds %struct.AllEnvs, ptr %6, i64 0, i32 1, i64 0, i32 0
  %11 = bitcast ptr %10 to ptr
  store ptr %3, ptr %11, align 8, !tbaa !28
  %12 = getelementptr inbounds %struct.AllEnvs, ptr %6, i64 0, i32 1, i64 0, i32 1
  %13 = bitcast ptr %12 to ptr
  store ptr %4, ptr %13, align 8, !tbaa !31
  %14 = getelementptr inbounds [2 x ptr addrspace(1)], ptr %3, i64 0, i64 1
  %15 = getelementptr inbounds %struct.AllEnvs, ptr %6, i64 0, i32 1, i64 1, i32 0
  %16 = bitcast ptr %15 to ptr
  store ptr %14, ptr %16, align 8, !tbaa !28
  %17 = getelementptr inbounds [2 x ptr addrspace(2)], ptr %4, i64 0, i64 1
  %18 = getelementptr inbounds %struct.AllEnvs, ptr %6, i64 0, i32 1, i64 1, i32 1
  %19 = bitcast ptr %18 to ptr
  store ptr %17, ptr %19, align 8, !tbaa !31
  %20 = getelementptr inbounds %struct.AllEnvs, ptr %6, i64 0, i32 1, i64 0
  %21 = call fast fastcc float @_ZL3tapRK7PairEnvDv3_f(ptr noundef nonnull align 8 dereferenceable(16) %20, <3 x float> noundef %1) #4
  %22 = getelementptr inbounds %struct.AllEnvs, ptr %6, i64 0, i32 1, i64 1
  %23 = call fast fastcc float @_ZL3tapRK7PairEnvDv3_f(ptr noundef nonnull align 8 dereferenceable(16) %22, <3 x float> noundef %2) #4
  %24 = insertelement <4 x float> <float poison, float poison, float 0.000000e+00, float 1.000000e+00>, float %21, i64 0
  %25 = insertelement <4 x float> %24, float %23, i64 1
  call void @llvm.lifetime.end.p0(ptr %6)
  ret <4 x float> %25
}

; Function Attrs: convergent mustprogress nofree noinline nounwind willreturn memory(read)
define internal fastcc float @_ZL3tapRK7PairEnvDv3_f(ptr noundef nonnull readonly align 8 captures(none) dereferenceable(16) %0, <3 x float> noundef %1) unnamed_addr #1 {
  %3 = getelementptr inbounds %struct.PairEnv, ptr %0, i64 0, i32 0
  %4 = load ptr, ptr %3, align 8, !tbaa !28
  %5 = getelementptr inbounds %struct.PairEnv, ptr %0, i64 0, i32 1
  %6 = load ptr, ptr %5, align 8, !tbaa !31
  %7 = getelementptr inbounds %"struct.metal::sampler", ptr %6, i64 0, i32 0
  %8 = load ptr addrspace(2), ptr %7, align 8, !tbaa.struct !32
  %9 = shufflevector <3 x float> %1, <3 x float> poison, <2 x i32> <i32 0, i32 1>
  %10 = extractelement <3 x float> %1, i64 2
  %11 = getelementptr inbounds %"struct.metal::depth2d", ptr %4, i64 0, i32 0
  %12 = load ptr addrspace(1), ptr %11, align 8, !tbaa !35
  %13 = tail call { float, i8 } @air.sample_compare_depth_2d.f32(ptr addrspace(1) readonly captures(none) %12, ptr addrspace(2) readonly captures(none) %8, i32 1, <2 x float> %9, float %10, i1 true, <2 x i32> zeroinitializer, i1 true, float 0.000000e+00, float 0.000000e+00, i32 0) #5
  %14 = extractvalue { float, i8 } %13, 0
  ret float %14
}

; Function Attrs: convergent mustprogress nofree nounwind willreturn memory(argmem: read)
declare { float, i8 } @air.sample_compare_depth_2d.f32(ptr addrspace(1) readonly captures(none), ptr addrspace(2) readonly captures(none), i32, <2 x float>, float, i1, <2 x i32>, i1, float, float, i32) local_unnamed_addr #2

declare void @llvm.lifetime.start.i64(i64)

declare void @llvm.lifetime.end.i64(i64)

; Function Attrs: nocallback nofree nosync nounwind willreturn memory(argmem: readwrite)
declare void @llvm.lifetime.start.p0(ptr captures(none)) #3

; Function Attrs: nocallback nofree nosync nounwind willreturn memory(argmem: readwrite)
declare void @llvm.lifetime.end.p0(ptr captures(none)) #3

attributes #0 = { convergent mustprogress nofree nounwind willreturn memory(read) "approx-func-fp-math"="true" "frame-pointer"="all" "min-legal-vector-width"="128" "no-builtins" "no-infs-fp-math"="true" "no-nans-fp-math"="true" "no-signed-zeros-fp-math"="true" "no-trapping-math"="true" "stack-protector-buffer-size"="8" "unsafe-fp-math"="true" }
attributes #1 = { convergent mustprogress nofree noinline nounwind willreturn memory(read) "approx-func-fp-math"="true" "frame-pointer"="all" "min-legal-vector-width"="96" "no-builtins" "no-infs-fp-math"="true" "no-nans-fp-math"="true" "no-signed-zeros-fp-math"="true" "no-trapping-math"="true" "stack-protector-buffer-size"="8" "unsafe-fp-math"="true" }
attributes #2 = { convergent mustprogress nofree nounwind willreturn memory(argmem: read) }
attributes #3 = { nocallback nofree nosync nounwind willreturn memory(argmem: readwrite) }
attributes #4 = { convergent nobuiltin "no-builtins" }
attributes #5 = { convergent nounwind willreturn memory(argmem: read) }

!llvm.module.flags = !{!0, !1, !2, !3, !4, !5, !6, !7, !8}
!air.fragment = !{!9}
!air.compile_options = !{!18, !19, !20}
!llvm.ident = !{!21}
!air.version = !{!22}
!air.language_version = !{!23}
!air.source_file_name = !{!24}

!0 = !{i32 2, !"SDK Version", [2 x i32] [i32 26, i32 2]}
!1 = !{i32 1, !"wchar_size", i32 4}
!2 = !{i32 7, !"frame-pointer", i32 2}
!3 = !{i32 7, !"air.max_device_buffers", i32 31}
!4 = !{i32 7, !"air.max_constant_buffers", i32 31}
!5 = !{i32 7, !"air.max_threadgroup_buffers", i32 31}
!6 = !{i32 7, !"air.max_textures", i32 128}
!7 = !{i32 7, !"air.max_read_write_textures", i32 8}
!8 = !{i32 7, !"air.max_samplers", i32 16}
!9 = !{ptr @lights_env, !10, !12}
!10 = !{!11}
!11 = !{!"air.render_target", i32 0, i32 0, !"air.arg_type_name", !"float4"}
!12 = !{!13, !14, !15, !16, !17}
!13 = !{i32 0, !"air.position", !"air.center", !"air.no_perspective", !"air.arg_type_name", !"float4", !"air.arg_name", !"position"}
!14 = !{i32 1, !"air.fragment_input", !"user(a)", !"air.center", !"air.perspective", !"air.arg_type_name", !"float3", !"air.arg_name", !"a"}
!15 = !{i32 2, !"air.fragment_input", !"user(b)", !"air.center", !"air.perspective", !"air.arg_type_name", !"float3", !"air.arg_name", !"b"}
!16 = !{i32 3, !"air.texture", !"air.location_index", i32 0, i32 2, !"air.sample", !"air.arg_type_name", !"array<depth2d<float, sample>, 2>", !"air.arg_name", !"maps"}
!17 = !{i32 4, !"air.sampler", !"air.location_index", i32 0, i32 2, !"air.arg_type_name", !"array<sampler, 2>", !"air.arg_name", !"cmps"}
!18 = !{!"air.compile.denorms_disable"}
!19 = !{!"air.compile.fast_math_enable"}
!20 = !{!"air.compile.framebuffer_fetch_enable"}
!21 = !{!"Apple metal version 32023.864 (metalfe-32023.864)"}
!22 = !{i32 2, i32 8, i32 0}
!23 = !{!"Metal", i32 3, i32 1, i32 0}
!24 = !{!"lights_env.metal"}
!25 = !{!26, !26, i64 0}
!26 = !{!"omnipotent char", !27, i64 0}
!27 = !{!"Simple C++ TBAA"}
!28 = !{!29, !30, i64 0}
!29 = !{!"_ZTS7PairEnv", !30, i64 0, !30, i64 8}
!30 = !{!"any pointer", !26, i64 0}
!31 = !{!29, !30, i64 8}
!32 = !{i64 0, i64 8, !33}
!33 = !{!34, !34, i64 0}
!34 = !{!"__metal_sampler_t", !26, i64 0}
!35 = !{!36, !37, i64 0}
!36 = !{!"_ZTSN5metal7depth2dIfLNS_6accessE0EvEE", !37, i64 0}
!37 = !{!"__metal_depth_2d_t", !26, i64 0}
