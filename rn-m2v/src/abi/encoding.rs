use super::*;

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_begin(
    commands: *mut CommandHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if let Some(cmd) = commands.as_mut() { cmd.surfaces.reject(); }
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    match commands
        .commands
        .compute_command_encoder(DispatchType::Serial)
    {
        Ok(encoder) => {
            commands.compute = Some(encoder);
            0
        }
        Err(e) => fail(err, errlen, format!("compute encoder: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_set_pipeline(
    commands: *mut CommandHandle,
    state: *mut ComputeHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(state) = state.as_ref() else {
        return fail(err, errlen, "pipeline is null");
    };
    let Some(encoder) = commands.compute.as_mut() else {
        return fail(err, errlen, "no compute encoder");
    };
    commands.leases.extend(state.leases.iter().cloned());
    match encoder.set_compute_pipeline_state(&state.state) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("set compute: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_set_buffer(
    commands: *mut CommandHandle,
    buffer: *mut BufferHandle,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    rn_m2v_compute_set_buffer_ex(commands, buffer, index, 0, err, errlen)
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_set_buffer_ex(
    commands: *mut CommandHandle,
    buffer: *mut BufferHandle,
    index: u32,
    offset: u64,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let buffer = buffer.as_ref().map(|b| &b.buffer);
    let Some(encoder) = commands.compute.as_mut() else {
        return fail(err, errlen, "no compute encoder");
    };
    match encoder.set_buffer(buffer, offset, index) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("set buffer: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_dispatch(
    commands: *mut CommandHandle,
    groups: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    rn_m2v_compute_dispatch_ex(commands, groups, 1, 1, 1, 1, 1, err, errlen)
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_dispatch_ex(
    commands: *mut CommandHandle,
    groups: u32,
    gy: u32,
    gz: u32,
    tx: u32,
    ty: u32,
    tz: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(encoder) = commands.compute.as_mut() else {
        return fail(err, errlen, "no compute encoder");
    };
    match encoder.dispatch_threadgroups([groups, gy, gz], [tx, ty, tz]) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("dispatch: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_end(commands: *mut CommandHandle) {
    if let Some(commands) = commands.as_mut() {
        if let Some(encoder) = commands.compute.take() {
            encoder.end_encoding();
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_begin(
    commands: *mut CommandHandle,
    texture: *mut TextureHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    rn_m2v_render_begin_ex(commands, texture, 2, 1, 0., 0., 0., 1., err, errlen)
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_pipeline(
    commands: *mut CommandHandle,
    state: *mut RenderHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(state) = state.as_ref() else {
        return fail(err, errlen, "pipeline is null");
    };
    let Some(encoder) = commands.render.as_mut() else {
        return fail(err, errlen, "no render encoder");
    };
    commands.leases.extend(state.leases.iter().cloned());
    commands.surfaces.render_pipeline(state.may_write_texture);
    match encoder.set_render_pipeline_state(&state.state) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("set render: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_draw(
    commands: *mut CommandHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(encoder) = commands.render.as_mut() else {
        return fail(err, errlen, "no render encoder");
    };
    commands.surfaces.draw();
    match encoder.draw_primitives(PrimitiveType::Triangle, 0, 3, 1, 0) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("draw: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_begin_ex(
    commands: *mut CommandHandle,
    texture: *mut TextureHandle,
    load: u32,
    store: u32,
    r: f64,
    g: f64,
    b: f64,
    a: f64,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(texture) = texture.as_ref() else {
        return fail(err, errlen, "texture is null");
    };
    commands.surfaces.attachment(texture, load, store);
    commands.leases.extend(texture.lease.iter().cloned());
    let mut pass = RenderPassDescriptor::default();
    pass.color_attachments[0].texture = Some(texture.texture.clone());
    if load > 2 {
        return fail(err, errlen, "unsupported load action");
    }
    let Ok(sa) = parse_store_action(store) else {
        return fail(err, errlen, "unsupported store action");
    };
    pass.color_attachments[0].load_action = load_action(load);
    pass.color_attachments[0].store_action = sa;
    pass.color_attachments[0].clear_color = ClearColor::new(r, g, b, a);
    match commands.commands.render_command_encoder(&pass) {
        Ok(encoder) => {
            commands.render = Some(encoder);
            0
        }
        Err(e) => fail(err, errlen, format!("render encoder: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_vertex_buffer(
    commands: *mut CommandHandle,
    buffer: *mut BufferHandle,
    offset: u64,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(encoder) = commands.render.as_mut() else {
        return fail(err, errlen, "no render encoder");
    };
    let buffer = buffer.as_ref().map(|b| &b.buffer);
    match encoder.set_vertex_buffer(buffer, offset, index) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("set vertex buffer: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_fragment_buffer(
    commands: *mut CommandHandle,
    buffer: *mut BufferHandle,
    offset: u64,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(encoder) = commands.render.as_mut() else {
        return fail(err, errlen, "no render encoder");
    };
    let buffer = buffer.as_ref().map(|b| &b.buffer);
    match encoder.set_fragment_buffer(buffer, offset, index) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("set fragment buffer: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_vertex_bytes(
    commands: *mut CommandHandle,
    bytes: *const u8,
    len: u64,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(encoder) = commands.render.as_mut() else {
        return fail(err, errlen, "no render encoder");
    };
    if bytes.is_null() || len > isize::MAX as u64 {
        return fail(err, errlen, "bytes is null");
    }
    let slice = unsafe { std::slice::from_raw_parts(bytes, len as usize) };
    match encoder.set_vertex_bytes(slice, index) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("set vertex bytes: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_fragment_bytes(
    commands: *mut CommandHandle,
    bytes: *const u8,
    len: u64,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(encoder) = commands.render.as_mut() else {
        return fail(err, errlen, "no render encoder");
    };
    if bytes.is_null() || len > isize::MAX as u64 {
        return fail(err, errlen, "bytes is null");
    }
    let slice = unsafe { std::slice::from_raw_parts(bytes, len as usize) };
    match encoder.set_fragment_bytes(slice, index) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("set fragment bytes: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_vertex_texture(
    commands: *mut CommandHandle,
    texture: *mut TextureHandle,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(encoder) = commands.render.as_mut() else {
        return fail(err, errlen, "no render encoder");
    };
    let texture = texture.as_ref().map(|item| {
        commands.surfaces.record_shader(item, true);
        commands.leases.extend(item.lease.iter().cloned());
        &item.texture
    });
    match encoder.set_vertex_texture(texture, index) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("set vertex texture: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_fragment_texture(
    commands: *mut CommandHandle,
    texture: *mut TextureHandle,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(encoder) = commands.render.as_mut() else {
        return fail(err, errlen, "no render encoder");
    };
    let texture = texture.as_ref().map(|item| {
        commands.surfaces.record_shader(item, true);
        commands.leases.extend(item.lease.iter().cloned());
        &item.texture
    });
    match encoder.set_fragment_texture(texture, index) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("set fragment texture: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_fragment_sampler(
    commands: *mut CommandHandle,
    sampler: *mut SamplerHandle,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(encoder) = commands.render.as_mut() else {
        return fail(err, errlen, "no render encoder");
    };
    let sampler = sampler.as_ref().map(|item| {
        commands.leases.push(item.lease.clone());
        &item.sampler
    });
    match encoder.set_fragment_sampler_state(sampler, index) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("set fragment sampler: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_viewport(
    commands: *mut CommandHandle,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    znear: f64,
    zfar: f64,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(encoder) = commands.render.as_mut() else {
        return fail(err, errlen, "no render encoder");
    };
    match encoder.set_viewport(Viewport {
        origin_x: x,
        origin_y: y,
        width: w,
        height: h,
        znear,
        zfar,
    }) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("viewport: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_scissor(
    commands: *mut CommandHandle,
    x: u64,
    y: u64,
    w: u64,
    h: u64,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(encoder) = commands.render.as_mut() else {
        return fail(err, errlen, "no render encoder");
    };
    commands.surfaces.scissor(x,y,w,h);
    encoder.set_scissor_rect(ScissorRect {
        x,
        y,
        width: w,
        height: h,
    });
    0
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_draw_ex(
    commands: *mut CommandHandle,
    primitive_type: u32,
    start: u32,
    count: u32,
    instances: u32,
    base_instance: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(encoder) = commands.render.as_mut() else {
        return fail(err, errlen, "no render encoder");
    };
    commands.surfaces.draw();
    match encoder.draw_primitives(
        match PrimitiveType::try_from(primitive_type) {
            Ok(v) => v,
            Err(_) => return fail(err, errlen, "bad primitive type"),
        },
        start,
        count,
        instances,
        base_instance,
    ) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("draw: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_draw_indexed(
    commands: *mut CommandHandle,
    primitive_type: u32,
    index_count: u32,
    index_type: u32,
    index_buffer: *mut BufferHandle,
    offset: u64,
    instances: u32,
    base_vertex: i32,
    base_instance: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(buffer) = index_buffer.as_ref() else {
        return fail(err, errlen, "index buffer is null");
    };
    let Some(encoder) = commands.render.as_mut() else {
        return fail(err, errlen, "no render encoder");
    };
    let indices = IndexBuffer {
        buffer: &buffer.buffer,
        offset,
        index_type: match IndexType::try_from(index_type) {
            Ok(v) => v,
            Err(_) => return fail(err, errlen, "bad index type"),
        },
    };
    commands.surfaces.draw();
    match encoder.draw_indexed_primitives(
        match PrimitiveType::try_from(primitive_type) {
            Ok(v) => v,
            Err(_) => return fail(err, errlen, "bad primitive type"),
        },
        index_count,
        indices,
        instances,
        base_vertex,
        base_instance,
    ) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("draw indexed: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_blit_begin(
    commands: *mut CommandHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if let Some(cmd) = commands.as_mut() { cmd.surfaces.reject(); }
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    match commands.commands.blit_command_encoder() {
        Ok(encoder) => {
            commands.blit = Some(encoder);
            0
        }
        Err(e) => fail(err, errlen, format!("blit encoder: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_blit_copy_texture(
    commands: *mut CommandHandle,
    source: *mut TextureHandle,
    destination: *mut TextureHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(source) = source.as_ref() else {
        return fail(err, errlen, "source texture is null");
    };
    let Some(destination) = destination.as_ref() else {
        return fail(err, errlen, "destination texture is null");
    };
    commands.surfaces.record(source, false);
    commands.surfaces.record(destination, true);
    commands
        .leases
        .extend(source.lease.iter().chain(destination.lease.iter()).cloned());
    let Some(encoder) = commands.blit.as_mut() else {
        return fail(err, errlen, "no blit encoder");
    };
    match encoder.copy_from_texture_to_texture(&source.texture, &destination.texture) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("blit copy: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_blit_copy_texture_region(
    commands: *mut CommandHandle,
    source: *mut TextureHandle,
    sx: u32,
    sy: u32,
    destination: *mut TextureHandle,
    dx: u32,
    dy: u32,
    width: u32,
    height: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(source) = source.as_ref() else {
        return fail(err, errlen, "source texture is null");
    };
    let Some(destination) = destination.as_ref() else {
        return fail(err, errlen, "destination texture is null");
    };
    commands.surfaces.record(source, false);
    commands.surfaces.record(destination, true);
    commands
        .leases
        .extend(source.lease.iter().chain(destination.lease.iter()).cloned());
    let Some(encoder) = commands.blit.as_mut() else {
        return fail(err, errlen, "no blit encoder");
    };
    match encoder.copy_from_texture(
        &source.texture,
        TexturePlace {
            slice: 0,
            level: 0,
            origin: [sx, sy, 0],
        },
        [width, height, 1],
        &destination.texture,
        TexturePlace {
            slice: 0,
            level: 0,
            origin: [dx, dy, 0],
        },
    ) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("blit region: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_blit_end(commands: *mut CommandHandle) {
    if let Some(commands) = commands.as_mut() {
        if let Some(encoder) = commands.blit.take() {
            encoder.end_encoding();
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_end(commands: *mut CommandHandle) {
    if let Some(commands) = commands.as_mut() {
        if let Some(encoder) = commands.render.take() {
            encoder.end_encoding();
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_set_bytes(
    commands: *mut CommandHandle,
    bytes: *const u8,
    len: u64,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(encoder) = commands.compute.as_mut() else {
        return fail(err, errlen, "no compute encoder");
    };
    if bytes.is_null() || len > isize::MAX as u64 {
        return fail(err, errlen, "bytes is null");
    }
    let slice = unsafe { std::slice::from_raw_parts(bytes, len as usize) };
    match encoder.set_bytes(slice, index) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("set vertex bytes: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_set_sampler(
    commands: *mut CommandHandle,
    sampler: *mut SamplerHandle,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(encoder) = commands.compute.as_mut() else {
        return fail(err, errlen, "no compute encoder");
    };
    let sampler = sampler.as_ref().map(|item| {
        commands.leases.push(item.lease.clone());
        &item.sampler
    });
    match encoder.set_sampler_state(sampler, index) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("set fragment sampler: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_vertex_sampler(
    commands: *mut CommandHandle,
    sampler: *mut SamplerHandle,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(encoder) = commands.render.as_mut() else {
        return fail(err, errlen, "no render encoder");
    };
    let sampler = sampler.as_ref().map(|item| {
        commands.leases.push(item.lease.clone());
        &item.sampler
    });
    match encoder.set_vertex_sampler_state(sampler, index) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("set vertex sampler: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_set_texture(
    commands: *mut CommandHandle,
    texture: *mut TextureHandle,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(encoder) = commands.compute.as_mut() else {
        return fail(err, errlen, "no compute encoder");
    };
    let texture = texture.as_ref().map(|item| {
        commands.surfaces.record_shader(item, false);
        commands.leases.extend(item.lease.iter().cloned());
        &item.texture
    });
    match encoder.set_texture(texture, index) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("set fragment texture: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_offset(
    commands: *mut CommandHandle,
    fragment: u32,
    offset: u64,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(enc) = commands.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, errlen, "no render encoder");
    };
    let result = if fragment == 0 {
        enc.set_vertex_buffer_offset(offset, index)
    } else {
        enc.set_fragment_buffer_offset(offset, index)
    };
    match result {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("buffer offset: {e}")),
    }
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_blend(
    commands: *mut CommandHandle,
    r: f32,
    g: f32,
    b: f32,
    a: f32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(enc) = commands.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, errlen, "no render encoder");
    };
    enc.set_blend_color(r, g, b, a);
    0
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_cull_mode(
    commands: *mut CommandHandle,
    raw: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(enc) = commands.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, errlen, "no render encoder");
    };
    let Ok(value) = metal2vulkan_runtime::CullMode::try_from(raw) else {
        return fail(err, errlen, "invalid cull_mode");
    };
    enc.set_cull_mode(value);
    0
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_front_facing_winding(
    commands: *mut CommandHandle,
    raw: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(enc) = commands.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, errlen, "no render encoder");
    };
    let Ok(value) = metal2vulkan_runtime::Winding::try_from(raw) else {
        return fail(err, errlen, "invalid front_facing_winding");
    };
    enc.set_front_facing_winding(value);
    0
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_triangle_fill_mode(
    commands: *mut CommandHandle,
    raw: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(enc) = commands.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, errlen, "no render encoder");
    };
    let Ok(value) = metal2vulkan_runtime::TriangleFillMode::try_from(raw) else {
        return fail(err, errlen, "invalid triangle_fill_mode");
    };
    if let Err(e) = enc.set_triangle_fill_mode(value) {
        return fail(err, errlen, e.to_string());
    }
    0
}

fn load_action(raw: u32) -> LoadAction {
    match raw {
        1 => LoadAction::Load,
        2 => LoadAction::Clear,
        _ => LoadAction::DontCare,
    }
}

pub(crate) fn parse_store_action(raw: u32) -> Result<StoreAction, &'static str> {
    match raw {
        0 => Ok(StoreAction::DontCare),
        1 => Ok(StoreAction::Store),
        2 => Ok(StoreAction::MultisampleResolve),
        3 => Ok(StoreAction::StoreAndMultisampleResolve),
        4 => Ok(StoreAction::Unknown),
        _ => Err("unsupported store action"),
    }
}

fn parse_depth_resolve_filter(raw: u32) -> Result<MultisampleDepthResolveFilter, &'static str> {
    match raw {
        0 => Ok(MultisampleDepthResolveFilter::Sample0),
        1 => Ok(MultisampleDepthResolveFilter::Min),
        2 => Ok(MultisampleDepthResolveFilter::Max),
        _ => Err("unsupported depth resolve filter"),
    }
}

fn parse_stencil_resolve_filter(raw: u32) -> Result<MultisampleStencilResolveFilter, &'static str> {
    match raw {
        0 => Ok(MultisampleStencilResolveFilter::Sample0),
        1 => Ok(MultisampleStencilResolveFilter::DepthResolvedSample),
        _ => Err("unsupported stencil resolve filter"),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_dispatch_threads(
    commands: *mut CommandHandle,
    groups: u32,
    gy: u32,
    gz: u32,
    tx: u32,
    ty: u32,
    tz: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(encoder) = commands.compute.as_mut() else {
        return fail(err, errlen, "no compute encoder");
    };
    match encoder.dispatch_threads([groups, gy, gz], [tx, ty, tz]) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("dispatch: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_begin_ex(
    commands: *mut CommandHandle,
    dispatch_type: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    commands.surfaces.reject();
    let mode = match dispatch_type {
        0 => DispatchType::Serial,
        1 => DispatchType::Concurrent,
        _ => return fail(err, errlen, "invalid dispatch type"),
    };
    match commands.commands.compute_command_encoder(mode) {
        Ok(encoder) => {
            commands.compute = Some(encoder);
            0
        }
        Err(e) => fail(err, errlen, format!("compute encoder: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_set_buffer_offset(
    commands: *mut CommandHandle,
    offset: u64,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(encoder) = commands.as_mut().and_then(|c| c.compute.as_mut()) else {
        return fail(err, errlen, "no compute encoder");
    };
    match encoder.set_buffer_offset(offset, index) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("compute buffer offset: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_set_threadgroup_memory(
    commands: *mut CommandHandle,
    length: u32,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(encoder) = commands.as_mut().and_then(|c| c.compute.as_mut()) else {
        return fail(err, errlen, "no compute encoder");
    };
    match encoder.set_threadgroup_memory_length(length, index) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("threadgroup memory: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_set_imageblock_size(
    commands: *mut CommandHandle,
    width: u32,
    height: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(encoder) = commands.as_mut().and_then(|c| c.compute.as_mut()) else {
        return fail(err, errlen, "no compute encoder");
    };
    match encoder.set_imageblock_size(width, height) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("imageblock size: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_memory_barrier(
    commands: *mut CommandHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(encoder) = commands.as_mut().and_then(|c| c.compute.as_mut()) else {
        return fail(err, errlen, "no compute encoder");
    };
    encoder.memory_barrier();
    0
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_begin_pass(
    commands: *mut CommandHandle,
    colors: *const RnRenderColorPass,
    color_count: u32,
    depth: *const RnRenderDepthPass,
    stencil: *const RnRenderStencilPass,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    rn_m2v_render_begin_pass_ex(
        commands,
        colors,
        color_count,
        depth,
        stencil,
        std::ptr::null(),
        err,
        errlen,
    )
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_begin_pass_ex(
    commands: *mut CommandHandle,
    colors: *const RnRenderColorPass,
    color_count: u32,
    depth: *const RnRenderDepthPass,
    stencil: *const RnRenderStencilPass,
    info: *const RnRenderPassInfo,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    rn_m2v_render_begin_samples(
        commands,
        colors,
        color_count,
        depth,
        stencil,
        info,
        std::ptr::null(),
        0,
        err,
        errlen,
    )
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_begin_samples(
    commands: *mut CommandHandle,
    colors: *const RnRenderColorPass,
    color_count: u32,
    depth: *const RnRenderDepthPass,
    stencil: *const RnRenderStencilPass,
    info: *const RnRenderPassInfo,
    positions: *const [f32; 2],
    count: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    if color_count > 8 {
        return fail(err, errlen, "too many color attachments");
    }
    let mut pass = RenderPassDescriptor::default();
    if count != 0 {
        if positions.is_null() || count > 8 {
            return fail(err, errlen, "invalid custom sample positions");
        }
        for &[x, y] in std::slice::from_raw_parts(positions, count as usize) {
            if !x.is_finite() || !y.is_finite() {
                return fail(err, errlen, "non-finite sample location");
            }
            pass.sample_positions
                .push(metal2vulkan_runtime::SamplePosition::new(x, y));
        }
    }
    if let Some(info) = unsafe { info.as_ref() } {
        pass.render_target_width = info.render_target_width;
        pass.render_target_height = info.render_target_height;
        pass.render_target_array_length = info.render_target_array_length;
        pass.default_raster_sample_count = info.default_raster_sample_count;
        if let Some(buf) = unsafe { info.visibility_result_buffer.as_ref() } {
            pass.visibility_result_buffer = Some(buf.buffer.clone());
        }
    }
    if color_count > 0 {
        if colors.is_null() {
            return fail(err, errlen, "color attachments are null");
        }
        for (idx, item) in unsafe { std::slice::from_raw_parts(colors, color_count as usize) }
            .iter()
            .enumerate()
        {
            if let Some(tex) = unsafe { item.texture.as_ref() } {
                if item.load_action > 2 {
                    return fail(err, errlen, "unsupported load action");
                }
                let Ok(sa) = parse_store_action(item.store_action) else {
                    return fail(err, errlen, "unsupported store action");
                };
                if color_count == 1 && idx == 0 && depth.is_null() && stencil.is_null()
                    && item.level == 0 && item.slice == 0 && item.depth_plane == 0
                    && item.resolve_texture.is_null() && count == 0 && pass.render_target_array_length <= 1
                    && ((pass.render_target_width == 0 && pass.render_target_height == 0)
                        || tex.shared_host.as_ref().and_then(|s| s.layout(tex)).is_some_and(
                            |(w, h, _)| pass.render_target_width == w && pass.render_target_height == h,
                        )) {
                    commands.surfaces.attachment(tex, item.load_action, item.store_action);
                } else {
                    commands.surfaces.record(tex,true);
                }
                commands.leases.extend(tex.lease.iter().cloned());
                let att = &mut pass.color_attachments[idx];
                att.texture = Some(tex.texture.clone());
                att.level = item.level;
                att.slice = item.slice;
                att.depth_plane = item.depth_plane;
                att.load_action = load_action(item.load_action);
                att.store_action = sa;
                att.clear_color =
                    ClearColor::new(item.clear_r, item.clear_g, item.clear_b, item.clear_a);
                if let Some(res) = unsafe { item.resolve_texture.as_ref() } {
                    commands.surfaces.record(res, true);
                    commands.leases.extend(res.lease.iter().cloned());
                    att.resolve_texture = Some(res.texture.clone());
                    att.resolve_level = item.resolve_level;
                    att.resolve_slice = item.resolve_slice;
                    att.resolve_depth_plane = item.resolve_depth_plane;
                }
            }
        }
    }
    if let Some(d) = unsafe { depth.as_ref() } {
        if let Some(tex) = unsafe { d.texture.as_ref() } {
            if d.load_action > 2 {
                return fail(err, errlen, "unsupported depth load action");
            }
            let Ok(sa) = parse_store_action(d.store_action) else {
                return fail(err, errlen, "unsupported depth store action");
            };
            let Ok(rf) = parse_depth_resolve_filter(d.resolve_filter) else {
                return fail(err, errlen, "unsupported depth resolve filter");
            };
            commands.surfaces.record(tex, true);
            commands.leases.extend(tex.lease.iter().cloned());
            pass.depth_attachment.texture = Some(tex.texture.clone());
            pass.depth_attachment.level = d.level;
            pass.depth_attachment.slice = d.slice;
            pass.depth_attachment.load_action = load_action(d.load_action);
            pass.depth_attachment.store_action = sa;
            pass.depth_attachment.clear_depth = d.clear_depth;
            pass.depth_attachment.depth_resolve_filter = rf;
            if let Some(res) = unsafe { d.resolve_texture.as_ref() } {
                commands.surfaces.record(res, true);
                commands.leases.extend(res.lease.iter().cloned());
                pass.depth_attachment.resolve_texture = Some(res.texture.clone());
                pass.depth_attachment.resolve_level = d.resolve_level;
                pass.depth_attachment.resolve_slice = d.resolve_slice;
                pass.depth_attachment.resolve_depth_plane = d.resolve_depth_plane;
            }
        }
    }
    if let Some(s) = unsafe { stencil.as_ref() } {
        if let Some(tex) = unsafe { s.texture.as_ref() } {
            if s.load_action > 2 {
                return fail(err, errlen, "unsupported stencil load action");
            }
            let Ok(sa) = parse_store_action(s.store_action) else {
                return fail(err, errlen, "unsupported stencil store action");
            };
            let Ok(rf) = parse_stencil_resolve_filter(s.resolve_filter) else {
                return fail(err, errlen, "unsupported stencil resolve filter");
            };
            commands.surfaces.record(tex, true);
            commands.leases.extend(tex.lease.iter().cloned());
            pass.stencil_attachment.texture = Some(tex.texture.clone());
            pass.stencil_attachment.level = s.level;
            pass.stencil_attachment.slice = s.slice;
            pass.stencil_attachment.load_action = load_action(s.load_action);
            pass.stencil_attachment.store_action = sa;
            pass.stencil_attachment.clear_stencil = s.clear_stencil;
            pass.stencil_attachment.stencil_resolve_filter = rf;
            if let Some(res) = unsafe { s.resolve_texture.as_ref() } {
                commands.surfaces.record(res, true);
                commands.leases.extend(res.lease.iter().cloned());
                pass.stencil_attachment.resolve_texture = Some(res.texture.clone());
                pass.stencil_attachment.resolve_level = s.resolve_level;
                pass.stencil_attachment.resolve_slice = s.resolve_slice;
                pass.stencil_attachment.resolve_depth_plane = s.resolve_depth_plane;
            }
        }
    }
    match commands.commands.render_command_encoder(&pass) {
        Ok(encoder) => {
            commands.render = Some(encoder);
            0
        }
        Err(e) => fail(err, errlen, format!("render encoder: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_depth_stencil_state(
    commands: *mut CommandHandle,
    state: *mut DepthStencilHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(enc) = commands.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, errlen, "no render encoder");
    };
    match enc.set_depth_stencil_state(state.as_ref().map(|s| &s.state)) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("depth stencil state: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_depth_clip_mode(
    commands: *mut CommandHandle,
    raw: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(enc) = commands.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, errlen, "no render encoder");
    };
    let Ok(mode) = DepthClipMode::try_from(raw) else {
        return fail(err, errlen, "invalid depth_clip_mode");
    };
    match enc.set_depth_clip_mode(mode) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("depth clip mode: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_depth_bias(
    commands: *mut CommandHandle,
    depth_bias: f32,
    slope_scale: f32,
    clamp: f32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(enc) = commands.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, errlen, "no render encoder");
    };
    enc.set_depth_bias(depth_bias, slope_scale, clamp);
    0
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_visibility_result_mode(
    commands: *mut CommandHandle,
    raw: u32,
    offset: u64,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(enc) = commands.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, errlen, "no render encoder");
    };
    let mode = match raw {
        0 => VisibilityResultMode::Disabled,
        1 => VisibilityResultMode::Boolean,
        2 => VisibilityResultMode::Counting,
        _ => return fail(err, errlen, "invalid visibility_result_mode"),
    };
    match enc.set_visibility_result_mode(mode, offset) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("visibility result mode: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_memory_barrier(
    commands: *mut CommandHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(enc) = commands.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, errlen, "no render encoder");
    };
    match enc.memory_barrier() {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("render barrier: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_stencil_reference(
    commands: *mut CommandHandle,
    front: u32,
    back: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(enc) = commands.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, errlen, "no render encoder");
    };
    enc.set_stencil_front_back_reference_value(front, back);
    0
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_viewports(
    commands: *mut CommandHandle,
    viewports: *const f64,
    count: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(enc) = commands.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, errlen, "no render encoder");
    };
    if count == 0 || viewports.is_null() || count > 32 {
        return fail(err, errlen, "invalid viewports");
    }
    let raw = unsafe { std::slice::from_raw_parts(viewports, (count as usize) * 6) };
    let list: Vec<Viewport> = raw
        .chunks_exact(6)
        .map(|v| Viewport {
            origin_x: v[0],
            origin_y: v[1],
            width: v[2],
            height: v[3],
            znear: v[4],
            zfar: v[5],
        })
        .collect();
    match enc.set_viewports(&list) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("viewports: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_scissor_rects(
    commands: *mut CommandHandle,
    rects: *const u64,
    count: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(cmd) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(enc) = cmd.render.as_mut() else {
        return fail(err, errlen, "no render encoder");
    };
    if count != 1 || rects.is_null() {
        cmd.surfaces.reject();
    }
    if count == 0 || rects.is_null() || count > 32 {
        return fail(err, errlen, "invalid scissor rects");
    }
    let raw = unsafe { std::slice::from_raw_parts(rects, (count as usize) * 4) };
    let list: Vec<ScissorRect> = raw
        .chunks_exact(4)
        .map(|r| ScissorRect {
            x: r[0],
            y: r[1],
            width: r[2],
            height: r[3],
        })
        .collect();
    match enc.set_scissor_rects(&list) {
        Ok(()) => {
            if count == 1 {
                cmd.surfaces.scissor(raw[0], raw[1], raw[2], raw[3]);
            }
            0
        }
        Err(e) => {
            cmd.surfaces.reject();
            fail(err, errlen, format!("scissor rects: {e}"))
        }
    }
}

fn blit_option(raw: u32) -> Result<BlitOption, &'static str> {
    match raw {
        0 => Ok(BlitOption::None),
        1 => Ok(BlitOption::DepthFromDepthStencil),
        2 => Ok(BlitOption::StencilFromDepthStencil),
        _ => Err("unsupported blit option"),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_blit_copy_texture_ex(
    commands: *mut CommandHandle,
    source: *mut TextureHandle,
    source_slice: u32,
    source_level: u32,
    sx: u32,
    sy: u32,
    sz: u32,
    width: u32,
    height: u32,
    depth: u32,
    destination: *mut TextureHandle,
    dest_slice: u32,
    dest_level: u32,
    dx: u32,
    dy: u32,
    dz: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(source) = source.as_ref() else {
        return fail(err, errlen, "source texture is null");
    };
    let Some(destination) = destination.as_ref() else {
        return fail(err, errlen, "destination texture is null");
    };
    commands.surfaces.record(source, false);
    commands.surfaces.record(destination, true);
    commands
        .leases
        .extend(source.lease.iter().chain(destination.lease.iter()).cloned());
    let Some(encoder) = commands.blit.as_mut() else {
        return fail(err, errlen, "no blit encoder");
    };
    match encoder.copy_from_texture(
        &source.texture,
        TexturePlace {
            slice: source_slice,
            level: source_level,
            origin: [sx, sy, sz],
        },
        [width, height, depth],
        &destination.texture,
        TexturePlace {
            slice: dest_slice,
            level: dest_level,
            origin: [dx, dy, dz],
        },
    ) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("blit texture copy: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_blit_copy_buffer_to_texture(
    commands: *mut CommandHandle,
    source: *mut BufferHandle,
    source_offset: u64,
    bytes_per_row: u64,
    bytes_per_image: u64,
    width: u32,
    height: u32,
    depth: u32,
    destination: *mut TextureHandle,
    dest_slice: u32,
    dest_level: u32,
    dx: u32,
    dy: u32,
    dz: u32,
    options: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(source) = source.as_ref() else {
        return fail(err, errlen, "source buffer is null");
    };
    let Some(destination) = destination.as_ref() else {
        return fail(err, errlen, "destination texture is null");
    };
    commands.surfaces.record(destination, true);
    commands.leases.extend(destination.lease.iter().cloned());
    let Some(encoder) = commands.blit.as_mut() else {
        return fail(err, errlen, "no blit encoder");
    };
    let opt = match blit_option(options) {
        Ok(v) => v,
        Err(msg) => return fail(err, errlen, msg),
    };
    let layout = BufferLayout {
        offset: source_offset,
        bytes_per_row,
        bytes_per_image,
    };
    let place = TexturePlace {
        slice: dest_slice,
        level: dest_level,
        origin: [dx, dy, dz],
    };
    let res = if opt == BlitOption::None {
        encoder.copy_from_buffer(
            &source.buffer,
            layout,
            [width, height, depth],
            &destination.texture,
            place,
        )
    } else {
        encoder.copy_from_buffer_with_options(
            &source.buffer,
            layout,
            [width, height, depth],
            &destination.texture,
            place,
            opt,
        )
    };
    match res {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("blit buffer to texture: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_blit_copy_texture_to_buffer(
    commands: *mut CommandHandle,
    source: *mut TextureHandle,
    source_slice: u32,
    source_level: u32,
    sx: u32,
    sy: u32,
    sz: u32,
    width: u32,
    height: u32,
    depth: u32,
    destination: *mut BufferHandle,
    dest_offset: u64,
    bytes_per_row: u64,
    bytes_per_image: u64,
    options: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(source) = source.as_ref() else {
        return fail(err, errlen, "source texture is null");
    };
    let Some(destination) = destination.as_ref() else {
        return fail(err, errlen, "destination buffer is null");
    };
    commands.surfaces.record(source, false);
    commands.leases.extend(source.lease.iter().cloned());
    let Some(encoder) = commands.blit.as_mut() else {
        return fail(err, errlen, "no blit encoder");
    };
    let opt = match blit_option(options) {
        Ok(v) => v,
        Err(msg) => return fail(err, errlen, msg),
    };
    let place = TexturePlace {
        slice: source_slice,
        level: source_level,
        origin: [sx, sy, sz],
    };
    let layout = BufferLayout {
        offset: dest_offset,
        bytes_per_row,
        bytes_per_image,
    };
    let res = if opt == BlitOption::None {
        encoder.copy_from_texture_to_buffer(
            &source.texture,
            place,
            [width, height, depth],
            &destination.buffer,
            layout,
        )
    } else {
        encoder.copy_from_texture_to_buffer_with_options(
            &source.texture,
            place,
            [width, height, depth],
            &destination.buffer,
            layout,
            opt,
        )
    };
    match res {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("blit texture to buffer: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_blit_copy_buffer_to_buffer(
    commands: *mut CommandHandle,
    source: *mut BufferHandle,
    source_offset: u64,
    destination: *mut BufferHandle,
    dest_offset: u64,
    size: u64,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(source) = source.as_ref() else {
        return fail(err, errlen, "source buffer is null");
    };
    let Some(destination) = destination.as_ref() else {
        return fail(err, errlen, "destination buffer is null");
    };
    let Some(encoder) = commands.blit.as_mut() else {
        return fail(err, errlen, "no blit encoder");
    };
    match encoder.copy_from_buffer_to_buffer(
        &source.buffer,
        source_offset,
        &destination.buffer,
        dest_offset,
        size,
    ) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("blit buffer copy: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_blit_generate_mipmaps(
    commands: *mut CommandHandle,
    texture: *mut TextureHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(texture) = texture.as_ref() else {
        return fail(err, errlen, "texture is null");
    };
    commands.surfaces.record(texture, true);
    commands.leases.extend(texture.lease.iter().cloned());
    let Some(encoder) = commands.blit.as_mut() else {
        return fail(err, errlen, "no blit encoder");
    };
    match encoder.generate_mipmaps(&texture.texture) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("generate mipmaps: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_blit_synchronize_buffer(
    commands: *mut CommandHandle,
    buffer: *mut BufferHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(buffer) = buffer.as_ref() else {
        return fail(err, errlen, "buffer is null");
    };
    let Some(encoder) = commands.blit.as_mut() else {
        return fail(err, errlen, "no blit encoder");
    };
    match encoder.synchronize_resource(Resource::Buffer(&buffer.buffer)) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("synchronize buffer: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_blit_synchronize_texture(
    commands: *mut CommandHandle,
    texture: *mut TextureHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(texture) = texture.as_ref() else {
        return fail(err, errlen, "texture is null");
    };
    commands.surfaces.record(texture, false);
    commands.leases.extend(texture.lease.iter().cloned());
    let Some(encoder) = commands.blit.as_mut() else {
        return fail(err, errlen, "no blit encoder");
    };
    match encoder.synchronize_resource(Resource::Texture(&texture.texture)) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("synchronize texture: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_blit_fill_buffer(
    commands: *mut CommandHandle,
    buffer: *mut BufferHandle,
    offset: u64,
    size: u64,
    value: u8,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(buffer) = buffer.as_ref() else {
        return fail(err, errlen, "buffer is null");
    };
    let Some(encoder) = commands.blit.as_mut() else {
        return fail(err, errlen, "no blit encoder");
    };
    let Some(end) = offset.checked_add(size) else {
        return fail(err, errlen, "fill range overflow");
    };
    match encoder.fill_buffer(&buffer.buffer, offset..end, value) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("fill buffer: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_set_buffer_stride(
    commands: *mut CommandHandle,
    buffer: *mut BufferHandle,
    offset: u64,
    stride: u64,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(encoder) = commands.as_mut().and_then(|c| c.compute.as_mut()) else {
        return fail(err, errlen, "no compute encoder");
    };
    let buffer = buffer.as_ref().map(|b| &b.buffer);
    match encoder.set_buffer_with_attribute_stride(buffer, offset, stride, index) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("compute buffer stride: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_set_buffer_offset_stride(
    commands: *mut CommandHandle,
    offset: u64,
    stride: u64,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(encoder) = commands.as_mut().and_then(|c| c.compute.as_mut()) else {
        return fail(err, errlen, "no compute encoder");
    };
    match encoder.set_buffer_offset_with_attribute_stride(offset, stride, index) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("compute buffer offset stride: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_set_bytes_stride(
    commands: *mut CommandHandle,
    bytes: *const u8,
    len: u64,
    stride: u64,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(encoder) = commands.as_mut().and_then(|c| c.compute.as_mut()) else {
        return fail(err, errlen, "no compute encoder");
    };
    if bytes.is_null() || len > isize::MAX as u64 {
        return fail(err, errlen, "bytes is null");
    }
    let slice = unsafe { std::slice::from_raw_parts(bytes, len as usize) };
    match encoder.set_bytes_with_attribute_stride(slice, stride, index) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("compute bytes stride: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_set_sampler_lod(
    commands: *mut CommandHandle,
    sampler: *mut SamplerHandle,
    lod_min: f32,
    lod_max: f32,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(encoder) = commands.compute.as_mut() else {
        return fail(err, errlen, "no compute encoder");
    };
    let sampler = sampler.as_ref().map(|item| {
        commands.leases.push(item.lease.clone());
        &item.sampler
    });
    match encoder.set_sampler_state_with_lod_clamps(sampler, lod_min, lod_max, index) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("compute sampler lod: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_set_stage_in_region(
    commands: *mut CommandHandle,
    x: u32,
    y: u32,
    z: u32,
    w: u32,
    h: u32,
    d: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(encoder) = commands.as_mut().and_then(|c| c.compute.as_mut()) else {
        return fail(err, errlen, "no compute encoder");
    };
    encoder.set_stage_in_region(Region {
        origin: [x, y, z],
        size: [w, h, d],
    });
    0
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_set_stage_in_region_indirect(
    commands: *mut CommandHandle,
    buffer: *mut BufferHandle,
    offset: u64,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(buffer) = buffer.as_ref() else {
        return fail(err, errlen, "indirect buffer is null");
    };
    let Some(encoder) = commands.as_mut().and_then(|c| c.compute.as_mut()) else {
        return fail(err, errlen, "no compute encoder");
    };
    match encoder.set_stage_in_region_with_indirect_buffer(&buffer.buffer, offset) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("stage-in indirect: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_dispatch_indirect(
    commands: *mut CommandHandle,
    buffer: *mut BufferHandle,
    offset: u64,
    tx: u32,
    ty: u32,
    tz: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(buffer) = buffer.as_ref() else {
        return fail(err, errlen, "indirect buffer is null");
    };
    let Some(encoder) = commands.as_mut().and_then(|c| c.compute.as_mut()) else {
        return fail(err, errlen, "no compute encoder");
    };
    match encoder.dispatch_threadgroups_with_indirect_buffer(&buffer.buffer, offset, [tx, ty, tz]) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("dispatch indirect: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_vertex_buffer_stride(
    commands: *mut CommandHandle,
    buffer: *mut BufferHandle,
    offset: u64,
    stride: u64,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(encoder) = commands.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, errlen, "no render encoder");
    };
    let buffer = buffer.as_ref().map(|b| &b.buffer);
    match encoder.set_vertex_buffer_with_attribute_stride(buffer, offset, stride, index) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("vertex buffer stride: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_vertex_buffer_offset_stride(
    commands: *mut CommandHandle,
    offset: u64,
    stride: u64,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(encoder) = commands.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, errlen, "no render encoder");
    };
    match encoder.set_vertex_buffer_offset_with_attribute_stride(offset, stride, index) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("vertex buffer offset stride: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_vertex_bytes_stride(
    commands: *mut CommandHandle,
    bytes: *const u8,
    len: u64,
    stride: u64,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(encoder) = commands.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, errlen, "no render encoder");
    };
    if bytes.is_null() || len > isize::MAX as u64 {
        return fail(err, errlen, "bytes is null");
    }
    let slice = unsafe { std::slice::from_raw_parts(bytes, len as usize) };
    match encoder.set_vertex_bytes_with_attribute_stride(slice, stride, index) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("vertex bytes stride: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_update_fence(
    commands: *mut CommandHandle,
    fence: *const FenceHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(encoder) = commands.as_mut().and_then(|c| c.compute.as_mut()) else {
        return fail(err, errlen, "no compute encoder");
    };
    let Some(fence) = fence.as_ref() else {
        return fail(err, errlen, "fence is null");
    };
    match encoder.update_fence(&fence.fence) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("compute update fence: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compute_wait_fence(
    commands: *mut CommandHandle,
    fence: *const FenceHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(encoder) = commands.as_mut().and_then(|c| c.compute.as_mut()) else {
        return fail(err, errlen, "no compute encoder");
    };
    let Some(fence) = fence.as_ref() else {
        return fail(err, errlen, "fence is null");
    };
    match encoder.wait_for_fence(&fence.fence) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("compute wait fence: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_update_fence(
    commands: *mut CommandHandle,
    fence: *const FenceHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(encoder) = commands.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, errlen, "no render encoder");
    };
    let Some(fence) = fence.as_ref() else {
        return fail(err, errlen, "fence is null");
    };
    match encoder.update_fence(&fence.fence) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("render update fence: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_wait_fence(
    commands: *mut CommandHandle,
    fence: *const FenceHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(encoder) = commands.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, errlen, "no render encoder");
    };
    let Some(fence) = fence.as_ref() else {
        return fail(err, errlen, "fence is null");
    };
    match encoder.wait_for_fence(&fence.fence) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("render wait fence: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_blit_update_fence(
    commands: *mut CommandHandle,
    fence: *const FenceHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(encoder) = commands.as_mut().and_then(|c| c.blit.as_mut()) else {
        return fail(err, errlen, "no blit encoder");
    };
    let Some(fence) = fence.as_ref() else {
        return fail(err, errlen, "fence is null");
    };
    match encoder.update_fence(&fence.fence) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("blit update fence: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_blit_wait_fence(
    commands: *mut CommandHandle,
    fence: *const FenceHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(encoder) = commands.as_mut().and_then(|c| c.blit.as_mut()) else {
        return fail(err, errlen, "no blit encoder");
    };
    let Some(fence) = fence.as_ref() else {
        return fail(err, errlen, "fence is null");
    };
    match encoder.wait_for_fence(&fence.fence) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("blit wait fence: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_color_store_action(
    commands: *mut CommandHandle,
    action: u32,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if let Some(cmd) = commands.as_mut() { cmd.surfaces.reject(); }
    let Some(encoder) = commands.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, errlen, "no render encoder");
    };
    let Ok(sa) = parse_store_action(action) else {
        return fail(err, errlen, "unsupported color store action");
    };
    match encoder.set_color_store_action(sa, index as usize) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("color store action: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_depth_store_action(
    commands: *mut CommandHandle,
    action: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(encoder) = commands.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, errlen, "no render encoder");
    };
    let Ok(sa) = parse_store_action(action) else {
        return fail(err, errlen, "unsupported depth store action");
    };
    match encoder.set_depth_store_action(sa) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("depth store action: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_stencil_store_action(
    commands: *mut CommandHandle,
    action: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(encoder) = commands.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, errlen, "no render encoder");
    };
    let Ok(sa) = parse_store_action(action) else {
        return fail(err, errlen, "unsupported stencil store action");
    };
    match encoder.set_stencil_store_action(sa) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("stencil store action: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_vertex_sampler_lod(
    commands: *mut CommandHandle,
    sampler: *mut SamplerHandle,
    lod_min: f32,
    lod_max: f32,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(encoder) = commands.render.as_mut() else {
        return fail(err, errlen, "no render encoder");
    };
    let sampler = sampler.as_ref().map(|item| {
        commands.leases.push(item.lease.clone());
        &item.sampler
    });
    match encoder.set_vertex_sampler_state_with_lod_clamps(sampler, lod_min, lod_max, index) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("vertex sampler lod: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_fragment_sampler_lod(
    commands: *mut CommandHandle,
    sampler: *mut SamplerHandle,
    lod_min: f32,
    lod_max: f32,
    index: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    let Some(encoder) = commands.render.as_mut() else {
        return fail(err, errlen, "no render encoder");
    };
    let sampler = sampler.as_ref().map(|item| {
        commands.leases.push(item.lease.clone());
        &item.sampler
    });
    match encoder.set_fragment_sampler_state_with_lod_clamps(sampler, lod_min, lod_max, index) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("fragment sampler lod: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_draw_indirect(
    commands: *mut CommandHandle,
    primitive_type: u32,
    indirect_buffer: *mut BufferHandle,
    offset: u64,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if let Some(cmd) = commands.as_mut() { cmd.surfaces.reject(); }
    let Some(encoder) = commands.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, errlen, "no render encoder");
    };
    let Some(buffer) = indirect_buffer.as_ref() else {
        return fail(err, errlen, "indirect buffer is null");
    };
    let Ok(prim) = PrimitiveType::try_from(primitive_type) else {
        return fail(err, errlen, "bad primitive type");
    };
    match encoder.draw_primitives_indirect(prim, &buffer.buffer, offset) {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("draw indirect: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_draw_indexed_indirect(
    commands: *mut CommandHandle,
    primitive_type: u32,
    index_type: u32,
    index_buffer: *mut BufferHandle,
    index_offset: u64,
    indirect_buffer: *mut BufferHandle,
    indirect_offset: u64,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if let Some(cmd) = commands.as_mut() { cmd.surfaces.reject(); }
    let Some(encoder) = commands.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, errlen, "no render encoder");
    };
    let Some(idx_buf) = index_buffer.as_ref() else {
        return fail(err, errlen, "index buffer is null");
    };
    let Some(ind_buf) = indirect_buffer.as_ref() else {
        return fail(err, errlen, "indirect buffer is null");
    };
    let Ok(prim) = PrimitiveType::try_from(primitive_type) else {
        return fail(err, errlen, "bad primitive type");
    };
    let Ok(idx_ty) = IndexType::try_from(index_type) else {
        return fail(err, errlen, "bad index type");
    };
    let indices = IndexBuffer {
        buffer: &idx_buf.buffer,
        offset: index_offset,
        index_type: idx_ty,
    };
    match encoder.draw_indexed_primitives_indirect(prim, indices, &ind_buf.buffer, indirect_offset)
    {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("draw indexed indirect: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_render_set_line_width(
    commands: *mut CommandHandle,
    width: f32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(encoder) = commands.as_mut().and_then(|c| c.render.as_mut()) else {
        return fail(err, errlen, "no render encoder");
    };
    encoder.set_line_width(width);
    0
}
