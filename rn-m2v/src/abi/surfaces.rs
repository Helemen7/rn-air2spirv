//! Reuse the device copy of an imported IOSurface across compositor passes.
//! CPU-visible pixels still have to be complete before the adapter publishes
//! the unlock seed. No scanout ownership or display connection is involved.

use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

pub type ReadSeed = extern "C" fn(*mut c_void) -> u32;
pub(super) const DEFAULT_LIMIT: u64 = 256 << 20;
// Keep the normal client budget unchanged. A compositor can hold the
// surfaces of several windows while preparing a second set for display.
pub(super) const COMPOSITOR_LIMIT: u64 = 512 << 20;
const UNKNOWN: u64 = u64::MAX;
static RESERVED: AtomicU64 = AtomicU64::new(0);
static PEAK: AtomicU64 = AtomicU64::new(0);
static LIMIT_MISSES: AtomicU64 = AtomicU64::new(0);

pub(super) fn occupancy() -> (u64, u64, u64) {
    (
        RESERVED.load(Ordering::Relaxed),
        PEAK.load(Ordering::Relaxed),
        LIMIT_MISSES.load(Ordering::Relaxed),
    )
}

// Called once by the admitted compositor, before publishing its device.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_compositor_mirrors(device: *mut DeviceHandle) {
    if let Some(d) = device.as_mut() {
        d.mirror_limit = COMPOSITOR_LIMIT;
    }
}

struct Reservation(u64);

impl Reservation {
    fn take(bytes: u64, limit: u64) -> Option<Self> {
        RESERVED
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(bytes).filter(|&n| n <= limit)
            })
            .ok()
            .map(|old| {
                PEAK.fetch_max(old + bytes, Ordering::Relaxed);
                Self(bytes)
            })
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        RESERVED.fetch_sub(self.0, Ordering::Relaxed);
    }
}

pub(super) struct Mirror {
    _block: Block,
    host: Buffer,
    history: Mutex<handoff::History>,
    _reservation: Reservation,
    id: u32,
    read: ReadSeed,
    seen: AtomicU64,
    compositor: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum MirrorFailure {
    Budget,
    Unavailable,
}

impl Mirror {
    pub(super) fn reclaimable_bytes(&self) -> Option<u64> {
        self.history
            .try_lock()
            .is_ok_and(|h| h.latest.is_none() && h.lost.is_none() && !h.local)
            .then_some(self._reservation.0)
    }

    pub(super) fn make(
        device: &Device,
        id: u32,
        span: std::ops::Range<u64>,
        host: &Block,
        read: Option<ReadSeed>,
        limit: u64,
    ) -> Result<(Buffer, Self), MirrorFailure> {
        use MirrorFailure::{Budget, Unavailable};
        let read = read.ok_or(Unavailable)?;
        let len = span.end.checked_sub(span.start).ok_or(Unavailable)?;
        if id == 0 || len == 0 || span.end > host.len || device.has_unified_memory() {
            return Err(Unavailable);
        }
        if RESERVED.load(Ordering::Relaxed).saturating_add(len) > limit {
            LIMIT_MISSES.fetch_add(1, Ordering::Relaxed);
            return Err(Budget);
        }
        let private = device
            .take_block(MemoryClass::Private, len)
            .map_err(|_| Unavailable)?;
        if !private.device_local {
            return Err(Unavailable);
        }
        // Charge the rounded allocation. Only the unrounded host span is valid.
        let Some(reservation) = Reservation::take(private.len, limit) else {
            LIMIT_MISSES.fetch_add(1, Ordering::Relaxed);
            return Err(Budget);
        };
        let buffer = device
            .new_managed_buffer((host.id, span.start), Some((private.id, 0)), len, len)
            .map_err(|_| Unavailable)?;
        Ok((
            buffer,
            Self {
                _block: private,
                host: device
                    .new_buffer(host.id, span.start, len, None)
                    .map_err(|_| Unavailable)?,
                history: Mutex::new(handoff::History::default()),
                _reservation: reservation,
                id,
                read,
                seen: AtomicU64::new(UNKNOWN),
                compositor: limit == COMPOSITOR_LIMIT,
            },
        ))
    }

