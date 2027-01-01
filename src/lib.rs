// SPDX-License-Identifier: GPL-2.0-or-later
//! Builds and changes page tables for x86_64: 4 levels, pages of 4 KiB and 2 MiB, kernel only.
//!
//! Nothing here executes a privileged instruction. [`PageTables`] writes entries into memory and
//! says with [`Flush`] what the CPU has to be told; loading the tables and flushing is left to the
//! caller. So all of it also runs in an ordinary program.
//!
//! The rules of the CPU behind it: docs/cpu-rules.md.
#![no_std]

mod address;
mod entry;
mod experiment;
mod tables;
mod walk;

pub use address::{DirectMap, PhysAddr, VirtAddr};
pub use entry::Level;
pub use tables::{DetachedTables, PageTables};
pub use walk::{Mapping, Walk, walk};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageSize {
    /// 4 KiB
    Small,
    /// 2 MiB
    Large,
}

impl PageSize {
    pub const fn bytes(self) -> u64 {
        match self {
            Self::Small => 1 << 12,
            Self::Large => 1 << 21,
        }
    }
}

/// What the kernel may do with a page. Reading is always allowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rights {
    pub write: bool,
    pub execute: bool,
    /// The translation survives a write to `CR3`. Needs `CR4.PGE`.
    pub global: bool,
}

/// What the CPU has to be told so that it does not go on with an old entry.
///
/// Also given when rights were only added. The manuals leave that flush to the kernel, but without
/// it an access that is allowed now can still fault once.
///
/// Dropping it without a word is a warning, also behind an `unwrap`:
/// ```
/// #![deny(unused_must_use)]
/// # use page_table_protection::{PageSize, PageTables, VirtAddr};
/// fn unmap(tables: &mut PageTables, page: VirtAddr) {
///     let (_frame, flush) = tables.unmap(page, PageSize::Small).unwrap();
///     flush.leave_old_translations();
/// }
/// ```
/// ```compile_fail
/// #![deny(unused_must_use)]
/// # use page_table_protection::{PageSize, PageTables, VirtAddr};
/// fn unmap(tables: &mut PageTables, page: VirtAddr) {
///     tables.unmap(page, PageSize::Small).unwrap();
/// }
/// ```
#[must_use = "the CPU may go on with the old entry: flush, or call `leave_old_translations`"]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flush {
    Nothing,
    /// `INVLPG` with this address. One is enough for a 2 MiB page too (Intel §5.10.4.2).
    Address(VirtAddr),
    /// All translations, the global ones and those of upper entries too: change `CR4.PGE`. A write
    /// to `CR3` is enough only if no page was ever global.
    Everything,
}

impl Flush {
    /// Does nothing. For the experiments that leave the CPU with the old entry on purpose.
    pub fn leave_old_translations(self) {}
}

/// Why a request was refused. Nothing has changed then, and frames taken for it went back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The virtual or the physical address is not a multiple of the page size.
    NotAligned,
    /// The physical address has more bits than the CPU supports.
    PhysicalTooLarge,
    AlreadyMapped,
    NotMapped,
    /// The address lies in a page larger than the one asked for.
    InsideLargePage,
    /// Asked for a 2 MiB page where a table for 4 KiB pages is. The table may be empty, then
    /// `PageTables::detach_empty_tables` removes it.
    SmallPages,
    /// An entry on the way has a reserved bit set, so the CPU does not use it either.
    ReservedBit,
    /// The entry maps a page and is not an upper level entry.
    NotUpper,
    /// No frame left for a table.
    NoFrame,
    /// A CPU has 32 to 52 bits of physical address.
    BadPhysicalBits,
}

/// Where the frames for the tables come from.
///
/// # Safety
/// A frame from `take` starts at a multiple of 4096, is within the physical address bits of the
/// CPU, can be read and written through the direct map, and is used by nobody else until
/// `give_back`.
pub unsafe trait Frames {
    /// 4 KiB. The content does not matter, it is overwritten before the CPU can see it.
    fn take(&mut self) -> Option<PhysAddr>;

    /// Gets only frames that came from `take`.
    fn give_back(&mut self, frame: PhysAddr);
}
