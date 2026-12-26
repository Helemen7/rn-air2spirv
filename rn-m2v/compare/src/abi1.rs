// SPDX-License-Identifier: LGPL-3.0-or-later
//! librn_air2spirv.dylib, used as RedNaviMTL/compute.m and rn_vk.c use it.

use crate::gpu::{self, Gpu, Stop};
use crate::Row;
use ash::vk;
use std::ffi::{c_char, CStr, CString};
use std::time::{Duration, Instant};

pub struct Ran {
    pub translate: Duration,
    pub result: Result<(), Stop>,
}

#[repr(C)]
struct Const {
    index: i32,
    name: *const c_char,
    size: u32,
    data: *const u8,
}

type Translate = unsafe extern "C" fn(u32, *const u8, usize, *const c_char, *const Const, u32, *const [u32; 2], u32, *mut u32, *mut *mut u32, *mut usize, *mut c_char, usize) -> i32;

const INFO_WORDS: usize = 4432 / 4;
const BINDING_WORDS: usize = 17;
const TAIL: usize = 1 + 64 * BINDING_WORDS;

pub fn run(lib: &str, row: &mut Row) -> Ran {
    let mut translate = Duration::ZERO;
    let result = go(lib, row, &mut translate);
    Ran { translate, result }
}

fn go(lib: &str, row: &mut Row, took: &mut Duration) -> Result<(), Stop> {
    // SAFETY: the library is the translator built from this repository, whose interface the types above restate.
    let library = unsafe { libloading::Library::new(lib) }.map_err(|e| Stop::Refused(e.to_string()))?;
    let translate: libloading::Symbol<Translate> = unsafe { library.get(b"rn_air_translate_stage_tg") }.map_err(|e| Stop::Refused(e.to_string()))?;
    let consts: Vec<Const> = row.constants.iter().map(|(i, b)| Const { index: *i as i32, name: std::ptr::null(), size: b.len() as u32, data: b.as_ptr() }).collect();
    let tgs: Vec<[u32; 2]> = row.tg.iter().map(|&(i, n)| [i, n]).collect();
    let entry = CString::new(row.entry.as_str()).map_err(|e| Stop::Refused(e.to_string()))?;
    let mut info = vec![0u32; INFO_WORDS];
    let (mut spirv, mut bytes) = (std::ptr::null_mut(), 0usize);
    let mut err = [0 as c_char; 1024];
    let start = Instant::now();
    // SAFETY: every pointer is valid for the sizes given.
    let code = unsafe {
        translate(0, row.air.as_ptr(), row.air.len(), entry.as_ptr(), consts.as_ptr(), consts.len() as u32, tgs.as_ptr(), tgs.len() as u32, info.as_mut_ptr(), &mut spirv, &mut bytes, err.as_mut_ptr(), err.len())
    };
    *took = start.elapsed();
    if code != 0 {
        return Err(Stop::Refused(unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy().into_owned()));
    }
    let words = unsafe { std::slice::from_raw_parts(spirv, bytes / 4) }.to_vec();
    if let Some(why) = row.gpu_blocked {
        return Err(Stop::NotRun(why.into()));
    }
    let gpu = Gpu::new(&[])?;
    let mut buffers = Vec::new();
    for b in &row.buffers {
        buffers.push((b.index, gpu.buffer(&b.bytes, 0)?));
    }
    let count = info[0] as usize;
    let mut set = Vec::new();
    for b in info[1..1 + count * BINDING_WORDS].chunks(BINDING_WORDS) {
        let (metal, binding, kind, dim) = (b[0], b[1], b[3], b[4]);
        if kind == 7 {
            continue;
        }
        if kind != 0 {
            return Err(Stop::NotRun(format!("a binding of kind {kind}")));
        }
        let buffer = if dim == 0x100 {
            let mut table = vec![0u8; 64 * 8];
            for ((i, b), r) in buffers.iter().zip(&row.buffers) {
                let offset = r.offset;
                for at in [*i as usize, 32 + *i as usize] {
                    table[at * 8..at * 8 + 8].copy_from_slice(&(b.address + offset).to_le_bytes());
                }
            }
            gpu.buffer(&table, 0)?
        } else {
            match buffers.iter().find(|(i, _)| *i == metal) {
                Some(&(_, b)) => b,
                None => gpu.buffer(&[], 4096)?,
            }
        };
        // as rn_vk.c: the descriptor starts at the app's offset
        let offset = row.buffers.iter().find(|r| r.index == metal).map_or(0, |r| r.offset);
        if offset % u64::from(gpu.storage_alignment.max(1)) != 0 {
            return Err(Stop::NotRun("an offset this tool cannot bind".into()));
        }
        set.push((binding, vk::DescriptorType::STORAGE_BUFFER, buffer, offset));
    }
    let ids = [info[TAIL + 3], info[TAIL + 4], info[TAIL + 5]];
    let push_bytes = info[TAIL + 6];
    // The threadgroup size is a specialization constant, so each region shape is its own pipeline, as in rn_vk.c.
    let groups_whole = [0, 1, 2].map(|d| row.grid[d].div_ceil(row.threads[d]));
    for (local, groups, base) in gpu::regions(row.grid, row.threads) {
        let spec: Vec<(u32, u32)> = ids.iter().zip(local).map(|(&id, v)| (id, v)).collect();
        let thread_base = [0, 1, 2].map(|d| base[d] * row.threads[d]);
        let push: Vec<u8> = [row.grid, thread_base, base, groups_whole].concat().iter().flat_map(|v| v.to_le_bytes()).collect();
        let push = push[..(push_bytes as usize).min(push.len())].to_vec();
        gpu.run(std::slice::from_ref(&words), &set, 1, push_bytes, &spec, (0, false), &[(0, push, groups)], false)?;
    }
    for b in &mut row.buffers {
        let made = buffers.iter().find(|(i, _)| *i == b.index).expect("made above").1;
        // SAFETY: the mapping is at least as long as the bytes it was made from.
        unsafe { std::ptr::copy_nonoverlapping(made.map, b.bytes.as_mut_ptr(), b.bytes.len()) };
    }
    Ok(())
}

pub fn translate(lib: &str, stage: u32, air: &[u8], entry: &str) -> Result<(Vec<u32>, Duration), String> {
    // SAFETY: as in go().
    let library = unsafe { libloading::Library::new(lib) }.map_err(|e| e.to_string())?;
    let translate: libloading::Symbol<Translate> = unsafe { library.get(b"rn_air_translate_stage_tg") }.map_err(|e| e.to_string())?;
    let entry = CString::new(entry).map_err(|e| e.to_string())?;
    let mut info = vec![0u32; INFO_WORDS];
    let (mut spirv, mut bytes) = (std::ptr::null_mut(), 0usize);
    let mut err = [0 as c_char; 1024];
    let start = Instant::now();
    // SAFETY: every pointer is valid for the sizes given.
    let code = unsafe { translate(stage, air.as_ptr(), air.len(), entry.as_ptr(), std::ptr::null(), 0, std::ptr::null(), 0, info.as_mut_ptr(), &mut spirv, &mut bytes, err.as_mut_ptr(), err.len()) };
    let took = start.elapsed();
    if code != 0 {
        return Err(unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy().into_owned());
    }
    Ok((unsafe { std::slice::from_raw_parts(spirv, bytes / 4) }.to_vec(), took))
}