    fn prepare(&self, import: &SurfaceBinding, seed: u32) -> Result<bool, String> {
        // Check here, after encoding. A retained texture may live across many
        // writes from another process, including partial updates.
        refresh_seed(&self.seen, seed, || {
            import
                .buffer
                .did_modify_range(0, import.buffer.length())
                .map_err(|e| format!("refresh IOSurface: {e}"))
        })
    }
}

fn refresh_seed(
    seen: &AtomicU64,
    seed: u32,
    upload: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    let seed = u64::from(seed);
    if seed != 0 && seen.load(Ordering::Acquire) == seed {
        return Ok(false);
    }
    upload()?;
    seen.store(seed, Ordering::Release);
    Ok(true)
}

impl SurfaceBinding {
    // CPU replacement is outside the draw stream. Never re-use the old damage
    // baseline, even if the caller has not yet published an unlock seed.
    pub(super) fn invalidate_export(&self) {
        if let Some(m) = &self.mirror {
            let mut h = m.history.lock().unwrap_or_else(|e| e.into_inner());
            h.baseline = None;
            m.seen.store(UNKNOWN, Ordering::Release);
        }
    }
}

// An IOSurface may be bound before a pipeline, reused in another pass or
// used as a render target in the same command. A confirmed write dominates
// all other accesses. Only drop potential render shader writebacks when
// every bound render pipeline in the command is proven read-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Use {
    Read,
    RenderBinding,
    Write,
}

impl Use {
    fn needs_sync(self, render_may_write: Option<bool>) -> bool {
        match self {
            Self::Read => false,
            Self::RenderBinding => render_may_write.unwrap_or(true),
            Self::Write => true,
        }
    }
}

struct Access {
    import: SurfaceBinding,
    usage: Use,
    descriptor: TextureUsage,
    zero_seed: bool,
    patch_bytes: u64,
    seed: u32,
}

#[derive(Default)]
pub(super) struct Surfaces {
    list: Vec<Access>,
    // Shared planes bypass managed transfers. Hold eligible fallbacks until
    // completion so reimport cannot replace them while a command uses them.
    pub(super) fallbacks: Vec<Arc<SharedHostImport>>,
    damage: damage::Damage,
    target: Option<(SurfaceBinding, Texture, u64)>,
    native: Option<(SurfaceBinding, Buffer)>,
    snapshot: Option<(Texture, Buffer)>,
    complex: bool,
    multiple_passes: bool,
    clear: bool,
    queue: u64,
    flight: Option<Arc<handoff::Flight>>,
    local: bool,
    chained: u64,
    x420_reused: u64,
    x420_refreshed: u64,
    render_may_write: Option<bool>,
}

impl Surfaces {
    pub(super) fn render_pipeline(&mut self, may_write: bool) {
        *self.render_may_write.get_or_insert(false) |= may_write;
    }

    pub(super) fn record_shader(&mut self, texture: &TextureHandle, render: bool) {
        let write = texture.usage.is_empty()
            || texture
                .usage
                .intersects(TextureUsage::SHADER_WRITE | TextureUsage::BLOCK_WRITES_ONLY);
        if render && write {
            self.add(texture, Use::RenderBinding);
        } else {
            self.record(texture, write);
        }
    }

    pub(super) fn record(&mut self, texture: &TextureHandle, write: bool) {
        if write {
            self.reject();
        }
        self.add(texture, if write { Use::Write } else { Use::Read });
    }

    fn add(&mut self, texture: &TextureHandle, usage: Use) {
        let Some(import) = &texture.shared_host else {
            return;
        };
        if usage != Use::Write && self.target.as_ref().is_some_and(|(s, _, _)| s.same(import)) {
            self.reject();
        }
        if import.mirror.is_none() {
            if import.owner.retry_x420
                && !self
                    .fallbacks
                    .iter()
                    .any(|held| Arc::ptr_eq(held, &import.owner))
            {
                self.fallbacks.push(import.owner.clone());
            }
            return;
        }
        if let Some(prev) = self.list.iter_mut().find(|a| a.import.same(import)) {
            prev.usage = prev.usage.max(usage);
        } else {
            self.list.push(Access {
                import: import.clone(),
                descriptor: texture.usage,
                zero_seed: false,
                patch_bytes: 0,
                seed: 0,
                usage,
            });
        }
    }

