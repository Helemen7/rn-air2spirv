//! Bitcode to LLVM IR text inside this process, through LLVM's C API.
//!
//! The translator's other path runs `llvm-dis` as a child process. A sandboxed caller — the GPU
//! process of a browser, for one — may not exec anything, so the same disassembly is done here
//! instead: LLVM's bitcode reader and IR printer, linked into this library (feature
//! `llvm-inproc`). The text that comes back is the text `llvm-dis` writes, so everything after
//! this step is unchanged.
//!
//! Without the feature the function answers `Err` and the caller falls back to the child
//! process, which is the only path a build without the LLVM archives has.

#[cfg(feature = "llvm-inproc")]
mod imp {
    use std::ffi::{CStr, CString};
    use std::os::raw::{c_char, c_int, c_void};

    type Context = *mut c_void;
    type Buffer = *mut c_void;
    type Module = *mut c_void;

    extern "C" {
        fn LLVMContextCreate() -> Context;
        fn LLVMContextDispose(context: Context);
        fn LLVMCreateMemoryBufferWithContentsOfFile(
            path: *const c_char,
            out_mem_buf: *mut Buffer,
            out_message: *mut *mut c_char,
        ) -> c_int;
        fn LLVMParseBitcodeInContext2(
            context: Context,
            mem_buf: Buffer,
            out_module: *mut Module,
        ) -> c_int;
        fn LLVMPrintModuleToString(module: Module) -> *mut c_char;
        fn LLVMDisposeMemoryBuffer(mem_buf: Buffer);
        fn LLVMDisposeModule(module: Module);
        fn LLVMDisposeMessage(message: *mut c_char);
    }

    unsafe fn message(text: *mut c_char) -> String {
        if text.is_null() {
            return String::new();
        }
        let s = CStr::from_ptr(text).to_string_lossy().into_owned();
        LLVMDisposeMessage(text);
        s
    }

    /// The LLVM IR text of the bitcode file at `src`, as `llvm-dis src -o -` prints it.
    pub fn disassemble_file(src: &str) -> Result<String, String> {
        let path = CString::new(src).map_err(|e| format!("path of {src}: {e}"))?;
        unsafe {
            let context = LLVMContextCreate();
            if context.is_null() {
                return Err("LLVMContextCreate failed".to_string());
            }
            let mut buffer: Buffer = std::ptr::null_mut();
            let mut diagnostic: *mut c_char = std::ptr::null_mut();
            let rc = LLVMCreateMemoryBufferWithContentsOfFile(
                path.as_ptr(),
                &mut buffer,
                &mut diagnostic,
            );
            if rc != 0 {
                let why = message(diagnostic);
                LLVMContextDispose(context);
                return Err(format!("read {src}: {why}"));
            }
            let mut module: Module = std::ptr::null_mut();
            let rc = LLVMParseBitcodeInContext2(context, buffer, &mut module);
            LLVMDisposeMemoryBuffer(buffer);
            if rc != 0 || module.is_null() {
                LLVMContextDispose(context);
                return Err(format!("llvm bitcode parse of {src} failed"));
            }
            let text_ptr = LLVMPrintModuleToString(module);
            let text = message(text_ptr);
            LLVMDisposeModule(module);
            LLVMContextDispose(context);
            Ok(text)
        }
    }
}

#[cfg(not(feature = "llvm-inproc"))]
mod imp {
    /// Without `llvm-inproc` there is no in-process disassembler; the caller uses `llvm-dis`.
    pub fn disassemble_file(_src: &str) -> Result<String, String> {
        Err("the translator was built without in-process LLVM (feature llvm-inproc)".to_string())
    }
}

pub use imp::disassemble_file;
