// SPDX-License-Identifier: GPL-2.0-or-later
//! Addresses, and the start of an empty tree.

use fault_on_purpose::{Error, PageTables, VirtAddr};

use crate::machine::{LEVELS, Machine, virt};
use crate::memory::Pool;
use crate::slow_walk::Found;

#[test]
fn only_canonical_addresses() {
    let last_low = 0x0000_7fff_ffff_ffff;
    let first_high = 0xffff_8000_0000_0000;
    for address in [0, 1, last_low, first_high, u64::MAX] {
        assert_eq!(VirtAddr::new(address).map(VirtAddr::get), Some(address));
    }
    for address in [last_low + 1, first_high - 1, 1 << 63, u64::MAX >> 1] {
        assert_eq!(VirtAddr::new(address), None, "{address:x}");
    }
    // One of bits 63 to 47 differs from the others.
    for bit in 47..64 {
        assert_eq!(VirtAddr::new(1 << bit), None);
        assert_eq!(VirtAddr::new(!(1 << bit)), None);
    }
}

#[test]
fn physical_bits_and_the_root() {
    let mut pool = Pool::new(0, 1, 0);
    let memory = pool.memory.direct_map();
    for physical_bits in [0, 31, 53, 64, u32::MAX] {
        // SAFETY: the pool hands out frames of its own memory only.
        let tables = unsafe { PageTables::new(memory, physical_bits, &mut pool) };
        assert_eq!(tables.err(), Some(Error::BadPhysicalBits));
        assert_eq!(pool.free(), 1);
    }
    // SAFETY: as above.
    let tables = unsafe { PageTables::new(memory, 32, &mut pool) }.unwrap();
    assert_eq!((tables.table_frames(), tables.root().get()), (1, 0));
    // SAFETY: as above.
    let second = unsafe { PageTables::new(memory, 32, &mut pool) };
    assert_eq!(second.err(), Some(Error::NoFrame));
}

#[test]
fn nothing_is_mapped_at_first() {
    let machine = Machine::new(0x10_0000, 1, 40, 0);
    for address in [0, 0x7fff_ffff_ffff, 0xffff_8000_0000_0000, u64::MAX] {
        assert_eq!(machine.slow_walk(address), Found::NotPresent(4));
        machine.check(address);
        assert_eq!(machine.tables.raw_entry(virt(address), LEVELS[0]), Ok(0));
    }
    machine.check_tree();
}
