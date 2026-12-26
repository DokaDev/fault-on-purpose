// SPDX-License-Identifier: GPL-2.0-or-later
//! Finds the addresses that depend on the machine and on the page tables in use.

use core::ops::Range;

use crate::boot_info::{BootInfo, USABLE};
use crate::cpu;

const PAGE: u64 = 4096;

const PRESENT: u64 = 1 << 0;
const LARGE: u64 = 1 << 7;
const ADDRESS: u64 = 0x000f_ffff_ffff_f000;

pub struct Places {
    /// The UEFI system table. The firmware used it at its physical address.
    pub firmware: u64,
    /// The first page in the lower half that leads anywhere, 0 if none does.
    pub low_page: u64,
    /// A physical address that is not in the direct map.
    pub hole: u64,
    /// Addresses of three free pages in a row, in the direct map.
    pub direct_pages: [u64; 3],
    /// Physical address of the second byte of an entry in the top page table. The entry is 0, and
    /// stays not present whatever this byte is.
    pub unused_entry: u64,
}

impl Places {
    pub fn find(info: &'static BootInfo) -> Places {
        let top = cpu::top_table();
        let tables = Tables {
            direct_map: info.hhdm_offset,
        };
        let unused = (0..512).find(|index| tables.entry(top, *index) == 0);
        Places {
            firmware: info.efi_system_table,
            low_page: tables.first_page(top, 39, 0..256).unwrap_or(0),
            hole: hole(info).expect("the direct map has no hole"),
            direct_pages: free_pages(info).expect("no three free pages"),
            unused_entry: top + unused.expect("no unused entry in the top page table") * 8 + 1,
        }
    }
}

struct Tables {
    direct_map: u64,
}

impl Tables {
    fn entry(&self, table: u64, index: u64) -> u64 {
        let address = self.direct_map + table + index * 8;
        // SAFETY: all page tables are in the direct map, and only the CPU writes to them.
        unsafe { (address as *const u64).read_volatile() }
    }

    /// The lowest address that these entries of a table map, counted from the first address of the
    /// table. `shift` is the number of address bits below the index.
    fn first_page(&self, table: u64, shift: u32, mut entries: Range<u64>) -> Option<u64> {
        entries.find_map(|index| {
            let entry = self.entry(table, index);
            if entry & PRESENT == 0 {
                return None;
            }
            let below = if shift == 12 || entry & LARGE != 0 {
                0
            } else {
                self.first_page(entry & ADDRESS, shift - 9, 0..512)?
            };
            Some((index << shift) + below)
        })
    }
}

/// The first page after a region of the direct map that belongs to no other one, nor to the
/// framebuffer.
fn hole(info: &'static BootInfo) -> Option<u64> {
    let mapped = |address: u64| {
        let framebuffer = info.fb_addr / PAGE * PAGE..info.fb_addr + info.fb_size;
        framebuffer.contains(&address)
            || info.regions().any(|region| {
                region.in_direct_map()
                    && (region.base..region.base + region.length).contains(&address)
            })
    };
    info.regions()
        .filter(|region| region.in_direct_map())
        .map(|region| region.base + region.length)
        .find(|end| !mapped(*end))
}

/// Zeroed. From the largest region, so not from the first MiB, where the firmware may have left something.
fn free_pages(info: &'static BootInfo) -> Option<[u64; 3]> {
    let region = info
        .regions()
        .filter(|region| region.kind == USABLE)
        .max_by_key(|region| region.length)?;
    let page = info.hhdm_offset + region.base;
    if region.length < 3 * PAGE {
        return None;
    }
    // SAFETY: free memory in the direct map, and this is the only place that takes any.
    unsafe { (page as *mut u8).write_bytes(0, 3 * PAGE as usize) };
    Some([page, page + PAGE, page + 2 * PAGE])
}
