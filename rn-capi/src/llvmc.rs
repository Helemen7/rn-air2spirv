//! LLVM and SPIRV-Tools inside the calling process, through their C interfaces, loaded with dlopen from the directory of this library (the plug-in ships `libLLVM.dylib` and
//! `libSPIRV-Tools.dylib` next to it). The translator otherwise runs `llvm-dis` and `spirv-val` as child processes; a sandboxed caller (iconservicesagent's profile is
//! `(deny default)` without `process-exec`) and a machine without the tools cannot. Nothing here writes a file.
//!
//! Only stable C entry points are used (`llvm-c/Core.h`, `BitReader.h`, `IRReader.h`, `Linker.h`; `libspirv.h`). Every symbol is looked up at run time, so the crate does not link
//! against either library and a missing library only turns the in-process path off.

use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::OnceLock;

extern "C" {
    fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dladdr(addr: *const c_void, info: *mut DlInfo) -> i32;
}
const RTLD_NOW: i32 = 2;
const RTLD_LOCAL: i32 = 4;

#[repr(C)]
struct DlInfo {
    fname: *const c_char,
    fbase: *mut c_void,
    sname: *const c_char,
    saddr: *mut c_void,
}

pub(crate) type P = *mut c_void;

/// The directory this library was loaded from (dladdr on one of its own functions).
fn own_dir() -> Option<String> {
    let mut info = DlInfo { fname: std::ptr::null(), fbase: std::ptr::null_mut(), sname: std::ptr::null(), saddr: std::ptr::null_mut() };
    if unsafe { dladdr(own_dir as *const c_void, &mut info) } == 0 || info.fname.is_null() {
        return None;
    }
    let path = unsafe { CStr::from_ptr(info.fname) }.to_string_lossy().into_owned();
    std::path::Path::new(&path).parent().map(|p| p.to_string_lossy().into_owned())
}

fn open_next_to_us(name: &str) -> Option<P> {
    let mut candidates = Vec::new();
    if let Some(dir) = own_dir() {
        candidates.push(format!("{dir}/{name}"));
    }
    candidates.push(name.to_string());
    for c in candidates {
        let c = CString::new(c).ok()?;
        let h = unsafe { dlopen(c.as_ptr(), RTLD_NOW | RTLD_LOCAL) };
        if !h.is_null() {
            return Some(h);
        }
    }
    None
}

macro_rules! sym {
    ($h:expr, $name:literal) => {{
        let p = unsafe { dlsym($h, concat!($name, "\0").as_ptr() as *const c_char) };
        if p.is_null() {
            return None;
        }
        unsafe { std::mem::transmute(p) }
    }};
}

pub struct Llvm {
    context_create: extern "C" fn() -> P,
    context_dispose: extern "C" fn(P),
    membuf_copy: extern "C" fn(*const c_char, usize, *const c_char) -> P,
    membuf_dispose: extern "C" fn(P),
    parse_bitcode: extern "C" fn(P, P, *mut P) -> i32,
    parse_ir: extern "C" fn(P, P, *mut P, *mut *mut c_char) -> i32,
    print_module: extern "C" fn(P) -> *mut c_char,
    dispose_message: extern "C" fn(*mut c_char),
    dispose_module: extern "C" fn(P),
    link: extern "C" fn(P, P) -> i32,
    named_function: extern "C" fn(P, *const c_char) -> P,
    global_value_type: extern "C" fn(P) -> P,
    return_type: extern "C" fn(P) -> P,
    count_params: extern "C" fn(P) -> u32,
    param_types: extern "C" fn(P, *mut P),
    print_type: extern "C" fn(P) -> *mut c_char,
    data_layout: extern "C" fn(P) -> *const c_char,
    target: extern "C" fn(P) -> *const c_char,
    first_function: extern "C" fn(P) -> P,
    next_function: extern "C" fn(P) -> P,
    linkage: extern "C" fn(P) -> i32,
    first_use: extern "C" fn(P) -> P,
    delete_function: extern "C" fn(P),
    is_declaration: extern "C" fn(P) -> i32,
    named_global: extern "C" fn(P, *const c_char) -> P,
    delete_global: extern "C" fn(P),
    pb_options_create: extern "C" fn() -> P,
    pb_options_dispose: extern "C" fn(P),
    run_passes: extern "C" fn(P, *const c_char, P, P) -> P,
}

