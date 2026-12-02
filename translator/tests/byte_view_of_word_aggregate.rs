//! A byte read at a dynamic index through a local `union { uint4 }` (the shape an ASTC block decoder uses for its
//! 16-byte scratch). LLVM sees `getelementptr [16 x i8]` over a pointer to `{ <4 x i32> }`; Logical SPIR-V has
//! no pointer to a byte inside a word, so the byte is taken from the word at the load.
use metal2vulkan::passes::Stage;
use metal2vulkan::{disassemble, translate_sanitized_native};
use std::path::PathBuf;

fn tmp() -> PathBuf {
    let d = std::env::temp_dir().join(format!("m2v_byte_view_of_word_aggregate_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&d);
    d
}

const SHADER: &str = r#"target triple = "air64_v28-apple-macosx26.5.0"
%union.Block = type { <4 x i32> }
define internal i32 @pick(ptr %u, i32 %k) {
entry:
  %back = sub nuw nsw i32 15, %k
  %wide = zext i32 %back to i64
  %p = getelementptr inbounds [16 x i8], ptr %u, i64 0, i64 %wide
  %b = load i8, ptr %p, align 1
  %r = zext i8 %b to i32
  ret i32 %r
}
define <4 x float> @fs_pick(<4 x float> %pos, <4 x float> %c) {
entry:
  %a = alloca %union.Block, align 16
  %bits = fptosi <4 x float> %c to <4 x i32>
  %f0 = getelementptr inbounds %union.Block, ptr %a, i64 0, i32 0
  store <4 x i32> %bits, ptr %f0, align 16
  %x = extractelement <4 x float> %c, i32 0
  %k = fptosi float %x to i32
  %v = call i32 @pick(ptr %a, i32 %k)
  %f = uitofp i32 %v to float
  %o = insertelement <4 x float> %c, float %f, i32 0
  ret <4 x float> %o
}
!air.fragment = !{!0}
!0 = !{ptr @fs_pick, !1, !4}
!1 = !{!2}
!2 = !{!"air.render_target", i32 0, i32 0, !"air.arg_type_name", !"float4", !"air.arg_name", !"color"}
!4 = !{!5, !6}
!5 = !{i32 0, !"air.position", !"air.center", !"air.no_perspective", !"air.arg_type_name", !"float4", !"air.arg_name", !"pos"}
!6 = !{i32 1, !"air.fragment_input", !"user(locn0)", !"air.center", !"air.perspective", !"air.arg_type_name", !"float4", !"air.arg_name", !"c"}
"#;

#[test]
fn a_dynamic_byte_read_through_a_word_union_takes_the_byte_from_its_word() {
    let spv = translate_sanitized_native(SHADER, Stage::Fragment, &tmp()).expect("translate");
    let asm = disassemble(&spv).expect("disassemble");
    assert!(asm.contains("OpShiftRightLogical"), "the byte is shifted out of its word:\n{asm}");
    assert!(asm.contains("OpUConvert"), "and narrowed to a byte:\n{asm}");
}
