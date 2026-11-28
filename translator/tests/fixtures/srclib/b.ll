; ModuleID = 'nvmtl-air'
source_filename = "glsl shader"
target datalayout = "e-p:64:64:64-i1:8:8-i8:8:8-i16:16:16-i32:32:32-i64:64:64-f32:32:32-f64:64:64-v16:16:16-v24:32:32-v32:32:32-v48:64:64-v64:64:64-v96:128:128-v128:128:128-v192:256:256-v256:256:256-v512:512:512-v1024:1024:1024-n8:16:32"
target triple = "air64-apple-macosx"

%struct.int4 = type { [4 x i32] }
%struct.Shape = type { %struct.int4 }

declare void @llvm.memcpy.p0.p2.i64(ptr, ptr addrspace(2), i64, i1)
define { <4 x float> } @__main(ptr addrspace(2) %0) #1 {
entry:
  %s = alloca %struct.Shape, align 16
  call void @llvm.memcpy.p0.p2.i64(ptr align 16 %s, ptr addrspace(2) align 16 %0, i64 16, i1 false)
  %v = load <4 x float>, ptr %s, align 16
  %r = insertvalue { <4 x float> } undef, <4 x float> %v, 0
  ret { <4 x float> } %r
}

attributes #1 = { nounwind }

!air.vertex = !{!0}
!air.version = !{!7}
!air.language_version = !{!8}
!llvm.module.flags = !{}

!0 = !{ptr @__main, !1, !3}
!1 = !{!2}
!2 = !{!"air.position", !"air.arg_type_name", !"float4", !"air.arg_name", !"pos"}
!3 = !{!5}
!5 = !{i32 0, !"air.buffer", !"air.buffer_size", i32 16, !"air.location_index", i32 0, i32 1, !"air.read", !"air.address_space", i32 2, !"air.arg_type_size", i32 16, !"air.arg_type_align_size", i32 16, !"air.arg_type_name", !"Shape", !"air.arg_name", !"shapeUniform"}
!7 = !{i32 2, i32 3, i32 0}
!8 = !{!"Metal", i32 2, i32 3, i32 0}