unsafe impl Send for Llvm {}
unsafe impl Sync for Llvm {}

impl Llvm {
    fn load() -> Option<Llvm> {
        let h = open_next_to_us("libLLVM.dylib")?;
        Some(Llvm {
            context_create: sym!(h, "LLVMContextCreate"),
            context_dispose: sym!(h, "LLVMContextDispose"),
            membuf_copy: sym!(h, "LLVMCreateMemoryBufferWithMemoryRangeCopy"),
            membuf_dispose: sym!(h, "LLVMDisposeMemoryBuffer"),
            parse_bitcode: sym!(h, "LLVMParseBitcodeInContext2"),
            parse_ir: sym!(h, "LLVMParseIRInContext"),
            print_module: sym!(h, "LLVMPrintModuleToString"),
            dispose_message: sym!(h, "LLVMDisposeMessage"),
            dispose_module: sym!(h, "LLVMDisposeModule"),
            link: sym!(h, "LLVMLinkModules2"),
            named_function: sym!(h, "LLVMGetNamedFunction"),
            global_value_type: sym!(h, "LLVMGlobalGetValueType"),
            return_type: sym!(h, "LLVMGetReturnType"),
            count_params: sym!(h, "LLVMCountParamTypes"),
            param_types: sym!(h, "LLVMGetParamTypes"),
            print_type: sym!(h, "LLVMPrintTypeToString"),
            data_layout: sym!(h, "LLVMGetDataLayoutStr"),
            target: sym!(h, "LLVMGetTarget"),
            first_function: sym!(h, "LLVMGetFirstFunction"),
            next_function: sym!(h, "LLVMGetNextFunction"),
            linkage: sym!(h, "LLVMGetLinkage"),
            first_use: sym!(h, "LLVMGetFirstUse"),
            delete_function: sym!(h, "LLVMDeleteFunction"),
            is_declaration: sym!(h, "LLVMIsDeclaration"),
            named_global: sym!(h, "LLVMGetNamedGlobal"),
            delete_global: sym!(h, "LLVMDeleteGlobal"),
            pb_options_create: sym!(h, "LLVMCreatePassBuilderOptions"),
            pb_options_dispose: sym!(h, "LLVMDisposePassBuilderOptions"),
            run_passes: sym!(h, "LLVMRunPasses"),
        })
    }

    fn message(&self, m: *mut c_char) -> String {
        if m.is_null() {
            return String::new();
        }
        let s = unsafe { CStr::from_ptr(m) }.to_string_lossy().into_owned();
        (self.dispose_message)(m);
        s
    }
}

/// The LLVM library, or None when it cannot be loaded (then the caller falls back to `llvm-dis`).
pub fn llvm() -> Option<&'static Llvm> {
    static L: OnceLock<Option<Llvm>> = OnceLock::new();
    L.get_or_init(Llvm::load).as_ref()
}

/// One LLVM context with the modules parsed into it; everything is released on drop.
pub struct Ctx<'a> {
    l: &'a Llvm,
    ctx: P,
    modules: Vec<P>,
}

