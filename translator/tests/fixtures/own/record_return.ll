; ModuleID = 'own'
source_filename = "record_return.metal"
target datalayout = "e-p:64:64:64-i1:8:8-i8:8:8-i16:16:16-i32:32:32-i64:64:64-f32:32:32-f64:64:64-v16:16:16-v24:32:32-v32:32:32-v48:64:64-v64:64:64-v96:128:128-v128:128:128-v192:256:256-v256:256:256-v512:512:512-v1024:1024:1024-n8:16:32"
target triple = "air64_v28-apple-macosx26.0.0"

%struct.Point = type { <4 x float>, <4 x float> }
%struct.Entry = type { %struct.Point, i32, [3 x i32] }

; Function Attrs: convergent mustprogress nofree nosync nounwind willreturn memory(argmem: readwrite)
define <{ <4 x float>, <4 x float> }> @record_return(i32 noundef %0, ptr addrspace(2) noundef readonly align 16 captures(none) dereferenceable(48) "air-buffer-no-alias" %1, ptr addrspace(1) noundef readonly captures(none) "air-buffer-no-alias" %2) local_unnamed_addr #0 {
  %4 = alloca %struct.Point, align 16
  %5 = bitcast ptr %4 to ptr
  call void @llvm.lifetime.start.p0(ptr %4)
  call fastcc void @_ZL4fillR5PointjRU11MTLconstantK5EntryPU9MTLdeviceKDv4_f(ptr noundef nonnull align 16 dereferenceable(32) %4, i32 noundef %0, ptr addrspace(2) noundef align 16 dereferenceable(48) %1, ptr addrspace(1) noundef %2) #3
  %6 = getelementptr inbounds %struct.Point, ptr %4, i64 0, i32 0
  %7 = load <4 x float>, ptr %6, align 16, !tbaa !26
  %8 = getelementptr inbounds %struct.Point, ptr %4, i64 0, i32 1
  %9 = load <4 x float>, ptr %8, align 16, !tbaa !26
  call void @llvm.lifetime.end.p0(ptr %4)
  %10 = insertvalue <{ <4 x float>, <4 x float> }> undef, <4 x float> %7, 0
  %11 = insertvalue <{ <4 x float>, <4 x float> }> %10, <4 x float> %9, 1
  ret <{ <4 x float>, <4 x float> }> %11
}

; Function Attrs: mustprogress nofree noinline norecurse nosync nounwind willreturn memory(argmem: readwrite)
define internal fastcc void @_ZL4fillR5PointjRU11MTLconstantK5EntryPU9MTLdeviceKDv4_f(ptr noundef nonnull align 16 captures(none) dereferenceable(32) %0, i32 noundef %1, ptr addrspace(2) noundef readonly align 16 captures(none) dereferenceable(48) %2, ptr addrspace(1) noundef readonly captures(none) %3) unnamed_addr #1 {
  %5 = getelementptr inbounds %struct.Entry, ptr addrspace(2) %2, i64 0, i32 0, i32 0
  %6 = load <4 x float>, ptr addrspace(2) %5, align 16, !tbaa !26
  %7 = getelementptr inbounds %struct.Point, ptr %0, i64 0, i32 0
  store <4 x float> %6, ptr %7, align 16, !tbaa !26
  %8 = getelementptr inbounds %struct.Entry, ptr addrspace(2) %2, i64 0, i32 0, i32 1
  %9 = load <4 x float>, ptr addrspace(2) %8, align 16, !tbaa !26
  %10 = getelementptr inbounds %struct.Point, ptr %0, i64 0, i32 1
  store <4 x float> %9, ptr %10, align 16, !tbaa !26
  %11 = getelementptr inbounds %struct.Entry, ptr addrspace(2) %2, i64 0, i32 1
  %12 = load i32, ptr addrspace(2) %11, align 16, !tbaa !29
  %13 = icmp ugt i32 %12, %1
  br i1 %13, label %14, label %19

14:                                               ; preds = %4
  %15 = zext i32 %1 to i64
  %16 = getelementptr inbounds <4 x float>, ptr addrspace(1) %3, i64 %15
  %17 = load <4 x float>, ptr addrspace(1) %16, align 16, !tbaa !26
  %18 = fadd fast <4 x float> %17, %6
  store <4 x float> %18, ptr %7, align 16, !tbaa !26
  br label %19

19:                                               ; preds = %14, %4
  ret void
}

declare void @llvm.lifetime.start.i64(i64)

declare void @llvm.lifetime.end.i64(i64)

; Function Attrs: nocallback nofree nosync nounwind willreturn memory(argmem: readwrite)
declare void @llvm.lifetime.start.p0(ptr captures(none)) #2

