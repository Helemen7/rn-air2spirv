use super::*;

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_queue_new(
    device: *mut DeviceHandle,
    out: *mut *mut QueueHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    rn_m2v_queue_with_limit(device, 64, out, err, errlen)
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_queue_with_limit(
    device: *mut DeviceHandle,
    limit: u32,
    out: *mut *mut QueueHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    let Some(device) = device.as_ref() else {
        return fail(err, errlen, "device is null");
    };
    match device.device.new_command_queue(limit) {
        Ok(queue) => {
            static QUEUES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let serial = QUEUES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            unsafe { *out = Box::into_raw(Box::new(QueueHandle { queue, serial })) };
            0
        }
        Err(e) => fail(err, errlen, format!("queue: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_queue_release(queue: *mut QueueHandle) {
    if !queue.is_null() {
        unsafe { drop(Box::from_raw(queue)) };
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_command_new(
    queue: *mut QueueHandle,
    out: *mut *mut CommandHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if out.is_null() {
        return fail(err, errlen, "null output");
    }
    *out = std::ptr::null_mut();
    let Some(queue) = queue.as_ref() else {
        return fail(err, errlen, "queue is null");
    };
    match queue.queue.command_buffer() {
        Ok(commands) => {
            unsafe {
                *out = Box::into_raw(Box::new(CommandHandle {
                    commands,
                    compute: None,
                    render: None,
                    blit: None,
                    leases: CommandLeases::default(),
                    surfaces: surfaces::Surfaces::new(queue.serial),
                }))
            };
            0
        }
        Err(e) => fail(err, errlen, format!("command buffer: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_command_commit_async(
    commands: *mut CommandHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_mut() else {
        return fail(err, errlen, "command buffer is null");
    };
    if commands.render.is_some() || commands.compute.is_some() || commands.blit.is_some() {
        return fail(err, errlen, "encoder still active");
    }
    if commands.commands.status() != CommandBufferStatus::NotEnqueued {
        return fail(err, errlen, "command already committed");
    }
    let _ordered = match commands.surfaces.serialize() {
        Ok(guard) => guard,
        Err(e) => return fail(err, errlen, e),
    };
    if let Err(e) = commands.surfaces.prepare(&commands.commands) {
        commands.surfaces.invalidate();
        return fail(err, errlen, e);
    }
    let leases = std::mem::take(&mut commands.leases);
    let fallbacks = std::mem::take(&mut commands.surfaces.fallbacks);
    if let Err(e) = commands
        .commands
        .add_completed_handler(move |_| drop((leases, fallbacks)))
    {
        commands.surfaces.invalidate();
        return fail(err, errlen, format!("completion: {e}"));
    }
    match commands.commands.commit() {
        Ok(()) => 0,
        Err(e) => {
            commands.surfaces.invalidate();
            fail(err, errlen, format!("commit: {e}"))
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_command_wait(
    commands: *mut CommandHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_ref() else {
        return fail(err, errlen, "command buffer is null");
    };
    if matches!(
        commands.commands.status(),
        CommandBufferStatus::NotEnqueued | CommandBufferStatus::Enqueued
    ) {
        return fail(err, errlen, "wait before commit");
    }
    if let Err(e) = commands.commands.wait_until_completed() {
        commands.surfaces.invalidate();
        return fail(err, errlen, format!("wait: {e}"));
    }
    match commands.commands.status() {
        CommandBufferStatus::Completed if commands.surfaces.succeeded() => 0,
        CommandBufferStatus::Completed => {
            commands.surfaces.invalidate();
            fail(err, errlen, "IOSurface predecessor failed")
        }
        other => {
            commands.surfaces.invalidate();
            fail(
                err,
                errlen,
                format!("status {other:?} error {:?}", commands.commands.error()),
            )
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_command_status(commands: *mut CommandHandle) -> u32 {
    commands
        .as_ref()
        .map(|c| match c.commands.status() {
            CommandBufferStatus::NotEnqueued => 0,
            CommandBufferStatus::Enqueued => 1,
            CommandBufferStatus::Committed => 2,
            CommandBufferStatus::Scheduled => 3,
            CommandBufferStatus::Completed => 4,
            CommandBufferStatus::Error => 5,
        })
        .unwrap_or(5)
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_command_commit(
    commands: *mut CommandHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    if rn_m2v_command_commit_async(commands, err, errlen) != 0 {
        return 1;
    }
    rn_m2v_command_wait(commands, err, errlen)
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_command_release(commands: *mut CommandHandle) {
    if !commands.is_null() {
        unsafe { drop(Box::from_raw(commands)) };
    }
}

/// Wait for the upstream queue's scheduling point, not for GPU retirement.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_command_wait_scheduled(
    commands: *const CommandHandle,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let Some(commands) = commands.as_ref() else {
        return fail(err, errlen, "command buffer is null");
    };
    if matches!(
        commands.commands.status(),
        CommandBufferStatus::NotEnqueued | CommandBufferStatus::Enqueued
    ) {
        return fail(err, errlen, "schedule wait before commit");
    }
    match commands.commands.wait_until_scheduled() {
        Ok(()) if commands.commands.status() != CommandBufferStatus::Error => 0,
        Ok(()) => fail(
            err,
            errlen,
            format!("scheduling failed: {:?}", commands.commands.error()),
        ),
        Err(e) => fail(err, errlen, format!("wait scheduled: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_command_gpu_start_time(commands: *const CommandHandle) -> f64 {
    commands
        .as_ref()
        .map_or(0.0, |c| c.commands.gpu_start_time() as f64 * 1e-9)
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_command_gpu_end_time(commands: *const CommandHandle) -> f64 {
    commands
        .as_ref()
        .map_or(0.0, |c| c.commands.gpu_end_time() as f64 * 1e-9)
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_command_kernel_start_time(commands: *const CommandHandle) -> f64 {
    commands
        .as_ref()
        .map_or(0.0, |c| c.commands.kernel_start_time() as f64 * 1e-9)
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_command_kernel_end_time(commands: *const CommandHandle) -> f64 {
    commands
        .as_ref()
        .map_or(0.0, |c| c.commands.kernel_end_time() as f64 * 1e-9)
}
