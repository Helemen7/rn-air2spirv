//! Shrinks a function whose constants have their values. CoreAnimation draws nearly everything with one function of some 9000 lines of LLVM text and about 60 function
//! constants; a given set of constants leaves a few hundred lines of it. Metal's compiler folds the rest away before it generates code. The translator works on the text as
//! written, which cost seconds for every new set (the window server stalls for as long), so LLVM does the folding here first.

use crate::llvmc;

/// Below this many bytes of text the translation is quick, and the text is left as it is.
const WORTH_IT: usize = 64 * 1024;

/// The constants are folded and what they switch off goes; then the few helpers left are inlined where they are called (a colour program calls one helper of 900 lines per
/// opcode, and each call uses a handful of them) and folded again. No block is turned into a select: a select between two textures is harder on the translator than a branch.
const PIPELINE: &str = "globalopt,ipsccp,function(instsimplify,simplifycfg<no-speculate-blocks>,adce),globaldce,\
always-inline,function(sroa,sccp,instsimplify,simplifycfg<no-speculate-blocks>,adce),globaldce";

/// The text must shrink to less than one part in this many: a variant that decides everything at run time (`fc_generic`) does not, and goes through as it was written.
const SHRINKS: usize = 4;

/// The flags of `fast` without "no NaN" and "no infinity". CoreAnimation does compute with an infinite limit in some variants, and there LLVM would fold the whole colour to an
/// undefined value, where the text as written gives the number the hardware computes.
const FAST_FINITE: &str = " reassoc nsz arcp contract afn ";

/// The AIR functions that initializers call, by the start of their declaration, with a body LLVM can evaluate. VideoToolbox turns its predicates into numbers with the second.
const BODIES: [(&str, &str); 2] = [
    (
        "declare i8 @air.normalize_function_constant_predicate.i8(",
        "define internal i8 @air.normalize_function_constant_predicate.i8(i8 %x) alwaysinline {\n  %set = icmp ne i8 %x, 0\n  %one = zext i1 %set to i8\n  ret i8 %one\n}",
    ),
    ("declare float @air.convert.f.f32.u.i1(", "define internal float @air.convert.f.f32.u.i1(i1 %x) alwaysinline {\n  %f = uitofp i1 %x to float\n  ret float %f\n}"),
];

/// The specialized text with everything its constants switch off removed; None when it is small, has no constants, or LLVM cannot evaluate how the module derives its globals.
pub fn reduce(text: &str) -> Option<String> {
    if text.len() < WORTH_IT || !text.contains("section \"air.fc_initializer\"") || std::env::var_os("RN_AIR_NO_REDUCE").is_some() {
        return None;
    }
    let out = reduce_text(text)?;
    if std::env::var_os("RN_AIR_DEBUG").is_some() {
        eprintln!("specialized text: {} bytes, reduced {}", text.len(), out.len());
        if let Some(path) = std::env::var_os("RN_AIR_DEBUG_REDUCED") {
            let _ = std::fs::write(path, &out);
        }
    }
    (out.len() < text.len() / SHRINKS).then_some(out)
}

fn reduce_text(text: &str) -> Option<String> {
    let l = llvmc::llvm()?;
    let mut ctx = llvmc::Ctx::new(l);
    let prepared = prepare(text)?;
    let m = ctx.parse_text(&prepared, "specialized").and_then(|m| ctx.run_passes(m, PIPELINE).map(|_| m));
    let m = match m {
        Ok(m) => m,
        Err(e) => {
            if std::env::var_os("RN_AIR_DEBUG").is_some() {
                eprintln!("the specialized text was not reduced: {e}");
            }
            return None;
        }
    };
    let out = ctx.print(m);
    // an initializer that is still there was not evaluated, and its globals would be read with no value
    if out.contains("section \"air.static_init\"") {
        if std::env::var_os("RN_AIR_DEBUG").is_some() {
            eprintln!("the specialized text was not reduced: LLVM did not evaluate its initializers");
        }
        return None;
    }
    let text: String = out.lines().filter(|l| !l.starts_with("@llvm.global_ctors = ") && !l.starts_with("@llvm.compiler.used = ")).flat_map(|l| [l, "\n"]).collect();
    // the translator knows the short spelling
    Some(text.replace(FAST_FINITE, " fast "))
}