    // Count each mirrored plane once per command, under its first binding.
    pub(super) fn count(&self, totals: &mut pacing::SurfacesUsed) {
        totals.chained += self.chained;
        totals.x420_reused += self.x420_reused;
        totals.x420_refreshed += self.x420_refreshed;
        for a in &self.list {
            let bin = if a.descriptor.is_empty() {
                0
            } else if a.descriptor == TextureUsage::SHADER_READ {
                1
            } else if a.descriptor == (TextureUsage::SHADER_READ | TextureUsage::RENDER_TARGET) {
                2
            } else {
                3
            };
            totals.usage[bin] += 1;
            totals.mirrored += 1;
            totals.zero_seed += u64::from(a.zero_seed);
            if a.usage.needs_sync(self.render_may_write) {
                if self.local {
                    totals.local += 1;
                } else if a.patch_bytes != 0 {
                    totals.patches += 1;
                    totals.patch_bytes += a.patch_bytes;
                    totals.requested += a.patch_bytes;
                    if self.multiple_passes || self.damage.regions().len() > 1 {
                        // Both cases previously requested a full managed sync.
                        totals.sparse_outputs += 1;
                        totals.sparse_saved += a.import.buffer.length() - a.patch_bytes;
                    }
                } else {
                    totals.requested += a.import.buffer.length();
                }
            } else if a.usage == Use::RenderBinding {
                totals.avoided += a.import.buffer.length();
            }
        }
    }

    pub(super) fn new(queue: u64) -> Self {
        Self {
            queue,
            ..Self::default()
        }
    }

    // Only consecutive LOAD/STORE passes on the exact same cached root
    // can extend the damage. Reads of that root and other writers reject it.
    pub(super) fn attachment(&mut self, texture: &TextureHandle, load: u32, store: u32) {
        let Some(import) = &texture.shared_host else {
            self.reject();
            return;
        };
        let Some((w, h, pitch)) = import.layout(texture) else {
            self.record(texture, true);
            return;
        };
        if let Some((root, _, _)) = &self.target {
            self.multiple_passes = true;
            if !self.clear && load == 1 && store == 1 && root.same(import) {
                // Already registered as a writer. Reset this encoder's scissor.
                self.damage.begin(w, h, load, store);
                return;
            }
            self.reject();
            self.add(texture, Use::Write);
            return;
        }
        if self.list.iter().any(|a| a.import.same(import))
            || store != 1
            || (load != 1 && load != 2)
        {
            self.reject();
        }
        self.clear = load == 2;
        self.damage.begin(w, h, load, store);
        self.target = Some((import.clone(), texture.texture.clone(), pitch));
        self.add(texture, Use::Write);
    }
    pub(super) fn reject(&mut self) {
        self.complex = true;
        self.damage.reject();
    }
    pub(super) fn draw(&mut self) {
        self.damage.draw();
    }
    pub(super) fn scissor(&mut self, x: u64, y: u64, w: u64, h: u64) {
        self.damage.scissor(x, y, w, h);
    }

    fn sole_writer(&self) -> bool {
        let Some((root, _, _)) = &self.target else {
            return false;
        };
        !self.complex
            && self.render_may_write != Some(true)
            && self
                .list
                .iter()
                .all(|a| !a.usage.needs_sync(self.render_may_write) || root.same(&a.import))
    }

    fn local_allowed(&self, tex: &TextureHandle) -> bool {
        let Some((root, _, _)) = &self.target else {
            return false;
        };
        let Some(m) = &root.mirror else { return false };
        self.sole_writer()
            && !self.multiple_passes
            && m.compositor
            && self.queue != 0
            && tex.shared_host.as_ref().is_some_and(|s| root.same(s))
            && root.layout(tex).is_some()
            && (m.read)(root.owner.surface_ctx as *mut c_void) != 0
    }