impl<'a> Ctx<'a> {
    pub fn new(l: &'a Llvm) -> Ctx<'a> {
        Ctx { l, ctx: (l.context_create)(), modules: Vec::new() }
    }

    /// Parses bitcode (raw or in the 0x0B17C0DE wrapper, which LLVM's reader accepts) into a module owned by this context.
    pub fn parse_bitcode(&mut self, bytes: &[u8], name: &str) -> Result<P, String> {
        let n = CString::new(name).unwrap_or_default();
        let buf = (self.l.membuf_copy)(bytes.as_ptr() as *const c_char, bytes.len(), n.as_ptr());
        if buf.is_null() {
            return Err("cannot make an LLVM memory buffer".into());
        }
        let mut m: P = std::ptr::null_mut();
        let failed = (self.l.parse_bitcode)(self.ctx, buf, &mut m);
        (self.l.membuf_dispose)(buf);
        if failed != 0 || m.is_null() {
            return Err(format!("LLVM cannot read the bitcode of {name}"));
        }
        self.modules.push(m);
        Ok(m)
    }

    /// Parses LLVM text into a module owned by this context.
    pub fn parse_text(&mut self, text: &str, name: &str) -> Result<P, String> {
        let n = CString::new(name).unwrap_or_default();
        // LLVMParseIRInContext takes the buffer over; the text needs no terminating zero (the length is given) but LLVM's text reader wants one inside the range
        let mut owned = text.as_bytes().to_vec();
        owned.push(0);
        let buf = (self.l.membuf_copy)(owned.as_ptr() as *const c_char, owned.len() - 1, n.as_ptr());
        if buf.is_null() {
            return Err("cannot make an LLVM memory buffer".into());
        }
        let mut m: P = std::ptr::null_mut();
        let mut msg: *mut c_char = std::ptr::null_mut();
        let failed = (self.l.parse_ir)(self.ctx, buf, &mut m, &mut msg);
        let msg = self.l.message(msg);
        if failed != 0 || m.is_null() {
            return Err(format!("LLVM cannot parse the text of {name}: {}", msg.lines().next().unwrap_or("")));
        }
        self.modules.push(m);
        Ok(m)
    }

    pub fn print(&self, m: P) -> String {
        self.l.message((self.l.print_module)(m))
    }

    /// Links `src` into `dest`; `src` is consumed (LLVMLinkModules2 destroys it).
    pub fn link(&mut self, dest: P, src: P) -> Result<(), String> {
        self.modules.retain(|&x| x != src);
        if (self.l.link)(dest, src) != 0 {
            return Err("LLVM could not link the stitched functions (a definition is in two of them?)".into());
        }
        Ok(())
    }

    pub fn data_layout(&self, m: P) -> String {
        let p = (self.l.data_layout)(m);
        if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
    }

    pub fn target(&self, m: P) -> String {
        let p = (self.l.target)(m);
        if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
    }

    /// The return type and the parameter types of a function defined or declared in `m`, as LLVM prints them.
    pub fn signature(&self, m: P, name: &str) -> Option<(String, Vec<String>)> {
        let n = CString::new(name).ok()?;
        let f = (self.l.named_function)(m, n.as_ptr());
        if f.is_null() {
            return None;
        }
        let fty = (self.l.global_value_type)(f);
        let ret = self.l.message((self.l.print_type)((self.l.return_type)(fty)));
        let count = (self.l.count_params)(fty) as usize;
        let mut tys: Vec<P> = vec![std::ptr::null_mut(); count];
        if count > 0 {
            (self.l.param_types)(fty, tys.as_mut_ptr());
        }
        let params = tys.iter().map(|&t| self.l.message((self.l.print_type)(t))).collect();
        Some((ret, params))
    }

    /// Runs the new pass manager's pipeline `passes` (for example `cgscc(inline)`) on `m`, without a target machine.
    pub fn run_passes(&self, m: P, passes: &str) -> Result<(), String> {
        let p = CString::new(passes).map_err(|_| "a pipeline with a NUL")?;
        let o = (self.l.pb_options_create)();
        let err = (self.l.run_passes)(m, p.as_ptr(), std::ptr::null_mut(), o);
        (self.l.pb_options_dispose)(o);
        if err.is_null() { Ok(()) } else { Err(format!("LLVM pipeline {passes} failed")) }
    }

    /// Removes `@llvm.compiler.used` and `@llvm.used` (they keep the stitching helpers alive) and then every internal function nothing calls, until none is left.
    pub fn drop_unused_internals(&self, m: P) {
        for g in ["llvm.compiler.used", "llvm.used"] {
            let n = CString::new(g).unwrap();
            let v = (self.l.named_global)(m, n.as_ptr());
            if !v.is_null() {
                (self.l.delete_global)(v);
            }
        }
        // LLVMInternalLinkage 8, LLVMPrivateLinkage 9
        loop {
            let mut dead = Vec::new();
            let mut f = (self.l.first_function)(m);
            while !f.is_null() {
                let link = (self.l.linkage)(f);
                if (link == 8 || link == 9) && (self.l.is_declaration)(f) == 0 && (self.l.first_use)(f).is_null() {
                    dead.push(f);
                }
                f = (self.l.next_function)(f);
            }
            if dead.is_empty() {
                break;
            }
            for f in dead {
                (self.l.delete_function)(f);
            }
        }
    }
}

impl Drop for Ctx<'_> {
    fn drop(&mut self) {
        for &m in &self.modules {
            (self.l.dispose_module)(m);
        }
        (self.l.context_dispose)(self.ctx);
    }
}

