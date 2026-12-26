// SPDX-License-Identifier: LGPL-3.0-or-later
//! MTLHeap, which the runtime leaves to its consumer: a block of memory, and where its resources lie in it.

use std::collections::BTreeMap;
use std::ptr::{null_mut, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use metal2vulkan_runtime as rt;

use crate::{call, give, take, texture, Backing, Buffer, Device, Indices};

pub struct Heap(Arc<Inner>);

pub(crate) struct Inner {
    device: rt::Device,
    textures: Arc<Indices>,
    block: rt::Block,
    contents: Option<NonNull<u8>>,
    size: u64,
    private: bool,
    placement: bool,
    places: Mutex<Places>,
}

// SAFETY: `contents` is the block's mapping, which lives as long as the block.
unsafe impl Send for Inner {}
unsafe impl Sync for Inner {}

/// An automatic heap's taken ranges (offset to length), and what both kinds count as used.
#[derive(Default)]
struct Places {
    taken: BTreeMap<u64, u64>,
    used: u64,
}

impl Places {
    fn free_runs(&self, size: u64) -> impl Iterator<Item = (u64, u64)> + '_ {
        let ends = std::iter::once(0).chain(self.taken.iter().map(|(at, len)| at + len));
        let starts = self.taken.keys().copied().chain(std::iter::once(size));
        ends.zip(starts)
    }

    fn first_fit(&self, size: u64, len: u64, align: u64) -> Option<u64> {
        self.free_runs(size).find_map(|(from, to)| {
            let at = from.checked_next_multiple_of(align)?;
            (at.checked_add(len)? <= to).then_some(at)
        })
    }
}

impl Inner {
    fn places(&self) -> MutexGuard<'_, Places> {
        self.places.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn range(&self) -> rt::HeapRange {
        rt::HeapRange { block: self.block.id, offset: 0, len: self.size }
    }
}

/// A resource's place in a heap: it holds the heap's memory, and in an automatic heap its range until it goes or is made aliasable.
pub(crate) struct Lease {
    heap: Arc<Inner>,
    offset: u64,
    len: u64,
    released: AtomicBool,
}

impl Lease {
    /// The place for `len` bytes: `offset` in a placement heap, the first free one in an automatic heap (`offset` u64::MAX).
    fn new(heap: &Arc<Inner>, len: u64, align: u64, offset: u64) -> Result<Lease, String> {
        let automatic = offset == u64::MAX;
        if automatic == heap.placement {
            return Err(if automatic { "a placement heap takes an offset" } else { "an automatic heap takes no offset" }.into());
        }
        let mut places = heap.places();
        let at = if automatic {
            let at = places.first_fit(heap.size, len, align).ok_or_else(|| format!("no room for {len} bytes in the heap"))?;
            places.taken.insert(at, len);
            places.used += len;
            at
        } else {
            if offset % align != 0 || offset.checked_add(len).is_none_or(|end| end > heap.size) {
                return Err(format!("{len} bytes at offset {offset} do not fit the heap or its alignment of {align}"));
            }
            offset
        };
        Ok(Lease { heap: heap.clone(), offset: at, len, released: AtomicBool::new(false) })
    }

    fn release(&self) {
        if self.released.swap(true, Ordering::AcqRel) || self.heap.placement {
            return;
        }
        let mut places = self.heap.places();
        places.taken.remove(&self.offset);
        places.used -= self.len;
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.release()
    }
}

