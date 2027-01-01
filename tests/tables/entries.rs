// SPDX-License-Identifier: GPL-2.0-or-later
//! Single bits of entries, written raw: both walks agree about each of them, and a change of a page
//! leaves the others alone.

use page_table_protection::{Error, Flush, Level, PageSize, PhysAddr, Rights, Walk};

use crate::machine::{LEVELS, Machine, agree, virt};
use crate::model::Request;
use crate::slow_walk::{Entry, Found, decode};

const LARGE: u64 = 0xffff_ffff_8020_0000;
const PAGE: u64 = 0xffff_ffff_8040_0000;
const OTHER: u64 = 0x1000;

const RIGHTS: Rights = Rights {
    write: true,
    execute: true,
    global: false,
};

fn machine(physical_bits: u32) -> Machine {
    let mut machine = Machine::new(0x10_0000, 16, physical_bits, 0);
    for request in [
        Request::Map(LARGE, 0x4000_0000, PageSize::Large, RIGHTS),
        Request::Map(PAGE, 0x1000, PageSize::Small, RIGHTS),
        Request::Map(OTHER, 0x2000, PageSize::Small, RIGHTS),
    ] {
        assert!(machine.request(request, &[]));
    }
    machine
}

/// Writes an entry. Returns what the CPU has to be told.
fn put(machine: &mut Machine, address: u64, level: Level, value: u64) -> Flush {
    let address = virt(address);
    let old = machine.tables.raw_entry(address, level).unwrap();
    // SAFETY: the tests write only entries that lead to the same table as before, or to none.
    let written = unsafe { machine.tables.experiment_write_raw(address, level, value) };
    let (returned, flush) = written.unwrap();
    assert_eq!(returned, old);
    // The CPU keeps nothing from an entry that was not present or had a reserved bit set.
    let physical_bits = machine.model.physical_bits;
    let kept = match decode(old, level as u32, physical_bits) {
        Entry::NotPresent | Entry::Reserved(_) => false,
        Entry::Table(_) | Entry::Page(_) => old != value,
    };
    assert_eq!(flush != Flush::Nothing, kept, "{old:x} to {value:x}");
    assert_eq!(machine.tables.raw_entry(address, level), Ok(value));
    flush
}

/// Writes an entry, tells the CPU what the library says, and compares.
fn write(machine: &mut Machine, address: u64, level: Level, value: u64) {
    let probes = [address, LARGE, LARGE + 4096, PAGE, PAGE + 4096, OTHER];
    let touch = |machine: &mut Machine| {
        for probe in probes {
            machine.cpu.touch(&machine.pool.memory, probe);
        }
    };
    touch(machine);
    let flush = put(machine, address, level, value);
    touch(machine);
    machine.cpu.flush(&machine.pool.memory, flush);
    for probe in probes {
        let (walk, found) = (machine.tables.walk(virt(probe)), machine.slow_walk(probe));
        let place = format!("{level:?} entry {value:x}, address {probe:x}");
        assert!(agree(walk, found), "{place}: {walk:x?}, {found:x?}");
        assert_eq!(machine.stale(probe), None, "{place}: now {found:x?}");
    }
}

/// Every bit of an entry in a table of each level, for a 4 KiB, a 2 MiB and a 1 GiB page.
#[test]
fn every_bit() {
    let mut seen_reserved = [0; 5];
    for physical_bits in [32, 36, 40, 51, 52] {
        let mut machine = machine(physical_bits);
        // 1 GiB from 1 GiB on: present, writable, large.
        let giant = (LARGE, Level::Pdpt, Some(0x4000_0083));
        let places = LEVELS.map(|level| (PAGE, level, None));
        for (address, level, start) in [&places[..], &[(LARGE, Level::Pd, None), giant]].concat() {
            let before = machine.tables.raw_entry(virt(address), level).unwrap();
            let start = start.unwrap_or(before);
            for bit in 0..64 {
                let value = start ^ 1 << bit;
                let table = decode(before, level as u32, physical_bits);
                match decode(value, level as u32, physical_bits) {
                    // There is no table at any other address.
                    other @ Entry::Table(_) if other != table => continue,
                    Entry::Reserved(_) => seen_reserved[level as usize] |= 1u64 << bit,
                    _ => {}
                }
                write(&mut machine, address, level, value);
                write(&mut machine, address, level, before);
            }
        }
        machine.check_tree();
    }
    // Which bits were ever reserved, by level. With bit 7 a table address becomes the address of a
    // large page, and has bits set that are reserved there.
    let from_32_on = (1 << 52) - (1u64 << 32);
    let expected = [
        0,
        from_32_on,
        from_32_on | 0x1f_e000 | 1 << 7,
        from_32_on | 0x3fff_e000 | 1 << 7,
        from_32_on | 1 << 7 | 1 << 8,
    ];
    assert_eq!(seen_reserved, expected, "{seen_reserved:x?}");
}