    // Wait on foreign queues outside the submission lock. Re-check because a
    // different producer may have committed while this thread was sleeping.
    pub(super) fn serialize(&self) -> Result<Option<std::sync::MutexGuard<'static, ()>>, String> {
        if self.list.is_empty() {
            return Ok(None);
        }
        loop {
            let guard = handoff::lock();
            let mut wait = None;
            for a in &self.list {
                let m = a.import.mirror.as_ref().unwrap();
                let h = m.history.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(prev) = &h.latest {
                    if !handoff::may_chain(
                        self.queue,
                        prev.queue,
                        prev.depth,
                        h.host_only || a.import.aliased.load(Ordering::Acquire),
                    ) && matches!(
                        prev.command.status(),
                        CommandBufferStatus::Committed | CommandBufferStatus::Scheduled
                    ) {
                        wait = Some(prev.command.clone());
                        break;
                    }
                }
            }
            let Some(fence) = wait else {
                return Ok(Some(guard));
            };
            drop(guard);
            fence
                .wait_until_completed()
                .map_err(|e| format!("foreign IOSurface predecessor: {e}"))?;
        }
    }

    pub(super) fn prepare(&mut self, command: &CommandBuffer) -> Result<(), String> {
        if self.list.is_empty() {
            return Ok(());
        }
        let single = self.sole_writer();
        if self.local && (!single || self.multiple_passes) {
            return Err("exclusive output changed after admission".into());
        }
        let mut parents = Vec::new();
        for a in &mut self.list {
            // A rejected preflight can be retried after a different writer.
            a.patch_bytes = 0;
            let mirror = a.import.mirror.as_ref().unwrap();
            let mut h = mirror.history.lock().unwrap_or_else(|e| e.into_inner());
            let aliased = a.import.aliased.load(Ordering::Acquire);
            let output = single
                && self
                    .target
                    .as_ref()
                    .is_some_and(|(s, _, _)| s.same(&a.import));
            if self.local && output && aliased {
                return Err("exclusive output acquired an alias".into());
            }
            let mut pending = false;
            if let Some(prev) = h.latest.clone() {
                match prev.command.status() {
                    CommandBufferStatus::Completed if prev.succeeded() => {}
                    CommandBufferStatus::Committed | CommandBufferStatus::Scheduled => {
                        if !handoff::may_chain(
                            self.queue,
                            prev.queue,
                            prev.depth,
                            h.host_only || aliased,
                        ) {
                            return Err("IOSurface changed while ordering submissions".into());
                        }
                        pending = true;
                        parents.push(prev);
                    }
                    _ => {
                        h.latest = None;
                        h.local = false;
                        h.baseline = None;
                        h.lost = Some(mirror.seen.swap(UNKNOWN, Ordering::AcqRel) as u32);
                    }
                }
            }
            if self.native.as_ref().is_some_and(|(s, _)| s.same(&a.import)) {
                // The compositor clears the entire slot. Older pixels are
                // never inputs, even on an imported-surface cache miss.
                a.seed = (mirror.read)(a.import.owner.surface_ctx as *mut c_void);
                continue;
            }
            if pending {
                // The host seed still describes older pixels. Ordered readers
                // and writers must use the producer's GPU bytes, even at seed 0.
                self.chained += 1;
                a.seed = mirror.seen.load(Ordering::Acquire) as u32;
                continue;
            }
            let seed = (mirror.read)(a.import.owner.surface_ctx as *mut c_void);
            a.seed = seed;
            if !handoff::can_recover(h.lost, seed, output && self.clear) {
                return Err("IOSurface producer failed".into());
            }
            if !output || !self.clear {
                h.lost = None;
            }
            if self.local && output && seed == 0 {
                return Err("unknown local IOSurface seed".into());
            }
            if h.local {
                if aliased || seed == 0 || mirror.seen.load(Ordering::Acquire) != u64::from(seed) {
                    return Err("local IOSurface acquired an external writer or alias".into());
                }
            } else {
                if seed == 0 || mirror.seen.load(Ordering::Acquire) != u64::from(seed) {
                    h.baseline = None;
                }
                let refresh = mirror.prepare(&a.import, seed)?;
                a.zero_seed = seed == 0;
                if a.import.owner.chroma.is_some() {
                    self.x420_reused += u64::from(!refresh);
                    self.x420_refreshed += u64::from(refresh);
                }
            }
            if output
                && !self.local
                && handoff::can_patch(h.baseline, seed, h.local, pending, aliased)
            {
                a.patch_bytes = self.damage.plan();
            }
        }
        let writes = || {
            self.list
                .iter()
                .filter(|a| a.usage.needs_sync(self.render_may_write))
        };
        let has_writes = writes().next().is_some();
        // Independent readers install no generation. Keep a flight for
        // chained reads so failures still propagate from their producers.
        if !has_writes && parents.is_empty() {
            return Ok(());
        }
        let flight = handoff::Flight::new(self.queue, command, parents);
        self.flight = Some(flight.clone());
        if !self.local && has_writes {
            let mut blit = command
                .blit_command_encoder()
                .map_err(|e| format!("IOSurface blit: {e}"))?;
            // This final read can't dirty any pixel. Encode it next to the
            // host export instead of opening a user blit (which must revoke
            // damage tracking). The rotating slot always gets a FULL frame.
            if let Some((image, dst)) = &self.snapshot {
                let place = TexturePlace { slice: 0, level: 0, origin: [0; 3] };
                let layout = BufferLayout {
                    offset: 0,
                    bytes_per_row: 7680,
                    bytes_per_image: NATIVE_BYTES,
                };
                blit.copy_from_texture_to_buffer(image, place, [1920, 1080, 1], dst, layout)
                    .map_err(|e| format!("final IOSurface snapshot: {e}"))?;
            }
            for a in writes() {
                if let Some((_, src)) = self.native.as_ref().filter(|(s, _)| s.same(&a.import)) {
                    let mirror = a.import.mirror.as_ref().unwrap();
                    blit.copy_from_buffer_to_buffer(src, 0, &mirror.host, 0, NATIVE_BYTES)
                        .map_err(|e| format!("native IOSurface export: {e}"))?;
                } else if let Some((_, texture, pitch)) =
                    self.target.as_ref().filter(|_| a.patch_bytes != 0)
                {
                    let m = a.import.mirror.as_ref().unwrap();
                    for r in self.damage.regions() {
                        let (place, size, layout) = r.transfer(*pitch);
                        blit.copy_from_texture_to_buffer(texture, place, size, &m.host, layout)
                            .map_err(|e| format!("IOSurface region export: {e}"))?;
                    }
                } else {
                    blit.synchronize_resource(Resource::Buffer(&a.import.buffer))
                        .map_err(|e| format!("export IOSurface: {e}"))?;
                }
            }
            blit.end_encoding();
        }
        for a in writes() {
            let mirror = a.import.mirror.as_ref().unwrap();
            let mut h = mirror.history.lock().unwrap_or_else(|e| e.into_inner());
            h.latest = Some(flight.clone());
            h.lost = None;
            h.local = self.local;
            h.host_only = self.native.as_ref().is_some_and(|(s, _)| s.same(&a.import));
            if h.host_only {
                mirror.seen.store(UNKNOWN, Ordering::Release);
            }
            h.baseline = None;
        }
        Ok(())
    }

    pub(super) fn succeeded(&self) -> bool {
        self.flight.as_ref().is_none_or(|f| f.succeeded())
    }

    pub(super) fn invalidate(&self) {
        // A failed preflight must not erase another command's pending
        // generation. Only the writer that installed a flight can revoke it.
        let Some(f) = &self.flight else {
            return;
        };
        f.fail();
        for a in &self.list {
            if let Some(m) = &a.import.mirror {
                let mut h = m.history.lock().unwrap_or_else(|e| e.into_inner());
                if h.latest
                    .as_ref()
                    .is_some_and(|latest| Arc::ptr_eq(latest, f))
                {
                    *h = handoff::History {
                        lost: Some(a.seed),
                        ..Default::default()
                    };
                    m.seen.store(UNKNOWN, Ordering::Release);
                }
            }
        }
    }
}

