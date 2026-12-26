// SPDX-License-Identifier: LGPL-3.0-or-later
//! librn_m2v.dylib, through rn_m2v.h.

use crate::abi1::Ran;
use crate::gpu::{self, Gpu, Stop};
use crate::Row;
use ash::vk::{self, Handle};
use std::ffi::{c_char, c_void, CStr, CString};
use std::time::{Duration, Instant};

#[repr(C)]
struct Const {
    index: i32,
    name: *const c_char,
    size: u32,
    data: *const u8,
    data_type: u32,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Binding {
    set: u32,
    binding: u32,
    descriptor_type: u32,
    count: u32,
    metal_index: u32,
    heap: u32,
    binding_flags: u32,
}
#[repr(C)]
struct Info {
    binding_count: u32,
    bindings: [Binding; 64],
    push_bytes: u32,
    required_subgroup_size: u32,
    require_full_subgroups: u32,
    threadgroup_multiple: u32,
    uses_zero_memory: u32,
    buffers_read: u32,
    buffers_written: u32,
}
#[repr(C)]
struct Buffer {
    index: u32,
    address: u64,
    offset: u64,
    length: u64,
}
#[repr(C)]
struct Args {
    buffers: *const Buffer,
    nbuffers: u32,
    textures: *const c_void,
    ntextures: u32,
    samplers: *const c_void,
    nsamplers: u32,
    zero_address: u64,
    storage_alignment: u32,
    uniform_alignment: u32,
    region_base: [u32; 3],
    threadgroup: [u32; 3],
    grid: [u32; 3],
}

fn message(err: &[c_char]) -> String {
    unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy().into_owned()
}

pub fn run(lib: &str, row: &mut Row) -> Ran {
    let mut translate = Duration::ZERO;
    let result = go(lib, row, &mut translate);
    Ran { translate, result }
}

macro_rules! symbol {
    ($library:expr, $name:literal, $ty:ty) => {
        // SAFETY: the library is built from this repository; the types restate rn_m2v.h.
        unsafe { $library.get::<$ty>($name) }.map_err(|e| Stop::Refused(e.to_string()))?
    };
}

fn go(lib: &str, row: &mut Row, took: &mut Duration) -> Result<(), Stop> {
    let library = unsafe { libloading::Library::new(lib) }.map_err(|e| Stop::Refused(e.to_string()))?;
    let abi = symbol!(library, b"rn_m2v_abi", unsafe extern "C" fn() -> u32);
    if unsafe { abi() } != 2 {
        return Err(Stop::Refused("another ABI".into()));
    }
    let make = symbol!(library, b"rn_m2v_device_from_vulkan", unsafe extern "C" fn(*const c_void, u64, u64, u32, *mut *mut c_void, *mut c_char, usize) -> i32);
    let enables = symbol!(library, b"rn_m2v_device_enables", unsafe extern "C" fn(*mut c_void, *mut c_char, usize) -> usize);
    let compile = symbol!(library, b"rn_m2v_compile_kernel", unsafe extern "C" fn(*mut c_void, *const u8, usize, *const c_char, *const Const, u32, *mut *mut c_void, *mut c_char, usize) -> i32);
    let info_of = symbol!(library, b"rn_m2v_kernel_info", unsafe extern "C" fn(*mut c_void, *mut Info) -> i32);
    let module = symbol!(library, b"rn_m2v_kernel_module", unsafe extern "C" fn(*mut c_void, *const [u32; 3], i32, *const [u32; 2], u32, *mut *mut u32, *mut usize, *mut c_char, usize) -> i32);
    let push_of = symbol!(library, b"rn_m2v_kernel_push", unsafe extern "C" fn(*mut c_void, *const Args, *mut u8, usize, *mut c_char, usize) -> i32);

    // The translator reads the device first, then the tool makes the device with what it asked for.
    let probe = Gpu::new(&[])?;
    let mut err = [0 as c_char; 1024];
    let mut device = std::ptr::null_mut();
    let gipa = probe.entry.static_fn().get_instance_proc_addr as *const c_void;
    if unsafe { make(gipa, probe.instance.handle().as_raw(), probe.physical.as_raw(), vk::API_VERSION_1_3, &mut device, err.as_mut_ptr(), err.len()) } != 0 {
        return Err(Stop::Refused(message(&err)));
    }
    let mut text = vec![0 as c_char; 8192];
    unsafe { enables(device, text.as_mut_ptr(), text.len()) };
    let wanted: Vec<String> = message(&text).lines().filter_map(|l| l.strip_prefix("extension ").map(str::to_string)).collect();
    let gpu = Gpu::new(&wanted)?;

    let consts: Vec<Const> = row.constants.iter().zip(&row.constant_types).map(|((i, b), &ty)| Const { index: *i as i32, name: std::ptr::null(), size: b.len() as u32, data: b.as_ptr(), data_type: ty }).collect();
    let entry = CString::new(row.entry.as_str()).map_err(|e| Stop::Refused(e.to_string()))?;
    let mut kernel = std::ptr::null_mut();
    let start = Instant::now();
    let code = unsafe { compile(device, row.air.as_ptr(), row.air.len(), entry.as_ptr(), consts.as_ptr(), consts.len() as u32, &mut kernel, err.as_mut_ptr(), err.len()) };
    *took = start.elapsed();
    if code != 0 {
        return Err(Stop::Refused(message(&err)));
    }
    let mut info: Box<Info> = Box::new(unsafe { std::mem::zeroed() });
    if unsafe { info_of(kernel, &mut *info) } != 0 {
        return Err(Stop::Refused("kernel info".into()));
    }
    let tgs: Vec<[u32; 2]> = row.tg.iter().map(|&(i, n)| [i, n]).collect();
    let mut modules = Vec::new();
    let mut shapes = Vec::new();
    let all = gpu::regions(row.grid, row.threads);
    for &(local, _, _) in &all {
        let multi = local != row.threads;
        if shapes.contains(&local) {
            continue;
        }
        let (mut words, mut bytes) = (std::ptr::null_mut(), 0usize);
        if unsafe { module(kernel, &local, i32::from(multi), tgs.as_ptr(), tgs.len() as u32, &mut words, &mut bytes, err.as_mut_ptr(), err.len()) } != 0 {
            return Err(Stop::Refused(message(&err)));
        }
        modules.push(unsafe { std::slice::from_raw_parts(words, bytes / 4) }.to_vec());
        shapes.push(local);
    }
    if let Some(why) = row.gpu_blocked {
        return Err(Stop::NotRun(why.into()));
    }
    let mut buffers = Vec::new();
    for b in &row.buffers {
        buffers.push((b.index, gpu.buffer(&b.bytes, 0)?, b.bytes.len() as u64));
    }
    let zero = gpu.buffer(&[], 4096)?;
    let mut set = Vec::new();
    let mut sets = 1;
    for b in &info.bindings[..info.binding_count as usize] {
        if b.heap != 0 {
            return Err(Stop::NotRun("the set-1 heap".into()));
        }
        if b.set != 0 || b.count != 1 {
            return Err(Stop::NotRun(format!("set {} count {}", b.set, b.count)));
        }
        sets = sets.max(b.set + 1);
        let buffer = buffers.iter().find(|(i, ..)| *i == b.metal_index).map(|&(_, b, _)| b).unwrap_or(zero);
        let ty = vk::DescriptorType::from_raw(b.descriptor_type as i32);
        let align = u64::from(if ty == vk::DescriptorType::UNIFORM_BUFFER { gpu.uniform_alignment } else { gpu.storage_alignment }).max(1);
        let offset = row.buffers.iter().find(|r| r.index == b.metal_index).map_or(0, |r| r.offset);
        set.push((b.binding, ty, buffer, offset / align * align));
    }
    let list: Vec<Buffer> = buffers
        .iter()
        .zip(&row.buffers)
        .map(|(&(index, b, length), r)| Buffer { index, address: b.address, offset: r.offset, length })
        .collect();
    let mut runs = Vec::new();
    for &(local, groups, base) in &all {
        let args = Args {
            buffers: list.as_ptr(),
            nbuffers: list.len() as u32,
            textures: std::ptr::null(),
            ntextures: 0,
            samplers: std::ptr::null(),
            nsamplers: 0,
            zero_address: zero.address,
            storage_alignment: gpu.storage_alignment,
            uniform_alignment: gpu.uniform_alignment,
            region_base: base,
            threadgroup: row.threads,
            grid: row.grid,
        };
        let mut push = vec![0u8; info.push_bytes as usize];
        if unsafe { push_of(kernel, &args, push.as_mut_ptr(), push.len(), err.as_mut_ptr(), err.len()) } != 0 {
            return Err(Stop::Refused(message(&err)));
        }
        let which = shapes.iter().position(|&s| s == local).expect("built above");
        runs.push((which, push, groups));
    }
    let subgroup = (info.required_subgroup_size, info.require_full_subgroups != 0);
    gpu.run(&modules, &set, sets, info.push_bytes, &[], subgroup, &runs)?;
    for b in &mut row.buffers {
        let made = buffers.iter().find(|(i, ..)| *i == b.index).expect("made above").1;
        // SAFETY: the mapping is at least as long as the bytes it was made from.
        unsafe { std::ptr::copy_nonoverlapping(made.map, b.bytes.as_mut_ptr(), b.bytes.len()) };
    }
    Ok(())
}
