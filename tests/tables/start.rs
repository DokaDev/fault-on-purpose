// SPDX-License-Identifier: GPL-2.0-or-later
//! Addresses, and the start of an empty tree.

use std::mem;

use page_table_protection::{Error, PageSize, PageTables, Rights, VirtAddr};

use crate::machine::{LEVELS, Machine, virt};
use crate::memory::Pool;
use crate::model::Request;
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

/// The frames are copied to another place in the host, so the old place shows every write that still
/// goes there, and the walks differ after every read.
#[test]
fn tables_reached_at_another_address() {
    const PAGE: u64 = 0xffff_ffff_8000_0000;
    let (base, frames) = (0x10_0000, 16);
    let rights = Rights {
        write: true,
        execute: false,
        global: false,
    };
    let map = |address| Request::Map(address, 0x1000, PageSize::Small, rights);
    let mut machine = Machine::new(base, frames, 40, 0);
    assert!(machine.request(map(PAGE), &[]));

    let mut old = Pool::new(base, frames, 0).memory;
    for (index, word) in machine.pool.memory.content().into_iter().enumerate() {
        old.write(base + index as u64 * 8, word);
    }
    mem::swap(&mut machine.pool.memory, &mut old);
    let memory = machine.pool.memory.direct_map();
    // SAFETY: the pool hands out frames of this memory from now on, and the old ones were copied.
    unsafe { machine.tables.reach_tables_at(memory) };

    let before = old.content();
    assert!(machine.request(map(0x1000), &[PAGE]));
    assert!(machine.request(Request::Unmap(PAGE, PageSize::Small), &[PAGE]));
    for address in [0x1000, PAGE] {
        machine.check(address);
    }
    machine.check_tree();
    assert!(old.content() == before, "written at the old address");
}