/// storage: RN_RT_SHARED or RN_RT_PRIVATE.
#[no_mangle]
pub unsafe extern "C" fn rn_rt_heap_new(d: *mut Device, size: u64, storage: u32, placement: i32) -> *mut Heap {
    call(null_mut(), || {
        let d = &*d;
        let (class, private) = match storage {
            0 => (rt::MemoryClass::Shared, false),
            2 => (rt::MemoryClass::Private, true),
            s => return Err(format!("a heap of MTLStorageMode {s}")),
        };
        if size == 0 {
            return Err("an empty heap".into());
        }
        let block = d.device.take_block(class, size).map_err(|e| e.to_string())?;
        let contents = if private { None } else { block.contents };
        Ok(give(Heap(Arc::new(Inner {
            device: d.device.clone(),
            textures: d.textures.clone(),
            block,
            contents,
            size,
            private,
            placement: placement != 0,
            places: Mutex::default(),
        }))))
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_heap_free(h: *mut Heap) {
    take(h)
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_heap_used_size(h: *const Heap) -> u64 {
    (*h).0.places().used
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_heap_max_available(h: *const Heap, alignment: u64) -> u64 {
    let heap = &(*h).0;
    if heap.placement {
        return 0; // as Metal answers: the caller keeps the places
    }
    let align = alignment.max(1);
    let places = heap.places();
    let free = places.free_runs(heap.size).map(|(from, to)| to.saturating_sub(from.checked_next_multiple_of(align).unwrap_or(to))).max();
    free.unwrap_or(0)
}

/// offset: u64::MAX in an automatic heap.
#[no_mangle]
pub unsafe extern "C" fn rn_rt_heap_buffer_new(h: *mut Heap, length: u64, offset: u64) -> *mut Buffer {
    call(null_mut(), || {
        let heap = &(*h).0;
        let needs = heap.device.heap_buffer_size_and_align(length, 0);
        let lease = Lease::new(heap, needs.size.max(1), needs.align, offset)?;
        let buffer = heap.device.new_heap_buffer(heap.range(), lease.offset, length).map_err(|e| e.to_string())?;
        // SAFETY: the lease's range lies in the block's mapping.
        let contents = heap.contents.map_or(null_mut(), |c| unsafe { c.as_ptr().add(lease.offset as usize) });
        Ok(give(Buffer { buffer, contents, _bytes: Backing::Heap(lease), _copy: None }))
    })
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_heap_texture_new(h: *mut Heap, descriptor: *const texture::Descriptor, offset: u64) -> *mut texture::Texture {
    call(null_mut(), || {
        let heap = &(*h).0;
        let descriptor = (*descriptor).to_rt()?;
        if (descriptor.storage_mode == rt::StorageMode::Private) != heap.private && descriptor.storage_mode != rt::StorageMode::Memoryless {
            return Err("a texture of another storage mode than its heap".into());
        }
        let needs = heap.device.heap_texture_size_and_align(&descriptor).map_err(|e| e.to_string())?;
        let lease = Lease::new(heap, needs.size, needs.align, offset)?;
        let (at, range) = (lease.offset, heap.range());
        texture::made(&heap.device, &heap.textures, Some(lease), |index| heap.device.new_heap_texture(&descriptor, index, range, at))
    })
}

/// Null where the buffer is not in a heap.
unsafe fn lease<'a>(b: *const Buffer) -> Option<&'a Lease> {
    match &(*b)._bytes {
        Backing::Heap(lease) => Some(lease),
        Backing::Block(_) => None,
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_buffer_heap_offset(b: *const Buffer) -> u64 {
    lease(b).map_or(0, |l| l.offset)
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_buffer_make_aliasable(b: *mut Buffer) {
    if let Some(l) = lease(b) {
        l.release()
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_texture_heap_offset(t: *const texture::Texture) -> u64 {
    (*t).heap_lease().map_or(0, |l| l.offset)
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_texture_make_aliasable(t: *mut texture::Texture) {
    if let Some(l) = (*t).heap_lease() {
        l.release()
    }
}

impl Heap {
    pub(crate) fn block(&self) -> rt::BlockId {
        self.0.block.id
    }
}

#[no_mangle]
pub unsafe extern "C" fn rn_rt_buffer_size_and_align(d: *mut Device, length: u64, size: *mut u64, align: *mut u64) {
    let a = (*d).device.heap_buffer_size_and_align(length, 0);
    (*size, *align) = (a.size, a.align);
}
