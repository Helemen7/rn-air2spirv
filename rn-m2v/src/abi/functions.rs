//! Runtime-owned function handles retain the link-time table numbering.
use super::*;
use advanced::{finish, narrow};
use metal2vulkan_runtime::{
    FunctionHandle, RenderPipelineFunctionsDescriptor, Stage, VisibleFunctionTable as Table,
    VisibleFunctionTableDescriptor,
};
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_linked_function(
    c: *const ComputeHandle,
    r: *const RenderHandle,
    stage: u32,
    f: *const Function,
) -> *mut FunctionHandle {
    let handle = (|| {
        let f = f.as_ref()?.linked().ok()?;
        if let Some(c) = c.as_ref() {
            return c.state.function_handle(&f);
        }
        let s = match stage {
            1 => Stage::Vertex,
            2 => Stage::Fragment,
            8 => Stage::Object,
            16 => Stage::Mesh,
            _ => return None,
        };
        r.as_ref()?.state.function_handle(&f, s)
    })();
    handle.map_or(std::ptr::null_mut(), |h| Box::into_raw(Box::new(h)))
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_function_word(h: *const FunctionHandle) -> u32 {
    h.as_ref().map_or(0, |h| h.word())
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_function_free(h: *mut FunctionHandle) {
    if !h.is_null() {
        drop(Box::from_raw(h))
    }
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_table_new(
    c: *const ComputeHandle,
    r: *const RenderHandle,
    count: u64,
) -> *mut Table {
    let d = VisibleFunctionTableDescriptor::new(count);
    let t = if let Some(c) = c.as_ref() {
        c.state.new_visible_function_table(&d)
    } else if let Some(r) = r.as_ref() {
        r.state.new_visible_function_table(&d)
    } else {
        return std::ptr::null_mut();
    };
    t.map_or(std::ptr::null_mut(), |t| Box::into_raw(Box::new(t)))
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_table_id(t: *const Table) -> u64 {
    t.as_ref().map_or(0, Table::gpu_resource_id)
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_table_free(t: *mut Table) {
    if !t.is_null() {
        drop(Box::from_raw(t))
    }
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_table_put(
    t: *const Table,
    f: *const FunctionHandle,
    i: u64,
) -> i32 {
    let (Some(t), Ok(i)) = (t.as_ref(), narrow(i)) else {
        return 1;
    };
    t.set_function(f.as_ref().copied(), i).is_err() as i32
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_bind_table(
    cmd: *mut CommandHandle,
    stage: u32,
    t: *const Table,
    index: u64,
    err: *mut c_char,
    n: usize,
) -> i32 {
    finish(
        (|| {
            let c = cmd.as_mut().ok_or("no command")?;
            let i = narrow(index)?;
            let t = t.as_ref();
            match stage {
                0 => c
                    .compute
                    .as_mut()
                    .ok_or("no compute encoder")?
                    .set_visible_function_table(t, i),
                1 => c
                    .render
                    .as_mut()
                    .ok_or("no render encoder")?
                    .set_vertex_visible_function_table(t, i),
                2 => c
                    .render
                    .as_mut()
                    .ok_or("no render encoder")?
                    .set_fragment_visible_function_table(t, i),
                _ => return Err("invalid table stage".into()),
            }
            .map_err(|e| e.to_string())
        })(),
        err,
        n,
    )
}
unsafe fn added(list: &Links) -> Result<Vec<metal2vulkan_runtime::LinkedFunction>, String> {
    list.list()?.iter().map(|f| f.linked()).collect()
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_add_compute(
    dev: *const DeviceHandle,
    c: *const ComputeHandle,
    links: *const Links,
    out: *mut *mut ComputeHandle,
    err: *mut c_char,
    n: usize,
) -> i32 {
    finish(
        (|| {
            let out = out.as_mut().ok_or("null output")?;
            *out = std::ptr::null_mut();
            let dev = dev.as_ref().ok_or("no device")?;
            let state = &c.as_ref().ok_or("no pipeline")?.state;
            let functions = added(links.as_ref().ok_or("missing linked functions")?)?;
            let mut leases = None;
            let state = state
                .new_compute_pipeline_state_with_additional_binary_functions(&functions, |s| {
                    dev.samplers.number(s.len(), &mut leases)
                })
                .map_err(|e| e.to_string())?;
            *out = Box::into_raw(Box::new(ComputeHandle { state, leases }));
            Ok(())
        })(),
        err,
        n,
    )
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_add_render(
    dev: *const DeviceHandle,
    r: *const RenderHandle,
    links: *const [Links; 2],
    out: *mut *mut RenderHandle,
    err: *mut c_char,
    n: usize,
) -> i32 {
    finish(
        (|| {
            let out = out.as_mut().ok_or("null output")?;
            *out = std::ptr::null_mut();
            let dev = dev.as_ref().ok_or("no device")?;
            let state = &r.as_ref().ok_or("no pipeline")?.state;
            let list = links.as_ref().ok_or("missing linked functions")?;
            let mut d = RenderPipelineFunctionsDescriptor::new();
            d.vertex_additional_binary_functions = added(&list[0])?;
            d.fragment_additional_binary_functions = added(&list[1])?;
            let mut leases = None;
            let state = state
                .new_render_pipeline_state_with_additional_binary_functions(&d, |s| {
                    dev.samplers.number(s.len(), &mut leases)
                })
                .map_err(|e| e.to_string())?;
            *out = Box::into_raw(Box::new(RenderHandle::new(state, leases)));
            Ok(())
        })(),
        err,
        n,
    )
}
