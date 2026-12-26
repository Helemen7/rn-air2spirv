// SPDX-License-Identifier: LGPL-3.0-or-later
//! ABI 2 of the RedNavi translator library (`include/rn_m2v.h`): compute kernels through upstream metal2vulkan, used through
//! its public API only. The SPIR-V is never edited here; specialization is upstream's own `pipeline::specialize`.

use std::ffi::{c_char, c_void, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};

use metal2vulkan::device::{Device, DeviceDescription};
use metal2vulkan::library::{FunctionConstantValue, FunctionConstantValues, Library};
use metal2vulkan::metal::DataType;
use metal2vulkan::pipeline::{
    specialize, threadgroup_constants, BindingSource, ComputePipeline, ComputePipelineDescriptor,
    FunctionDescriptor, PushField, PushLoc, RuntimeFact, SlotClass, SlotRef, SpecKey, StageSource,
};
use metal2vulkan::Budget;

pub const ABI: u32 = 2;
const MAX_BINDINGS: usize = 64;

#[repr(C)]
pub struct Const {
    index: i32,
    name: *const c_char,
    size: u32,
    data: *const u8,
    data_type: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Binding {
    set: u32,
    binding: u32,
    descriptor_type: u32,
    count: u32,
    metal_index: u32,
    heap: u32,
    binding_flags: u32,
}

#[repr(C)]
pub struct Info {
    binding_count: u32,
    bindings: [Binding; MAX_BINDINGS],
    push_bytes: u32,
    required_subgroup_size: u32,
    require_full_subgroups: u32,
    threadgroup_multiple: u32,
    uses_zero_memory: u32,
    buffers_read: u32,
    buffers_written: u32,
    robust_storage_buffers: u32,
}

#[repr(C)]
pub struct TgLength {
    index: u32,
    bytes: u32,
}

#[repr(C)]
pub struct Buffer {
    index: u32,
    address: u64,
    offset: u64,
    length: u64,
}

#[repr(C)]
pub struct Resource {
    index: u32,
    id: u64,
}

#[repr(C)]
pub struct Args {
    buffers: *const Buffer,
    nbuffers: u32,
    textures: *const Resource,
    ntextures: u32,
    samplers: *const Resource,
    nsamplers: u32,
    zero_address: u64,
    uniform_alignment: u32,
    region_base: [u32; 3],
    threadgroup: [u32; 3],
    grid: [u32; 3],
}

pub struct Kernel {
    pipeline: ComputePipeline,
    multiple: u32,
}

/// Runs `f`, turning an error or a panic into a return code and a message: nothing unwinds into C.
unsafe fn guard(err: *mut c_char, errlen: usize, f: impl FnOnce() -> Result<(), String>) -> i32 {
    let (code, msg) = match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(())) => return 0,
        Ok(Err(e)) => (1, e),
        Err(_) => (2, "the translator panicked".to_string()),
    };
    if !err.is_null() && errlen != 0 {
        let n = msg.len().min(errlen - 1);
        std::ptr::copy_nonoverlapping(msg.as_ptr(), err.cast::<u8>(), n);
        *err.add(n) = 0;
    }
    code
}

unsafe fn slice<'a, T>(p: *const T, n: u32) -> &'a [T] {
    if p.is_null() || n == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(p, n as usize)
    }
}

#[no_mangle]
pub extern "C" fn rn_m2v_abi() -> u32 {
    ABI
}

/// # Safety
/// As `rn_m2v.h` states: live Vulkan handles, a writable `out` and `err`.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_device_from_vulkan(
    get_instance_proc_addr: *mut c_void,
    instance: *mut c_void,
    physical_device: *mut c_void,
    instance_api_version: u32,
    out: *mut *mut Device,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    guard(err, errlen, || {
        if get_instance_proc_addr.is_null() || instance.is_null() || physical_device.is_null() || out.is_null() {
            return Err("a null argument".into());
        }
        use ash::vk::Handle;
        let entry = ash::StaticFn {
            get_instance_proc_addr: std::mem::transmute::<*mut c_void, ash::vk::PFN_vkGetInstanceProcAddr>(get_instance_proc_addr),
        };
        let instance = ash::Instance::load(&entry, ash::vk::Instance::from_raw(instance as u64));
        let physical = ash::vk::PhysicalDevice::from_raw(physical_device as u64);
        let version = ash::vk::make_api_version(
            0,
            ash::vk::api_version_major(instance_api_version),
            ash::vk::api_version_minor(instance_api_version),
            0,
        );
        let description = DeviceDescription::query(&instance, physical, metal2vulkan::device::ApiVersion::from_packed(version))
            .map_err(|e| e.to_string())?;
        let device = Device::from_queries(description).map_err(|e| e.to_string())?;
        *out = Box::into_raw(Box::new(device));
        Ok(())
    })
}

