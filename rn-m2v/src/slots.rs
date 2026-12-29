//! The consumer owns resource IDs. Upstream deliberately allows replacing a live
//! ID, so keep each lease until both its handle and all GPU users have retired.
use metal2vulkan_runtime::{Device, Error, IndexClass, Refusal};
use std::sync::{Arc, Mutex};

type Free = Arc<Mutex<Vec<u32>>>;
pub(crate) struct Pool(Free);
pub(crate) struct Slots {
    free: Free,
    ids: Vec<u32>,
}
pub(crate) type Lease = Arc<Slots>;

// Keep one strong reference for the typical pipeline, textures and samplers.
// Bound the work for commands streaming many unrelated resources. A miss
// only adds a reference, never evicts an earlier one or skips a binding.
#[derive(Default)]
pub(crate) struct CommandLeases(Vec<Lease>);

impl CommandLeases {
    const SMALL_SET: usize = 32;

    #[inline]
    pub fn hold(&mut self, lease: &Lease) {
        let held = &self.0;
        if held.iter().rev().take(4).any(|v| Arc::ptr_eq(v, lease)) {
            return;
        }
        // Four-at-a-time keeps the common comparisons unrolled. Stop the
        // wider search once the command has outgrown a small working set.
        if held.len() > 4
            && held.len() <= Self::SMALL_SET
            && held[..held.len() - 4]
                .chunks(4)
                .any(|group| group.iter().any(|v| Arc::ptr_eq(v, lease)))
        {
            return;
        }
        self.0.push(lease.clone());
    }

    #[inline]
    pub fn hold_optional(&mut self, lease: &Option<Lease>) {
        if let Some(lease) = lease {
            self.hold(lease);
        }
    }
}

impl Pool {
    pub fn grant(device: &Device, class: IndexClass) -> Result<Self, String> {
        let range = class.range();
        device
            .grant_indices(class, range.start, range.len() as u32)
            .map_err(|e| format!("grant {class:?}: {e}"))?;
        Ok(Self(Arc::new(Mutex::new(range.rev().collect()))))
    }

    fn reserve(&self, n: usize) -> Result<Lease, Error> {
        let mut free = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let Some(start) = free.len().checked_sub(n) else {
            return Err(Error::Refused(Refusal::SamplerIds {
                numbered: n,
                given: free.len(),
            }));
        };
        Ok(Arc::new(Slots {
            free: self.0.clone(),
            ids: free.split_off(start),
        }))
    }

    pub fn one(&self) -> Result<Lease, String> {
        self.reserve(1)
            .map_err(|_| "resource index grant exhausted".into())
    }

    // Pipeline numbering uses the same pool as explicit sampler states.
    pub fn number(&self, count: usize, owner: &mut Option<Lease>) -> Result<Vec<u32>, Error> {
        let lease = self.reserve(count)?;
        let ids = lease.ids.clone();
        *owner = Some(lease);
        Ok(ids)
    }
}

