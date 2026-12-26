// SPDX-License-Identifier: GPL-2.0-or-later
//! Free memory, handed out by the buddy system of which-page-next.

use which_page_next::buddy::Buddy;
use which_page_next::memory_map::MemoryMap;
use which_page_next::{DirectMap, PAGE_SIZE, PageAllocator};

use crate::boot_info::BootInfo;

pub struct Memory {
    buddy: Buddy,
    direct_map: DirectMap,
}

impl Memory {
    /// Takes over all Usable regions.
    ///
    /// # Safety
    /// Nobody else uses a page of them, now or later, except through this.
    pub unsafe fn start(info: &'static BootInfo) -> Memory {
        let direct_map = DirectMap {
            offset: info.hhdm_offset,
        };
        let map = MemoryMap::from_bytes(info.memory_map(), info.memmap_stride as usize);
        // SAFETY: the loader maps all regions the allocator may use at this offset, and so do the
        // kernel's own page tables. The caller promises the rest.
        let buddy = unsafe { Buddy::start(&map.expect("the memory map"), direct_map) };
        let buddy = buddy.expect("no room for the bookkeeping of the allocator");
        println!(
            "MEMORY free={} total={} bookkeeping={}",
            buddy.free_pages(),
            buddy.total_pages(),
            buddy.bookkeeping_pages()
        );
        Memory { buddy, direct_map }
    }

    /// Physical address of so many pages in a row, a power of two up to 512. It is a multiple of
    /// their size. They are filled with zeros.
    pub fn take(&mut self, pages: u64) -> u64 {
        let range = self.buddy.alloc(pages, pages).expect("free memory");
        let start = self.direct_map.pointer(range.first);
        // SAFETY: the pages are in the direct map, and belong to the caller of this from now on.
        unsafe { start.write_bytes(0, (range.count * PAGE_SIZE) as usize) };
        range.first * PAGE_SIZE
    }
}
