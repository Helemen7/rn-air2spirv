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
}
