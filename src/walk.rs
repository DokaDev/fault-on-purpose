// SPDX-License-Identifier: GPL-2.0-or-later
//! Follows an address through the tables as the CPU does, without changing anything.

use crate::entry::{Entry, Kind, Slot};
use crate::{DirectMap, Level, PageSize, PhysAddr, Rights, VirtAddr};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mapping {
    /// The start of the page, not the address that `virt` leads to.
    pub frame: PhysAddr,
    pub size: PageSize,
    /// Over all levels: an upper entry can take a right away.
    pub rights: Rights,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Walk {
    Page(Mapping),
    /// The entry in the table of this level is not present.
    NotPresent(Level),
    /// The entry in the table of this level has a reserved bit set. The CPU faults on it.
    ReservedBit(Level),
    /// A 1 GiB page. Never made here, but other tables and raw entries can have one.
    GiantPage,
}

/// Also for tables that somebody else built. Bit 63 counts as "no execute", which needs `EFER.NXE`.
///
/// # Safety
/// `root` is the start of a PML4. It and all tables it leads to can be read at `memory` and are not
/// changed meanwhile, except for the accessed and dirty bits. `physical_bits` is what the CPU
/// reports, 32 to 52.
pub unsafe fn walk(root: PhysAddr, memory: DirectMap, physical_bits: u32, virt: VirtAddr) -> Walk {
    let mut table = root;
    let mut level = Level::Pml4;
    let mut write = true;
    let mut execute = true;
    loop {
        // SAFETY: the root, or a table that a present entry leads to.
        let entry: Entry = unsafe { Slot::of(table, level, virt).read(memory) };
        let own = entry.rights();
        write &= own.write;
        execute &= own.execute;
        match entry.kind(level, physical_bits) {
            Kind::NotPresent => return Walk::NotPresent(level),
            Kind::ReservedBit => return Walk::ReservedBit(level),
            Kind::Table(next, below) => (table, level) = (next, below),
            Kind::Page => {
                let size = match level {
                    Level::Pt => PageSize::Small,
                    Level::Pd => PageSize::Large,
                    Level::Pdpt | Level::Pml4 => return Walk::GiantPage,
                };
                return Walk::Page(Mapping {
                    frame: entry.frame(size),
                    size,
                    rights: Rights {
                        write,
                        execute,
                        global: own.global,
                    },
                });
            }
        }
    }
}
