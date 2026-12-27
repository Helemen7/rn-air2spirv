//! Local Metal event timelines, including the compositor's inter-queue waits.
use super::*;
use metal2vulkan_runtime::{Event, SharedEvent};

pub enum EventHandle {
    Local(Event),
    Shared(SharedEvent),
}

pub struct FenceHandle {
    pub(crate) fence: Fence,
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_fence_new(device: *const DeviceHandle) -> *mut FenceHandle {
    let Some(device) = device.as_ref() else {
        return std::ptr::null_mut();
    };
    Box::into_raw(Box::new(FenceHandle {
        fence: device.device.new_fence(),
    }))
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_fence_release(fence: *mut FenceHandle) {
    if !fence.is_null() {
        drop(Box::from_raw(fence));
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_event_new(
    device: *const DeviceHandle,
    shared: u32,
) -> *mut EventHandle {
    let Some(device) = device.as_ref() else {
        return std::ptr::null_mut();
    };
    let event = if shared == 0 {
        device.device.new_event().map(EventHandle::Local)
    } else {
        device.device.new_shared_event().map(EventHandle::Shared)
    };
    event.map_or(std::ptr::null_mut(), |e| Box::into_raw(Box::new(e)))
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_event_release(event: *mut EventHandle) {
    if !event.is_null() {
        drop(Box::from_raw(event));
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_command_event(
    command: *const CommandHandle,
    event: *const EventHandle,
    value: u64,
    signal: u32,
    err: *mut c_char,
    errlen: usize,
) -> i32 {
    let (Some(c), Some(event)) = (command.as_ref(), event.as_ref()) else {
        return fail(err, errlen, "invalid event or command");
    };
    let timeline = match event {
        EventHandle::Local(e) => e,
        EventHandle::Shared(e) => e.as_event(),
    };
    let result = if signal == 0 {
        c.commands.encode_wait_for_event(timeline, value)
    } else {
        c.commands.encode_signal_event(timeline, value)
    };
    match result {
        Ok(()) => 0,
        Err(e) => fail(err, errlen, format!("event: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_event_value(event: *const EventHandle) -> u64 {
    match event.as_ref() {
        Some(EventHandle::Shared(e)) => e.signaled_value(),
        Some(EventHandle::Local(e)) => e.signaled_value(),
        None => 0,
    }
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_event_signal(event: *const EventHandle, value: u64) {
    if let Some(EventHandle::Shared(e)) = event.as_ref() {
        e.set_signaled_value(value);
    }
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_event_wait(event: *const EventHandle, value: u64, ms: u64) -> i32 {
    let Some(EventHandle::Shared(e)) = event.as_ref() else {
        return 0;
    };
    e.wait_until_signaled_value(value, Duration::from_millis(ms))
        .unwrap_or(false) as i32
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_event_notify(
    event: *const EventHandle,
    value: u64,
    ctx: *mut c_void,
    notify: extern "C" fn(*mut c_void, u64),
    release: extern "C" fn(*mut c_void),
) -> i32 {
    let guard = Release {
        ctx: ctx as usize,
        release: Some(release),
    };
    let Some(EventHandle::Shared(e)) = event.as_ref() else {
        return 1;
    };
    // Ownership transfers even on refusal or device teardown.
    e.notify_listener(value, move |reached| {
        notify(guard.ctx as *mut c_void, reached);
        drop(guard);
    })
    .is_err() as i32
}