/// # Safety
/// `device` is from `rn_m2v_device_from_vulkan`; `buf` holds `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_device_enables(device: *const Device, buf: *mut c_char, len: usize) -> usize {
    let Some(device) = device.as_ref() else { return 0 };
    let enables = device.required_enables();
    let text: String = enables
        .features
        .iter()
        .map(|f| format!("feature {f:?}\n"))
        .chain(enables.extensions.iter().map(|e| format!("extension {e:?}\n")))
        .collect();
    if !buf.is_null() && len != 0 {
        let n = text.len().min(len - 1);
        std::ptr::copy_nonoverlapping(text.as_ptr(), buf.cast::<u8>(), n);
        *buf.add(n) = 0;
    }
    text.len() + 1
}

/// # Safety
/// `device` is null or from `rn_m2v_device_from_vulkan`, not used again.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_device_free(device: *mut Device) {
    if !device.is_null() {
        drop(Box::from_raw(device));
    }
}

/// # Safety
/// As `rn_m2v.h` states.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compile_kernel(
    device: *const Device,
    air: *const u8,
    bytes: usize,
    entry: *const c_char,
    consts: *const Const,
    nconsts: u32,
    out: *mut *mut Kernel,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    guard(err, errlen, || {
        let device = device.as_ref().ok_or("no device")?;
        if air.is_null() || bytes == 0 || entry.is_null() || out.is_null() {
            return Err("a null argument".into());
        }
        let entry = CStr::from_ptr(entry).to_str().map_err(|_| "the entry name is not UTF-8")?;
        let library = Library::parse(std::slice::from_raw_parts(air, bytes)).map_err(|e| e.to_string())?;
        let function = library.function(entry).map_err(|e| e.to_string())?;
        let mut values = FunctionConstantValues::defaults();
        {
            let declared = function.info().constants;
            for c in slice(consts, nconsts) {
                let data = slice(c.data, c.size).to_vec();
                let found = if c.index >= 0 {
                    declared.iter().find(|d| d.index == Some(c.index as u32))
                } else if c.name.is_null() {
                    return Err("a function constant without an index or a name".into());
                } else {
                    let name = CStr::from_ptr(c.name).to_bytes();
                    declared.iter().find(|d| d.name.as_bytes() == name)
                };
                // Metal ignores a value for a constant the function does not declare.
                let Some(found) = found else { continue };
                let ty = if c.data_type != 0 {
                    DataType::try_from(c.data_type).map_err(|_| format!("function constant {:?}: unknown MTLDataType {}", found.name, c.data_type))?
                } else {
                    found.ty.ok_or_else(|| format!("function constant {:?}: the container does not state its type, give data_type", found.name))?
                };
                let value = FunctionConstantValue::new(ty, data);
                values = match found.index {
                    Some(i) => values.with_index(i, value),
                    None => values.with_name(found.name.clone(), value),
                };
            }
        }
        let mut descriptor = FunctionDescriptor::new(function);
        descriptor.constants = values;
        let pipeline = device
            .compile_compute_pipeline(&ComputePipelineDescriptor::new(StageSource::Function(descriptor)), &Budget::standard())
            .map_err(|e| e.to_string())?;
        // Refuse here what rn_m2v_kernel_push cannot fill, so that a compiled kernel can always be run.
        let mut multiple = 1;
        for dependency in &pipeline.dependencies {
            match dependency.fact {
                RuntimeFact::LocalSizeConstraint { multiple: m } => multiple = m,
                RuntimeFact::AddressAlignment { .. } => {}
                // Stated in rn_m2v_info: the caller makes the pipeline with robust buffer access 2.
                RuntimeFact::RobustStorageBuffers => {}
                // SIMD groups emulated in workgroup memory: a size limit pipeline creation checks, nothing to bind.
                RuntimeFact::SimdgroupEmulation { .. } => {}
                ref other => return Err(format!("not supported yet: the kernel needs {other:?} from the runtime")),
            }
        }
        for placement in &pipeline.interface.push {
            if placement.argument_table_size != 0 {
                return Err("not supported yet: more push data than the window holds (a parameter block)".into());
            }
            for f in &placement.fields {
                use PushField as F;
                match f.field {
                    F::DispatchRegion | F::SlotGuestBase(_) | F::SlotBounds(_) | F::SlotBindOffset(_) | F::ZeroAddress | F::TextureRows(_) => {}
                    other => return Err(format!("not supported yet: push field {other:?}")),
                }
            }
        }
        *out = Box::into_raw(Box::new(Kernel { pipeline, multiple }));
        Ok(())
    })
}

