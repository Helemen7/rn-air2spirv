// SPDX-License-Identifier: LGPL-3.0-or-later
//! C interface of metal2vulkan-runtime for the RedNavi plug-in. `include/rn_m2rt.h` is the contract.
#![allow(clippy::missing_safety_doc)] // every function's contract is in rn_m2rt.h

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::{c_char, c_void, CStr, CString};
use std::fmt::Display;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::ptr::{null_mut, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ash::vk::{self, Handle};
use metal2vulkan::library::{FunctionConstantValue, FunctionConstantValues};
use metal2vulkan::metal::DataType;
use metal2vulkan::pipeline::{ComputePipelineDescriptor, FunctionDescriptor, StageSource};
use metal2vulkan_runtime as rt;

mod argument;
mod table;
mod blit;
mod encode;
mod heap;
mod reflect;
mod render;
mod sampler;
mod stitching;
mod texture;

thread_local!(static ERROR: RefCell<CString> = RefCell::default());

fn fail(why: impl Display) {
    let text = why.to_string().replace('\0', " ");
    ERROR.with(|e| *e.borrow_mut() = CString::new(text).unwrap_or_default());
}

/// Runs `f`; a failure or a panic becomes `bad`, with its reason kept for `rn_rt_error`.
fn call<T>(bad: T, f: impl FnOnce() -> Result<T, String>) -> T {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(v)) => v,
        Ok(Err(why)) => {
            fail(why);
            bad
        }
        Err(panic) => {
            let text = panic.downcast_ref::<String>().cloned().or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()));
            fail(format!("the runtime panicked: {}", text.unwrap_or_default()));
            bad
        }
    }
}

fn done(r: Result<(), rt::Error>) -> i32 {
    call(0, || r.map(|()| 1).map_err(|e| e.to_string()))
}

fn give<T>(v: T) -> *mut T {
    Box::into_raw(Box::new(v))
}

unsafe fn take<T>(p: *mut T) {
    if !p.is_null() {
        let _ = catch_unwind(AssertUnwindSafe(|| drop(Box::from_raw(p))));
    }
}

unsafe fn text<'a>(p: *const c_char) -> Result<Option<&'a str>, String> {
    if p.is_null() {
        return Ok(None);
    }
    CStr::from_ptr(p).to_str().map(Some).map_err(|_| "a string that is not UTF-8".into())
}

/// The indices of one class that are free, the longest free first. The runtime leaves it to its consumer that an index is not placed anew while work in flight may still read its
/// last object: with tens of thousands of textures and thousands of samplers, the first index freed comes back only after all the others.
pub(crate) struct Indices(Mutex<VecDeque<u32>>);

impl Indices {
    fn new(range: std::ops::Range<u32>) -> Arc<Indices> {
        Arc::new(Indices(Mutex::new(range.collect())))
    }

    fn free(&self) -> std::sync::MutexGuard<'_, VecDeque<u32>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn take(self: &Arc<Self>) -> Result<Index, String> {
        let n = self.free().pop_front().ok_or("every index of the class is taken")?;
        Ok(Index(n, self.clone()))
    }
}

/// One index, given back when its owner goes.
pub(crate) struct Index(pub(crate) u32, Arc<Indices>);

impl Drop for Index {
    fn drop(&mut self) {
        self.1.free().push_back(self.0);
    }
}

pub struct Device {
    pub(crate) device: rt::Device,
    pub(crate) samplers: Arc<Indices>,
    pub(crate) textures: Arc<Indices>,
    name: CString,
    /// The size of the largest device-local heap (VRAM).
    vram: u64,
    // Dropped after the device.
    _instance: rt::Instance,
}

pub struct Buffer {
    // The buffer goes before the blocks it is placed in.
    pub(crate) buffer: rt::Buffer,
    pub(crate) contents: *mut u8,
    pub(crate) _bytes: Backing,
    pub(crate) _copy: Option<rt::Block>,
}

/// What holds a buffer's memory.
pub(crate) enum Backing {
    Block(#[allow(dead_code)] rt::Block),
    Heap(heap::Lease),
}

pub struct Pipeline {
    state: Option<rt::ComputePipelineState>,
    ids: Vec<u32>,
    samplers: Arc<Indices>,
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        self.state = None;
        self.samplers.free().extend(self.ids.drain(..));
    }
}