/// A 2 MiB entry with one more bit set, or with all that are allowed.
fn large_entries() -> Vec<u64> {
    // Present, large, at 1 GiB.
    let plain = 0x4000_0081;
    // Write, PWT, PCD, accessed, dirty, global, free bits, PAT, free bits, no execute.
    let bits = [1, 3, 4, 5, 6, 8, 9, 10, 11, 12];
    let bits: Vec<u64> = bits.into_iter().chain(52..64).collect();
    let mut entries: Vec<u64> = bits.iter().map(|bit| plain | 1 << bit).collect();
    entries.push(bits.iter().fold(plain, |entry, bit| entry | 1 << bit));
    entries.push(plain);
    entries
}

#[test]
fn split_keeps_the_bits_and_moves_pat() {
    for large in large_entries() {
        let mut machine = machine(40);
        put(&mut machine, LARGE, Level::Pd, large).leave_old_translations();
        let Found::Page { write, execute, .. } = machine.slow_walk(LARGE) else {
            panic!("{large:x} maps nothing");
        };
        let flush = machine.tables.split(&mut machine.pool, virt(LARGE));
        assert_eq!(flush, Ok(Flush::Everything));
        for index in 0..512 {
            let small = virt(LARGE + index * 4096);
            // Bit 7 (large) goes, bit 12 (PAT) becomes bit 7.
            let mut expected = large - (1 << 7) + index * 4096;
            if large & 1 << 12 != 0 {
                expected = expected - (1 << 12) + (1 << 7);
            }
            let entry = machine.tables.raw_entry(small, Level::Pt);
            assert_eq!(entry, Ok(expected), "{large:x}, page {index}");
            let Walk::Page(page) = machine.tables.walk(small) else {
                panic!("{large:x}, page {index} is not mapped");
            };
            assert_eq!((page.rights.write, page.rights.execute), (write, execute));
        }
    }
}

/// Bits that neither the frame nor the rights own stay: PWT, PCD, PAT, accessed, dirty, free ones.
#[test]
fn changes_keep_the_other_bits() {
    let read = Rights {
        write: false,
        execute: false,
        global: true,
    };
    let cases = large_entries().into_iter().flat_map(|large| {
        // The same bits in a 4 KiB entry, PAT at bit 7 as well.
        let small = large & !(1 << 7 | 1 << 12) | (large >> 12 & 1) << 7;
        [
            (LARGE, Level::Pd, PageSize::Large, large, 0x60_0000),
            (PAGE, Level::Pt, PageSize::Small, small, 0x3000),
        ]
    });
    for (address, level, size, entry, frame) in cases {
        let mut machine = machine(40);
        put(&mut machine, address, level, entry).leave_old_translations();
        let address = virt(address);
        let old = 0x4000_0000;

        let tables = &mut machine.tables;
        let flush = tables.set_rights(address, size, read).unwrap();
        let expected = entry & !(1 << 1) | 1 << 8 | 1 << 63;
        assert_eq!(tables.raw_entry(address, level), Ok(expected));
        assert_eq!(flush == Flush::Nothing, entry == expected);

        let replaced = tables.replace_frame(address, size, PhysAddr::new(frame));
        assert_eq!(replaced, Ok((PhysAddr::new(old), Flush::Address(address))));
        let expected = expected - old + frame;
        assert_eq!(tables.raw_entry(address, level), Ok(expected));

        let unmapped = tables.unmap(address, size);
        assert_eq!(
            unmapped,
            Ok((PhysAddr::new(frame), Flush::Address(address)))
        );
        assert_eq!(tables.raw_entry(address, level), Ok(0));
    }
}

