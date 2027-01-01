// SPDX-License-Identifier: GPL-2.0-or-later
//! Host memory in the place of physical memory, and the frames in it.

use std::alloc::{Layout, alloc, dealloc, handle_alloc_error};
use std::collections::BTreeSet;

use page_table_protection::{DirectMap, Frames, PhysAddr};

use crate::rng::Rng;

pub const FRAME: u64 = 4096;

/// Fills every frame that is not handed out. Read as an entry it is present and leads to a place
/// outside the memory, so a walk through a frame that is not a table is noticed.
const GARBAGE: u64 = 0xdead_b003;

/// Physical memory from `base` on.
pub struct Memory {
    host: *mut u64,
    layout: Layout,
    base: u64,
}

impl Memory {
    fn new(base: u64, frames: u64) -> Self {
        let layout = Layout::from_size_align((frames * FRAME) as usize, FRAME as usize).unwrap();
        assert!(frames > 0);
        // SAFETY: the size is not 0.
        let host = unsafe { alloc(layout) }.cast::<u64>();
        if host.is_null() {
            handle_alloc_error(layout);
        }
        for index in 0..layout.size() / 8 {
            // SAFETY: inside the memory allocated above.
            unsafe { host.add(index).write(GARBAGE) };
        }
        Self { host, layout, base }
    }

    pub fn direct_map(&self) -> DirectMap {
        let address = self.host.expose_provenance() as u64;
        DirectMap {
            offset: address.wrapping_sub(self.base),
        }
    }

    fn place(&self, address: u64) -> Option<*mut u64> {
        assert!(address.is_multiple_of(8));
        let offset = address.checked_sub(self.base)?;
        // SAFETY: checked to be inside the memory.
        (offset < self.layout.size() as u64)
            .then(|| unsafe { self.host.add((offset / 8) as usize) })
    }

    /// 8 bytes at a physical address, `None` where there is no memory. Volatile, because the
    /// library writes to the same place through a pointer of its own.
    pub fn read(&self, address: u64) -> Option<u64> {
        // SAFETY: inside the memory, all of which was written in `new`.
        self.place(address)
            .map(|place| unsafe { place.read_volatile() })
    }

    pub fn write(&self, address: u64, value: u64) {
        let place = self.place(address).unwrap();
        // SAFETY: inside the memory, and no reference to it exists.
        unsafe { place.write_volatile(value) };
    }

    pub fn content(&self) -> Vec<u64> {
        (0..self.layout.size() as u64 / 8)
            .map(|index| self.read(self.base + index * 8).unwrap())
            .collect()
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        // SAFETY: allocated in `new` with the same layout.
        unsafe { dealloc(self.host.cast(), self.layout) };
    }
}

/// Hands out the frames of the memory in random order and complains about every wrong use.
pub struct Pool {
    pub memory: Memory,
    free: Vec<u64>,
    pub out: BTreeSet<u64>,
    rng: Rng,
}

impl Pool {
    pub fn new(base: u64, frames: u64, seed: u64) -> Self {
        Self {
            memory: Memory::new(base, frames),
            free: (0..frames).map(|index| base + index * FRAME).collect(),
            out: BTreeSet::new(),
            rng: Rng(seed),
        }
    }

    pub fn free(&self) -> usize {
        self.free.len()
    }
}

// SAFETY: every frame is inside the memory and is handed out once until it comes back.
unsafe impl Frames for Pool {
    fn take(&mut self) -> Option<PhysAddr> {
        if self.free.is_empty() {
            return None;
        }
        let choice = self.rng.below(self.free.len() as u64) as usize;
        let frame = self.free.swap_remove(choice);
        for address in (frame..frame + FRAME).step_by(8) {
            let found = self.memory.read(address);
            assert_eq!(found, Some(GARBAGE), "a free frame was written to");
        }
        self.out.insert(frame);
        Some(PhysAddr::new(frame))
    }

    fn give_back(&mut self, frame: PhysAddr) {
        let frame = frame.get();
        assert!(self.out.remove(&frame), "{frame:x} was not handed out");
        for address in (frame..frame + FRAME).step_by(8) {
            self.memory.write(address, GARBAGE);
        }
        self.free.push(frame);
    }
}