#[no_mangle]
pub extern "C" fn rn_rt_abi() -> u32 {
    1
}

#[no_mangle]
pub extern "C" fn rn_rt_error() -> *const c_char {
    ERROR.with(|e| e.borrow().as_ptr())
}

unsafe fn driver_entry(path: &str) -> Result<vk::PFN_vkGetInstanceProcAddr, String> {
    let c = CString::new(path).map_err(|e| e.to_string())?;
    // Kept loaded for the process's life: the runtime asks for it to outlive the instance.
    let library = libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
    if library.is_null() {
        return Err(CStr::from_ptr(libc::dlerror()).to_string_lossy().into_owned());
    }
    let f = libc::dlsym(library, c"vk_icdGetInstanceProcAddr".as_ptr());
    if f.is_null() {
        return Err(format!("{path} exports no vk_icdGetInstanceProcAddr"));
    }
    Ok(std::mem::transmute::<*mut c_void, vk::PFN_vkGetInstanceProcAddr>(f))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_device_new(loader: *const c_char, driver: *const c_char, cache_dir: *const c_char) -> *mut Device {
    call(null_mut(), || {
        let drivers: Vec<_> = text(driver)?.map(|p| driver_entry(p)).transpose()?.into_iter().collect();
        let instance = rt::Instance::with_drivers(text(loader)?.map(Path::new), &[], &drivers).map_err(|e| e.to_string())?;
        let mut options = rt::DeviceOptions::default();
        options.pipeline_cache_dir = text(cache_dir)?.map(Into::into);
        let mut why = "no Vulkan device".to_string();
        for physical in instance.physical_devices().map_err(|e| e.to_string())? {
            match rt::Device::new(&physical, options.clone()) {
                Ok(device) => {
                    let [samplers, textures] = [rt::IndexClass::Sampler, rt::IndexClass::Texture].map(|class| {
                        let range = class.range();
                        device.grant_indices(class, range.start, range.len() as u32).map(|_| Indices::new(range)).map_err(|e| e.to_string())
                    });
                    let properties = instance.raw().1.get_physical_device_properties(physical.raw());
                    let name = properties.device_name_as_c_str().map(CStr::to_owned).unwrap_or_default();
                    let memory = instance.raw().1.get_physical_device_memory_properties(physical.raw());
                    let vram = (memory.memory_heaps_as_slice().iter())
                        .filter(|heap| heap.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL))
                        .map(|heap| heap.size)
                        .max()
                        .unwrap_or(0);
                    return Ok(give(Device { device, samplers: samplers?, textures: textures?, name, vram, _instance: instance }));
                }
                Err(e) => why = e.to_string(),
            }
        }
        Err(why)
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_device_free(d: *mut Device) {
    take(d)
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_device_name(d: *const Device) -> *const c_char {
    (*d).name.as_ptr()
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_device_vram(d: *const Device) -> u64 {
    (*d).vram
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_supports_restart_index(d: *const Device) -> i32 {
    d.as_ref().map_or(0, |d| i32::from(d.device.supports_primitive_restart_index()))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_supports_sample_count(d: *const Device, count: u32) -> i32 {
    d.as_ref().map_or(0, |d| i32::from(d.device.supports_texture_sample_count(count)))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_device_lost(d: *const Device) -> *const c_char {
    match (*d).device.loss() {
        None => std::ptr::null(),
        Some(loss) => {
            fail(format!("{} answered {:?}", loss.call, loss.result));
            rn_rt_error()
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_device_vulkan(
    d: *const Device,
    instance: *mut *mut c_void,
    physical: *mut *mut c_void,
    device: *mut *mut c_void,
    family: *mut u32,
) {
    let raw = (*d).device.raw();
    *instance = raw.instance.handle().as_raw() as *mut c_void;
    *physical = raw.physical_device.as_raw() as *mut c_void;
    *device = raw.device.handle().as_raw() as *mut c_void;
    *family = raw.queue_family_index;
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_buffer_new(d: *mut Device, length: u64, storage: u32, bytes: *const c_void) -> *mut Buffer {
    call(null_mut(), || {
        let device = &(*d).device;
        let e = |e: rt::Error| e.to_string();
        if storage == 2 {
            if !bytes.is_null() {
                return Err("bytes for a private buffer".into());
            }
            let block = device.take_block(rt::MemoryClass::Private, length).map_err(e)?;
            let buffer = device.new_buffer(block.id, 0, length, Some(0)).map_err(e)?;
            return Ok(give(Buffer { buffer, contents: null_mut(), _bytes: Backing::Block(block), _copy: None }));
        }
        let block = device.take_block(rt::MemoryClass::Shared, length).map_err(e)?;
        let contents = block.contents.ok_or("a shared block without a mapping")?.as_ptr();
        if bytes.is_null() {
            std::ptr::write_bytes(contents, 0, length as usize);
        } else {
            std::ptr::copy_nonoverlapping(bytes.cast::<u8>(), contents, length as usize);
        }
        let (buffer, copy) = if storage == 1 {
            let copy = match device.has_unified_memory() {
                true => None,
                false => Some(device.take_block(rt::MemoryClass::Private, length).map_err(e)?),
            };
            let copied = if bytes.is_null() { 0 } else { length };
            (device.new_managed_buffer((block.id, 0), copy.as_ref().map(|c| (c.id, 0)), length, copied).map_err(e)?, copy)
        } else {
            (device.new_buffer(block.id, 0, length, None).map_err(e)?, None)
        };
        Ok(give(Buffer { buffer, contents, _bytes: Backing::Block(block), _copy: copy }))
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_buffer_new_no_copy(
    d: *mut Device,
    bytes: *mut c_void,
    length: u64,
    release: Handler,
    context: *mut c_void,
) -> *mut Buffer {
    call(null_mut(), || {
        let pointer = NonNull::new(bytes.cast::<u8>()).ok_or("no bytes")?;
        // The runtime releases the pages of a failed buffer too: the caller has them back by the null, and is not called.
        let made = Arc::new(AtomicBool::new(false));
        let (context, kept) = (Context(context), made.clone());
        let release = Box::new(move || {
            let whole = context;
            if kept.load(Ordering::Acquire) {
                release(whole.0)
            }
        });
        let (block, _) = (*d).device.import_host_memory(pointer, length, Some(release)).map_err(|e| e.to_string())?;
        let buffer = (*d).device.new_buffer(block.id, 0, length, None).map_err(|e| e.to_string())?;
        made.store(true, Ordering::Release);
        Ok(give(Buffer { buffer, contents: pointer.as_ptr(), _bytes: Backing::Block(block), _copy: None }))
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_buffer_new_dma_buf(d: *mut Device, fd: std::ffi::c_int, length: u64, flags: u32) -> *mut Buffer {
    call(null_mut(), || {
        #[cfg(unix)]
        {
            use std::os::fd::{FromRawFd, OwnedFd};
            if fd < 0 {
                return Err("invalid dma-buf fd".into());
            }
            // Take unconditional ownership of `fd` so every error path closes it cleanly.
            let owned = OwnedFd::from_raw_fd(fd);
            if d.is_null() {
                return Err("no device".into());
            }
            if (flags & !1) != 0 {
                return Err(format!("unknown dma-buf flags {flags:#x}"));
            }
            let (block, _) = if (flags & 1) != 0 {
                #[cfg(feature = "dma-buf-device")]
                {
                    (*d).device.import_dma_buf_device(owned, length, None).map_err(|e| e.to_string())?
                }
                #[cfg(not(feature = "dma-buf-device"))]
                {
                    drop(owned);
                    return Err("RN_RT_DMA_BUF_DEVICE_LOCAL requires the dma-buf-device feature".into());
                }
            } else {
                (*d).device.import_dma_buf((owned, length), length, None).map_err(|e| e.to_string())?
            };
            // `zero_from` must be `None`: imported dma-bufs carry producer data and may be mapped read-only.
            let buffer = (*d).device.new_buffer(block.id, 0, length, None).map_err(|e| e.to_string())?;
            Ok(give(Buffer { buffer, contents: null_mut(), _bytes: Backing::Block(block), _copy: None }))
        }
        #[cfg(not(unix))]
        {
            let _ = (d, fd, length, flags);
            Err("dma-buf import requires Unix".into())
        }
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_buffer_free(b: *mut Buffer) {
    take(b)
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_buffer_contents(b: *const Buffer) -> *mut c_void {
    (*b).contents.cast()
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_buffer_gpu_address(b: *const Buffer) -> u64 {
    (*b).buffer.gpu_address()
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_buffer_did_modify(b: *mut Buffer, start: u64, length: u64) -> i32 {
    done((*b).buffer.did_modify_range(start, length))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_library_new(data: *const c_void, bytes: usize) -> *mut rt::Library {
    call(null_mut(), || {
        if data.is_null() || bytes == 0 {
            return Err("an empty library".into());
        }
        rt::Library::parse(std::slice::from_raw_parts(data.cast(), bytes)).map(give).map_err(|e| e.to_string())
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_library_free(l: *mut rt::Library) {
    take(l)
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_library_count(l: *const rt::Library) -> u32 {
    (*l).len()
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_library_name(l: *const rt::Library, i: u32, buf: *mut c_char, len: usize) -> usize {
    call(0, || {
        let function = (*l).function_at(i).map_err(|e| e.to_string())?;
        let name = function.info().name.to_string();
        if !buf.is_null() && len != 0 {
            let n = name.len().min(len - 1);
            std::ptr::copy_nonoverlapping(name.as_ptr(), buf.cast(), n);
            *buf.add(n) = 0;
        }
        Ok(name.len() + 1)
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_library_type(l: *const rt::Library, i: u32) -> u32 {
    use metal2vulkan::library::FunctionStage as S;
    call(0, || {
        Ok(match (*l).function_at(i).map_err(|e| e.to_string())?.info().stage {
            S::Vertex => 1,
            S::Fragment => 2,
            S::Kernel => 3,
            S::Visible => 5,
            S::Intersection => 6,
            S::Mesh => 7,
            S::Object => 8,
            _ => 0,
        })
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_library_hash(l: *const rt::Library, i: u32, out: *mut [u8; 32]) -> i32 {
    call(0, || {
        *out = (*l).function_at(i).map_err(|e| e.to_string())?.info().air_hash;
        Ok(1)
    })
}

#[repr(C)]
pub struct Constant {
    index: i32,
    name: *const c_char,
    data_type: u32,
    data: *const c_void,
    size: usize,
}

#[repr(C)]
pub struct ComputeOptions {
    max_total_threads_per_threadgroup: u32,
    multiple_of_execution_width: u32,
}

/// A library's function with the caller's constant values (rn_rt_constant).
pub(crate) unsafe fn function_descriptor(
    library: *const rt::Library,
    name: *const c_char,
    constants: *const Constant,
    nconstants: u32,
    specialized: bool,
) -> Result<FunctionDescriptor, String> {
    let library = library.as_ref().ok_or("no library")?;
    let function = library.function(text(name)?.ok_or("no function name")?).map_err(|e| e.to_string())?;
    let mut values = FunctionConstantValues::defaults();
    {
        let declared = function.info().constants;
        for k in 0..nconstants as usize {
            let c = &*constants.add(k);
            let by = text(c.name)?;
            let found = declared.iter().find(|f| if c.index >= 0 { f.index == Some(c.index as u32) } else { Some(&*f.name) == by });
            // Metal ignores a value for a constant the function does not have.
            let Some(found) = found else { continue };
            let ty = match c.data_type {
                0 => found.ty.ok_or_else(|| format!("function constant {:?}: no type stated", found.name))?,
                t => DataType::try_from(t).map_err(|_| format!("function constant {:?}: unknown MTLDataType {t}", found.name))?,
            };
            let value = FunctionConstantValue::new(ty, std::slice::from_raw_parts(c.data.cast::<u8>(), c.size).to_vec());
            values = match found.index {
                Some(i) => values.with_index(i, value),
                None => values.with_name(found.name.clone(), value),
            };
        }
    }
    let mut stage = FunctionDescriptor::new(function).with_specialized(specialized);
    stage.constants = values;
    Ok(stage)
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_pipeline_new(
    d: *mut Device,
    function: *const render::Function,
    options: *const ComputeOptions,
) -> *mut Pipeline {
    call(null_mut(), || {
        let stage = (*function).described()?.ok_or("no function")?;
        let mut descriptor = ComputePipelineDescriptor::new(StageSource::Function(stage));
        if let Some(o) = options.as_ref() {
            descriptor.max_total_threads_per_threadgroup = Some(o.max_total_threads_per_threadgroup).filter(|&n| n != 0);
            descriptor.threadgroup_size_is_multiple_of_execution_width = o.multiple_of_execution_width != 0;
        }
        let samplers = (*d).samplers.clone();
        let mut made = Pipeline { state: None, ids: Vec::new(), samplers: samplers.clone() };
        let ids = &mut made.ids;
        let state = (*d).device.new_compute_pipeline_state(&descriptor, |wanted| {
            let mut free = samplers.free();
            let n = wanted.len().min(free.len());
            // Fewer than asked is refused by the runtime, as a count that does not match.
            ids.extend(free.drain(..n));
            Ok(ids.clone())
        });
        made.state = Some(state.map_err(|e| e.to_string())?);
        Ok(give(made))
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_pipeline_free(p: *mut Pipeline) {
    take(p)
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_pipeline_limits(p: *const Pipeline, max: *mut u32, width: *mut u32, memory: *mut u32) {
    if let Some(s) = &(*p).state {
        *max = s.max_total_threads_per_threadgroup();
        *width = s.thread_execution_width();
        *memory = s.static_threadgroup_memory_length();
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_queue_new(d: *mut Device, max: u32) -> *mut rt::CommandQueue {
    call(null_mut(), || (*d).device.new_command_queue(if max == 0 { 64 } else { max }).map(give).map_err(|e| e.to_string()))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_queue_free(q: *mut rt::CommandQueue) {
    take(q)
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_command_buffer_new(q: *mut rt::CommandQueue) -> *mut rt::CommandBuffer {
    call(null_mut(), || (*q).command_buffer().map(give).map_err(|e| e.to_string()))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_command_buffer_free(c: *mut rt::CommandBuffer) {
    take(c)
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_command_buffer_enqueue(c: *mut rt::CommandBuffer) -> i32 {
    done((*c).enqueue())
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_command_buffer_commit(c: *mut rt::CommandBuffer) -> i32 {
    done((*c).commit())
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_command_buffer_wait_scheduled(c: *mut rt::CommandBuffer) -> i32 {
    done((*c).wait_until_scheduled())
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_command_buffer_wait_completed(c: *mut rt::CommandBuffer) -> i32 {
    done((*c).wait_until_completed())
}

/// Whether the GPU gave up the command buffer: the driver reports the end of work it dropped after a hang as it does any other's, and only the
/// GPU timestamps, which that work would have written, are missing. The runtime gives a command buffer with nothing for the GPU the time of the
/// work before it, so a completed one without an end time did not run to its end. (One made while the device has no timestamp query left would
/// read the same; that takes a failed allocation of a query pool.)
fn dropped(c: &rt::CommandBuffer) -> bool {
    c.status() == rt::CommandBufferStatus::Completed && c.gpu_end_time() == 0
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_command_buffer_status(c: *const rt::CommandBuffer) -> u32 {
    use rt::CommandBufferStatus as S;
    match (*c).status() {
        S::NotEnqueued => 0,
        S::Enqueued => 1,
        S::Committed => 2,
        S::Scheduled => 3,
        S::Completed if !dropped(&*c) => 4,
        _ => 5,
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_command_buffer_error(c: *const rt::CommandBuffer) -> i32 {
    match (*c).error() {
        None if dropped(&*c) => {
            fail("the GPU hung and the driver dropped the work");
            2
        }
        None => 0,
        Some(e) => {
            fail(format!("{e:?}"));
            1
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_command_buffer_times(c: *const rt::CommandBuffer, ks: *mut u64, ke: *mut u64, gs: *mut u64, ge: *mut u64) {
    *ks = (*c).kernel_start_time();
    *ke = (*c).kernel_end_time();
    *gs = (*c).gpu_start_time();
    *ge = (*c).gpu_end_time();
}

type Handler = extern "C" fn(*mut c_void);
struct Context(*mut c_void);
// SAFETY: the caller hands its context to a handler that runs on the runtime's thread (rn_m2rt.h).
unsafe impl Send for Context {}

fn handler(f: Handler, context: *mut c_void) -> impl FnOnce(&rt::CommandBuffer) + Send + 'static {
    let context = Context(context);
    move |_| {
        let whole = context;
        f(whole.0)
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_command_buffer_on_scheduled(c: *mut rt::CommandBuffer, f: Handler, context: *mut c_void) -> i32 {
    done((*c).add_scheduled_handler(handler(f, context)))
}

/// Calls its handler when it goes, whether the runtime called it or dropped it: a command buffer that ends before its submission drops its submitted handlers.
struct Always(Handler, Context);
impl Drop for Always {
    fn drop(&mut self) {
        (self.0)(self.1 .0)
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_command_buffer_on_submitted(c: *mut rt::CommandBuffer, f: Handler, context: *mut c_void) -> i32 {
    let always = Always(f, Context(context));
    done((*c).add_submitted_handler(move |_| drop(always)))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_command_buffer_on_completed(c: *mut rt::CommandBuffer, f: Handler, context: *mut c_void) -> i32 {
    done((*c).add_completed_handler(handler(f, context)))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_command_buffer_signal(c: *mut rt::CommandBuffer, e: *const rt::SharedEvent, value: u64) -> i32 {
    done((*c).encode_signal_event((*e).as_event(), value))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_command_buffer_wait_event(c: *mut rt::CommandBuffer, e: *const rt::SharedEvent, value: u64) -> i32 {
    done((*c).encode_wait_for_event((*e).as_event(), value))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_event_new(d: *mut Device) -> *mut rt::SharedEvent {
    call(null_mut(), || (*d).device.new_shared_event().map(give).map_err(|e| e.to_string()))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_event_free(e: *mut rt::SharedEvent) {
    take(e)
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_event_value(e: *const rt::SharedEvent) -> u64 {
    (*e).signaled_value()
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_event_set(e: *mut rt::SharedEvent, value: u64) {
    call((), || {
        (*e).set_signaled_value(value);
        Ok(())
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_event_notify(e: *mut rt::SharedEvent, value: u64, f: extern "C" fn(*mut c_void, u64), context: *mut c_void) -> i32 {
    let context = Context(context);
    call(0, || {
        let listener = move |value| {
            let whole = context;
            f(whole.0, value)
        };
        (*e).notify_listener(value, listener).map(|_| 1).map_err(|e| e.to_string())
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_event_wait(e: *mut rt::SharedEvent, value: u64, timeout_ms: u64) -> i32 {
    call(-1, || (*e).wait_until_signaled_value(value, Duration::from_millis(timeout_ms)).map(i32::from).map_err(|e| e.to_string()))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_begin(c: *mut rt::CommandBuffer, concurrent: i32) -> *mut rt::ComputeCommandEncoder {
    let kind = if concurrent != 0 { rt::DispatchType::Concurrent } else { rt::DispatchType::Serial };
    call(null_mut(), || (*c).compute_command_encoder(kind).map(give).map_err(|e| e.to_string()))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_set_pipeline(e: *mut rt::ComputeCommandEncoder, p: *const Pipeline) -> i32 {
    call(0, || (*e).set_compute_pipeline_state((*p).state.as_ref().ok_or("no pipeline")?).map(|()| 1).map_err(|e| e.to_string()))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_set_buffer(e: *mut rt::ComputeCommandEncoder, b: *const Buffer, offset: u64, index: u32) -> i32 {
    call(0, || (*e).set_buffer(b.as_ref().map(|b| &b.buffer), offset, index).map(|()| 1).map_err(|e| e.to_string()))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_set_buffer_offset(e: *mut rt::ComputeCommandEncoder, offset: u64, index: u32) -> i32 {
    call(0, || (*e).set_buffer_offset(offset, index).map(|()| 1).map_err(|e| e.to_string()))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_set_bytes(e: *mut rt::ComputeCommandEncoder, bytes: *const c_void, length: usize, index: u32) -> i32 {
    call(0, || {
        let bytes = if length == 0 { &[] } else { std::slice::from_raw_parts(bytes.cast::<u8>(), length) };
        (*e).set_bytes(bytes, index).map(|()| 1).map_err(|e| e.to_string())
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_set_threadgroup_memory(e: *mut rt::ComputeCommandEncoder, length: u32, index: u32) -> i32 {
    call(0, || (*e).set_threadgroup_memory_length(length, index).map(|()| 1).map_err(|e| e.to_string()))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_use_buffer(e: *mut rt::ComputeCommandEncoder, b: *const Buffer, usage: u32) -> i32 {
    use rt::ResourceUsage as U;
    let bits = [(1, U::READ), (2, U::WRITE), (4, U::SAMPLE)];
    let Some(usage) = bits.into_iter().filter(|(bit, _)| usage & bit != 0).map(|(_, u)| u).reduce(|a, b| a | b) else { return 1 };
    call(0, || (*e).use_resource(rt::Resource::Buffer(&(*b).buffer), usage).map(|()| 1).map_err(|e| e.to_string()))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_barrier(e: *mut rt::ComputeCommandEncoder) {
    call((), || {
        (*e).memory_barrier();
        Ok(())
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_dispatch_threadgroups(e: *mut rt::ComputeCommandEncoder, groups: *const [u32; 3], threads: *const [u32; 3]) -> i32 {
    call(0, || (*e).dispatch_threadgroups(*groups, *threads).map(|()| 1).map_err(|e| e.to_string()))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_dispatch_threads(e: *mut rt::ComputeCommandEncoder, grid: *const [u32; 3], threads: *const [u32; 3]) -> i32 {
    call(0, || (*e).dispatch_threads(*grid, *threads).map(|()| 1).map_err(|e| e.to_string()))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_dispatch_indirect(e: *mut rt::ComputeCommandEncoder, b: *const Buffer, offset: u64, threads: *const [u32; 3]) -> i32 {
    call(0, || (*e).dispatch_threadgroups_with_indirect_buffer(&(*b).buffer, offset, *threads).map(|()| 1).map_err(|e| e.to_string()))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_compute_end(e: *mut rt::ComputeCommandEncoder) {
    call((), || {
        Box::from_raw(e).end_encoding();
        Ok(())
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_blit_begin(c: *mut rt::CommandBuffer) -> *mut rt::BlitCommandEncoder {
    call(null_mut(), || (*c).blit_command_encoder().map(give).map_err(|e| e.to_string()))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_blit_copy_buffer(
    e: *mut rt::BlitCommandEncoder,
    from: *const Buffer,
    from_offset: u64,
    to: *const Buffer,
    to_offset: u64,
    size: u64,
) -> i32 {
    call(0, || {
        (*e).copy_from_buffer_to_buffer(&(*from).buffer, from_offset, &(*to).buffer, to_offset, size).map(|()| 1).map_err(|e| e.to_string())
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_blit_fill_buffer(e: *mut rt::BlitCommandEncoder, b: *const Buffer, start: u64, length: u64, value: u8) -> i32 {
    call(0, || {
        let end = start.checked_add(length).ok_or("a fill past the address space")?;
        (*e).fill_buffer(&(*b).buffer, start..end, value).map(|()| 1).map_err(|e| e.to_string())
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_blit_synchronize_buffer(e: *mut rt::BlitCommandEncoder, b: *const Buffer) -> i32 {
    call(0, || (*e).synchronize_resource(rt::Resource::Buffer(&(*b).buffer)).map(|()| 1).map_err(|e| e.to_string()))
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_blit_end(e: *mut rt::BlitCommandEncoder) {
    call((), || {
        Box::from_raw(e).end_encoding();
        Ok(())
    })
}

impl Pipeline {
    pub(crate) fn state(&self) -> &rt::ComputePipelineState {
        self.state.as_ref().expect("a pipeline that was handed out has its state")
    }
}
