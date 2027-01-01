// SPDX-License-Identifier: GPL-2.0-or-later
//! Whether the CPU goes on with the old entry after a change. The second table of docs/plan.md.
//!
//! Each try is made at an address of its own: a page is mapped and used, so that the CPU may hold its
//! entry, then the entry is changed, then the page is used again. The result says which of the two
//! entries counted. Nothing is printed between the first use and the last one, because each
//! character leaves the virtual machine.
//!
//! An old entry that did not count need not have been removed by the change. The CPU may drop a
//! translation at any time, and here are some reasons for it to do so in between:
//! - The virtual machine was left, by an instruction that the host has to carry out or by an
//!   interrupt of the host. The row with `told=exit` shows what that alone does. The host may also go
//!   on with the virtual machine on another CPU, whose TLB knows nothing of it.
//! - The TLB is full. In between the CPU also needs the code, the stack, the data and the window.
//!   These are few pages, and most rows leave the rest of the TLB alone.
//! - The tables that turn addresses of the virtual machine into those of the host have changed.
//!
//! So a count of old entries says that they do survive, and not how often they would on a CPU
//! without a virtual machine. A write to `CR4` leaves the virtual machine too. Where an exit alone
//! removes everything, the rows that change `CR4.PGE` do not show that this is what removed it.

use page_table_protection::{Flush, Level, PageSize, PhysAddr, Rights, Walk};

use crate::accesses::{read, write};
use crate::attempt::{Code, Outcome, attempt};
use crate::boot_info::BootInfo;
use crate::cpu;
use crate::exceptions::{Fault, PAGE_FAULT};
use crate::memory::Memory;
use crate::own_tables::{EXPERIMENTS, OwnTables, carry_out, virt};

const TRIES: u64 = 1000;

const SMALL: u64 = PageSize::Small.bytes();
const LARGE: u64 = PageSize::Large.bytes();

/// What lies in the frame of the old entry, and in that of the new one.
const OLD: u8 = 0xa1;
const NEW: u8 = 0xb2;

const NOT_PRESENT: u64 = 0;
const READ_ONLY: u64 = 0b11;

#[derive(Clone, Copy, PartialEq)]
enum Change {
    Unmap,
    /// The same with a global page.
    UnmapGlobal,
    TakeWrite,
    OtherFrame,
    Map,
    GiveWrite,
    /// A 2 MiB page becomes 4 KiB pages, and one of them read-only.
    SplitAndTakeWrite,
    /// The entry of the page directory becomes read-only. The page is global, and its own entry
    /// stays writable. Not in the plan: the only row that depends on a flush of everything. After the
    /// split an `INVLPG` for the same address follows, and that is enough for this one page.
    TakeWriteAbove,
}

impl Change {
    /// Whether a page loses the right to write.
    fn takes_write(self) -> bool {
        matches!(
            self,
            Change::TakeWrite | Change::SplitAndTakeWrite | Change::TakeWriteAbove
        )
    }
}

/// What the CPU is told after the change.
#[derive(Clone, Copy, PartialEq)]
enum Told {
    /// What the library asks for: `INVLPG`, or a change of `CR4.PGE`.
    AsAsked,
    /// Only `CR3` is written again, with the same value.
    Cr3,
    /// Nothing, but `CPUID` is executed. A virtual machine is left for that and entered again.
    Exit,
    Nothing,
}

#[derive(Clone, Copy, PartialEq)]
enum Expected {
    /// The new entry counts every time.
    New,
    Either,
}

fn rows() -> [(&'static str, Change, Told, Expected); 17] {
    use Change::*;
    use Expected::{Either, New};
    use Told::{AsAsked, Cr3, Exit, Nothing};
    [
        ("unmapped", Unmap, AsAsked, New),
        ("unmapped", Unmap, Cr3, New),
        ("unmapped", Unmap, Nothing, Either),
        ("read_only", TakeWrite, AsAsked, New),
        ("read_only", TakeWrite, Nothing, Either),
        ("other_frame", OtherFrame, AsAsked, New),
        ("other_frame", OtherFrame, Nothing, Either),
        // The CPU keeps nothing about an entry that is not present.
        ("mapped", Map, Nothing, New),
        // The old entry may count once. The access after that has to go through.
        ("writable", GiveWrite, Nothing, Either),
        ("global_unmapped", UnmapGlobal, AsAsked, New),
        ("global_unmapped", UnmapGlobal, Cr3, Either),
        // Not in the plan: what leaving the virtual machine does by itself.
        ("global_unmapped", UnmapGlobal, Exit, Either),
        ("split_read_only", SplitAndTakeWrite, AsAsked, New),
        ("split_read_only", SplitAndTakeWrite, Nothing, Either),
        ("global_upper_read_only", TakeWriteAbove, AsAsked, New),
        ("global_upper_read_only", TakeWriteAbove, Cr3, Either),
        ("global_upper_read_only", TakeWriteAbove, Nothing, Either),
    ]
}

/// Which entry counted.
#[derive(Clone, Copy)]
enum Counted {
    Old,
    New,
    /// Something that neither of the two leads to.
    Other,
}

struct Experiment<'a> {
    own: &'a mut OwnTables,
    /// Physical addresses: a page filled with `OLD`, one filled with `NEW`, and 2 MiB.
    old: u64,
    new: u64,
    large: u64,
}

