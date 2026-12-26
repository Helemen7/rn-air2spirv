// SPDX-License-Identifier: LGPL-3.0-or-later
//! A minimal Vulkan compute runner: host-visible buffers with device addresses, set 0 from a list, an empty set for every other
//! set number, push constants, one or more regions per submit.

use ash::vk;

pub enum Stop {
    Refused(String),
    Vulkan(String),
    NotRun(String),
}

pub fn vk_err<T>(what: &str, r: Result<T, vk::Result>) -> Result<T, Stop> {
    r.map_err(|e| Stop::Vulkan(format!("{what}: {e}")))
}

pub struct Gpu {
    pub entry: ash::Entry,
    pub instance: ash::Instance,
    pub physical: vk::PhysicalDevice,
    pub device: ash::Device,
    family: u32,
    memory: vk::PhysicalDeviceMemoryProperties,
    pub storage_alignment: u32,
    pub uniform_alignment: u32,
    /// (host copy, device-local buffer, bytes)
    staged: std::cell::RefCell<Vec<(vk::Buffer, vk::Buffer, u64)>>,
}

#[derive(Clone, Copy)]
pub struct Buffer {
    pub handle: vk::Buffer,
    pub address: u64,
    pub map: *mut u8,
    pub size: u64,
    /// the bytes of the Metal buffer, without the padding
    pub used: u64,
}

const USAGE: vk::BufferUsageFlags = vk::BufferUsageFlags::from_raw(
    vk::BufferUsageFlags::STORAGE_BUFFER.as_raw()
        | vk::BufferUsageFlags::UNIFORM_BUFFER.as_raw()
        | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS.as_raw()
        | vk::BufferUsageFlags::TRANSFER_SRC.as_raw()
        | vk::BufferUsageFlags::TRANSFER_DST.as_raw(),
);

