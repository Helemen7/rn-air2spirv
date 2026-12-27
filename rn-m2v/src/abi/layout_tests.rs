// The linker checks names, but aggregate return conventions also depend on size.
use super::*;
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn clang_and_rust_agree_on_c_records() {
    let mut code = String::from("#include \"rn_m2v.h\"\n");
    macro_rules! check {
        ($c:ident, $r:ty) => {
            code.push_str(&format!(
                "_Static_assert(sizeof({0}) == {1} && _Alignof({0}) == {2}, \"{0} layout\");\n",
                stringify!($c),
                std::mem::size_of::<$r>(),
                std::mem::align_of::<$r>()
            ));
        };
    }
    check!(rn_m2v_target_stats, TargetStats);
    check!(rn_m2v_vertex_attr, RnVertexAttr);
    check!(rn_m2v_vertex_layout, RnVertexLayout);
    check!(rn_m2v_color_attachment, RnColorAttachment);
    check!(rn_m2v_constant, RnConstant);
    check!(rn_m2v_stencil_desc, RnStencilDesc);
    check!(rn_m2v_depth_stencil_desc, RnDepthStencilDesc);
    check!(rn_m2v_texture_desc, RnTextureDesc);
    check!(rn_m2v_x420_layout, X420Layout);
    check!(rn_m2v_sampler_desc, RnSamplerDesc);
    check!(rn_m2v_render_color_pass, RnRenderColorPass);
    check!(rn_m2v_render_depth_pass, RnRenderDepthPass);
    check!(rn_m2v_render_stencil_pass, RnRenderStencilPass);
    check!(rn_m2v_render_pass_info, RnRenderPassInfo);
    check!(rn_m2v_fn, Function);
    check!(rn_m2v_links, Links);
    check!(rn_m2v_kernel, Kernel);
    check!(rn_m2v_graphics, Graphics);
    check!(rn_m2v_mesh, Mesh);
    check!(rn_m2v_facts, Facts);
    check!(rn_m2v_caps, DeviceCaps);
    check!(rn_m2v_mesh_sizes, MeshSizes);
    check!(rn_m2v_patches, Patches);
    check!(rn_m2v_arg, Arg);
    check!(rn_m2v_icb_record, Record);
    check!(rn_m2v_icb_desc, IndirectDesc);
    check!(rn_m2v_fit, Fit);
    check!(rn_m2v_meta, Meta);
    check!(rn_m2v_reflect, ReflectionSink);
    let mut child = Command::new("clang")
        .args([
            "-std=c11",
            "-Werror",
            "-Iplugin",
            "-x",
            "c",
            "-fsyntax-only",
            "-",
        ])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(code.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
}