impl Slots {
    pub fn index(&self) -> u32 {
        self.ids[0]
    }
}
impl Drop for Slots {
    fn drop(&mut self) {
        self.free
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .append(&mut self.ids);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pipeline_and_inflight_resources_do_not_alias() {
        let pool = Pool(Arc::new(Mutex::new(vec![3, 2, 1])));
        let sampler = pool.one().unwrap();
        let flight = sampler.clone();
        let mut pipeline = None;
        let ids = pool.number(2, &mut pipeline).unwrap();
        assert!(!ids.contains(&sampler.index()));
        drop(sampler);
        assert!(pool.one().is_err());
        drop(flight);
        assert_eq!(pool.one().unwrap().index(), 1);
        drop(pipeline);
        for _ in 0..10000 {
            assert!(pool.reserve(3).is_ok());
        }
    }

    #[test]
    fn repeated_bindings_keep_slots_until_each_command_retires() {
        let pool = Pool(Arc::new(Mutex::new((1..=8).collect())));
        let handles: Vec<_> = (0..8).map(|_| pool.one().unwrap()).collect();
        let mut first = CommandLeases::default();
        first.hold_optional(&None);
        for lease in handles[..4].iter().cycle().take(1024) {
            first.hold(lease);
        }
        assert_eq!(first.0.len(), 4);
        // Numeric IDs can coincide across sampler and texture pools.
        let other = Pool(Arc::new(Mutex::new(vec![handles[0].index()])));
        first.hold(&other.one().unwrap());
        assert!(other.one().is_err());
        for lease in &handles[4..] {
            first.hold(lease);
        }
        // Revisit an older binding, then share it with another command.
        first.hold(&handles[0]);
        let mut second = CommandLeases::default();
        let id = handles[0].index();
        second.hold_optional(&Some(handles[0].clone()));
        let retiring = std::mem::take(&mut first);
        drop(handles);
        assert!(pool.one().is_err());
        drop(retiring);
        assert!(other.one().is_ok());
        let others = pool.reserve(7).unwrap();
        assert!(!others.ids.contains(&id));
        assert!(pool.one().is_err());
        drop(second);
        assert_eq!(pool.one().unwrap().index(), id);
    }

    #[test]
    fn cycling_render_resources_retain_one_lease_per_identity() {
        let pool = Pool(Arc::new(Mutex::new((1..=32).collect())));
        let handles: Vec<_> = (0..32).map(|_| pool.one().unwrap()).collect();
        for count in [5, 8, 9, 16, 17, 32] {
            let mut command = CommandLeases::default();
            for lease in handles[..count].iter().cycle().take(4096) {
                command.hold(lease);
            }
            assert_eq!(command.0.len(), count);
            assert!(handles[..count].iter().all(|v| Arc::strong_count(v) == 2));
        }
        assert!(handles.iter().all(|v| Arc::strong_count(v) == 1));
    }

    #[test]
    fn large_commands_preserve_recent_hits_and_older_owners() {
        let pool = Pool(Arc::new(Mutex::new((1..=64).collect())));
        let handles: Vec<_> = (0..64).map(|_| pool.one().unwrap()).collect();
        let mut command = CommandLeases::default();
        for lease in handles.iter().chain(handles[60..].iter().cycle().take(256)) {
            command.hold(lease);
        }
        assert_eq!(command.0.len(), 64);
        command.hold(&handles[0]);
        drop(handles);
        assert!(pool.one().is_err());
        drop(command);
        assert!(pool.reserve(64).is_ok());
    }

    // CPU-only. Alternate against the four-entry search, including allocation
    // and retirement. Exercise both small working sets and a stream of misses.
    #[test]
    #[ignore = "cargo test --release --offline --locked --lib bench_command_leases -- --ignored --nocapture"]
    fn bench_command_leases() {
        use std::hint::black_box;
        use std::time::Instant;
        const N: usize = 4096;
        const BATCHES: usize = 8;
        const TRIALS: usize = 129;
        let pool = Pool(Arc::new(Mutex::new((1..=N as u32).collect())));
        let handles: Vec<_> = (0..N).map(|_| pool.one().unwrap()).collect();
        for unique in [1, 4, 5, 8, 12, 16, 17, 24, 32, 33, 64, N] {
            let stream: Vec<_> = handles[..unique].iter().cycle().take(N).collect();
            let mut results = [Vec::new(), Vec::new()];
            for trial in 0..=TRIALS {
                for arm in [trial % 2, 1 - trial % 2] {
                    let start = Instant::now();
                    for _ in 0..BATCHES {
                        let mut held = CommandLeases::default();
                        if arm == 0 {
                            for &lease in black_box(&stream) {
                                if !held.0.iter().rev().take(4).any(|v| Arc::ptr_eq(v, lease)) {
                                    held.0.push(lease.clone());
                                }
                            }
                        } else {
                            for &lease in black_box(&stream) {
                                held.hold(lease);
                            }
                        }
                        assert_eq!(
                            black_box(&held.0).len(),
                            if unique > [4, CommandLeases::SMALL_SET][arm] {
                                N
                            } else {
                                unique
                            }
                        );
                    }
                    if trial > 0 {
                        results[arm].push(start.elapsed().as_nanos() as f64 / (BATCHES * N) as f64);
                    }
                }
            }
            let [before, after] = results.map(|mut times| {
                times.sort_by(f64::total_cmp);
                times[TRIALS / 2]
            });
            println!(
                "{unique}/{N} unique, median ns/bind baseline={before:.2} candidate={after:.2}"
            );
        }
    }
}
