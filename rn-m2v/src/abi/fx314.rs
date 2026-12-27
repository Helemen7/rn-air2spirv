// SPDX-License-Identifier: LGPL-3.0-or-later
//! Optional MetalFX bridge. No exposure of the runtime's private images,
//! descriptors or queue. The device outlives all FX objects.
use super::{c_void, DeviceHandle};
use ash::vk;

#[repr(C)]
pub struct FxDevice {
    owner: *mut c_void,
    device: vk::Device,
    lookup: vk::PFN_vkGetDeviceProcAddr,
    family: u32,
    memory_type_count: u32,
    properties: [u32; vk::MAX_MEMORY_TYPES],
    submit: unsafe extern "C" fn(*mut c_void, vk::CommandBuffer, vk::Fence) -> vk::Result,
}

unsafe extern "C" fn submit(
    owner: *mut c_void,
    buffer: vk::CommandBuffer,
    fence: vk::Fence,
) -> vk::Result {
    let Some(handle) = owner.cast::<DeviceHandle>().as_ref() else {
        return vk::Result::ERROR_INITIALIZATION_FAILED;
    };
    let raw = handle.device.raw();
    let commands = [buffer];
    let batch = vk::SubmitInfo::default().command_buffers(&commands);
    // The bridge waits for its own fence outside this critical section.
    handle.device.with_present_queue(|queue| {
        raw.device
            .queue_submit(queue, &[batch], fence)
            .err()
            .unwrap_or(vk::Result::SUCCESS)
    })
}

/// # Safety
/// The plug-in owns a live DeviceHandle until it has destroyed all FX objects.
/// The output must point to writable RNFXVKDevice storage.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_fx_device(handle: *mut DeviceHandle, out: *mut FxDevice) -> i32 {
    let Some(owner) = handle.as_ref() else {
        return 0;
    };
    if out.is_null() {
        return 0;
    }
    let raw = owner.device.raw();
    let props = raw
        .instance
        .get_physical_device_properties(raw.physical_device);
    if (props.vendor_id, props.device_id) != (0x1002, 0x7480)
        || props.device_type != vk::PhysicalDeviceType::DISCRETE_GPU
        || props.limits.max_compute_work_group_invocations < 256
        || props.limits.max_per_stage_descriptor_storage_images < 14
        || props.limits.max_per_stage_descriptor_sampled_images < 16
    {
        return 0;
    }
    let mem = raw
        .instance
        .get_physical_device_memory_properties(raw.physical_device);
    out.write(FxDevice {
        owner: handle.cast(),
        device: raw.device.handle(),
        lookup: raw.instance.fp_v1_0().get_device_proc_addr,
        family: raw.queue_family_index,
        memory_type_count: mem.memory_type_count,
        properties: mem.memory_types.map(|m| m.property_flags.as_raw()),
        submit,
    });
    1
}
