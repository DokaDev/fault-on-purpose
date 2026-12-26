// SPDX-License-Identifier: GPL-2.0-or-later
//! The bits of an entry.

use crate::{DirectMap, PageSize, PhysAddr, Rights, VirtAddr};

pub const ENTRIES: usize = 512;

const PRESENT: u64 = 1 << 0;
const WRITE: u64 = 1 << 1;
/// In a PDPT or PD entry: maps a page. In a PT entry the same bit is `SMALL_PAT`.
const LARGE: u64 = 1 << 7;
const SMALL_PAT: u64 = 1 << 7;
const GLOBAL: u64 = 1 << 8;
/// In an entry that maps a 2 MiB page. In others the bit belongs to the address.
const LARGE_PAT: u64 = 1 << 12;
const NO_EXECUTE: u64 = 1 << 63;

/// Bits 51 to 12.
const ADDRESS: u64 = bits(12, 51);

const fn bits(first: u32, last: u32) -> u64 {
    u64::MAX >> (63 - last) & u64::MAX << first
}

/// Named after the table that holds the entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Page table: 4 KiB for each entry.
    Pt = 1,
    /// Page directory: 2 MiB for each entry.
    Pd = 2,
    /// Page directory pointer table: 1 GiB for each entry.
    Pdpt = 3,
    /// The root: 512 GiB for each entry.
    Pml4 = 4,
}

impl Level {
    pub(crate) const UPWARDS: [Self; 4] = [Self::Pt, Self::Pd, Self::Pdpt, Self::Pml4];

    /// The level whose entries map pages of this size.
    pub(crate) fn of(size: PageSize) -> Self {
        match size {
            PageSize::Small => Self::Pt,
            PageSize::Large => Self::Pd,
        }
    }
}

/// The place of an entry in memory.
#[derive(Clone, Copy)]
pub struct Slot {
    table: PhysAddr,
    index: usize,
}

impl Slot {
    pub fn nth(table: PhysAddr, index: usize) -> Self {
        Self { table, index }
    }

    /// The entry for `virt` in a table of this level.
    pub fn of(table: PhysAddr, level: Level, virt: VirtAddr) -> Self {
        let index = virt.get() >> (3 + 9 * level as u32);
        Self::nth(table, index as usize % ENTRIES)
    }

    /// Volatile, because the CPU sets the accessed and dirty bits on its own.
    ///
    /// # Safety
    /// The table can be read at `memory`.
    pub unsafe fn read(self, memory: DirectMap) -> Entry {
        let table = memory.pointer(self.table).cast::<u64>();
        // SAFETY: the index is below 512, and the caller promises the rest.
        Entry(unsafe { table.add(self.index).read_volatile() })
    }

    /// One write of 8 bytes, so the CPU sees the old entry or the new one. Volatile writes keep
    /// their order: a table is filled before an entry leads to it.
    ///
    /// # Safety
    /// The table can be written at `memory`, and nobody else uses its frame.
    pub unsafe fn write(self, memory: DirectMap, entry: Entry) {
        let table = memory.pointer(self.table).cast::<u64>();
        // SAFETY: the index is below 512, and the caller promises the rest.
        unsafe { table.add(self.index).write_volatile(entry.0) };
    }
}

/// What the CPU takes an entry for.
pub enum Kind {
    NotPresent,
    ReservedBit,
    /// Leads to a table of this level.
    Table(PhysAddr, Level),
    Page,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Entry(pub u64);

impl Entry {
    pub const NONE: Self = Self(0);

    /// Allows everything, so that the last entry alone decides what a page allows. U/S stays 0.
    pub fn table(table: PhysAddr) -> Self {
        Self(table.get() | WRITE | PRESENT)
    }

    pub fn page(frame: PhysAddr, size: PageSize, rights: Rights) -> Self {
        let large = match size {
            PageSize::Small => 0,
            PageSize::Large => LARGE,
        };
        Self(frame.get() | large | PRESENT).with_rights(rights)
    }

    /// Bit 63 counts as allowed, which needs `EFER.NXE`.
    pub fn kind(self, level: Level, physical_bits: u32) -> Kind {
        if self.0 & PRESENT == 0 {
            return Kind::NotPresent;
        }
        let is_page = match level {
            Level::Pt => true,
            Level::Pd | Level::Pdpt => self.0 & LARGE != 0,
            Level::Pml4 => false,
        };
        let reserved = match level {
            // Bit 8 only on AMD, but it has no use on Intel either.
            Level::Pml4 => bits(7, 8),
            Level::Pdpt if is_page => bits(13, 29),
            Level::Pd if is_page => bits(13, 20),
            _ => 0,
        };
        // Not `bits`: with 52 address bits there is none.
        let too_large = (1 << 52) - (1 << physical_bits);
        if self.0 & (reserved | too_large) != 0 {
            return Kind::ReservedBit;
        }
        let table = PhysAddr::new(self.0 & ADDRESS);
        match level {
            _ if is_page => Kind::Page,
            Level::Pml4 => Kind::Table(table, Level::Pdpt),
            Level::Pdpt => Kind::Table(table, Level::Pd),
            Level::Pd | Level::Pt => Kind::Table(table, Level::Pt),
        }
    }

    pub fn is_present(self) -> bool {
        self.0 & PRESENT != 0
    }

    /// The start of the page.
    pub fn frame(self, size: PageSize) -> PhysAddr {
        PhysAddr::new(self.0 & Self::frame_bits(size))
    }

    /// Without the bits below the page size: in a 2 MiB entry bit 12 is `LARGE_PAT`.
    fn frame_bits(size: PageSize) -> u64 {
        ADDRESS & !(size.bytes() - 1)
    }

    pub fn with_frame(self, frame: PhysAddr, size: PageSize) -> Self {
        Self(self.0 & !Self::frame_bits(size) | frame.get())
    }

    pub fn rights(self) -> Rights {
        Rights {
            write: self.0 & WRITE != 0,
            execute: self.0 & NO_EXECUTE == 0,
            global: self.0 & GLOBAL != 0,
        }
    }

    pub fn with_rights(self, rights: Rights) -> Self {
        self.with(WRITE, rights.write)
            .with(NO_EXECUTE, !rights.execute)
            .with(GLOBAL, rights.global)
    }

    /// `with_rights` for an entry that leads to a table. It has no global bit; in a PML4 entry
    /// that bit is reserved.
    pub fn with_upper_rights(self, write: bool, execute: bool) -> Self {
        self.with(WRITE, write).with(NO_EXECUTE, !execute)
    }

    fn with(self, bit: u64, on: bool) -> Self {
        Self(if on { self.0 | bit } else { self.0 & !bit })
    }

    /// For the entry of a 2 MiB page: the entry of the 4 KiB page `index` in it. All other bits
    /// are kept, only PAT is at another place.
    pub fn small_part(self, index: usize) -> Self {
        let frame = self.frame(PageSize::Large).get() + index as u64 * PageSize::Small.bytes();
        let kept = self.0 & !(Self::frame_bits(PageSize::Large) | LARGE | LARGE_PAT);
        Self(kept | frame).with(SMALL_PAT, self.0 & LARGE_PAT != 0)
    }
}
