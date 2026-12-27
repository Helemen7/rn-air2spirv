//! Metal encoder operations supported by the pinned public runtime.
use super::*;
use metal2vulkan_runtime::PatchIndexBuffers;

pub(super) fn narrow(value: u64) -> Result<u32, String> {
    u32::try_from(value).map_err(|_| "Metal argument exceeds runtime width".into())
}
fn size(s: [u64; 3]) -> Result<[u32; 3], String> {
    Ok([narrow(s[0])?, narrow(s[1])?, narrow(s[2])?])
}
pub(super) fn finish(result: Result<(), String>, err: *mut c_char, n: usize) -> i32 {
    match result {
        Ok(()) => 0,
        Err(e) => fail(err, n, e),
    }
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_device_samples(dev: *const DeviceHandle, count: u64) -> i32 {
    dev.as_ref().is_some_and(|d| {
        count.is_power_of_two()
            && count <= 64
            && d.device.supports_texture_sample_count(count as u32)
    }) as i32
}
#[repr(C)]
#[derive(Default)]
pub struct DeviceCaps {
    arguments: u32,
    functions: u32,
    render_functions: u32,
    positions: u32,
    sampler_count: u32,
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_device_caps(dev: *const DeviceHandle) -> DeviceCaps {
    let Some(d) = dev.as_ref() else {
        return DeviceCaps::default();
    };
    DeviceCaps {
        arguments: (d.device.argument_buffers_support()
            == metal2vulkan_runtime::ArgumentBuffersTier::Tier2) as u32,
        functions: d.device.supports_function_pointers() as u32,
        render_functions: d.device.supports_function_pointers_from_render() as u32,
        positions: d.device.programmable_sample_positions_supported() as u32,
        sampler_count: IndexClass::Sampler.range().len() as u32,
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_sample_positions(
    dev: *const DeviceHandle,
    count: u64,
    out: *mut [f32; 2],
) -> i32 {
    let Some(d) = dev.as_ref() else { return -1 };
    if out.is_null() || !(1..=8).contains(&count) {
        return -1;
    }
    let Ok(positions) = d.device.default_sample_positions(count as u32) else {
        return -1;
    };
    if positions.len() != count as usize {
        return -1;
    }
    for (i, p) in positions.iter().enumerate() {
        out.add(i).write([p.x, p.y]);
    }
    0
}

#[repr(C)]
#[derive(Default)]
pub struct Facts {
    bytes: u64,
    indirect: u32,
    shared_bytes: u32,
    image_sample: u32,
    max_object: u32,
    max_mesh: u32,
    max_groups: u32,
    object_width: u32,
    mesh_width: u32,
    object_threads: [u32; 3],
    mesh_threads: [u32; 3],
    threads: [u32; 3],
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_pipeline_facts(
    c: *const ComputeHandle,
    r: *const RenderHandle,
) -> Facts {
    if let Some(c) = c.as_ref() {
        let s = &c.state;
        return Facts {
            bytes: s.allocated_size(),
            indirect: s.support_indirect_command_buffers() as u32,
            shared_bytes: s.static_threadgroup_memory_length(),
            threads: s.required_threads_per_threadgroup(),
            ..Default::default()
        };
    }
    if let Some(r) = r.as_ref() {
        let s = &r.state;
        return Facts {
            bytes: s.allocated_size(),
            indirect: s.support_indirect_command_buffers() as u32,
            image_sample: s.imageblock_sample_length().unwrap_or_default(),
            max_object: s.max_total_threads_per_object_threadgroup(),
            max_mesh: s.max_total_threads_per_mesh_threadgroup(),
            max_groups: s.max_total_threadgroups_per_mesh_grid(),
            object_width: s.object_thread_execution_width(),
            mesh_width: s.mesh_thread_execution_width(),
            object_threads: s.required_threads_per_object_threadgroup(),
            mesh_threads: s.required_threads_per_mesh_threadgroup(),
            ..Default::default()
        };
    }
    Facts::default()
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_image_memory(
    c: *const ComputeHandle,
    r: *const RenderHandle,
    x: u32,
    y: u32,
    z: u32,
) -> u64 {
    if let Some(c) = c.as_ref() {
        return c
            .state
            .imageblock_memory_length_for_dimensions([x, y, z])
            .unwrap_or_default();
    }
    r.as_ref()
        .and_then(|r| {
            r.state
                .imageblock_memory_length_for_dimensions([x, y, z])
                .ok()
        })
        .unwrap_or_default()
}
macro_rules! render {
    ($cmd:ident,$enc:ident,$err:ident,$cap:ident,$op:expr) => {{
        let Some($cmd) = $cmd.as_mut() else {
            return fail($err, $cap, "missing command buffer");
        };
        let Some($enc) = $cmd.render.as_mut() else {
            return fail($err, $cap, "render encoder inactive");
        };
        finish(
            (|| -> Result<(), String> { ($op).map_err(|e| e.to_string()) })(),
            $err,
            $cap,
        )
    }};
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_mesh_buffer(
    cmd: *mut CommandHandle,
    mesh: u32,
    b: *const BufferHandle,
    off: u64,
    i: u64,
    offset_only: u32,
    err: *mut c_char,
    cap: usize,
) -> i32 {
    let b = b.as_ref().map(|v| &v.buffer);
    render!(
        cmd,
        e,
        err,
        cap,
        match (mesh, offset_only) {
            (0, 0) => e.set_object_buffer(b, off, narrow(i)?),
            (1, 0) => e.set_mesh_buffer(b, off, narrow(i)?),
            (0, 1) => e.set_object_buffer_offset(off, narrow(i)?),
            (1, 1) => e.set_mesh_buffer_offset(off, narrow(i)?),
            _ => return Err("unknown mesh binding".into()),
        }
    )
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_mesh_bytes(
    cmd: *mut CommandHandle,
    mesh: u32,
    data: *const u8,
    len: u64,
    i: u64,
    err: *mut c_char,
    cap: usize,
) -> i32 {
    if data.is_null() || len > isize::MAX as u64 {
        return fail(err, cap, "invalid inline data");
    }
    let bytes = std::slice::from_raw_parts(data, len as usize);
    render!(
        cmd,
        e,
        err,
        cap,
        if mesh != 0 {
            e.set_mesh_bytes(bytes, narrow(i)?)
        } else {
            e.set_object_bytes(bytes, narrow(i)?)
        }
    )
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_mesh_texture(
    cmd: *mut CommandHandle,
    mesh: u32,
    tex: *const TextureHandle,
    i: u64,
    err: *mut c_char,
    cap: usize,
) -> i32 {
    render!(cmd, e, err, cap, {
        let tex = tex.as_ref().map(|t| {
            cmd.surfaces.record_shader(t, true);
            cmd.leases.extend(t.lease.iter().cloned());
            &t.texture
        });
        if mesh != 0 {
            e.set_mesh_texture(tex, narrow(i)?)
        } else {
            e.set_object_texture(tex, narrow(i)?)
        }
    })
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_mesh_sampler(
    cmd: *mut CommandHandle,
    mesh: u32,
    s: *const SamplerHandle,
    i: u64,
    lod: u32,
    lo: f32,
    hi: f32,
    err: *mut c_char,
    cap: usize,
) -> i32 {
    render!(cmd, e, err, cap, {
        let s = s.as_ref().map(|v| {
            cmd.leases.push(v.lease.clone());
            &v.sampler
        });
        match (mesh, lod) {
            (0, 0) => e.set_object_sampler_state(s, narrow(i)?),
            (1, 0) => e.set_mesh_sampler_state(s, narrow(i)?),
            (0, 1) => e.set_object_sampler_state_with_lod_clamps(s, lo, hi, narrow(i)?),
            (1, 1) => e.set_mesh_sampler_state_with_lod_clamps(s, lo, hi, narrow(i)?),
            _ => return Err("unknown sampler binding".into()),
        }
    })
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_object_memory(
    cmd: *mut CommandHandle,
    len: u64,
    i: u64,
    err: *mut c_char,
    cap: usize,
) -> i32 {
    render!(
        cmd,
        e,
        err,
        cap,
        e.set_object_threadgroup_memory_length(narrow(len)?, narrow(i)?)
    )
}
#[repr(C)]
pub struct MeshSizes {
    grid: [u64; 3],
    object: [u64; 3],
    mesh: [u64; 3],
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_mesh_draw(
    cmd: *mut CommandHandle,
    mode: u32,
    d: *const MeshSizes,
    b: *const BufferHandle,
    off: u64,
    err: *mut c_char,
    cap: usize,
) -> i32 {
    if let Some(cmd) = cmd.as_mut() { cmd.surfaces.reject(); }
    render!(cmd, e, err, cap, {
        let d = d.as_ref().ok_or("missing mesh sizes")?;
        let (o, m) = (size(d.object)?, size(d.mesh)?);
        match mode {
            0 => e.draw_mesh_threadgroups(size(d.grid)?, o, m),
            1 => e.draw_mesh_threads(size(d.grid)?, o, m),
            2 => e.draw_mesh_threadgroups_indirect(
                &b.as_ref().ok_or("missing indirect buffer")?.buffer,
                off,
                o,
                m,
            ),
            _ => return Err("invalid mesh draw".into()),
        }
    })
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_tess_buffer(
    cmd: *mut CommandHandle,
    b: *const BufferHandle,
    off: u64,
    stride: u64,
    err: *mut c_char,
    cap: usize,
) -> i32 {
    render!(
        cmd,
        e,
        err,
        cap,
        e.set_tessellation_factor_buffer(b.as_ref().map(|b| &b.buffer), off, stride)
    )
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_tess_scale(
    cmd: *mut CommandHandle,
    value: f32,
    err: *mut c_char,
    cap: usize,
) -> i32 {
    let Some(e) = cmd.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, cap, "no render encoder");
    };
    e.set_tessellation_factor_scale(value);
    0
}
#[repr(C)]
pub struct Patches {
    pub(super) points: u64,
    pub(super) start: u64,
    pub(super) count: u64,
    pub(super) instances: u64,
    pub(super) base: u64,
    pub(super) patch: *const BufferHandle,
    pub(super) control: *const BufferHandle,
    pub(super) indirect: *const BufferHandle,
    pub(super) patch_offset: u64,
    pub(super) control_offset: u64,
    pub(super) indirect_offset: u64,
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_patch_draw(
    cmd: *mut CommandHandle,
    d: *const Patches,
    err: *mut c_char,
    cap: usize,
) -> i32 {
    if let Some(cmd) = cmd.as_mut() { cmd.surfaces.reject(); }
    render!(cmd, e, err, cap, {
        let d = d.as_ref().ok_or("missing patch parameters")?;
        let n = narrow(d.points)?;
        let p = d.patch.as_ref().map(|b| (&b.buffer, d.patch_offset));
        let indices = d.control.as_ref().map(|b| PatchIndexBuffers {
            patches: p,
            control_points: (&b.buffer, d.control_offset),
        });
        match (indices, d.indirect.as_ref()) {
            (None, None) => e.draw_patches(
                n,
                narrow(d.start)?,
                narrow(d.count)?,
                p,
                narrow(d.instances)?,
                narrow(d.base)?,
            ),
            (Some(i), None) => e.draw_indexed_patches(
                n,
                narrow(d.start)?,
                narrow(d.count)?,
                i,
                narrow(d.instances)?,
                narrow(d.base)?,
            ),
            (None, Some(b)) => e.draw_patches_indirect(n, p, &b.buffer, d.indirect_offset),
            (Some(i), Some(b)) => {
                e.draw_indexed_patches_indirect(n, i, &b.buffer, d.indirect_offset)
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mesh_dimensions_and_invalid_encoders() {
        assert_eq!(size([3, 2, 1]).unwrap(), [3, 2, 1]);
        assert!(size([1, u32::MAX as u64 + 1, 1]).is_err());
        unsafe {
            let mut text = [0i8; 64];
            assert_ne!(
                rn_m2v_patch_draw(
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    text.as_mut_ptr(),
                    64
                ),
                0
            );
            assert_ne!(text[0], 0);
        }
    }
}

// Count each runtime allocation once. Placed buffers, texture views and the
// pool's idle ranges are already covered by the underlying pool allocations.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_allocated_bytes(dev: *const DeviceHandle) -> u64 {
    let Some(d) = dev.as_ref() else { return 0 };
    let g = d.device.counters().gauges();
    g.shared_allocation_bytes
        .saturating_add(g.private_allocation_bytes)
        .saturating_add(g.texture_own_bytes)
        .saturating_add(g.import_bytes)
        .saturating_add(g.surface_import_bytes)
        .saturating_add(g.export_bytes)
}