/// Every request for this address. The answers must be this error, and nothing may change.
fn refused(machine: &mut Machine, address: u64, size: PageSize, error: Error) {
    let content = machine.pool.memory.content();
    for request in [
        Request::Map(address, 0, size, RIGHTS),
        Request::Unmap(address, size),
        Request::SetRights(address, size, RIGHTS),
        Request::ReplaceFrame(address, size, 0),
    ] {
        let answer = machine.send(request).map(|(answer, _)| answer);
        assert_eq!(answer, Err(error), "{request:x?}");
    }
    assert!(machine.pool.memory.content() == content);
}

/// The library does not follow an entry the CPU would not follow, and does not repair it.
#[test]
fn reserved_bit_in_the_way() {
    for level in LEVELS {
        let mut machine = machine(40);
        let before = machine.tables.raw_entry(virt(PAGE), level).unwrap();
        write(&mut machine, PAGE, level, before | 1 << 45);
        assert_eq!(machine.tables.walk(virt(PAGE)), Walk::ReservedBit(level));
        refused(&mut machine, PAGE, PageSize::Small, Error::ReservedBit);
        for below in LEVELS.into_iter().filter(|below| *below <= level) {
            let request = Request::RestrictUpper(PAGE, below, false, false);
            let answer = machine.send(request).map(|(answer, _)| answer);
            assert_eq!(answer, Err(Error::ReservedBit), "{below:?} below {level:?}");
        }
        let (detached, flush) = machine.tables.detach_empty_tables(virt(PAGE));
        assert_eq!(flush, Flush::Nothing);
        // SAFETY: nothing was detached.
        unsafe { machine.tables.give_back(detached, &mut machine.pool) };
        assert_eq!(machine.tables.table_frames(), machine.pool.out.len() as u64);

        write(&mut machine, PAGE, level, before);
        machine.check_tree();
    }

    let mut machine = machine(40);
    let before = machine.tables.raw_entry(virt(LARGE), Level::Pd).unwrap();
    write(&mut machine, LARGE, Level::Pd, before | 1 << 13);
    refused(&mut machine, LARGE, PageSize::Large, Error::ReservedBit);
    refused(&mut machine, LARGE, PageSize::Small, Error::ReservedBit);
    let split = machine.tables.split(&mut machine.pool, virt(LARGE));
    assert_eq!(split, Err(Error::ReservedBit));
}

#[test]
fn giant_page_in_the_way() {
    let mut machine = machine(40);
    write(&mut machine, LARGE, Level::Pdpt, 0x4000_0083);
    assert_eq!(machine.tables.walk(virt(PAGE)), Walk::GiantPage);
    refused(&mut machine, PAGE, PageSize::Small, Error::InsideLargePage);
    refused(&mut machine, PAGE, PageSize::Large, Error::InsideLargePage);
    let split = machine.tables.split(&mut machine.pool, virt(LARGE));
    assert_eq!(split, Err(Error::InsideLargePage));
    let raw = machine.tables.raw_entry(virt(PAGE), Level::Pd);
    assert_eq!(raw, Err(Error::InsideLargePage));
}

#[test]
fn raw_entry_without_a_table() {
    let machine = machine(40);
    let raw = |address, level| machine.tables.raw_entry(virt(address), level);
    assert_eq!(raw(LARGE, Level::Pt), Err(Error::InsideLargePage));
    // Nothing below 2^39 but the page at 0x1000.
    assert_eq!(raw(1 << 21, Level::Pd), Ok(0));
    assert_eq!(raw(1 << 21, Level::Pt), Err(Error::NotMapped));
    assert_eq!(raw(1 << 30, Level::Pd), Err(Error::NotMapped));
    assert_eq!(raw(1 << 39, Level::Pml4), Ok(0));
    assert_eq!(raw(1 << 39, Level::Pdpt), Err(Error::NotMapped));
}