/// Goes through all rows. Returns whether the new entry counted wherever it has to.
pub fn run(info: &BootInfo, own: &mut OwnTables, memory: &mut Memory) -> bool {
    let table_frames = own.table_frames();
    let (old, new, large) = (memory.take(1), memory.take(1), memory.take(LARGE / SMALL));
    for (frame, byte) in [(old, OLD), (new, NEW)] {
        let page = (info.hhdm_offset + frame) as *mut u8;
        // SAFETY: a page in the direct map that was taken from the allocator above.
        unsafe { page.write_bytes(byte, SMALL as usize) };
    }
    let mut experiment = Experiment {
        own,
        old,
        new,
        large,
    };
    let mut success = true;
    for (name, change, told, expected) in rows() {
        let mut counts = [0; 3];
        for index in 0..TRIES {
            counts[experiment.once(change, told, index) as usize] += 1;
        }
        let [old, new, other] = counts;
        let wrong = other > 0 || expected == Expected::New && old > 0;
        success &= !wrong;
        println!(
            "OLD_ENTRY change={name} told={} tries={TRIES} old={old} new={new} other={other} expected={} verdict={}",
            match told {
                Told::AsAsked => "flush",
                Told::Cr3 => "cr3",
                Told::Exit => "exit",
                Told::Nothing => "nothing",
            },
            match expected {
                Expected::New => "new",
                Expected::Either => "either",
            },
            match (wrong, expected) {
                (true, _) => "wrong",
                (false, Expected::New) => "as_expected",
                (false, Expected::Either) => "recorded",
            },
        );
    }
    assert!(
        own.table_frames() == table_frames,
        "tables of the experiment are left"
    );
    for (frames, pages) in [(old, 1), (new, 1), (large, LARGE / SMALL)] {
        // SAFETY: `clean` unmapped them after each try and flushed.
        unsafe { memory.give_back(frames, pages) };
    }
    success
}

