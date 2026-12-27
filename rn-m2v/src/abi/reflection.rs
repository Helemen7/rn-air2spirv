//! Synchronous visitor over the pinned translator's typed reflection. No pointers
//! outlive a callback. A library without a reflection tag stays unreflected.
use super::*;
use metal2vulkan::{reflection::*, Budget};

#[repr(C)]
#[derive(Default)]
pub struct Meta {
    kind: u32,
    depth: u32,
    index: u32,
    ty: u32,
    data: u32,
    flags: u32,
    access: u32,
    count: u32,
    size: u64,
    alignment: u64,
}
type Visit = extern "C" fn(*mut c_void, &Meta, *const u8, usize);
struct Writer {
    context: *mut c_void,
    callback: Visit,
    left: u32,
}
impl Writer {
    fn emit(&mut self, m: Meta, name: &str) -> Option<()> {
        self.left = self.left.checked_sub(1)?;
        if m.depth > 64 {
            return None;
        }
        (self.callback)(self.context, &m, name.as_ptr(), name.len());
        Some(())
    }
    fn structure(&mut self, ty: Option<StructType>, depth: u32) -> Option<()> {
        let Some(ty) = ty else { return Some(()) };
        self.emit(
            Meta {
                kind: 7,
                depth,
                ..Default::default()
            },
            "",
        )?;
        for m in ty.members() {
            self.emit(
                Meta {
                    kind: 8,
                    depth: depth + 1,
                    index: m.argument_index(),
                    ty: m.data_type() as u32,
                    size: m.offset(),
                    ..Default::default()
                },
                m.name(),
            )?;
            self.structure(m.struct_type(), depth + 2)?;
            self.array(m.array_type(), depth + 2)?;
            self.pointer(m.pointer_type(), depth + 2)?;
            self.texture(m.texture_reference_type(), depth + 2)?;
        }
        Some(())
    }
    fn array(&mut self, t: Option<ArrayType>, depth: u32) -> Option<()> {
        let Some(t) = t else { return Some(()) };
        self.emit(
            Meta {
                kind: 9,
                depth,
                index: t.argument_index_stride(),
                ty: t.element_type() as u32,
                count: t.array_length(),
                size: t.stride(),
                ..Default::default()
            },
            "",
        )?;
        self.structure(t.element_struct_type(), depth + 1)?;
        self.array(t.element_array_type(), depth + 1)?;
        self.pointer(t.element_pointer_type(), depth + 1)?;
        self.texture(t.element_texture_reference_type(), depth + 1)
    }
    fn pointer(&mut self, t: Option<PointerType>, depth: u32) -> Option<()> {
        let Some(t) = t else { return Some(()) };
        self.emit(
            Meta {
                kind: 10,
                depth,
                ty: t.element_type() as u32,
                access: t.access() as u32,
                size: t.data_size(),
                alignment: t.alignment(),
                flags: t.element_is_argument_buffer() as u32,
                ..Default::default()
            },
            "",
        )?;
        self.structure(t.element_struct_type(), depth + 1)?;
        self.array(t.element_array_type(), depth + 1)
    }
    fn texture(&mut self, t: Option<&TextureReferenceType>, depth: u32) -> Option<()> {
        let Some(t) = t else { return Some(()) };
        self.emit(
            Meta {
                kind: 11,
                depth,
                ty: t.texture_type() as u32,
                access: t.access() as u32,
                data: t.texture_data_type() as u32,
                flags: t.is_depth_texture() as u32,
                ..Default::default()
            },
            "",
        )
    }
    fn binding(&mut self, b: &Binding) -> Option<()> {
        let mut v = Meta {
            kind: 6,
            index: b.index(),
            ty: b.binding_type() as u32,
            access: b.access() as u32,
            flags: b.is_used() as u32 | ((b.is_argument() as u32) << 1),
            ..Default::default()
        };
        if let Some(t) = b.buffer() {
            v.alignment = t.buffer_alignment();
            v.size = t.buffer_data_size();
            v.data = t.buffer_data_type() as u32;
        } else if let Some(t) = b.texture() {
            v.count = t.array_length();
            v.data = t.texture_data_type() as u32;
            v.index = b.index();
            v.flags |= (t.is_depth_texture() as u32) << 2;
            v.size = t.texture_type() as u64;
        } else if let Some(t) = b.threadgroup() {
            v.alignment = t.threadgroup_memory_alignment();
            v.size = t.threadgroup_memory_data_size();
        } else if let Some(t) = b.object_payload() {
            v.alignment = t.object_payload_alignment();
            v.size = t.object_payload_data_size();
        }
        self.emit(v, b.name())?;
        if let Some(t) = b.buffer() {
            self.pointer(t.buffer_pointer_type(), 1)?;
        }
        Some(())
    }
    fn describe(&mut self, f: metal2vulkan_runtime::LinkedFunction, what: u32) -> Option<()> {
        let budget = Budget::standard();
        match what {
            0 => {
                let p = if f.specialized {
                    f.function.specialized_properties(&f.constants, &budget)
                } else {
                    f.function.properties(&budget)
                }
                .ok()?;
                self.emit(
                    Meta {
                        kind: 1,
                        ty: p.patch_type() as u32,
                        count: p.patch_control_point_count().unwrap_or(u32::MAX),
                        flags: p.vertex_attributes().is_some() as u32
                            | ((p.stage_input_attributes().is_some() as u32) << 1),
                        ..Default::default()
                    },
                    "",
                )?;
                for (kind, list) in [(2, p.vertex_attributes()), (3, p.stage_input_attributes())] {
                    for a in list.unwrap_or_default() {
                        self.emit(
                            Meta {
                                kind,
                                index: a.attribute_index(),
                                ty: a.attribute_type() as u32,
                                flags: a.is_active() as u32
                                    | ((a.is_patch_data() as u32) << 1)
                                    | ((a.is_patch_control_point_data() as u32) << 2),
                                ..Default::default()
                            },
                            a.name(),
                        )?;
                    }
                }
            }
            1 => {
                for (name, c) in f.function.function_constants_dictionary().ok()? {
                    self.emit(
                        Meta {
                            kind: 4,
                            index: c.index(),
                            ty: c.data_type() as u32,
                            flags: c.is_required() as u32,
                            ..Default::default()
                        },
                        &name,
                    )?;
                }
            }
            2 => {
                let r = f.function.reflection(&budget).ok()??;
                if let Some(a) = r.user_annotation() {
                    self.emit(
                        Meta {
                            kind: 5,
                            ..Default::default()
                        },
                        a,
                    )?;
                }
                for b in r.bindings() {
                    self.binding(b)?;
                }
            }
            3 => {
                let code = f.function.bitcode();
                (self.callback)(
                    self.context,
                    &Meta {
                        kind: 12,
                        ..Default::default()
                    },
                    code.as_ptr(),
                    code.len(),
                );
            }
            _ => return None,
        }
        Some(())
    }
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_metadata(
    f: *const Function,
    what: u32,
    context: *mut c_void,
    callback: Option<Visit>,
) -> i32 {
    let (Some(f), Some(callback)) = (f.as_ref(), callback) else {
        return -1;
    };
    let Ok(linked) = f.linked() else {
        return -1;
    };
    let mut visitor = Writer {
        context,
        callback,
        left: 65536,
    };
    if visitor.describe(linked, what).is_some() {
        0
    } else {
        -1
    }
}

// Compute uses lane 0. Render uses vertex, fragment, tile, object and mesh.
// The visitor is synchronous and only requested for explicit reflection options.
#[repr(C)]
pub struct ReflectionSink {
    callback: Option<Visit>,
    lanes: [*mut c_void; 5],
}
impl ReflectionSink {
    pub(super) fn requested(&self) -> bool {
        self.callback.is_some()
    }
    fn send(&self, lane: usize, bindings: &[Binding]) -> Result<(), String> {
        let mut output = Writer {
            context: self.lanes[lane],
            callback: self.callback.ok_or("no reflection callback")?,
            left: 65536,
        };
        if output.context.is_null() {
            return Err("no reflection destination".into());
        }
        for b in bindings {
            output
                .binding(b)
                .ok_or("binding reflection exceeds budget")?;
        }
        Ok(())
    }
    pub(super) fn compute(&self, r: ComputePipelineReflection) -> Result<(), String> {
        self.send(0, r.bindings())
    }
    pub(super) fn render(&self, r: RenderPipelineReflection) -> Result<(), String> {
        self.send(0, r.vertex_bindings())?;
        self.send(1, r.fragment_bindings())?;
        self.send(2, r.tile_bindings())?;
        self.send(3, r.object_bindings())?;
        self.send(4, r.mesh_bindings())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    extern "C" fn collect(ctx: *mut c_void, meta: &Meta, _ptr: *const u8, _len: usize) {
        if meta.kind == 6 {
            let list = unsafe { &mut *ctx.cast::<Vec<u32>>() };
            list.push(meta.index);
        }
    }
    #[test]
    fn requested_compute_reflection_tracks_the_descriptor() {
        let bytes = std::process::Command::new("clang")
            .args([
                "-c",
                "-emit-llvm",
                "-Wno-override-module",
                "shaders/copy_word.ll",
                "-o",
                "-",
            ])
            .output()
            .unwrap();
        assert!(bytes.status.success());
        let l = Library::from_air(&bytes.stdout).unwrap();
        let f = FunctionDescriptor::new(l.function("copy_word").unwrap());
        let descriptor = ComputePipelineDescriptor::new(StageSource::Function(f));
        let mut bindings = Vec::<u32>::new();
        let mut sink = ReflectionSink {
            callback: Some(collect),
            lanes: [std::ptr::null_mut(); 5],
        };
        sink.lanes[0] = std::ptr::from_mut(&mut bindings).cast();
        sink.compute(descriptor.reflection(&Budget::standard()).unwrap())
            .unwrap();
        assert_eq!(bindings, [0, 1]);
    }
}
