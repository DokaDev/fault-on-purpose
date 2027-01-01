// SPDX-License-Identifier: GPL-2.0-or-later
//! Long random sequences of requests. After each one all places of interest are compared.

use page_table_protection::{PageSize, Rights};

use crate::machine::{LEVELS, Machine};
use crate::model::Request;
use crate::rng::Rng;

const SMALL: u64 = 4 << 10;
const LARGE: u64 = 2 << 20;

/// Each is 2 MiB long and at a border: the first or the last entry of a table, or both.
const PLACES: [u64; 12] = [
    // Address 0, the page after it, and the end of the first directory.
    0,
    LARGE,
    (1 << 30) - LARGE,
    // The next directory, the end of the first PDPT, the start of the second.
    1 << 30,
    (1 << 39) - LARGE,
    1 << 39,
    // Both sides of the addresses that are not canonical.
    (1 << 47) - LARGE,
    0xffff_8000_0000_0000,
    // The last GiB but one, with both ends of its directory.
    0xffff_ffff_8000_0000,
    0xffff_ffff_c000_0000 - LARGE,
    // The last directory and the last 2 MiB of all.
    0xffff_ffff_c000_0000,
    0xffff_ffff_ffe0_0000,
];

/// Pages of a place that are used on their own.
const PAGES: [u64; 5] = [0, 1, 255, 510, 511];

/// The used pages and their neighbours.
fn probes() -> Vec<u64> {
    let mut probes = Vec::new();
    for place in PLACES {
        for page in PAGES {
            let start = place + page * SMALL;
            // The last byte too: an offset inside the page must not matter.
            probes.extend([start, start + (SMALL - 1)]);
            probes.extend(start.checked_sub(SMALL));
            probes.extend(start.checked_add(SMALL));
        }
    }
    probes.retain(|address| page_table_protection::VirtAddr::new(*address).is_some());
    probes.sort_unstable();
    probes.dedup();
    probes
}

struct Sequence {
    machine: Machine,
    rng: Rng,
    probes: Vec<u64>,
    /// Requests that were carried out and that were refused.
    count: [u64; 2],
}

impl Sequence {
    fn size(&mut self) -> PageSize {
        if self.rng.below(4) == 0 {
            PageSize::Large
        } else {
            PageSize::Small
        }
    }

    fn rights(&mut self) -> Rights {
        Rights {
            write: self.rng.coin(),
            execute: self.rng.coin(),
            global: self.rng.coin(),
        }
    }

    /// Sometimes one that must be refused.
    fn phys(&mut self, size: PageSize) -> u64 {
        let limit = 1 << self.machine.model.physical_bits;
        let last = limit - size.bytes();
        match self.rng.below(40) {
            0 => limit,
            1 => 1 << 63,
            2 => self.rng.below(limit / 512) * 512 + 512,
            3..6 => 0,
            6..10 => last,
            _ => self.rng.below(limit / size.bytes()) * size.bytes(),
        }
    }

    /// Mostly something that is mapped, so that changes find a page.
    fn target(&mut self) -> (u64, PageSize) {
        if self.rng.below(5) == 0 || self.machine.model.pages.is_empty() {
            let size = self.size();
            return (self.address(size), size);
        }
        let from = self.rng.pick(&PLACES) + self.rng.below(512) * SMALL;
        let pages = &self.machine.model.pages;
        let (start, page) = pages
            .range(from..)
            .next()
            .or(pages.first_key_value())
            .unwrap();
        (*start, page.size)
    }

    fn address(&mut self, size: PageSize) -> u64 {
        let place = self.rng.pick(&PLACES);
        let address = match size {
            PageSize::Small => place + self.rng.pick(&PAGES) * SMALL,
            PageSize::Large => place,
        };
        match self.rng.below(50) {
            0 => address + 8,
            1 => address + SMALL / 2,
            _ => address,
        }
    }

    fn send(&mut self, request: Request) {
        let done = self.machine.request(request, &self.probes);
        self.count[usize::from(!done)] += 1;
    }

    fn check_all(&self) {
        for address in &self.probes {
            self.machine.check(*address);
        }
        self.machine.check_tree();
    }

    fn step(&mut self, filling: bool) {
        let share_of_maps = if filling { 50 } else { 15 };
        let request = match self.rng.below(100) {
            0..4 => Request::Split(self.target().0),
            4..10 => Request::Detach(self.target().0),
            10..14 => {
                let level = self.rng.pick(&LEVELS);
                Request::RestrictUpper(self.target().0, level, self.rng.coin(), self.rng.coin())
            }
            14 => return self.empty_a_place(),
            choice if choice < 15 + share_of_maps => {
                let size = self.size();
                Request::Map(self.address(size), self.phys(size), size, self.rights())
            }
            choice => {
                let (address, size) = self.target();
                match choice % 4 {
                    0 => Request::SetRights(address, size, self.rights()),
                    1 => Request::ReplaceFrame(address, size, self.phys(size)),
                    _ => Request::Unmap(address, size),
                }
            }
        };
        self.send(request);
        self.check_all();
    }

    /// Otherwise the 512 pages of a 2 MiB page that was split would stay for ever.
    fn empty_a_place(&mut self) {
        let place = self.rng.pick(&PLACES);
        self.empty(place);
        self.check_all();
    }

    fn empty(&mut self, place: u64) {
        let pages = self.machine.model.pages.range(place..=place + (LARGE - 1));
        let pages: Vec<_> = pages.map(|(start, page)| (*start, page.size)).collect();
        for (start, size) in pages {
            // Only the page and its neighbours. All places are compared at the end.
            let near = [start, start.saturating_sub(SMALL), start | (SMALL - 1)];
            let near = near.map(|address| address.clamp(place, place + (LARGE - 1)));
            assert!(self.machine.request(Request::Unmap(start, size), &near));
            near.iter().for_each(|address| self.machine.check(*address));
        }
        self.send(Request::Detach(place));
    }
}

fn run(seed: u64, base: u64, frames: u64, physical_bits: u32, steps: u64) -> [u64; 2] {
    println!("seed {seed}, {frames} frames from {base:x}, {physical_bits} physical address bits");
    let mut sequence = Sequence {
        machine: Machine::new(base, frames, physical_bits, seed),
        rng: Rng(seed),
        probes: probes(),
        count: [0; 2],
    };
    for step in 0..steps {
        sequence.step(step / 250 % 2 == 0);
    }
    for place in PLACES {
        sequence.empty(place);
    }
    sequence.check_all();
    assert_eq!(sequence.machine.tables.table_frames(), 1, "only the root");
    assert_eq!(sequence.machine.pool.free() as u64, frames - 1);
    sequence.count
}

/// The places need 12 tables of 4 KiB pages, 8 directories, 5 PDPTs and the root.
#[test]
fn enough_frames() {
    for (seed, bits) in [(1, 36), (2, 39), (3, 48), (4, 52)] {
        // The last frames that the CPU can address.
        let [done, refused] = run(seed, (1 << bits) - 26 * SMALL, 26, bits, 1500);
        println!("{done} done, {refused} refused");
        assert!(done > 750 && refused > 150);
    }
}

#[test]
fn too_few_frames() {
    for (seed, frames) in [(5, 1), (6, 4), (7, 7), (8, 13)] {
        // Frame 0 is one of them.
        let [done, refused] = run(seed, 0, frames, 40, 1000);
        println!("{done} done, {refused} refused");
        assert!(refused > 250);
    }
}