impl Experiment<'_> {
    fn once(&mut self, change: Change, told: Told, index: u64) -> Counted {
        let large = change == Change::SplitAndTakeWrite;
        let page = EXPERIMENTS + index * if large { LARGE } else { SMALL };
        // In a 2 MiB page another of its 4 KiB pages each time.
        let address = page
            + if large {
                index % (LARGE / SMALL) * SMALL
            } else {
                0
            };
        let writes = change.takes_write() || change == Change::GiveWrite;
        self.prepare(change, page);

        // The first use. A page that will lose the right to write is written: otherwise the CPU would
        // go to the entry again to set the dirty bit, and see the change.
        let first: Code = if change.takes_write() { write } else { read };
        let before = use_page(first, address);
        let flushes = self.change(change, page, address);
        for flush in flushes {
            match told {
                Told::AsAsked => carry_out(flush),
                Told::Cr3 | Told::Exit | Told::Nothing => flush.leave_old_translations(),
            }
        }
        match told {
            Told::Cr3 => cpu::write_top_table_again(),
            Told::Exit => cpu::leave_virtual_machine(),
            Told::AsAsked | Told::Nothing => {}
        }
        // `attempt` writes to `cr2`, which makes the CPU finish the write to the entry before it goes
        // on. So if the old entry counts, the CPU held it, and did not just read it too early.
        let after = use_page(if writes { write } else { read }, address);

        let counted = match change {
            Change::Map => match (&before, &after) {
                (Outcome::Stopped(_), Outcome::Through(byte)) if *byte == u64::from(OLD) => {
                    Counted::New
                }
                (Outcome::Stopped(_), after) if is_fault(after, NOT_PRESENT, address) => {
                    Counted::Old
                }
                _ => Counted::Other,
            },
            _ if !matches!(before, Outcome::Through(_)) => Counted::Other,
            Change::Unmap | Change::UnmapGlobal => match after {
                Outcome::Through(byte) if byte == u64::from(OLD) => Counted::Old,
                after if is_fault(&after, NOT_PRESENT, address) => Counted::New,
                _ => Counted::Other,
            },
            Change::OtherFrame => match after {
                Outcome::Through(byte) if byte == u64::from(OLD) => Counted::Old,
                Outcome::Through(byte) if byte == u64::from(NEW) => Counted::New,
                _ => Counted::Other,
            },
            Change::TakeWrite | Change::SplitAndTakeWrite | Change::TakeWriteAbove => match after {
                Outcome::Through(_) => Counted::Old,
                after if is_fault(&after, READ_ONLY, address) => Counted::New,
                _ => Counted::Other,
            },
            Change::GiveWrite => match after {
                Outcome::Through(_) => Counted::New,
                after if is_fault(&after, READ_ONLY, address) => match use_page(write, address) {
                    Outcome::Through(_) => Counted::Old,
                    Outcome::Stopped(_) => Counted::Other,
                },
                _ => Counted::Other,
            },
        };
        self.clean(page, large);
        counted
    }

    /// Maps the page as it is before the change.
    fn prepare(&mut self, change: Change, page: u64) {
        let (frame, size) = match change {
            Change::Map => return,
            Change::SplitAndTakeWrite => (self.large, PageSize::Large),
            _ => (self.old, PageSize::Small),
        };
        let rights = Rights {
            write: change != Change::GiveWrite,
            execute: false,
            global: matches!(change, Change::UnmapGlobal | Change::TakeWriteAbove),
        };
        self.own
            .change(|tables, frames| {
                tables.map(frames, virt(page), PhysAddr::new(frame), size, rights)
            })
            .unwrap();
    }

    /// Returns what the CPU has to be told.
    fn change(&mut self, change: Change, page: u64, address: u64) -> [Flush; 2] {
        let (old, new) = (PhysAddr::new(self.old), PhysAddr::new(self.new));
        let (page, address) = (virt(page), virt(address));
        let rights = |write| Rights {
            write,
            execute: false,
            global: false,
        };
        let small = PageSize::Small;
        let first = self.own.change(|tables, frames| match change {
            Change::Unmap | Change::UnmapGlobal => {
                tables.unmap(page, small).map(|(_, flush)| flush)
            }
            Change::TakeWrite => tables.set_rights(page, small, rights(false)),
            Change::GiveWrite => tables.set_rights(page, small, rights(true)),
            Change::OtherFrame => tables
                .replace_frame(page, small, new)
                .map(|(_, flush)| flush),
            Change::Map => tables
                .map(frames, page, old, small, rights(true))
                .map(|()| Flush::Nothing),
            Change::SplitAndTakeWrite => tables.split(frames, page),
            Change::TakeWriteAbove => {
                tables.experiment_restrict_upper(page, Level::Pd, false, true)
            }
        });
        let second = if change == Change::SplitAndTakeWrite {
            self.own
                .change(|tables, _| tables.set_rights(address, small, rights(false)))
        } else {
            Ok(Flush::Nothing)
        };
        [first.unwrap(), second.unwrap()]
    }

    /// Unmaps everything the try left and removes what the CPU holds about it.
    fn clean(&mut self, page: u64, large: bool) {
        let pages = if large { LARGE / SMALL } else { 1 };
        self.own.change(|tables, _| {
            for page in (0..pages).map(|index| virt(page + index * SMALL)) {
                if let Walk::Page(_) = tables.walk(page) {
                    let (_, flush) = tables.unmap(page, PageSize::Small).unwrap();
                    // All at once below.
                    flush.leave_old_translations();
                }
            }
        });
        if large {
            // The CPU may still hold the 2 MiB page, in parts. `INVLPG` need not remove all of them.
            cpu::flush_everything();
        } else {
            cpu::flush_page(page);
        }
        self.own.remove_empty_tables(page);
    }
}

fn use_page(code: Code, address: u64) -> Outcome {
    // SAFETY: the address is one of those for experiments. It leads to a frame of this experiment
    // or nowhere, by the old entry as by the new one.
    unsafe { attempt(code, address, u64::from(OLD)) }
}

fn is_fault(outcome: &Outcome, code: u64, address: u64) -> bool {
    matches!(
        outcome,
        Outcome::Stopped(Fault { vector: PAGE_FAULT, error_code, cr2, .. })
            if *error_code == code && *cr2 == Some(address)
    )
}