const NATIVE_BYTES: u64 = 7680 * 1080;

// Only the internal terminal copy into a fresh private display slot may
// share the export encoder. The public blit path remains conservative.
// Decline without side effects so the caller can still use that path.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_command_plan_snapshot(
    command: *mut CommandHandle,
    buffer: *const BufferHandle,
    texture: *const TextureHandle,
) -> i32 {
    let (Some(c), Some(b), Some(t)) = (command.as_mut(), buffer.as_ref(), texture.as_ref()) else {
        return 1;
    };
    let Some(s) = &t.shared_host else { return 1 };
    if c.render.is_some()
        || c.compute.is_some()
        || c.blit.is_some()
        || c.commands.status() != CommandBufferStatus::NotEnqueued
        || c.surfaces.local
        || c.surfaces.native.is_some()
        || c.surfaces.snapshot.is_some()
        || b.buffer.length() != NATIVE_BYTES
        || b.buffer.contents().is_some()
        || s.start != 0
        || s.chroma
        || s.owner.chroma.is_some()
        || !s.mirror.as_ref().is_some_and(|m| m.compositor)
        || s.layout(t) != Some((1920, 1080, 7680))
        || !c.surfaces.list.iter().any(|a| a.import.same(s) && a.usage == Use::Write)
    {
        return 1;
    }
    {
        let root = s.root.lock().unwrap_or_else(|e| e.into_inner());
        if !root.as_ref().is_some_and(|r| r.desc.pixel_format == PixelFormat::BGRA8Unorm) {
            return 1;
        }
    }
    c.leases.hold_optional(&t.lease);
    c.surfaces.snapshot = Some((t.texture.clone(), b.buffer.clone()));
    0
}

