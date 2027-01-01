// SPDX-License-Identifier: GPL-2.0-or-later
//! Pages for the accesses that need entries the loader does not make: rights that are missing in an
//! upper level only, and a reserved bit.
//!
//! Each page has a page table of its own, so an entry of the page directory belongs to one of them
//! alone. The entries of the first two pages allow writing and executing. Nothing else in the own
//! tables allows both, and these pages are gone again after the accesses.

use page_table_protection::{Level, PageSize, PhysAddr, Rights};

use crate::own_tables::{EXPERIMENTS, OwnTables, carry_out, virt};

const LARGE: u64 = PageSize::Large.bytes();

const PRESENT: u64 = 1 << 0;
const LARGE_PAGE: u64 = 1 << 7;
const NO_EXECUTE: u64 = 1 << 63;

/// Far behind the addresses of old_entries.rs, so that the pages with a reserved bit have addresses
/// that never lead anywhere.
const START: u64 = EXPERIMENTS + (1 << 40);

/// The entry of the page directory gets `R/W` = 0.
pub const READ_ONLY: u64 = START;
/// The entry of the page directory gets to forbid executing.
pub const NO_EXECUTE_ABOVE: u64 = START + LARGE;
/// The first and the last bit that is reserved in the entry of a 2 MiB page on every CPU, and the
/// address of a page whose entry has it set.
const RESERVED: [(u32, u64); 2] = [(13, START + 2 * LARGE), (20, START + 3 * LARGE)];

pub struct UpperPages {
    /// Physical address of the one frame that all of them lead to.
    frame: u64,
    table_frames_before: u64,
}

impl UpperPages {
    /// At first the upper entries allow everything, as in all other places. An access at this time
    /// shows that it is the upper entry that stops the same one later.
    pub fn map(own: &mut OwnTables, frame: u64) -> UpperPages {
        let table_frames_before = own.table_frames();
        let rights = Rights {
            write: true,
            execute: true,
            global: false,
        };
        for page in [READ_ONLY, NO_EXECUTE_ABOVE] {
            let physical = PhysAddr::new(frame);
            own.change(|tables, frames| {
                tables.map(frames, virt(page), physical, PageSize::Small, rights)
            })
            .unwrap();
        }
        let large_frame = frame - frame % LARGE;
        for (bit, page) in RESERVED {
            // Without the reserved bit this is a right entry.
            let entry = large_frame | NO_EXECUTE | LARGE_PAGE | PRESENT | 1 << bit;
            own.write_directory_entry(page, entry);
        }
        UpperPages {
            frame,
            table_frames_before,
        }
    }

    /// Takes one right away from each of the two upper entries.
    pub fn restrict(&self, own: &mut OwnTables) {
        for (page, write, execute) in [(READ_ONLY, false, true), (NO_EXECUTE_ABOVE, true, false)] {
            let flush = own.change(|tables, _| {
                tables.experiment_restrict_upper(virt(page), Level::Pd, write, execute)
            });
            carry_out(flush.unwrap());
        }
    }

    /// For each reserved bit an address that never led anywhere, so the CPU can hold nothing about it.
    /// If the CPU ignored the bit, it would lead to the frame.
    pub fn reserved(&self) -> [u64; 2] {
        RESERVED.map(|(_, page)| page + self.frame % LARGE)
    }

    pub fn unmap(self, own: &mut OwnTables) {
        for (_, page) in RESERVED {
            own.write_directory_entry(page, 0);
        }
        for page in [READ_ONLY, NO_EXECUTE_ABOVE] {
            let (_, flush) = own
                .change(|tables, _| tables.unmap(virt(page), PageSize::Small))
                .unwrap();
            carry_out(flush);
            own.remove_empty_tables(page);
        }
        assert!(
            own.table_frames() == self.table_frames_before,
            "tables of the experiment are left"
        );
    }
}
