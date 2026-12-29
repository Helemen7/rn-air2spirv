//! Post-publication diagnostics. Only the desktop WindowServer adapter calls
//! the entry point. Keep interval totals, never surface IDs, content or paths.
use super::*;

const INTERVAL_NS: u64 = 12_000_000_000;

#[derive(Default)]
pub(super) struct SurfacesUsed {
    pub usage: [u64; 4],
    pub mirrored: u64,
    pub zero_seed: u64,
    pub requested: u64,
    pub avoided: u64,
    pub patches: u64,
    pub patch_bytes: u64,
    pub sparse_outputs: u64,
    pub sparse_saved: u64,
    pub local: u64,
    pub chained: u64,
    pub x420_reused: u64,
    pub x420_refreshed: u64,
}

#[derive(Default)]
struct Totals {
    timed: u64,
    scheduled_ns: u64,
    queued_ns: u64,
    behind_ns: u64,
    gpu_ns: u64,
    slow_queue: u64,
    slow_gpu: u64,
    upload: u64,
    shared_copy: u64,
    imported: u64,
    host_memory: u64,
    submit_ns: u64,
    lock_ns: u64,
    handler_ns: u64,
    flush_ns: u64,
    limit_misses: u64,
    reserved: u64,
    peak: u64,
    over: u64,
    spared: u64,
}

impl Totals {
    // The runtime already gathers device-wide timings. Read its counters
    // once per interval. Histogram bucket 13 starts at 2^13 microseconds.
    fn read(device: &Device) -> Self {
        let m = device.counters().metrics();
        let (reserved, peak, limit_misses) = surfaces::occupancy();
        Self {
            timed: m.gpu_run.iter().sum(),
            scheduled_ns: m.commit_to_scheduled_nanos,
            queued_ns: m.scheduled_to_gpu_start_nanos,
            behind_ns: m.scheduled_to_gpu_start_behind_nanos,
            gpu_ns: m.gpu_run_nanos,
            slow_queue: m.scheduled_to_gpu_start.iter().skip(13).sum(),
            slow_gpu: m.gpu_run.iter().skip(13).sum(),
            upload: m.managed_bytes_captured,
            shared_copy: m.over_copy_bytes_shared,
            imported: m.over_copy_bytes_imported,
            host_memory: m.over(metal2vulkan_runtime::OverCause::HostMemory).bytes,
            submit_ns: m.submit_call_nanos,
            lock_ns: m.queue_lock_wait_nanos,
            handler_ns: m.gpu_end_to_handler_nanos,
            flush_ns: m.shared_flush_nanos,
            limit_misses,
            reserved,
            peak,
            over: m.over_copy_bytes,
            spared: m.synchronizations_spared,
        }
    }
}

#[derive(Default)]
pub(super) struct Pacing {
    started: u64,
    previous: Totals,
    commands: u64,
    surfaces: SurfacesUsed,
}

impl Pacing {
    fn note(&mut self, now: u64, snapshot: impl FnOnce() -> Totals) -> Option<String> {
        self.commands += 1;
        if self.started == 0 {
            self.started = now;
        }
        let elapsed = now.saturating_sub(self.started);
        if elapsed < INTERVAL_NS {
            return None;
        }
        let current = snapshot();
        let prior = &self.previous;
        let seconds = elapsed as f64 * 1e-9;
        let timed = current.timed.saturating_sub(prior.timed);
        let mean = |a: u64, b: u64| a.saturating_sub(b) / timed.max(1) / 1000;
        let rate = |bytes: u64| (bytes as f64 / (1024.0 * 1024.0 * seconds)).round() as u64;
        let s = &self.surfaces;
        let msg = format!(
            concat!(
                "span_ms={} commands={} timed={} mirror_usage_0_1_5_other={}/{}/{}/{} ",
                "mirrors={} seed0={} MiBps managed_in={} sync_requested={} read_only_saved={} ",
                "shared_copy={} over_total={} sync_spared={} ",
                "imported={} host_memory={} mirror_MiB_now_peak={}/{} budget_misses={} total_misses={} ",
                "mean_us schedule={} queued={} behind={} gpu={} ge8192us_queue_gpu={}/{} ",
                "submit={} lock={} handler={} flush={} ",
                "region_exports={} region_bytes={} local_outputs={} chained={} x420_reuse_refresh={}/{} ",
                "sparse_outputs={} sparse_saved_bytes={}"
            ),
            elapsed / 1_000_000,
            self.commands,
            timed,
            s.usage[0],
            s.usage[1],
            s.usage[2],
            s.usage[3],
            s.mirrored,
            s.zero_seed,
            rate(current.upload.saturating_sub(prior.upload)),
            rate(s.requested),
            rate(s.avoided),
            rate(current.shared_copy.saturating_sub(prior.shared_copy)),
            rate(current.over.saturating_sub(prior.over)),
            current.spared.saturating_sub(prior.spared),
            rate(current.imported.saturating_sub(prior.imported)),
            rate(current.host_memory.saturating_sub(prior.host_memory)),
            current.reserved >> 20,
            current.peak >> 20,
            current.limit_misses.saturating_sub(prior.limit_misses),
            current.limit_misses,
            mean(current.scheduled_ns, prior.scheduled_ns),
            mean(current.queued_ns, prior.queued_ns),
            mean(current.behind_ns, prior.behind_ns),
            mean(current.gpu_ns, prior.gpu_ns),
            current.slow_queue.saturating_sub(prior.slow_queue),
            current.slow_gpu.saturating_sub(prior.slow_gpu),
            mean(current.submit_ns, prior.submit_ns),
            mean(current.lock_ns, prior.lock_ns),
            mean(current.handler_ns, prior.handler_ns),
            mean(current.flush_ns, prior.flush_ns),
            s.patches, s.patch_bytes, s.local, s.chained, s.x420_reused, s.x420_refreshed,
            s.sparse_outputs, s.sparse_saved,
        );
        *self = Self {
            started: now,
            previous: current,
            ..Self::default()
        };
        Some(msg)
    }
}

