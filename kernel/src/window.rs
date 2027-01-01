// SPDX-License-Identifier: GPL-2.0-or-later
//! How the kernel writes to what a wrong pointer must not change: its page tables, the interrupt
//! table, the segment table and the task state segment.
//!
//! In the kernel's own page tables all of them are read-only, at their own address and in the direct
//! map. The window is one more range of addresses. Only their frames are mapped there, for writing:
//! a frame is at `START` + physical address.
//!
//! The other way is to turn `CR0.WP` off for the time of a write. It needs no second mapping, so
//! outside of that time no address leads there. The window was chosen for two reasons:
//! - With WP off every read-only page can be written, the code too, by all that runs in that time:
//!   the allocator that is asked for a frame, the handler of an exception. The window gives no right
//!   to any other page.
//! - With WP off each change needs two more writes to `CR0`, and the CPU finishes everything before
//!   it goes on after each of them.
//!
//! The price: a wrong pointer that happens to lead into the window is not stopped (the access
//! `window_write`), and the window needs page tables of its own.
//!
//! The choice is made in this file. With the feature `write-protect-off` the page tables are written
//! the other way, in the direct map, to compare the times. All else stays as it is: the window is
//! still there, and the tables of the CPU are written through it.

use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

use page_table_protection::DirectMap;

use crate::boot_info::BootInfo;
use crate::cpu;

/// Whether page tables are written the other way.
pub const WRITE_PROTECT_OFF: bool = cfg!(feature = "write-protect-off");

/// 64 TiB behind the usual start of the direct map.
pub const START: u64 = 0xffff_c000_0000_0000;

/// What to add to an address in the kernel image to get to the same byte in the window. 0 as long as
/// the page tables of the loader are in use: they have no window, and the image can be written at
/// its own address.
static DISTANCE: AtomicU64 = AtomicU64::new(0);

/// From now on the window is used. The kernel's own page tables are loaded.
pub fn open(info: &BootInfo) {
    let base = info.kernel_virt_base;
    DISTANCE.store((START + info.physical(base)).wrapping_sub(base), Relaxed);
}

/// The address at which a byte of the interrupt table, the segment table or the task state segment
/// can be written.
pub fn writable_address(address: u64) -> u64 {
    address.wrapping_add(DISTANCE.load(Relaxed))
}

/// The same word of the interrupt table, the segment table or the task state segment, where it can
/// be written.
pub fn writable<T>(word: &'static T) -> &'static T {
    let address = writable_address(core::ptr::from_ref(word).expose_provenance() as u64);
    // SAFETY: the same memory as `word`. The callers have atomic words only, so nothing relies on it
    // staying the same.
    unsafe { &*core::ptr::with_exposed_provenance(address as usize) }
}

/// Where the page tables are read and written.
pub fn page_tables(info: &BootInfo) -> DirectMap {
    let offset = if WRITE_PROTECT_OFF {
        info.hhdm_offset
    } else {
        START
    };
    DirectMap { offset }
}

/// Every change of the page tables in use is made in here. With the window there is nothing to do
/// before and after it.
pub fn change<R>(write: impl FnOnce() -> R) -> R {
    if WRITE_PROTECT_OFF {
        cpu::set_write_protect(false);
    }
    let result = write();
    if WRITE_PROTECT_OFF {
        cpu::set_write_protect(true);
    }
    result
}