/// The text as LLVM needs it to evaluate the constants: the values are final, the AIR functions the initializers call have bodies, and the initializers (which AIR marks
/// with a section) are listed where LLVM looks for them. None when a constant has no value yet.
fn prepare(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len() + 1024);
    let mut initializers = Vec::new();
    // the metadata names the constants and the static samplers, and the reflection numbers them by it: they stay, also where no code reads them any more
    let mut kept = Vec::new();
    for line in text.lines() {
        if line.starts_with("@llvm.compiler.used = ") || line.starts_with("@llvm.global_ctors = ") {
            return None;
        }
        if line.starts_with('@') && line.contains("section \"air.fc_initializer\"") {
            if !line.contains(" externally_initialized constant ") {
                return None;
            }
            kept.push(line.split(" = ").next()?);
            out.push_str(&line.replacen(" externally_initialized constant ", " constant ", 1));
        } else if let Some((_, body)) = BODIES.iter().find(|(declaration, _)| line.starts_with(declaration)) {
            out.push_str(body);
        } else {
            if line.starts_with("define ") && line.contains("section \"air.static_init\"") {
                initializers.push(line[line.find('@')?..].split("()").next()?);
            }
            // what an argument or a sampler is described with: its place (a buffer, texture or colour attachment index) can be computed from the constants
            if line.starts_with('!') && line.contains("!\"air.") {
                kept.extend(line.match_indices("ptr addrspace(2) @").filter_map(|(at, _)| line[at..].split(['}', ',']).next()?.split(' ').nth(2)));
            }
            if line.starts_with("attributes #") {
                out.push_str(&line.replace(" noinline ", " "));
            } else {
                match always_inline(line) {
                    Some(l) => out.push_str(&l),
                    None if line.starts_with("  ") => out.push_str(&line.replacen(" fast ", FAST_FINITE, 1)),
                    None => out.push_str(line),
                }
            }
        }
        out.push('\n');
    }
    if !initializers.is_empty() {
        let list: Vec<String> = initializers.iter().map(|f| format!("{{ i32, ptr, ptr }} {{ i32 65535, ptr {f}, ptr null }}")).collect();
        out.push_str(&format!("@llvm.global_ctors = appending global [{} x {{ i32, ptr, ptr }}] [{}]\n", list.len(), list.join(", ")));
    }
    if !kept.is_empty() {
        kept.sort_unstable();
        kept.dedup();
        let list: Vec<String> = kept.iter().map(|g| format!("ptr addrspacecast (ptr addrspace(2) {g} to ptr)")).collect();
        out.push_str(&format!("@llvm.compiler.used = appending global [{} x ptr] [{}], section \"llvm.metadata\"\n", list.len(), list.join(", ")));
    }
    Some(out)
}

/// The first line of a helper's definition with `alwaysinline` before its attribute group.
fn always_inline(line: &str) -> Option<String> {
    if !line.starts_with("define internal ") || line.contains("section \"air.static_init\"") {
        return None;
    }
    let at = line.rfind(") ").and_then(|end| line[end..].find(" #").map(|a| end + a))?;
    Some(format!("{} alwaysinline{}", &line[..at], &line[at..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODULE: &str = r#"
@fc.MTL_FC_INIT_0_b = internal addrspace(2) externally_initialized constant i8 VALUE, section "air.fc_initializer", align 1
@pred = internal addrspace(2) global i8 0, align 1

define internal void @_GLOBAL__sub_I_x() section "air.static_init" {
  %a = load i8, ptr addrspace(2) @fc.MTL_FC_INIT_0_b, align 1
  %b = tail call i8 @air.normalize_function_constant_predicate.i8(i8 %a)
  store i8 %b, ptr addrspace(2) @pred, align 1
  ret void
}

declare i8 @air.normalize_function_constant_predicate.i8(i8)

define float @f(float %x) {
  %p = load i8, ptr addrspace(2) @pred, align 1
  %c = icmp eq i8 %p, 0
  br i1 %c, label %off, label %on
on:
  ret float 1.0
off:
  ret float 2.0
}
"#;

    #[test]
    fn the_initializers_run_with_the_values_supplied() {
        if llvmc::llvm().is_none() {
            eprintln!("no libLLVM.dylib next to the test: skipped");
            return;
        }
        // the first value would come out the same if the initializer were dropped, the second would not
        for (value, kept, gone) in [("0", "2.0", "1.0"), ("4", "1.0", "2.0")] {
            let out = reduce_text(&MODULE.replace("VALUE", value)).expect("reduced");
            let digits = |v: &str| format!("ret float {}.000000e+00", &v[..1]);
            assert!(out.contains(&digits(kept)) && !out.contains(&digits(gone)), "{value}: {out}");
            assert!(!out.contains("global_ctors") && !out.contains("static_init"));
        }
    }

    #[test]
    fn an_argument_keeps_the_place_its_constants_give_it() {
        if llvmc::llvm().is_none() {
            return;
        }
        let text = MODULE
            .replace("VALUE", "1")
            .replace("@pred = ", "@place = internal addrspace(2) global i32 0, align 4\n@pred = ")
            .replace("  store i8 %b,", "  %n = tail call fast float @air.convert.f.f32.u.i1(i1 true)\n  %i = fptosi float %n to i32\n  %p = add i32 %i, 6\n  store i32 %p, ptr addrspace(2) @place, align 4\n  store i8 %b,")
            + "\ndeclare float @air.convert.f.f32.u.i1(i1) local_unnamed_addr #1\nattributes #1 = { nounwind }\n!air.kernel = !{!0}\n!0 = !{i32 0, !\"air.texture\", !\"air.location_index\", ptr addrspace(2) @place, i32 1}\n!air.other = !{!1}\n!1 = !{!\"air.render_target\", ptr addrspace(2) @place, i32 0}\n";
        let out = reduce_text(&text).expect("reduced");
        assert!(out.contains("@place = internal addrspace(2) global i32 7") && out.contains("!\"air.location_index\", ptr addrspace(2) @place") && out.contains("!\"air.render_target\", ptr addrspace(2) @place"), "{out}");
    }

    #[test]
    fn an_infinite_limit_does_not_make_the_result_undefined() {
        if llvmc::llvm().is_none() {
            return;
        }
        let text = MODULE.replace("VALUE", "0").replace("  ret float 2.0", "  %l = fdiv fast float 1.0, 0.0\n  %i = fdiv fast float 1.0, %l\n  %r = fadd fast float %x, %i\n  ret float %r");
        let out = reduce_text(&text).expect("reduced");
        assert!(!out.contains("poison") && out.contains("%x"), "{out}");
    }

    #[test]
    fn a_constant_without_a_value_is_left_alone() {
        assert!(prepare(&MODULE.replace("externally_initialized constant i8 VALUE", "externally_initialized global i8 undef")).is_none());
    }
}
