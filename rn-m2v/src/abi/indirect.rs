//! CPU record encoding and GPU execution use the same upstream command buffer.
use super::*;
use advanced::{finish, narrow, Patches};
use metal2vulkan_runtime::{
    CommandFactors, CommandPatches, IndirectCommandBuffer as Icb,
    IndirectCommandBufferDescriptor as Desc, IndirectCommandType as Types, PatchIndexBuffers,
    ResourceUsage as Usage,
};
use std::ops::Range;

#[repr(C)]
pub struct IndirectDesc {
    types: u64,
    count: u64,
    vertex: u64,
    fragment: u64,
    kernel: u64,
    memory: u64,
    pipeline: u32,
    buffers: u32,
    stride: u32,
}
impl IndirectDesc {
    fn descriptor(&self) -> Result<Desc, String> {
        let mut d = Desc::new();
        d.command_types = Types::from_bits(self.types);
        d.inherit_pipeline_state = self.pipeline != 0;
        d.inherit_buffers = self.buffers != 0;
        d.max_vertex_buffer_bind_count = narrow(self.vertex)?;
        d.max_fragment_buffer_bind_count = narrow(self.fragment)?;
        d.max_kernel_buffer_bind_count = narrow(self.kernel)?;
        d.max_kernel_threadgroup_memory_bind_count = narrow(self.memory)?;
        d.support_dynamic_attribute_stride = self.stride != 0;
        Ok(d)
    }
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_icb_new(
    dev: *const DeviceHandle,
    raw: *const IndirectDesc,
    err: *mut c_char,
    n: usize,
) -> *mut Icb {
    let result = (|| -> Result<Icb, String> {
        let dev = dev.as_ref().ok_or("missing device")?;
        let raw = raw.as_ref().ok_or("missing indirect descriptor")?;
        dev.device
            .new_indirect_command_buffer(&raw.descriptor()?, narrow(raw.count)?)
            .map_err(|e| e.to_string())
    })();
    match result {
        Ok(v) => Box::into_raw(Box::new(v)),
        Err(e) => {
            fail(err, n, e);
            std::ptr::null_mut()
        }
    }
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_icb_free(i: *mut Icb) {
    if !i.is_null() {
        drop(Box::from_raw(i))
    }
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_icb_id(i: *const Icb) -> u64 {
    i.as_ref().map_or(0, Icb::gpu_resource_id)
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_icb_size(i: *const Icb) -> u64 {
    i.as_ref().map_or(0, |v| v.records_length(v.size()))
}
fn range(first: u64, len: u64) -> Result<Range<u32>, String> {
    Ok(narrow(first)?..narrow(first.checked_add(len).ok_or("range overflow")?)?)
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_icb_reset(
    i: *const Icb,
    first: u64,
    len: u64,
    err: *mut c_char,
    n: usize,
) -> i32 {
    finish(
        (|| {
            i.as_ref()
                .ok_or("no ICB")?
                .reset(range(first, len)?)
                .map_err(|e| e.to_string())
        })(),
        err,
        n,
    )
}

#[repr(C)]
pub struct Record {
    op: u32,
    args: [u64; 6],
    base_vertex: i64,
    buffer: *const BufferHandle,
    compute: *const ComputeHandle,
    render: *const RenderHandle,
    patches: *const Patches,
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_icb_encode(
    i: *const Icb,
    compute: u32,
    slot: u64,
    raw: *const Record,
    err: *mut c_char,
    n: usize,
) -> i32 {
    finish(
        (|| {
            let i = i.as_ref().ok_or("missing ICB")?;
            let r = raw.as_ref().ok_or("missing indirect record")?;
            let a = r.args;
            let u = |i: usize| narrow(a[i]);
            let buffer = r.buffer.as_ref().map(|b| &b.buffer);
            if compute != 0 {
                let c = i
                    .indirect_compute_command(narrow(slot)?)
                    .map_err(|e| e.to_string())?;
                return match r.op {
                    0 => {
                        c.reset();
                        Ok(())
                    }
                    1 => c.set_barrier(),
                    2 => c.clear_barrier(),
                    3 => c.set_compute_pipeline_state(
                        &r.compute.as_ref().ok_or("missing compute state")?.state,
                    ),
                    4 => c.set_kernel_buffer(buffer, a[0], u(1)?),
                    5 => c.set_kernel_buffer_with_attribute_stride(buffer, a[0], a[2], u(1)?),
                    9 => c.set_threadgroup_memory_length(u(0)?, u(1)?),
                    10 => c.set_imageblock_size(u(0)?, u(1)?),
                    11 => {
                        c.set_stage_in_region(Region {
                            origin: [u(0)?, u(1)?, u(2)?],
                            size: [u(3)?, u(4)?, u(5)?],
                        });
                        Ok(())
                    }
                    12 => c.concurrent_dispatch_threadgroups(
                        [u(0)?, u(1)?, u(2)?],
                        [u(3)?, u(4)?, u(5)?],
                    ),
                    13 => {
                        c.concurrent_dispatch_threads([u(0)?, u(1)?, u(2)?], [u(3)?, u(4)?, u(5)?])
                    }
                    16 => Ok(()),
                    _ => return Err("unsupported indirect compute command".into()),
                }
                .map_err(|e| e.to_string());
            }
            let c = i
                .indirect_render_command(narrow(slot)?)
                .map_err(|e| e.to_string())?;
            let primitive =
                || PrimitiveType::try_from(u(0)?).map_err(|_| "invalid primitive".to_string());
            match r.op {
                0 => {
                    c.reset();
                    Ok(())
                }
                1 => c.set_barrier(),
                2 => c.clear_barrier(),
                3 => c.set_render_pipeline_state(
                    &r.render.as_ref().ok_or("missing render state")?.state,
                ),
                4 => c.set_vertex_buffer(buffer, a[0], u(1)?),
                5 => c.set_vertex_buffer_with_attribute_stride(buffer, a[0], a[2], u(1)?),
                6 => c.set_fragment_buffer(buffer, a[0], u(1)?),
                7 => c.draw_primitives(primitive()?, u(1)?, u(2)?, u(3)?, u(4)?),
                8 => c.draw_indexed_primitives(
                    primitive()?,
                    u(1)?,
                    IndexBuffer {
                        index_type: IndexType::try_from(u(2)?).map_err(|_| "invalid index type")?,
                        buffer: buffer.ok_or("no index buffer")?,
                        offset: a[3],
                    },
                    u(4)?,
                    r.base_vertex
                        .try_into()
                        .map_err(|_| "base vertex overflow")?,
                    u(5)?,
                ),
                14 | 15 => {
                    let p = r.patches.as_ref().ok_or("missing patch descriptor")?;
                    let patches = CommandPatches {
                        number_of_patch_control_points: narrow(p.points)?,
                        patch_start: narrow(p.start)?,
                        patch_count: narrow(p.count)?,
                        instance_count: narrow(p.instances)?,
                        base_instance: narrow(p.base)?,
                    };
                    let factors = CommandFactors {
                        buffer: buffer.ok_or("missing factors")?,
                        offset: a[0],
                        instance_stride: a[1],
                    };
                    let indices = p.patch.as_ref().map(|v| (&v.buffer, p.patch_offset));
                    if r.op == 14 {
                        c.draw_patches(patches, indices, factors)
                    } else {
                        c.draw_indexed_patches(
                            patches,
                            PatchIndexBuffers {
                                patches: indices,
                                control_points: (
                                    &p.control.as_ref().ok_or("no control points")?.buffer,
                                    p.control_offset,
                                ),
                            },
                            factors,
                        )
                    }
                }
                16 => Ok(()),
                _ => return Err("unsupported indirect render command".into()),
            }
            .map_err(|e| e.to_string())
        })(),
        err,
        n,
    )
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_icb_commands(
    cmd: *mut CommandHandle,
    op: u32,
    src: *const Icb,
    first: u64,
    len: u64,
    dst: *const Icb,
    buffer: *const BufferHandle,
    offset: u64,
    err: *mut c_char,
    n: usize,
) -> i32 {
    if let Some(cmd) = cmd.as_mut() { cmd.surfaces.reject(); }
    finish(
        (|| {
            let c = cmd.as_mut().ok_or("missing command")?;
            let src = src.as_ref().ok_or("no indirect buffer")?;
            let range = range(first, len)?;
            let result = match op {
                0 | 1 => {
                    let b = buffer.as_ref().map(|b| &b.buffer);
                    if let Some(e) = c.compute.as_mut() {
                        if op == 0 {
                            e.execute_commands_in_buffer(src, range)
                        } else {
                            e.execute_commands_in_buffer_with_range(
                                src,
                                b.ok_or("missing range buffer")?,
                                offset,
                            )
                        }
                    } else {
                        let e = c
                            .render
                            .as_mut()
                            .ok_or("missing render or compute encoder")?;
                        c.surfaces.render_pipeline(true);
                        if op == 0 {
                            e.execute_commands_in_buffer(src, range)
                        } else {
                            e.execute_commands_in_buffer_with_range(
                                src,
                                b.ok_or("missing range buffer")?,
                                offset,
                            )
                        }
                    }
                }
                2 => c
                    .blit
                    .as_mut()
                    .ok_or("no blit")?
                    .reset_commands_in_buffer(src, range),
                3 => c
                    .blit
                    .as_mut()
                    .ok_or("no blit")?
                    .optimize_indirect_command_buffer(src, range),
                4 => c
                    .blit
                    .as_mut()
                    .ok_or("no blit")?
                    .copy_indirect_command_buffer(
                        src,
                        range,
                        dst.as_ref().ok_or("no destination")?,
                        narrow(offset)?,
                    ),
                _ => return Err("invalid indirect operation".into()),
            };
            result.map_err(|e| e.to_string())
        })(),
        err,
        n,
    )
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_use_resource(
    cmd: *mut CommandHandle,
    b: *const BufferHandle,
    t: *const TextureHandle,
    i: *const Icb,
    usage: u32,
    err: *mut c_char,
    n: usize,
) -> i32 {
    finish(
        (|| {
            let c = cmd.as_mut().ok_or("missing command")?;
            if usage == 0 || usage & !7 != 0 {
                return Err("invalid resource usage".into());
            }
            let mut u = if usage & 1 != 0 {
                Usage::READ
            } else if usage & 2 != 0 {
                Usage::WRITE
            } else {
                Usage::SAMPLE
            };
            if usage & 2 != 0 {
                u = u | Usage::WRITE
            }
            if usage & 4 != 0 {
                u = u | Usage::SAMPLE
            }
            let resource = match (b.as_ref(), t.as_ref(), i.as_ref()) {
                (Some(b), None, None) => Resource::Buffer(&b.buffer),
                (None, Some(t), None) => {
                    c.surfaces.record(t, usage & 2 != 0);
                    c.leases.extend(t.lease.iter().cloned());
                    Resource::Texture(&t.texture)
                }
                (None, None, Some(i)) => Resource::IndirectCommandBuffer(i),
                _ => return Err("invalid resource declaration".into()),
            };
            if let Some(e) = c.compute.as_mut() {
                e.use_resource(resource, u)
            } else {
                c.render
                    .as_mut()
                    .ok_or("missing resource encoder")?
                    .use_resource(resource, u)
            }
            .map_err(|e| e.to_string())
        })(),
        err,
        n,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_range_and_descriptor_are_checked() {
        assert_eq!(range(2, 4).unwrap(), 2..6);
        assert!(range(u64::MAX, 1).is_err());
        assert!(range(u32::MAX.into(), 1).is_err());
        let mut d = IndirectDesc {
            types: 1,
            count: 8,
            vertex: 3,
            fragment: 2,
            kernel: 0,
            memory: 0,
            pipeline: 1,
            buffers: 0,
            stride: 1,
        };
        let a = d.descriptor().unwrap();
        assert_eq!(a.command_types, Types::DRAW);
        assert_eq!(a.max_vertex_buffer_bind_count, 3);
        assert!(
            a.inherit_pipeline_state && a.support_dynamic_attribute_stride && !a.inherit_buffers
        );
        d.vertex = u64::MAX;
        assert!(d.descriptor().is_err());
    }
}
