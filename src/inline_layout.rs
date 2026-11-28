//! The inline-constant layout of an argument buffer (`rn_air_inline_layout_v1`): a layout query
//! over one function's AIR metadata, with no translation and no Vulkan device. The answer is
//! only for flat layouts of inline constants; a layout with a resource, a nested layout or an
//! array of structs is refused as a whole rather than reported as constants.

use super::{function_constants, rn_air_const, set_error, TranslationPermit};
use m2v::{bind::ArgumentType, library::Library, Budget};
use std::ffi::{c_char, c_int, c_void, CStr};

/// One span of the answer (rn_air.h `rn_air_inline_span`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct InlineSpan {
    pub index: u32,
    pub count: u32,
    pub offset: u64,
    pub stride: u64,
    pub size: u64,
}

/// The answer (rn_air.h `rn_air_inline_layout`); `spans` is released by the caller with free().
#[repr(C)]
pub struct InlineLayout {
    pub length: u64,
    pub alignment: u64,
    pub count: u32,
    pub reserved: u32,
    pub spans: *mut InlineSpan,
}

struct Answer {
    length: u64,
    alignment: u64,
    spans: Vec<InlineSpan>,
}

fn query(
    code: &[u8],
    entry: &str,
    fcs: *const rn_air_const,
    nfcs: u32,
    index: u32,
) -> Result<Answer, String> {
    let constants = function_constants(code, fcs, nfcs)?;
    let lib = Library::from_air(code).map_err(|e| format!("not readable AIR: {e}"))?;
    let function = lib
        .function(entry)
        .map_err(|e| format!("function {entry}: {e}"))?;
    let layout = function
        .argument_buffer_layout(index, &constants, &Budget::standard())
        .map_err(|e| format!("no argument buffer at buffer index {index}: {e:?}"))?;
    if layout.members.is_empty() {
        return Err("the argument buffer has no members".to_string());
    }
    let mut spans = Vec::with_capacity(layout.members.len());
    for m in &layout.members {
        if m.ty != ArgumentType::Constant || m.layout.is_some() || m.ids_per_element != 1 {
            return Err(format!(
                "the argument buffer holds more than inline constants (argument {})",
                m.id
            ));
        }
        spans.push(InlineSpan {
            index: m.id,
            count: m.count,
            offset: m.offset,
            stride: m.stride,
            size: m.size,
        });
    }
    Ok(Answer {
        length: layout.encoded_length,
        alignment: layout.alignment,
        spans,
    })
}

/// The inline-constant layout of the argument buffer at Metal buffer `index` of function
/// `entry`, specialized by the function constants `fcs`. Returns 0 and a malloc'd span array in
/// `out`, or nonzero with the reason in `err` and `out` empty.
#[no_mangle]
pub unsafe extern "C" fn rn_air_inline_layout_v1(
    bitcode: *const c_void,
    bytes: usize,
    entry: *const c_char,
    fcs: *const rn_air_const,
    nfcs: u32,
    index: u32,
    out: *mut InlineLayout,
    err: *mut c_char,
    errlen: usize,
) -> c_int {
    if out.is_null() {
        set_error(err, errlen, "invalid argument");
        return 1;
    }
    *out = InlineLayout {
        length: 0,
        alignment: 0,
        count: 0,
        reserved: 0,
        spans: std::ptr::null_mut(),
    };
    if bitcode.is_null() || bytes == 0 || bytes > isize::MAX as usize || entry.is_null() {
        set_error(err, errlen, "invalid argument");
        return 1;
    }
    if nfcs != 0 && fcs.is_null() {
        set_error(err, errlen, "function constants were counted but not given");
        return 1;
    }
    let Ok(name) = CStr::from_ptr(entry).to_str() else {
        set_error(err, errlen, "the function name is not UTF-8");
        return 1;
    };
    let code = std::slice::from_raw_parts(bitcode.cast::<u8>(), bytes);
    let _permit = TranslationPermit::acquire();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        query(code, name, fcs, nfcs, index)
    }));
    let answer = match result {
        Ok(Ok(a)) => a,
        Ok(Err(reason)) => {
            set_error(err, errlen, &reason);
            return 1;
        }
        Err(_) => {
            set_error(err, errlen, "the layout query failed internally");
            return 1;
        }
    };
    let Ok(count) = u32::try_from(answer.spans.len()) else {
        set_error(err, errlen, "too many spans");
        return 1;
    };
    let array = libc::calloc(answer.spans.len(), std::mem::size_of::<InlineSpan>()) as *mut InlineSpan;
    if array.is_null() {
        set_error(err, errlen, "out of memory");
        return 1;
    }
    std::ptr::copy_nonoverlapping(answer.spans.as_ptr(), array, answer.spans.len());
    *out = InlineLayout {
        length: answer.length,
        alignment: answer.alignment,
        count,
        reserved: 0,
        spans: array,
    };
    0
}
