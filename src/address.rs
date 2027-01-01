// SPDX-License-Identifier: GPL-2.0-or-later
//! Physical and virtual addresses are different types, so mixing them up does not compile:
//!
//! ```
//! use page_table_protection::{DirectMap, PhysAddr};
//! DirectMap { offset: 0 }.pointer(PhysAddr::new(0x1000));
//! ```
//! ```compile_fail
//! use page_table_protection::{DirectMap, VirtAddr};
//! DirectMap { offset: 0 }.pointer(VirtAddr::new(0x1000).unwrap());
//! ```

use crate::PageSize;

/// Any number. How many bits are allowed depends on the CPU, so [`crate::PageTables`] checks it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PhysAddr(u64);

impl PhysAddr {
    pub const fn new(address: u64) -> Self {
        Self(address)
    }

    pub const fn get(self) -> u64 {
        self.0
    }

    pub(crate) fn is_start_of(self, size: PageSize) -> bool {
        self.0.is_multiple_of(size.bytes())
    }
}

/// Always canonical: bits 63 to 47 are equal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VirtAddr(u64);

impl VirtAddr {
    /// `None` if the address is not canonical.
    pub const fn new(address: u64) -> Option<Self> {
        match address >> 47 {
            0 | 0x1_ffff => Some(Self(address)),
            _ => None,
        }
    }

    pub const fn get(self) -> u64 {
        self.0
    }

    pub(crate) fn is_start_of(self, size: PageSize) -> bool {
        self.0.is_multiple_of(size.bytes())
    }
}

/// Where physical memory is visible: virtual address = physical address + offset.
#[derive(Clone, Copy, Debug)]
pub struct DirectMap {
    pub offset: u64,
}

impl DirectMap {
    /// Wraps around at 2^64, so the offset can also be "negative".
    pub fn pointer(self, address: PhysAddr) -> *mut u8 {
        let address = address.0.wrapping_add(self.offset);
        core::ptr::with_exposed_provenance_mut(address as usize)
    }
}
