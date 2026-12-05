//! The inline-constant layout of an argument buffer (`rn_air_inline_layout_v1`): a layout query
//! over one function's AIR metadata, with no translation and no Vulkan device. The answer is
//! only for flat layouts of inline constants; a layout with a resource, a nested layout or an
//! array of structs is refused as a whole rather than reported as constants.

use super::{function_constants, rn_air_const, set_error, TranslationPermit};
use m2v::{
    bind::{ArgumentBufferLayout, ArgumentDescriptor, ArgumentType},
    library::Library,
    metal::DataType,
    Budget,
};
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

// ============================================================================
// Full Argument Buffers Tier 2 layout queries (constants, buffers, textures,
// samplers, ICBs, PSOs, function tables, acceleration structures, nested
// argument buffers, and inline structs).
// ============================================================================

pub const RN_ARG_CONSTANT: u32 = 0;
pub const RN_ARG_BUFFER: u32 = 1;
pub const RN_ARG_TEXTURE: u32 = 2;
pub const RN_ARG_SAMPLER: u32 = 3;
pub const RN_ARG_ICB: u32 = 4;
pub const RN_ARG_COMPUTE_PSO: u32 = 5;
pub const RN_ARG_RENDER_PSO: u32 = 6;
pub const RN_ARG_VISIBLE_FUNC_TABLE: u32 = 7;
pub const RN_ARG_INTERSECTION_FUNC_TABLE: u32 = 8;
pub const RN_ARG_ACCEL_STRUCT: u32 = 9;
pub const RN_ARG_DEPTH_STENCIL: u32 = 10;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ArgEntry {
    pub index: u32,
    pub count: u32,
    pub arg_type: u32,
    pub nested_table: i32,
    pub offset: u64,
    pub stride: u64,
    pub size: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ArgTable {
    pub encoded_length: u64,
    pub alignment: u64,
    pub entry_start: u32,
    pub entry_count: u32,
}

#[repr(C)]
pub struct ArgLayout {
    pub table_count: u32,
    pub entry_count: u32,
    pub tables: *mut ArgTable,
    pub entries: *mut ArgEntry,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ArgDesc {
    pub data_type: u32,
    pub index: u32,
    pub array_length: u32,
    pub constant_block_alignment: u32,
}

const MAX_FLATTENED_ENTRIES: usize = 65536;
const MAX_ARG_TABLES: usize = 256;

fn arg_type_code(ty: ArgumentType) -> Option<u32> {
    Some(match ty {
        ArgumentType::Constant => RN_ARG_CONSTANT,
        ArgumentType::Buffer => RN_ARG_BUFFER,
        ArgumentType::Texture => RN_ARG_TEXTURE,
        ArgumentType::Sampler => RN_ARG_SAMPLER,
        ArgumentType::IndirectCommandBuffer => RN_ARG_ICB,
        ArgumentType::ComputePipelineState => RN_ARG_COMPUTE_PSO,
        ArgumentType::RenderPipelineState => RN_ARG_RENDER_PSO,
        ArgumentType::VisibleFunctionTable => RN_ARG_VISIBLE_FUNC_TABLE,
        ArgumentType::IntersectionFunctionTable => RN_ARG_INTERSECTION_FUNC_TABLE,
        ArgumentType::AccelerationStructure => RN_ARG_ACCEL_STRUCT,
        ArgumentType::DepthStencilState => RN_ARG_DEPTH_STENCIL,
        ArgumentType::Struct => return None,
        _ => return None,
    })
}

fn flatten_members(
    layout: &ArgumentBufferLayout,
    id_base: u32,
    offset_base: u64,
    entries_out: &mut Vec<ArgEntry>,
    nested_queue: &mut Vec<(usize, std::sync::Arc<ArgumentBufferLayout>)>,
    depth: u32,
) -> Result<(), String> {
    if depth > 16 {
        return Err("argument buffer struct nesting exceeds limit".to_string());
    }
    for m in &layout.members {
        if m.ty == ArgumentType::Struct {
            let Some(sub) = m.layout.as_ref() else {
                continue;
            };
            let count = m.count.max(1);
            for elem in 0..count {
                let elem_id = id_base
                    .checked_add(m.id)
                    .and_then(|v| v.checked_add(elem.saturating_mul(m.ids_per_element)))
                    .ok_or_else(|| "argument index overflow".to_string())?;
                let elem_off = offset_base
                    .checked_add(m.offset)
                    .and_then(|v| v.checked_add(u64::from(elem).saturating_mul(m.stride)))
                    .ok_or_else(|| "argument offset overflow".to_string())?;
                flatten_members(sub, elem_id, elem_off, entries_out, nested_queue, depth + 1)?;
            }
            continue;
        }
        let Some(code) = arg_type_code(m.ty) else {
            return Err(format!("unsupported argument buffer member type {:?}", m.ty));
        };
        if entries_out.len() >= MAX_FLATTENED_ENTRIES {
            return Err("argument buffer exceeds maximum flattened entry count".to_string());
        }
        let idx = id_base
            .checked_add(m.id)
            .ok_or_else(|| "argument index overflow".to_string())?;
        let off = offset_base
            .checked_add(m.offset)
            .ok_or_else(|| "argument offset overflow".to_string())?;
        let entry_pos = entries_out.len();
        entries_out.push(ArgEntry {
            index: idx,
            count: m.count.max(1),
            arg_type: code,
            nested_table: -1,
            offset: off,
            stride: m.stride,
            size: m.size,
        });
        if m.ty == ArgumentType::Buffer {
            if let Some(sub) = m.layout.as_ref() {
                nested_queue.push((entry_pos, std::sync::Arc::clone(sub)));
            }
        }
    }
    Ok(())
}

fn serialize_arg_layout(
    root: &ArgumentBufferLayout,
) -> Result<(Vec<ArgTable>, Vec<ArgEntry>), String> {
    let mut tables: Vec<ArgTable> = Vec::new();
    let mut entries: Vec<ArgEntry> = Vec::new();
    let mut pending: Vec<Option<std::sync::Arc<ArgumentBufferLayout>>> = Vec::new();

    // Populate table 0 (root).
    let mut queue: Vec<(usize, std::sync::Arc<ArgumentBufferLayout>)> = Vec::new();
    let root_start = 0u32;
    flatten_members(root, 0, 0, &mut entries, &mut queue, 0)?;
    tables.push(ArgTable {
        encoded_length: root.encoded_length,
        alignment: root.alignment.max(1),
        entry_start: root_start,
        entry_count: entries.len() as u32,
    });
    for (entry_pos, sub) in queue {
        if tables.len() >= MAX_ARG_TABLES {
            return Err("too many nested argument buffer tables".to_string());
        }
        let table_idx = tables.len() as i32;
        entries[entry_pos].nested_table = table_idx;
        tables.push(ArgTable {
            encoded_length: sub.encoded_length,
            alignment: sub.alignment.max(1),
            entry_start: 0,
            entry_count: 0,
        });
        pending.push(Some(sub));
    }

    // BFS over nested argument buffer tables.
    let mut cursor = 0usize;
    while cursor < pending.len() {
        let table_idx = cursor + 1;
        let sub = pending[cursor].take().unwrap();
        let start = entries.len() as u32;
        let mut sub_queue: Vec<(usize, std::sync::Arc<ArgumentBufferLayout>)> = Vec::new();
        flatten_members(&sub, 0, 0, &mut entries, &mut sub_queue, 0)?;
        let count = (entries.len() as u32) - start;
        tables[table_idx].entry_start = start;
        tables[table_idx].entry_count = count;
        for (entry_pos, child) in sub_queue {
            if tables.len() >= MAX_ARG_TABLES {
                return Err("too many nested argument buffer tables".to_string());
            }
            let child_idx = tables.len() as i32;
            entries[entry_pos].nested_table = child_idx;
            tables.push(ArgTable {
                encoded_length: child.encoded_length,
                alignment: child.alignment.max(1),
                entry_start: 0,
                entry_count: 0,
            });
            pending.push(Some(child));
        }
        cursor += 1;
    }
    Ok((tables, entries))
}

unsafe fn write_arg_layout(
    tables: Vec<ArgTable>,
    entries: Vec<ArgEntry>,
    out: *mut ArgLayout,
    err: *mut c_char,
    errlen: usize,
) -> c_int {
    let t_count = tables.len();
    let e_count = entries.len();
    let t_ptr = if t_count == 0 {
        std::ptr::null_mut()
    } else {
        let p = libc::calloc(t_count, std::mem::size_of::<ArgTable>()) as *mut ArgTable;
        if p.is_null() {
            set_error(err, errlen, "out of memory");
            return 1;
        }
        std::ptr::copy_nonoverlapping(tables.as_ptr(), p, t_count);
        p
    };
    let e_ptr = if e_count == 0 {
        std::ptr::null_mut()
    } else {
        let p = libc::calloc(e_count, std::mem::size_of::<ArgEntry>()) as *mut ArgEntry;
        if p.is_null() {
            libc::free(t_ptr.cast());
            set_error(err, errlen, "out of memory");
            return 1;
        }
        std::ptr::copy_nonoverlapping(entries.as_ptr(), p, e_count);
        p
    };
    *out = ArgLayout {
        table_count: t_count as u32,
        entry_count: e_count as u32,
        tables: t_ptr,
        entries: e_ptr,
    };
    0
}

/// Full argument-buffer layout of the buffer parameter at `index` of function `entry`.
#[no_mangle]
pub unsafe extern "C" fn rn_air_argument_layout_v1(
    bitcode: *const c_void,
    bytes: usize,
    entry: *const c_char,
    fcs: *const rn_air_const,
    nfcs: u32,
    index: u32,
    out: *mut ArgLayout,
    err: *mut c_char,
    errlen: usize,
) -> c_int {
    if out.is_null() {
        set_error(err, errlen, "invalid argument");
        return 1;
    }
    *out = ArgLayout {
        table_count: 0,
        entry_count: 0,
        tables: std::ptr::null_mut(),
        entries: std::ptr::null_mut(),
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
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<_, String> {
        let constants = function_constants(code, fcs, nfcs)?;
        let lib = Library::from_air(code).map_err(|e| format!("not readable AIR: {e}"))?;
        let function = lib
            .function(entry_str(name))
            .map_err(|e| format!("function {name}: {e}"))?;
        let layout = function
            .argument_buffer_layout(index, &constants, &Budget::standard())
            .map_err(|e| format!("no argument buffer at buffer index {index}: {e:?}"))?;
        serialize_arg_layout(&layout)
    }));
    match result {
        Ok(Ok((tables, entries))) => write_arg_layout(tables, entries, out, err, errlen),
        Ok(Err(reason)) => {
            set_error(err, errlen, &reason);
            1
        }
        Err(_) => {
            set_error(err, errlen, "argument buffer layout query failed internally");
            1
        }
    }
}

fn entry_str(name: &str) -> &str {
    name
}

/// Full argument-buffer layout from explicit `MTLArgumentDescriptor` entries
/// (`-[MTLDevice newArgumentEncoderWithArguments:]`).
#[no_mangle]
pub unsafe extern "C" fn rn_air_argument_layout_from_descs_v1(
    descs: *const ArgDesc,
    count: u32,
    out: *mut ArgLayout,
    err: *mut c_char,
    errlen: usize,
) -> c_int {
    if out.is_null() {
        set_error(err, errlen, "invalid argument");
        return 1;
    }
    *out = ArgLayout {
        table_count: 0,
        entry_count: 0,
        tables: std::ptr::null_mut(),
        entries: std::ptr::null_mut(),
    };
    if descs.is_null() || count == 0 || count > 4096 {
        set_error(err, errlen, "invalid argument descriptor list");
        return 1;
    }
    let slice = std::slice::from_raw_parts(descs, count as usize);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<_, String> {
        let mut m2v_descs = Vec::with_capacity(slice.len());
        for (i, d) in slice.iter().enumerate() {
            let dt = DataType::try_from(d.data_type)
                .map_err(|e| format!("argument descriptor {i}: unsupported dataType {}: {e}", d.data_type))?;
            let mut ad = ArgumentDescriptor::new(dt, d.index);
            ad.array_length = d.array_length;
            ad.constant_block_alignment = d.constant_block_alignment;
            m2v_descs.push(ad);
        }
        let layout = ArgumentBufferLayout::from_descriptors(&m2v_descs)
            .map_err(|e| format!("argument descriptor layout failed: {e:?}"))?;
        serialize_arg_layout(&layout)
    }));
    match result {
        Ok(Ok((tables, entries))) => write_arg_layout(tables, entries, out, err, errlen),
        Ok(Err(reason)) => {
            set_error(err, errlen, &reason);
            1
        }
        Err(_) => {
            set_error(err, errlen, "argument descriptor layout query failed internally");
            1
        }
    }
}