; Function Attrs: nocallback nofree nosync nounwind willreturn memory(argmem: readwrite)
declare void @llvm.lifetime.end.p0(ptr captures(none)) #2

attributes #0 = { convergent mustprogress nofree nosync nounwind willreturn memory(argmem: readwrite) "approx-func-fp-math"="true" "frame-pointer"="all" "min-legal-vector-width"="0" "no-builtins" "no-infs-fp-math"="true" "no-nans-fp-math"="true" "no-signed-zeros-fp-math"="true" "no-trapping-math"="true" "stack-protector-buffer-size"="8" "unsafe-fp-math"="true" }
attributes #1 = { mustprogress nofree noinline norecurse nosync nounwind willreturn memory(argmem: readwrite) "approx-func-fp-math"="true" "frame-pointer"="all" "min-legal-vector-width"="0" "no-builtins" "no-infs-fp-math"="true" "no-nans-fp-math"="true" "no-signed-zeros-fp-math"="true" "no-trapping-math"="true" "stack-protector-buffer-size"="8" "unsafe-fp-math"="true" }
attributes #2 = { nocallback nofree nosync nounwind willreturn memory(argmem: readwrite) }
attributes #3 = { nobuiltin "no-builtins" }

!llvm.module.flags = !{!0, !1, !2, !3, !4, !5, !6, !7, !8}
!air.vertex = !{!9}
!air.compile_options = !{!19, !20, !21}
!llvm.ident = !{!22}
!air.version = !{!23}
!air.language_version = !{!24}
!air.source_file_name = !{!25}

!0 = !{i32 2, !"SDK Version", [2 x i32] [i32 26, i32 2]}
!1 = !{i32 1, !"wchar_size", i32 4}
!2 = !{i32 7, !"frame-pointer", i32 2}
!3 = !{i32 7, !"air.max_device_buffers", i32 31}
!4 = !{i32 7, !"air.max_constant_buffers", i32 31}
!5 = !{i32 7, !"air.max_threadgroup_buffers", i32 31}
!6 = !{i32 7, !"air.max_textures", i32 128}
!7 = !{i32 7, !"air.max_read_write_textures", i32 8}
!8 = !{i32 7, !"air.max_samplers", i32 16}
!9 = !{ptr @record_return, !10, !13}
!10 = !{!11, !12}
!11 = !{!"air.position", !"air.arg_type_name", !"float4", !"air.arg_name", !"position"}
!12 = !{!"air.vertex_output", !"user(locn0)", !"air.arg_type_name", !"float4", !"air.arg_name", !"colour"}
!13 = !{!14, !15, !18}
!14 = !{i32 0, !"air.vertex_id", !"air.arg_type_name", !"uint", !"air.arg_name", !"vid"}
!15 = !{i32 1, !"air.buffer", !"air.buffer_size", i32 48, !"air.location_index", i32 0, i32 1, !"air.read", !"air.address_space", i32 2, !"air.struct_type_info", !16, !"air.arg_type_size", i32 48, !"air.arg_type_align_size", i32 16, !"air.arg_type_name", !"Entry", !"air.arg_name", !"entry"}
!16 = !{!"air.struct_type_info", !17, i32 0, i32 32, i32 0, !"Point", !"point", i32 32, i32 4, i32 0, !"uint", !"group", i32 36, i32 4, i32 3, !"uint", !"pad"}
!17 = !{i32 0, i32 16, i32 0, !"float4", !"position", i32 16, i32 16, i32 0, !"float4", !"colour"}
!18 = !{i32 2, !"air.buffer", !"air.location_index", i32 1, i32 1, !"air.read", !"air.address_space", i32 1, !"air.arg_type_size", i32 16, !"air.arg_type_align_size", i32 16, !"air.arg_type_name", !"float4", !"air.arg_name", !"offsets"}
!19 = !{!"air.compile.denorms_disable"}
!20 = !{!"air.compile.fast_math_enable"}
!21 = !{!"air.compile.framebuffer_fetch_enable"}
!22 = !{!"Apple metal version 32023.864 (metalfe-32023.864)"}
!23 = !{i32 2, i32 8, i32 0}
!24 = !{!"Metal", i32 3, i32 1, i32 0}
!25 = !{!"record_return.metal"}
!26 = !{!27, !27, i64 0}
!27 = !{!"omnipotent char", !28, i64 0}
!28 = !{!"Simple C++ TBAA"}
!29 = !{!30, !32, i64 32}
!30 = !{!"_ZTS5Entry", !31, i64 0, !32, i64 32, !27, i64 36}
!31 = !{!"_ZTS5Point", !27, i64 0, !27, i64 16}
!32 = !{!"int", !27, i64 0}
