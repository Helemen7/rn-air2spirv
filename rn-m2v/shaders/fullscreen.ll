; Owned Stage 2 fixture: a fullscreen triangle from vertex_id, constant fragment color.
source_filename = "fullscreen.metal"

define <4 x float> @fullscreen_vertex(i32 %vid) {
  %is1 = icmp eq i32 %vid, 1
  %is2 = icmp eq i32 %vid, 2
  %x = select i1 %is1, float 3.000000e+00, float -1.000000e+00
  %y = select i1 %is2, float 3.000000e+00, float -1.000000e+00
  %p0 = insertelement <4 x float> poison, float %x, i64 0
  %p1 = insertelement <4 x float> %p0, float %y, i64 1
  %p2 = insertelement <4 x float> %p1, float 0.000000e+00, i64 2
  %p3 = insertelement <4 x float> %p2, float 1.000000e+00, i64 3
  ret <4 x float> %p3
}

define <4 x float> @constant_color() {
  ret <4 x float> <float 2.500000e-01, float 5.000000e-01, float 7.500000e-01, float 1.000000e+00>
}

!air.vertex = !{!0}
!air.fragment = !{!3}
!0 = !{ptr @fullscreen_vertex, !1, !2}
!1 = !{!4}
!2 = !{!5}
!3 = !{ptr @constant_color, !6, !7}
!4 = !{!"air.position", !"air.arg_type_name", !"float4", !"air.arg_name", !"position"}
!5 = !{i32 0, !"air.vertex_id", !"air.arg_type_name", !"uint", !"air.arg_name", !"vid"}
!6 = !{!8}
!7 = !{}
!8 = !{!"air.render_target", i32 0, i32 0, !"air.arg_type_name", !"float4", !"air.arg_name", !"color"}