/// # Safety
/// `kernel` is null or from `rn_m2v_compile_kernel`, not used again.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_kernel_free(kernel: *mut Kernel) {
    if !kernel.is_null() {
        drop(Box::from_raw(kernel));
    }
}

/// # Safety
/// `kernel` is from `rn_m2v_compile_kernel`; `info` is writable.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_kernel_info(kernel: *const Kernel, info: *mut Info) -> i32 {
    let (Some(kernel), false) = (kernel.as_ref(), info.is_null()) else { return 1 };
    let p = &kernel.pipeline;
    let mut out = Info {
        binding_count: 0,
        bindings: [Binding::default(); MAX_BINDINGS],
        push_bytes: p.layout.push_constants.iter().map(|r| r.offset + r.size).max().unwrap_or(0),
        required_subgroup_size: p.stage.required_subgroup_size.unwrap_or(0),
        require_full_subgroups: u32::from(
            ash::vk::PipelineShaderStageCreateFlags::from(p.stage.stage_flags)
                .contains(ash::vk::PipelineShaderStageCreateFlags::REQUIRE_FULL_SUBGROUPS),
        ),
        threadgroup_multiple: kernel.multiple,
        uses_zero_memory: u32::from(p.interface.push.iter().any(|s| s.fields.iter().any(|f| matches!(f.field, PushField::ZeroAddress)))),
        buffers_read: p.buffers.read_only | p.buffers.written,
        buffers_written: p.buffers.written,
        robust_storage_buffers: u32::from(p.dependencies.iter().any(|d| d.fact == RuntimeFact::RobustStorageBuffers)),
    };
    for set in &p.layout.sets {
        for b in &set.bindings {
            let (metal_index, heap) = match b.source {
                BindingSource::Buffer(slot) => (slot.index, 0),
                BindingSource::IdentityArray => (0, 1),
                _ => return 1,
            };
            let Some(slot) = out.bindings.get_mut(out.binding_count as usize) else { return 1 };
            *slot = Binding {
                set: set.set,
                binding: b.binding,
                descriptor_type: ash::vk::DescriptorType::from(b.ty).as_raw() as u32,
                count: b.count,
                metal_index,
                heap,
                binding_flags: ash::vk::DescriptorBindingFlags::from(b.flags).as_raw(),
            };
            out.binding_count += 1;
        }
    }
    info.write(out);
    0
}

/// # Safety
/// As `rn_m2v.h` states.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_kernel_module(
    kernel: *const Kernel,
    threadgroup: *const [u32; 3],
    multi_region: i32,
    tgs: *const TgLength,
    ntgs: u32,
    spirv: *mut *mut u32,
    spirv_bytes: *mut usize,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    guard(err, errlen, || {
        let kernel = kernel.as_ref().ok_or("no kernel")?;
        let size = *threadgroup.as_ref().ok_or("no threadgroup size")?;
        if spirv.is_null() || spirv_bytes.is_null() {
            return Err("a null argument".into());
        }
        if size.iter().any(|&n| n == 0 || n > 1024) {
            return Err(format!("threadgroup size {size:?} is out of Metal's range"));
        }
        let threads = size.iter().map(|&n| u64::from(n)).product::<u64>();
        if threads % u64::from(kernel.multiple.max(1)) != 0 {
            return Err(format!("not supported yet: {threads} threads a threadgroup, not a multiple of {} (needs the emulated SIMD-group variant)", kernel.multiple));
        }
        let lengths = slice(tgs, ntgs);
        let constants = threadgroup_constants(size);
        let stage = &kernel.pipeline.stage;
        let mut values = Vec::new();
        for c in &stage.specialization.constants {
            let value = match c.key {
                SpecKey::MultiRegion => u64::from(multi_region != 0),
                SpecKey::TgLength(i) => u64::from(
                    lengths.iter().find(|t| t.index == i).ok_or_else(|| format!("no length for [[threadgroup({i})]]"))?.bytes,
                ),
                SpecKey::DeepThreadgroup => u64::from(threads > 0 && size[2] > metal2vulkan::pipeline::DEEP_THREADGROUP),
                key => match constants.iter().find(|(k, _)| *k == key) {
                    Some(&(_, v)) => v,
                    None => c.default,
                },
            };
            values.push((c.id, value));
        }
        let words = specialize(&stage.spirv, &values).map_err(|e| e.to_string())?.into_boxed_slice();
        *spirv_bytes = words.len() * 4;
        *spirv = Box::into_raw(words).cast::<u32>();
        Ok(())
    })
}

