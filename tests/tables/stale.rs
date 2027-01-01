// SPDX-License-Identifier: GPL-2.0-or-later
//! Does the CPU of cpu.rs notice a flush that is missing or too small? The random sequences only
//! show something if it does.

use page_table_protection::{Flush, Level, PageSize, Rights};

use crate::machine::{Machine, virt};
use crate::model::Request;
use crate::slow_walk::Found;

/// A 2 MiB page and, in the 2 MiB behind it, two pages of 4 KiB next to each other.
const LARGE: u64 = 0xffff_ffff_8020_0000;
const PAGE: u64 = 0xffff_ffff_8040_0000;
const NEXT: u64 = PAGE + 4096;

const ALL: Rights = Rights {
    write: true,
    execute: true,
    global: true,
};
const READ: Rights = Rights {
    write: false,
    execute: false,
    global: true,
};

fn addresses() -> Vec<u64> {
    let in_large = [0, 4096, 511 * 4096].map(|offset| LARGE + offset);
    [&in_large[..], &[PAGE, NEXT, NEXT + 4096]].concat()
}

fn touch(machine: &mut Machine) {
    for address in addresses() {
        machine.cpu.touch(&machine.pool.memory, address);
    }
}

/// All of it was used once, so the CPU may know everything.
fn machine() -> Machine {
    let mut machine = Machine::new(0x10_0000, 16, 40, 0);
    for request in [
        Request::Map(LARGE, 0x4000_0000, PageSize::Large, ALL),
        Request::Map(PAGE, 0x1000, PageSize::Small, ALL),
        Request::Map(NEXT, 0x2000, PageSize::Small, ALL),
    ] {
        assert!(machine.request(request, &addresses()));
    }
    touch(&mut machine);
    assert_eq!(stale(&machine), []);
    machine
}

fn stale(machine: &Machine) -> Vec<u64> {
    let mut addresses = addresses();
    addresses.retain(|address| machine.stale(*address).is_some());
    addresses
}

/// Which addresses still lead to the old place if the CPU is told `flush` after the request?
fn after(request: Request, flush: Flush) -> Vec<u64> {
    let mut machine = machine();
    let (answer, _) = machine.send(request).unwrap();
    assert_ne!(answer.flush, flush);
    touch(&mut machine);
    machine.cpu.flush(&machine.pool.memory, flush);
    let left = stale(&machine);

    // The flush the library asked for leaves nothing, also after the wrong one.
    machine.cpu.flush(&machine.pool.memory, answer.flush);
    assert_eq!(stale(&machine), []);
    left
}

#[test]
fn missing_flush() {
    let small = PageSize::Small;
    let not_global = Rights {
        global: false,
        ..ALL
    };
    for request in [
        Request::Unmap(PAGE, small),
        Request::SetRights(PAGE, small, READ),
        Request::SetRights(PAGE, small, not_global),
        Request::ReplaceFrame(PAGE, small, 0x5000),
    ] {
        assert_eq!(after(request, Flush::Nothing), [PAGE], "{request:x?}");
    }

    let large = PageSize::Large;
    let in_large = [LARGE, LARGE + 4096, LARGE + 511 * 4096];
    for request in [
        Request::Unmap(LARGE, large),
        Request::SetRights(LARGE, large, READ),
        Request::ReplaceFrame(LARGE, large, 0x20_0000),
        Request::Split(LARGE),
    ] {
        assert_eq!(after(request, Flush::Nothing), in_large, "{request:x?}");
    }
}

#[test]
fn one_address_instead_of_everything() {
    let split = after(Request::Split(LARGE), Flush::Address(virt(LARGE)));
    assert_eq!(split, [LARGE + 4096, LARGE + 511 * 4096]);

    let request = Request::RestrictUpper(PAGE, Level::Pd, false, true);
    assert_eq!(after(request, Flush::Address(virt(PAGE))), [NEXT]);

    let request = Request::RestrictUpper(PAGE, Level::Pml4, true, false);
    let left = after(request, Flush::Address(virt(PAGE)));
    assert_eq!(
        left,
        [&[LARGE, LARGE + 4096, LARGE + 511 * 4096, NEXT][..]].concat()
    );
}

/// `map` needs no flush, but it does not make up for one that was left out before.
#[test]
fn map_after_a_missing_flush() {
    let mut machine = machine();
    for request in [
        Request::Unmap(PAGE, PageSize::Small),
        Request::Map(PAGE, 0x5000, PageSize::Small, ALL),
    ] {
        let (answer, _) = machine.send(request).unwrap();
        answer.flush.leave_old_translations();
    }
    assert_eq!(stale(&machine), [PAGE]);
}

/// The first reason in tables.rs why empty tables do not go back at once: the CPU reads the frame
/// after its next owner wrote to it, and the flush for the page does not remove what it found.
#[test]
fn table_given_back_before_the_flush() {
    let mut machine = machine();
    for page in [PAGE, NEXT] {
        assert!(machine.request(Request::Unmap(page, PageSize::Small), &addresses()));
    }
    // The CPU may look again, and keep the upper entry though there is nothing below it.
    touch(&mut machine);
    let (answer, detached) = machine.send(Request::Detach(PAGE)).unwrap();
    // SAFETY: the promise is broken on purpose. Only the CPU of the test reads the frame.
    unsafe {
        machine
            .tables
            .give_back(detached.unwrap(), &mut machine.pool)
    };
    touch(&mut machine);
    machine.cpu.flush(&machine.pool.memory, answer.flush);
    assert_eq!(stale(&machine), [NEXT, NEXT + 4096]);
    // The content of a free frame, read as an entry.
    assert!(matches!(
        machine.stale(NEXT),
        Some(Found::Page {
            frame: 0xdead_b000,
            ..
        })
    ));
}