impl Gpu {
    pub fn new(extensions: &[String]) -> Result<Gpu, Stop> {
        // SAFETY: the loader named by the dynamic linker's search path.
        let entry = unsafe { ash::Entry::load() }.map_err(|e| Stop::Vulkan(e.to_string()))?;
        let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_3);
        // SAFETY: well-formed create infos, live for each call, throughout this module.
        unsafe {
            let instance = vk_err("instance", entry.create_instance(&vk::InstanceCreateInfo::default().application_info(&app), None))?;
            let physical = *vk_err("physical devices", instance.enumerate_physical_devices())?.first().ok_or(Stop::Vulkan("no device".into()))?;
            let family = instance
                .get_physical_device_queue_family_properties(physical)
                .iter()
                .position(|q| q.queue_flags.contains(vk::QueueFlags::COMPUTE))
                .ok_or(Stop::Vulkan("no compute queue".into()))? as u32;
            let mut f11 = vk::PhysicalDeviceVulkan11Features::default();
            let mut f12 = vk::PhysicalDeviceVulkan12Features::default();
            let mut f13 = vk::PhysicalDeviceVulkan13Features::default();
            let mut robust = vk::PhysicalDeviceRobustness2FeaturesEXT::default();
            let mut pipeline_robust = vk::PhysicalDevicePipelineRobustnessFeaturesEXT::default();
            let mut atomic_float = vk::PhysicalDeviceShaderAtomicFloatFeaturesEXT::default();
            let supported: Vec<String> = vk_err("extensions", instance.enumerate_device_extension_properties(physical))?
                .iter()
                .filter_map(|e| e.extension_name_as_c_str().ok().map(|s| s.to_string_lossy().into_owned()))
                .collect();
            let want: Vec<std::ffi::CString> = supported
                .iter()
                .filter(|s| {
                    ["VK_EXT_robustness2", "VK_EXT_shader_atomic_float", "VK_KHR_push_descriptor", "VK_EXT_pipeline_robustness"].contains(&s.as_str())
                        || extensions.iter().any(|e| e.eq_ignore_ascii_case(&s.replace('_', "")) || *e == **s)
                })
                .map(|s| std::ffi::CString::new(s.as_str()).unwrap())
                .collect();
            let pointers: Vec<_> = want.iter().map(|s| s.as_ptr()).collect();
            let mut all = vk::PhysicalDeviceFeatures2::default()
                .push_next(&mut f11)
                .push_next(&mut f12)
                .push_next(&mut f13)
                .push_next(&mut robust)
                .push_next(&mut atomic_float)
                .push_next(&mut pipeline_robust);
            instance.get_physical_device_features2(physical, &mut all);
            let priorities = [1.0f32];
            let queues = [vk::DeviceQueueCreateInfo::default().queue_family_index(family).queue_priorities(&priorities)];
            let info = vk::DeviceCreateInfo::default().queue_create_infos(&queues).enabled_extension_names(&pointers).push_next(&mut all);
            let device = vk_err("device", instance.create_device(physical, &info, None))?;
            let memory = instance.get_physical_device_memory_properties(physical);
            let storage_alignment = instance.get_physical_device_properties(physical).limits.min_storage_buffer_offset_alignment as u32;
            let uniform_alignment = instance.get_physical_device_properties(physical).limits.min_uniform_buffer_offset_alignment as u32;
            Ok(Gpu { entry, instance, physical, device, family, memory, storage_alignment, uniform_alignment, staged: Default::default() })
        }
    }

    /// A buffer in host memory, or with M2V_COMPARE_VRAM=1 in device-local memory with a host copy that `run` moves in and out.
    /// Over PCIe a card has only fetch-add, swap and compare-and-swap atomics; the other integer ones need its own memory.
    pub fn buffer(&self, bytes: &[u8], at_least: u64) -> Result<Buffer, Stop> {
        let host = self.host_buffer(bytes, at_least)?;
        if std::env::var_os("M2V_COMPARE_VRAM").is_none() {
            return Ok(host);
        }
        // SAFETY: as above.
        unsafe {
            let handle = vk_err("buffer", self.device.create_buffer(&vk::BufferCreateInfo::default().size(host.size).usage(USAGE), None))?;
            let need = self.device.get_buffer_memory_requirements(handle);
            let kind = (0..self.memory.memory_type_count)
                .find(|&i| {
                    let have = self.memory.memory_types[i as usize].property_flags;
                    need.memory_type_bits & (1 << i) != 0 && have.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL) && !have.contains(vk::MemoryPropertyFlags::HOST_VISIBLE)
                })
                .ok_or(Stop::Vulkan("no device-local memory".into()))?;
            let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
            let info = vk::MemoryAllocateInfo::default().allocation_size(need.size).memory_type_index(kind).push_next(&mut flags);
            let memory = vk_err("memory", self.device.allocate_memory(&info, None))?;
            vk_err("bind", self.device.bind_buffer_memory(handle, memory, 0))?;
            let address = self.device.get_buffer_device_address(&vk::BufferDeviceAddressInfo::default().buffer(handle));
            self.staged.borrow_mut().push((host.handle, handle, host.size));
            Ok(Buffer { handle, address, ..host })
        }
    }

    fn host_buffer(&self, bytes: &[u8], at_least: u64) -> Result<Buffer, Stop> {
        let size = (bytes.len() as u64).max(at_least).max(4).next_multiple_of(16);
        // SAFETY: as above; the mapping covers `size` bytes.
        unsafe {
            let handle = vk_err("buffer", self.device.create_buffer(&vk::BufferCreateInfo::default().size(size).usage(USAGE), None))?;
            let need = self.device.get_buffer_memory_requirements(handle);
            let host = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
            let kind = (0..self.memory.memory_type_count)
                .find(|&i| need.memory_type_bits & (1 << i) != 0 && self.memory.memory_types[i as usize].property_flags.contains(host))
                .ok_or(Stop::Vulkan("no host memory".into()))?;
            let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
            let info = vk::MemoryAllocateInfo::default().allocation_size(need.size).memory_type_index(kind).push_next(&mut flags);
            let memory = vk_err("memory", self.device.allocate_memory(&info, None))?;
            vk_err("bind", self.device.bind_buffer_memory(handle, memory, 0))?;
            let map = vk_err("map", self.device.map_memory(memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()))? as *mut u8;
            std::ptr::write_bytes(map, 0, size as usize);
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), map, bytes.len());
            let address = self.device.get_buffer_device_address(&vk::BufferDeviceAddressInfo::default().buffer(handle));
            Ok(Buffer { handle, address, map, size, used: (bytes.len() as u64).max(at_least) })
        }
    }

    /// `bindings`: set 0 as (binding, type, buffer). `regions`: (push bytes, group counts) with the pipeline of `modules[region.0]`.
    pub fn run(
        &self,
        modules: &[Vec<u32>],
        bindings: &[(u32, vk::DescriptorType, Buffer, u64)],
        sets: u32,
        push_bytes: u32,
        spec: &[(u32, u32)],
        subgroup: (u32, bool),
        regions: &[(usize, Vec<u8>, [u32; 3])],
        robust: bool,
    ) -> Result<(), Stop> {
        let d = &self.device;
        // SAFETY: as above; the objects live until the process ends.
        unsafe {
            let entries: Vec<_> = bindings
                .iter()
                .map(|&(b, ty, _, _)| vk::DescriptorSetLayoutBinding::default().binding(b).descriptor_type(ty).descriptor_count(1).stage_flags(vk::ShaderStageFlags::COMPUTE))
                .collect();
            let first = vk_err("set layout", d.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().bindings(&entries), None))?;
            let empty = vk_err("set layout", d.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default(), None))?;
            let layouts: Vec<_> = (0..sets.max(1)).map(|i| if i == 0 { first } else { empty }).collect();
            let ranges = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::COMPUTE).size(push_bytes.max(4))];
            let mut plci = vk::PipelineLayoutCreateInfo::default().set_layouts(&layouts);
            if push_bytes > 0 {
                plci = plci.push_constant_ranges(&ranges);
            }
            let layout = vk_err("pipeline layout", d.create_pipeline_layout(&plci, None))?;
            let map: Vec<_> = spec.iter().enumerate().map(|(i, &(id, _))| vk::SpecializationMapEntry { constant_id: id, offset: i as u32 * 4, size: 4 }).collect();
            let data: Vec<u8> = spec.iter().flat_map(|&(_, v)| v.to_le_bytes()).collect();
            let special = vk::SpecializationInfo::default().map_entries(&map).data(&data);
            let mut pipelines = Vec::new();
            for words in modules {
                let module = vk_err("module", d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(words), None))?;
                let mut size = vk::PipelineShaderStageRequiredSubgroupSizeCreateInfo::default().required_subgroup_size(subgroup.0);
                let mut stage = vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE).module(module).name(c"main").specialization_info(&special);
                if subgroup.0 != 0 {
                    stage = stage.push_next(&mut size);
                }
                if subgroup.1 {
                    stage = stage.flags(vk::PipelineShaderStageCreateFlags::REQUIRE_FULL_SUBGROUPS);
                }
                let mut info = [vk::ComputePipelineCreateInfo::default().stage(stage).layout(layout)];
                let mut robustness = vk::PipelineRobustnessCreateInfoEXT::default().storage_buffers(vk::PipelineRobustnessBufferBehaviorEXT::ROBUST_BUFFER_ACCESS_2);
                if robust {
                    info[0] = info[0].push_next(&mut robustness);
                }
                let made = d.create_compute_pipelines(vk::PipelineCache::null(), &info, None).map_err(|e| Stop::Vulkan(format!("pipeline: {}", e.1)))?;
                pipelines.push(made[0]);
            }
            let sizes = [
                vk::DescriptorPoolSize::default().ty(vk::DescriptorType::STORAGE_BUFFER).descriptor_count(64),
                vk::DescriptorPoolSize::default().ty(vk::DescriptorType::UNIFORM_BUFFER).descriptor_count(64),
            ];
            let pool = vk_err("pool", d.create_descriptor_pool(&vk::DescriptorPoolCreateInfo::default().max_sets(1).pool_sizes(&sizes), None))?;
            let set = vk_err("set", d.allocate_descriptor_sets(&vk::DescriptorSetAllocateInfo::default().descriptor_pool(pool).set_layouts(&layouts[..1])))?[0];
            for &(b, ty, buffer, offset) in bindings {
                let info = [vk::DescriptorBufferInfo::default().buffer(buffer.handle).offset(offset).range(buffer.used.max(1) - offset)];
                d.update_descriptor_sets(&[vk::WriteDescriptorSet::default().dst_set(set).dst_binding(b).descriptor_type(ty).buffer_info(&info)], &[]);
            }
            let cpool = vk_err("command pool", d.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(self.family), None))?;
            let cb = vk_err("command buffer", d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(cpool).command_buffer_count(1)))?[0];
            vk_err("begin", d.begin_command_buffer(cb, &vk::CommandBufferBeginInfo::default()))?;
            let full = [vk::MemoryBarrier::default()
                .src_access_mask(vk::AccessFlags::MEMORY_WRITE)
                .dst_access_mask(vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE)];
            let all = vk::PipelineStageFlags::ALL_COMMANDS;
            for &(host, local, size) in self.staged.borrow().iter() {
                d.cmd_copy_buffer(cb, host, local, &[vk::BufferCopy::default().size(size)]);
            }
            d.cmd_pipeline_barrier(cb, all, all, vk::DependencyFlags::empty(), &full, &[], &[]);
            d.cmd_bind_descriptor_sets(cb, vk::PipelineBindPoint::COMPUTE, layout, 0, &[set], &[]);
            for (module, push, groups) in regions {
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, pipelines[*module]);
                if push_bytes > 0 {
                    d.cmd_push_constants(cb, layout, vk::ShaderStageFlags::COMPUTE, 0, push);
                }
                d.cmd_dispatch(cb, groups[0], groups[1], groups[2]);
                let barrier = [vk::MemoryBarrier::default().src_access_mask(vk::AccessFlags::SHADER_WRITE).dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE)];
                d.cmd_pipeline_barrier(cb, vk::PipelineStageFlags::COMPUTE_SHADER, vk::PipelineStageFlags::COMPUTE_SHADER, vk::DependencyFlags::empty(), &barrier, &[], &[]);
            }
            d.cmd_pipeline_barrier(cb, all, all, vk::DependencyFlags::empty(), &full, &[], &[]);
            for &(host, local, size) in self.staged.borrow().iter() {
                d.cmd_copy_buffer(cb, local, host, &[vk::BufferCopy::default().size(size)]);
            }
            vk_err("end", d.end_command_buffer(cb))?;
            let queue = d.get_device_queue(self.family, 0);
            let cbs = [cb];
            vk_err("submit", d.queue_submit(queue, &[vk::SubmitInfo::default().command_buffers(&cbs)], vk::Fence::null()))?;
            vk_err("wait", d.queue_wait_idle(queue))
        }
    }
}

/// Metal's dispatchThreads: the whole threadgroups and, for each dimension with a remainder, a strip of one smaller one.
/// Returns (threads per group, group counts, first group).
pub fn regions(grid: [u32; 3], tpt: [u32; 3]) -> Vec<([u32; 3], [u32; 3], [u32; 3])> {
    let mut out = Vec::new();
    for mask in 0..8u32 {
        let (mut local, mut groups, mut base) = (tpt, [0u32; 3], [0u32; 3]);
        let mut keep = true;
        for d in 0..3 {
            let (full, tail) = (grid[d] / tpt[d], grid[d] % tpt[d]);
            if mask & (1 << d) == 0 {
                groups[d] = full;
            } else if tail == 0 {
                keep = false;
            } else {
                local[d] = tail;
                groups[d] = 1;
                base[d] = full;
            }
            keep &= groups[d] != 0;
        }
        if keep {
            out.push((local, groups, base));
        }
    }
    out
}