// Post-fence counters describe requested work, not traffic on the memory bus.
// A completed buffer without a mirror reports zeroes, never a fake saving.
#[repr(C)]
pub struct OutputUsage {
    mirrored: u64,
    export_bytes: u64,
    region_bytes: u64,
    local: u64,
    chained: u64,
}
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_command_surface_usage(
    command: *const CommandHandle,
    out: *mut OutputUsage,
) -> i32 {
    let (Some(c), Some(out)) = (command.as_ref(), out.as_mut()) else {
        return 1;
    };
    if c.commands.status() != CommandBufferStatus::Completed || !c.surfaces.succeeded() {
        return 1;
    }
    let mut s = SurfacesUsed::default();
    c.surfaces.count(&mut s);
    *out = OutputUsage {
        mirrored: s.mirrored,
        export_bytes: s.requested,
        region_bytes: s.patch_bytes,
        local: s.local,
        chained: s.chained,
    };
    0
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_command_desktop_stats(
    device: *const DeviceHandle,
    command: *const CommandHandle,
    out: *mut c_char,
    len: usize,
) -> i32 {
    let (Some(d), Some(c)) = (device.as_ref(), command.as_ref()) else {
        return 0;
    };
    if out.is_null() || len == 0 {
        return 0;
    }
    // Never wait for a parallel completion to finish reporting.
    let Ok(mut pacing) = d.pacing.try_lock() else {
        return 0;
    };
    c.surfaces.count(&mut pacing.surfaces);
    let Some(msg) = pacing.note(metal2vulkan_runtime::host_time(), || {
        Totals::read(&d.device)
    }) else {
        return 0;
    };
    write_err(out, len, &msg);
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reporting_is_rate_limited_and_uses_interval_deltas() {
        let mut p = Pacing::default();
        assert!(p.note(1, || panic!()).is_none());
        assert!(p.note(INTERVAL_NS, || panic!()).is_none());
        p.surfaces.zero_seed = 9;
        p.surfaces.x420_reused = 81;
        p.surfaces.x420_refreshed = 2;
        p.surfaces.patches = 1;
        p.surfaces.patch_bytes = 845824;
        p.surfaces.sparse_outputs = 1;
        p.surfaces.sparse_saved = 8294400 - 845824;
        let first = p
            .note(INTERVAL_NS + 1, || Totals {
                timed: 2,
                upload: 12 << 20,
                limit_misses: 7,
                peak: 510 << 20,
                reserved: 439 << 20,
                gpu_ns: 300_000,
                ..Totals::default()
            })
            .unwrap();
        assert!(first.contains("commands=3 timed=2"));
        assert!(first.contains("region_exports=1 region_bytes=845824"));
        assert!(first.contains("sparse_outputs=1 sparse_saved_bytes=7448576"));
        assert!(first.contains("seed0=9 MiBps managed_in=1"));
        assert!(first.contains("gpu=150 "));
        assert!(first.contains("x420_reuse_refresh=81/2"));
        assert!(first.contains("mirror_MiB_now_peak=439/510 budget_misses=7"));
        let second = p
            .note(2 * INTERVAL_NS + 1, || Totals {
                timed: 3,
                upload: 36 << 20,
                limit_misses: 9,
                gpu_ns: 320_000,
                ..Totals::default()
            })
            .unwrap();
        assert!(second.contains("commands=1 timed=1"));
        assert!(second.contains("seed0=0 MiBps managed_in=2"));
        assert!(second.contains("gpu=20 "));
        assert!(second.contains("budget_misses=2 total_misses=9 "));
        assert!(second.contains("region_exports=0 region_bytes=0"));
        assert!(second.contains("sparse_outputs=0 sparse_saved_bytes=0"));
        assert!(second.contains("x420_reuse_refresh=0/0"));
        assert!(second.len() < 512);
    }
}