/// LLVM text of one bitcode module (what `llvm-dis` prints).
pub fn bitcode_to_text(bytes: &[u8]) -> Option<Result<String, String>> {
    let l = llvm()?;
    let mut c = Ctx::new(l);
    Some(c.parse_bitcode(bytes, "function").map(|m| c.print(m)))
}

// ---------------------------------------------------------------------------------------------------------------------------------------- SPIRV-Tools

pub struct SpirvTools {
    context_create: extern "C" fn(i32) -> P,
    context_destroy: extern "C" fn(P),
    validate: extern "C" fn(P, *const u32, usize, *mut P) -> i32,
    diagnostic_destroy: extern "C" fn(P),
}
unsafe impl Send for SpirvTools {}
unsafe impl Sync for SpirvTools {}

const SPV_ENV_VULKAN_1_2: i32 = 23;

impl SpirvTools {
    fn load() -> Option<SpirvTools> {
        let h = open_next_to_us("libSPIRV-Tools.dylib")?;
        Some(SpirvTools {
            context_create: sym!(h, "spvContextCreate"),
            context_destroy: sym!(h, "spvContextDestroy"),
            validate: sym!(h, "spvValidateBinary"),
            diagnostic_destroy: sym!(h, "spvDiagnosticDestroy"),
        })
    }

    /// What `spirv-val --target-env vulkan1.2` says about the module: Ok, or the first line of the diagnostic.
    pub fn validate(&self, spv: &[u8]) -> Result<(), String> {
        if spv.len() % 4 != 0 {
            return Err("SPIR-V of a size that is not a whole number of words".into());
        }
        let words: Vec<u32> = spv.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        let ctx = (self.context_create)(SPV_ENV_VULKAN_1_2);
        if ctx.is_null() {
            return Err("spvContextCreate failed".into());
        }
        let mut diag: P = std::ptr::null_mut();
        let rc = (self.validate)(ctx, words.as_ptr(), words.len(), &mut diag);
        let mut text = String::new();
        if !diag.is_null() {
            // spv_diagnostic_t: spv_position_t (three size_t), then char *error
            let err = unsafe { *((diag as *const u8).add(24) as *const *const c_char) };
            if !err.is_null() {
                text = unsafe { CStr::from_ptr(err) }.to_string_lossy().into_owned();
            }
            (self.diagnostic_destroy)(diag);
        }
        (self.context_destroy)(ctx);
        if rc == 0 { Ok(()) } else { Err(format!("spirv-val (in process): {}", text.lines().next().unwrap_or("invalid module"))) }
    }
}

pub fn spirv_tools() -> Option<&'static SpirvTools> {
    static S: OnceLock<Option<SpirvTools>> = OnceLock::new();
    S.get_or_init(SpirvTools::load).as_ref()
}