// Called after the final encoder. Export straight from the linear render
// buffer into the imported host pages in this submission. A refusal leaves
// the encoder free to materialize into its original texture instead.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_command_export_target(
    command: *mut CommandHandle,
    buffer: *const BufferHandle,
    texture: *const TextureHandle,
) -> i32 {
    let (Some(c), Some(b), Some(t)) = (command.as_mut(), buffer.as_ref(), texture.as_ref()) else {
        return 1;
    };
    let Some(s) = &t.shared_host else { return 1 };
    if c.render.is_some()
        || c.compute.is_some()
        || c.blit.is_some()
        || c.commands.status() != CommandBufferStatus::NotEnqueued
        || c.surfaces.local
        || c.surfaces.native.is_some()
        || b.buffer.length() != NATIVE_BYTES
        || b.buffer.contents().is_some()
        || c.surfaces.snapshot.is_some()
        || s.chroma
        || s.owner.chroma.is_some()
        || s.start != 0
        || s.aliased.load(Ordering::Acquire)
        || !s
            .mirror
            .as_ref()
            .is_some_and(|m| m.compositor && m.host.length() >= NATIVE_BYTES)
        || c.surfaces
            .list
            .iter()
            .any(|a| a.import.same(s) || a.usage.needs_sync(c.surfaces.render_may_write))
    {
        return 1;
    }
    {
        let root = s.root.lock().unwrap_or_else(|e| e.into_inner());
        let Some(r) = root.as_ref() else { return 1 };
        if (r.desc.width, r.desc.height, r.pitch, r.offset) != (1920, 1080, 7680, 0)
            || r.desc.pixel_format != PixelFormat::BGRA8Unorm
        {
            return 1;
        }
    }
    c.surfaces.add(t, Use::Write);
    c.surfaces.native = Some((s.clone(), b.buffer.clone()));
    0
}

// The caller has an explicit same-queue, GPU-only contract for this output.
// A refusal leaves the old publication and host synchronization path intact.
#[no_mangle]
pub unsafe extern "C" fn rn_m2v_command_keep_local(
    command: *mut CommandHandle,
    texture: *const TextureHandle,
) -> i32 {
    let (Some(c), Some(t)) = (command.as_mut(), texture.as_ref()) else {
        return 1;
    };
    if c.render.is_some()
        || c.compute.is_some()
        || c.blit.is_some()
        || c.surfaces.snapshot.is_some()
        || !c.surfaces.local_allowed(t)
        || c.commands.status() != CommandBufferStatus::NotEnqueued
    {
        return 1;
    }
    c.surfaces.local = true;
    0
}

// Advance only the version we have actually synchronized. An intervening CPU
// writer must force a fresh upload on the next use.
fn published(seen: &AtomicU64, before: u32, after: u32) {
    if before.wrapping_add(1) != after {
        return;
    }
    let _ = seen.compare_exchange(
        u64::from(before),
        u64::from(after),
        Ordering::AcqRel,
        Ordering::Acquire,
    );
}