/// # Safety
/// `spirv` and `bytes` are what `rn_m2v_kernel_module` answered.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_free(spirv: *mut u32, bytes: usize) {
    if !spirv.is_null() {
        drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(spirv, bytes / 4)));
    }
}

/// # Safety
/// As `rn_m2v.h` states; `push` holds `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_kernel_push(
    kernel: *const Kernel,
    args: *const Args,
    push: *mut u8,
    len: usize,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    guard(err, errlen, || {
        let kernel = kernel.as_ref().ok_or("no kernel")?;
        let args = args.as_ref().ok_or("no arguments")?;
        let range = kernel.pipeline.layout.push_constants.iter().map(|r| r.offset + r.size).max().unwrap_or(0) as usize;
        if range == 0 {
            return Ok(());
        }
        if push.is_null() || len < range {
            return Err(format!("the push block needs {range} bytes"));
        }
        let out = std::slice::from_raw_parts_mut(push, range);
        // zero: the tail word, and every nil resource
        out.fill(0);
        let buffers = slice(args.buffers, args.nbuffers);
        let buffer = |slot: SlotRef| buffers.iter().find(|b| b.index == slot.index);
        let resource = |slot: SlotRef| {
            let list = if slot.class == SlotClass::Sampler { slice(args.samplers, args.nsamplers) } else { slice(args.textures, args.ntextures) };
            list.iter().find(|r| r.index == slot.index).map_or(0, |r| r.id)
        };
        for placement in &kernel.pipeline.interface.push {
            for f in &placement.fields {
                let PushLoc::Push { offset: at } = f.loc else { return Err("a field outside the push window".into()) };
                let out = out.get_mut(at as usize..(at + f.size) as usize).ok_or("a field outside the push range")?;
                let mut bytes = [0u8; 32];
                match f.field {
                    PushField::DispatchRegion => {
                        let [x, y, z] = args.threadgroup.map(|n| n.wrapping_sub(1));
                        let words = [args.region_base[0], args.region_base[1], args.region_base[2], x | y << 10 | z << 20, args.grid[0], args.grid[1], args.grid[2], 0];
                        for (to, w) in bytes.chunks_exact_mut(4).zip(words) {
                            to.copy_from_slice(&w.to_le_bytes());
                        }
                    }
                    PushField::SlotGuestBase(slot) if slot.class == SlotClass::Buffer => {
                        // nil: address 0 and offset 0, less 2^31
                        let address = buffer(slot).map_or(0, |b| b.address.wrapping_add(b.offset));
                        bytes[..8].copy_from_slice(&address.wrapping_sub(1 << 31).to_le_bytes());
                    }
                    PushField::SlotGuestBase(slot) => bytes[..8].copy_from_slice(&resource(slot).to_le_bytes()),
                    PushField::SlotBounds(slot) => {
                        if let Some(b) = buffer(slot) {
                            let word = |v: u64| u32::try_from(v).map_err(|_| "a buffer of 4 GiB or more");
                            bytes[..4].copy_from_slice(&word(b.offset)?.to_le_bytes());
                            bytes[4..8].copy_from_slice(&word(b.length)?.to_le_bytes());
                        }
                    }
                    PushField::SlotBindOffset(slot) => {
                        let uniform = kernel.pipeline.layout.sets.iter().flat_map(|s| &s.bindings).any(|b| {
                            b.source == BindingSource::Buffer(slot) && ash::vk::DescriptorType::from(b.ty) == ash::vk::DescriptorType::UNIFORM_BUFFER
                        });
                        // A storage descriptor starts at the buffer's first byte, so an access before the bind offset is inside it, as in Metal.
                        let align = if uniform { u64::from(args.uniform_alignment.max(16)) } else { u64::MAX };
                        let residual = buffer(slot).map_or(0, |b| (b.offset % align) as u32);
                        bytes[..4].copy_from_slice(&residual.to_le_bytes());
                    }
                    PushField::ZeroAddress => {
                        if args.zero_address == 0 {
                            return Err("zero_address is needed".into());
                        }
                        bytes[..8].copy_from_slice(&args.zero_address.to_le_bytes());
                    }
                    // 0: the texture is reached through its image
                    PushField::TextureRows(_) => {}
                    other => return Err(format!("push field {other:?}")),
                }
                out.copy_from_slice(bytes.get(..out.len()).ok_or("a field larger than expected")?);
            }
        }
        Ok(())
    })
}
