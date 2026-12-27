//! Commit order of mirrored IOSurfaces, independent of the host unlock seed.
//! The submit lock covers declaration through commit, never a GPU wait.
//! Completion and publication run on the adapter's serial retirement lane.
use super::*;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::MutexGuard;

static SUBMIT: Mutex<()> = Mutex::new(());
static NEXT: AtomicU64 = AtomicU64::new(1);
pub(super) fn lock() -> MutexGuard<'static, ()> {
    SUBMIT.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) struct Flight {
    pub generation: u64,
    pub queue: u64,
    pub depth: u8,
    pub command: CommandBuffer,
    failed: AtomicBool,
    parents: Mutex<Vec<Arc<Flight>>>,
}

impl Flight {
    pub fn new(queue: u64, command: &CommandBuffer, parents: Vec<Arc<Self>>) -> Arc<Self> {
        let depth = parents.iter().map(|p| p.depth).max().unwrap_or(0) + 1;
        Arc::new(Self {
            depth,
            generation: NEXT.fetch_add(1, Ordering::Relaxed),
            queue,
            command: command.clone(),
            failed: AtomicBool::new(false),
            parents: Mutex::new(parents),
        })
    }
    pub fn fail(&self) {
        self.failed.store(true, Ordering::Release);
    }
    // Only evaluate once the GPU has completed this generation. Drain
    // predecessor references to keep a long-lived root from retaining history.
    pub fn succeeded(&self) -> bool {
        if self.failed.load(Ordering::Acquire)
            || self.command.status() != CommandBufferStatus::Completed
        {
            return false;
        }
        let mut parents = self.parents.lock().unwrap_or_else(|e| e.into_inner());
        if !parents.iter().all(|p| p.succeeded()) {
            self.fail();
        }
        parents.clear();
        !self.failed.load(Ordering::Acquire)
    }
}

#[derive(Default)]
pub(super) struct History {
    pub latest: Option<Arc<Flight>>,
    pub baseline: Option<u32>,
    pub local: bool,
    // This generation was rendered outside the cached device image. Its
    // only authoritative imported bytes are on the host after retirement.
    pub host_only: bool,
    pub lost: Option<u32>,
}
impl History {
    pub fn confirm(&mut self, generation: u64, before: u32, after: u32, seen: u64) {
        if self
            .latest
            .as_ref()
            .is_some_and(|v| v.generation == generation)
        {
            self.baseline = confirmed(before, after, seen).then_some(after);
            self.local = false;
        }
    }
}

// Do not keep an unbounded chain of failed or unretired generations.
// Alias views use normal serialization, even on the same queue.
pub(super) fn may_chain(own: u64, writer: u64, depth: u8, aliased: bool) -> bool {
    own != 0 && own == writer && depth < 32 && !aliased
}

// Never silently substitute pre-failure host pixels for a failed generation.
// An external rewrite or a proven full clear can establish a new baseline.
pub(super) fn can_recover(lost: Option<u32>, seed: u32, clear: bool) -> bool {
    lost.is_none_or(|old| clear || (seed != 0 && seed != old))
}

fn confirmed(before: u32, after: u32, seen: u64) -> bool {
    before != 0 && after != 0 && before.checked_add(1) == Some(after) && u64::from(after) == seen
}

pub(super) fn can_patch(
    baseline: Option<u32>,
    seed: u32,
    local: bool,
    pending: bool,
    alias: bool,
) -> bool {
    seed != 0 && baseline == Some(seed) && !local && !pending && !alias
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_ordered_readers_follow_pending_writes() {
        assert!(may_chain(1, 1, 31, false));
        assert!(!may_chain(1, 1, 32, false));
        assert!(!may_chain(1, 1, 1, true));
        assert!(!may_chain(1, 2, 1, false));
        assert!(!may_chain(0, 0, 1, false));
        assert!(!can_recover(Some(5), 5, false));
        assert!(!can_recover(Some(5), 0, false));
        assert!(can_recover(Some(5), 6, false));
        assert!(can_recover(Some(5), 5, true));
    }
    #[test]
    fn partial_requires_current_confirmed_generation() {
        assert!(confirmed(11, 12, 12));
        assert!(!confirmed(0, 1, 1));
        assert!(!confirmed(11, 13, 13));
        assert!(!confirmed(11, 12, 11));
        assert!(!confirmed(u32::MAX, 0, 0));
        assert!(can_patch(Some(12), 12, false, false, false));
        for old in [Some(0), None, Some(13)] {
            assert!(!can_patch(old, 12, false, false, false));
        }
        for mask in 1..8 {
            assert!(!can_patch(
                Some(12),
                12,
                mask & 1 != 0,
                mask & 2 != 0,
                mask & 4 != 0
            ));
        }
    }
}