#[no_mangle]
pub unsafe extern "C" fn rn_m2v_command_surface_published(
    command: *const CommandHandle,
    id: u32,
    before: u32,
    after: u32,
) {
    let Some(command) = command.as_ref() else {
        return;
    };
    if command.surfaces.local || !command.surfaces.succeeded() {
        return;
    }
    for a in &command.surfaces.list {
        if let Some(mirror) = &a.import.mirror {
            if a.usage.needs_sync(command.surfaces.render_may_write) && mirror.id == id {
                if let Some(f) = &command.surfaces.flight {
                    let mut h = mirror.history.lock().unwrap_or_else(|e| e.into_inner());
                    published(&mirror.seen, before, after);
                    h.confirm(
                        f.generation,
                        before,
                        after,
                        mirror.seen.load(Ordering::Acquire),
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_planes_refresh_independently_and_retry_unknown_or_failed_versions() {
        let y = AtomicU64::new(UNKNOWN);
        let uv = AtomicU64::new(UNKNOWN);
        for plane in [&uv, &y] {
            assert!(refresh_seed(plane, 5, || Ok(())).unwrap());
            assert!(!refresh_seed(plane, 5, || panic!("duplicate upload")).unwrap());
        }
        assert!(refresh_seed(&y, 6, || Ok(())).unwrap());
        assert!(refresh_seed(&uv, 6, || Err("failed".into())).is_err());
        assert_eq!(uv.load(Ordering::Relaxed), 5);
        assert!(refresh_seed(&uv, 6, || Ok(())).unwrap());
        for _ in 0..2 {
            assert!(refresh_seed(&uv, 0, || Ok(())).unwrap());
        }
        assert!(refresh_seed(&uv, 6, || Ok(())).unwrap());
        assert!(!refresh_seed(&y, 6, || panic!("unrelated upload")).unwrap());
    }

    #[test]
    fn publication_never_claims_an_external_edit_or_failed_upload() {
        let seen = AtomicU64::new(12);
        published(&seen, 12, 13);
        assert_eq!(seen.load(Ordering::Relaxed), 13);
        published(&seen, 13, 15);
        published(&seen, 14, 15);
        assert_eq!(seen.load(Ordering::Relaxed), 13);
        seen.store(UNKNOWN, Ordering::Relaxed);
        published(&seen, u32::MAX, 0);
        assert_eq!(seen.load(Ordering::Relaxed), UNKNOWN);
        seen.store(u64::from(u32::MAX), Ordering::Relaxed);
        published(&seen, u32::MAX, 0);
        assert_eq!(seen.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn unresolved_and_mixed_render_states_always_sync() {
        let mut surfaces = Surfaces::default();
        let bound = Use::RenderBinding;
        assert!(bound.needs_sync(surfaces.render_may_write));
        surfaces.render_pipeline(false);
        assert!(!bound.needs_sync(surfaces.render_may_write));
        surfaces.render_pipeline(true);
        surfaces.render_pipeline(false);
        assert!(bound.needs_sync(surfaces.render_may_write));
        assert!(!Use::Read.needs_sync(surfaces.render_may_write));
    }

    #[test]
    fn aliasing_render_and_blit_stores_dominate_all_read_bindings() {
        for proof in [None, Some(false), Some(true)] {
            for read in [Use::Read, Use::RenderBinding] {
                assert!(read.max(Use::Write).needs_sync(proof));
                assert!(Use::Write.max(read).needs_sync(proof));
                assert!(read.max(Use::Write).max(read).needs_sync(proof));
                assert!(Use::Write.max(read).max(Use::Write).needs_sync(proof));
            }
        }
    }

    #[test]
    fn mirror_budget_is_released() {
        let normal = Reservation::take(DEFAULT_LIMIT, DEFAULT_LIMIT).unwrap();
        assert!(Reservation::take(1, DEFAULT_LIMIT).is_none());
        let extra = Reservation::take(COMPOSITOR_LIMIT - DEFAULT_LIMIT, COMPOSITOR_LIMIT).unwrap();
        assert!(Reservation::take(1, COMPOSITOR_LIMIT).is_none());
        assert!(Reservation::take(u64::MAX, COMPOSITOR_LIMIT).is_none());
        drop((normal, extra));
        assert_eq!(occupancy().0, 0);
        assert!(Reservation::take(COMPOSITOR_LIMIT, COMPOSITOR_LIMIT).is_some());
    }
}
