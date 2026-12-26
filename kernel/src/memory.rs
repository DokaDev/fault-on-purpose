// SPDX-License-Identifier: GPL-2.0-or-later
//! Free memory, handed out by the buddy system of which-page-next.

use core::slice;

use which_page_next::buddy::Buddy;
use which_page_next::memory_map::MemoryMap;
use which_page_next::{DirectMap, PAGE_SIZE, PageAllocator, PageRange};

use crate::boot_info::{BootInfo, LOADER, USABLE};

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

    /// Adds the memory of the loader to the free memory. Returns the number of pages.
    ///
    /// # Safety
    /// Nobody uses it any more: not the first stack, the page tables, the segment table, BootInfo or
    /// one of the memory maps. `info` is a copy that lies somewhere else.
    pub unsafe fn add_loader(&mut self, info: &'static BootInfo) -> u64 {
        let before = self.buddy.free_pages();
        for region in info.regions().filter(|region| region.kind == LOADER) {
            let pages = PageRange {
                first: region.base / PAGE_SIZE,
                count: region.length / PAGE_SIZE,
            };
            // SAFETY: the caller promises it.
            unsafe { self.buddy.add(pages) }.expect("a region of the memory map");
        }
        self.buddy.free_pages() - before
    }

    /// Whether all pages of the Usable regions and of the loader belong to the allocator now. It
    /// never hands out page 0.
    pub fn has_everything(&self, info: &'static BootInfo) -> bool {
        let pages: u64 = info
            .regions()
            .filter(|region| matches!(region.kind, USABLE | LOADER))
            .map(|region| region.length / PAGE_SIZE - u64::from(region.base == 0))
            .sum();
        self.buddy.total_pages() + self.buddy.bookkeeping_pages() == pages
    }

    /// Takes every free page, writes to all of them, then reads all of them, and gives them back.
    /// Returns their number. A page that somebody else still uses is changed by this, and one that
    /// two addresses lead to does not hold what was written first.
    pub fn use_every_page(&mut self) -> u64 {
        // One word for each block: its first page, and its order in the bits below the page number.
        // Most blocks have 512 pages. The smaller ones lie at the edges of regions.
        let free = self.buddy.free_pages();
        let blocks = free / 512 + 2048;
        let list_pages = (blocks * 8).div_ceil(PAGE_SIZE).next_power_of_two();
        let list = self.take(list_pages);
        // SAFETY: the pages were just taken. They are filled with zeros, and aligned for words.
        let list_words = unsafe {
            let start = self.direct_map.pointer(list / PAGE_SIZE).cast::<u64>();
            slice::from_raw_parts_mut(start, (list_pages * PAGE_SIZE / 8) as usize)
        };

        let mut count = 0;
        let mut pages = 0;
        for order in (0..=9).rev() {
            while let Ok(range) = self.buddy.alloc(1 << order, 1) {
                list_words[count] = range.first * PAGE_SIZE + order;
                count += 1;
                pages += range.count;
            }
        }
        assert!(self.buddy.free_pages() == 0, "free pages are left");
        let blocks = list_words[..count].iter().map(|word| PageRange {
            first: word / PAGE_SIZE,
            count: 1 << (word % PAGE_SIZE),
        });

        // Different in every word of the memory.
        let pattern = |address: u64| address ^ 0x5a5a_a5a5_5a5a_a5a5;
        let words = |range: PageRange| {
            let start = range.first * PAGE_SIZE;
            (start..start + range.count * PAGE_SIZE).step_by(8)
        };
        let pointer = |address| (self.direct_map.offset + address) as *mut u64;
        for address in blocks.clone().flat_map(words) {
            // SAFETY: a word of a page that was taken above, in the direct map.
            unsafe { pointer(address).write_volatile(pattern(address)) };
        }
        for address in blocks.clone().flat_map(words) {
            // SAFETY: as above.
            let found = unsafe { pointer(address).read_volatile() };
            assert!(
                found == pattern(address),
                "{found:#x} at physical address {address:#x}"
            );
        }

        for range in blocks {
            // SAFETY: taken above, and not used after this.
            unsafe { self.buddy.free(range) }.expect("pages that were taken");
        }
        // SAFETY: as above; the list is not read again.
        unsafe { self.give_back(list, list_pages) };
        assert!(self.buddy.free_pages() == free, "pages were not given back");
        pages
    }

    /// Takes back what `take` returned for this number of pages.
    ///
    /// # Safety
    /// Nobody uses them any more, and the CPU holds no translation that leads there but those of the
    /// direct map.
    pub unsafe fn give_back(&mut self, start: u64, pages: u64) {
        let range = PageRange {
            first: start / PAGE_SIZE,
            count: pages,
        };
        // SAFETY: the caller promises it.
        unsafe { self.buddy.free(range) }.expect("pages that were taken");
    }
}
