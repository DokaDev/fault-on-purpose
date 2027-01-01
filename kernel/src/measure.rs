// SPDX-License-Identifier: GPL-2.0-or-later
//! The measurements of docs/plan.md: frames for page tables, time to change a page, time to write
//! `CR3` and to read pages after it. Only with the feature `measure`.
//!
//! Times come from the time stamp counter. It counts at a fixed rate whatever the clock of the CPU
//! does, so a cycle here is one step of that counter. The tries of a row all use the same addresses,
//! one after the other, so the tables and the code are in the caches. Nothing is printed between
//! them. `empty` is the median of the same measurement with nothing in it. It is not subtracted.
//!
//! The counter may go up by many cycles at once (`resolution`), and a change of one page takes hardly
//! longer than that. So short rows come twice: once with one change in each try, and once with
//! `at_once` changes in a row, all numbers divided by that. In the second form the CPU may work on
//! several at the same time, and a try that took long is spread over all of them.
//!
//! In a virtual machine some instructions are carried out by the host. The way out and back takes
//! far longer than the instruction, so a row with `exit=yes` is mostly that, and not what the same
//! costs on a CPU without a virtual machine. To find out which ones they are, each instruction is
//! timed alone and compared with `CPUID`, for which the machine is always left. Longer rows take it
//! from the instructions in them, because their own time may be long without an exit.
//!
//! What `exit=no` does not say: in a virtual machine the CPU also has to translate the address of each
//! table it reads, so the first read of a page may still take longer there.

use core::arch::asm;
use core::fmt;
use core::hint::black_box;
use core::iter::successors;
use core::ops::Range;
use core::slice;

use page_table_protection::{Flush, PageSize, PhysAddr, Rights};

use crate::boot_info::BootInfo;
use crate::cpu;
use crate::image;
use crate::machine;
use crate::memory::Memory;
use crate::own_tables::{EXPERIMENTS, OwnTables, carry_out, next_stretch, virt};
use crate::places::{ADDRESS, LARGE as LARGE_PAGE, PRESENT, Tables};
use crate::window::{self, WRITE_PROTECT_OFF};

const TRIES: usize = 10_000;

const SMALL: u64 = PageSize::Small.bytes();
const LARGE: u64 = PageSize::Large.bytes();
const GIB: u64 = 1 << 30;

/// The first of the pages that are changed. Far behind the addresses of old_entries.rs and upper.rs.
const PAGE: u64 = EXPERIMENTS + (2 << 40);
/// Pages that are only read. They are not global, so a write to `CR3` removes their translations.
const READ_PAGES: u64 = PAGE + LARGE;
const READ_PAGES_COUNT: u64 = 256;

/// How often the work is done in one try of the second form.
const AT_ONCE: u64 = 64;

macro_rules! read_register {
    ($name:literal) => {{
        let value: u64;
        // SAFETY: reading a control register changes nothing.
        unsafe { asm!(concat!("mov {}, ", $name), out(reg) value, options(nostack, preserves_flags)) };
        value
    }};
}

/// Unsafe: the caller answers for what the new value does.
macro_rules! write_register {
    ($name:literal, $value:expr) => {
        asm!(concat!("mov ", $name, ", {}"), in(reg) $value, options(nostack, preserves_flags))
    };
}

pub fn run(info: &'static BootInfo, own: &mut OwnTables, memory: &mut Memory) {
    count_tables(info, own);

    let table_frames = own.table_frames();
    let frame = memory.take(1);
    let read_frames = memory.take(READ_PAGES_COUNT);
    let times_pages = (TRIES as u64 * 8).div_ceil(SMALL).next_power_of_two();
    let times_frames = memory.take(times_pages);
    // SAFETY: the pages were just taken, are in the direct map and filled with zeros, and have room
    // for so many words. They are given back after the last use.
    let times =
        unsafe { slice::from_raw_parts_mut((info.hhdm_offset + times_frames) as *mut u64, TRIES) };
    for index in 0..READ_PAGES_COUNT {
        // Neighbours do not get neighbouring frames: a CPU may keep such pages as one translation.
        let frame = read_frames + index * 37 % READ_PAGES_COUNT * SMALL;
        map(own, READ_PAGES + index * SMALL, frame, false);
    }

    Measurement::start(own, times).all_rows(frame);

    for offset in (0..READ_PAGES_COUNT).map(|index| index * SMALL) {
        unmap(own, READ_PAGES + offset);
    }
    own.remove_empty_tables(PAGE);
    own.remove_empty_tables(READ_PAGES);
    assert!(
        own.table_frames() == table_frames,
        "tables of the measurement are left"
    );
    for (start, pages) in [
        (frame, 1),
        (read_frames, READ_PAGES_COUNT),
        (times_frames, times_pages),
    ] {
        // SAFETY: nobody uses them any more. `unmap` flushed every page that led there.
        unsafe { memory.give_back(start, pages) };
    }
}

/// Prints how many frames the tables of each level take: counted in the tables in use, and
/// calculated from the ranges that are mapped. Both have to be the same.
fn count_tables(info: &'static BootInfo, own: &OwnTables) {
    let print = |machine, how, tables: [u64; 4]| {
        let [top, third, second, first] = tables;
        let total: u64 = tables.iter().sum();
        println!(
            "TABLE_FRAMES machine={machine} {how} PML4={top} PDPT={third} PD={second} PT={first} total={total} KiB={}",
            total * SMALL / 1024
        );
    };
    let direct_map = Tables {
        direct_map: info.hhdm_offset,
    };
    let mut counted = [0; 4];
    count_below(&direct_map, own.root(), 0, &mut counted);
    print("this", "counted", counted);
    let calculated = calculate_tables(info, own, None);
    print("this", "calculated", calculated);
    assert!(counted == calculated, "the calculation is wrong");

    // From 2816 MiB on QEMU puts 2 GiB of the memory of this kind of machine below 4 GiB, and the
    // rest from there on. So 5 GiB are a machine with 2 GiB and 3 GiB more. Where the loader would
    // put the image there is not known. It can change the number of `PT` by a few.
    let mut stretches = stretches(info);
    if stretches
        .clone()
        .any(|range| range.contains(&(2 * GIB - 1)))
        && stretches.all(|range| range.end <= 4 * GIB)
    {
        let more = Some(4 * GIB..7 * GIB);
        print("5GiB", "calculated", calculate_tables(info, own, more));
    }
}

/// Counts this table and all below it. `level` is 0 for the top table.
fn count_below(tables: &Tables, table: u64, level: usize, counts: &mut [u64; 4]) {
    counts[level] += 1;
    if level == 3 {
        return;
    }
    for entry in (0..512).map(|index| tables.entry(table, index)) {
        if entry & PRESENT != 0 && entry & LARGE_PAGE == 0 {
            count_below(tables, entry & ADDRESS, level + 1, counts);
        }
    }
}

/// The parts of the direct map, physical addresses.
fn stretches(info: &'static BootInfo) -> impl Iterator<Item = Range<u64>> + Clone {
    successors(next_stretch(info, 0), move |last| {
        next_stretch(info, last.end)
    })
}

/// Which tables the layout of own_tables.rs needs, from the top level down, with `more` memory in the
/// direct map behind what there is.
fn calculate_tables(
    info: &'static BootInfo,
    own: &OwnTables,
    more: Option<Range<u64>>,
) -> [u64; 4] {
    let physical = |pages: Range<u64>| info.physical(pages.start)..info.physical(pages.end);
    let direct_map = stretches(info)
        .chain(more)
        .map(|range| (info.hhdm_offset + range.start, range));
    let mut in_window = [own.block(), physical(image::cpu_tables())];
    in_window.sort_unstable_by_key(|range| range.start);
    let in_window = in_window.map(|range| (window::START + range.start, range));
    let segments = image::segments().map(|segment| (segment.pages.start, physical(segment.pages)));

    let mut counts = [1, 0, 0, 0];
    // The addresses only go up, so an area was counted before if it is the last one.
    let mut last = [None; 4];
    for (start, physical) in direct_map.chain(in_window).chain(segments) {
        let end = start + (physical.end - physical.start);
        for (level, size) in [(1, 512 * GIB), (2, GIB), (3, LARGE)] {
            for area in start / size..end.div_ceil(size) {
                let whole = start <= area * size && end - area * size >= size;
                let large_page = level == 3 && whole && (start - physical.start) % LARGE == 0;
                if !large_page && last[level] != Some(area) {
                    counts[level] += 1;
                    last[level] = Some(area);
                }
            }
        }
    }
    counts
}

/// In cycles of the time stamp counter, for the whole try.
#[derive(Clone, Copy)]
struct Times {
    /// How often the work was done in each try.
    at_once: u64,
    smallest: u64,
    median: u64,
    percentile_99: u64,
}

/// Whether the virtual machine is left for an instruction.
struct Exits {
    invlpg: bool,
    /// Reading or writing.
    cr0: bool,
    cr4: bool,
}

/// What the CPU is told after a change.
#[derive(Clone, Copy)]
enum Told {
    Nothing,
    Invlpg,
    /// `CR4.PGE` off and on.
    Cr4,
}

struct Measurement<'a> {
    own: &'a mut OwnTables,
    times: &'a mut [u64],
    cycles_per_ms: u64,
}

/// A number with one digit behind the point.
struct Tenths(u64);

impl fmt::Display for Tenths {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}.{}", self.0 / 10, self.0 % 10)
    }
}

impl Measurement<'_> {
    fn start<'a>(own: &'a mut OwnTables, times: &'a mut [u64]) -> Measurement<'a> {
        Measurement {
            own,
            times,
            cycles_per_ms: machine::count_for_50_ms(time_stamp) / 50,
        }
    }

    fn all_rows(&mut self, frame: u64) {
        let empty = self.time(1, |_| {}, |_| {});
        let resolution = self.times.iter().copied().fold(0, greatest_common_divisor);
        println!(
            "MEASURE cycles_per_ms={} resolution={resolution}",
            self.cycles_per_ms
        );
        let exits = self.time_instructions(empty);
        self.time_changes(frame, empty, &exits);
        self.time_reads(empty);
    }

    /// Times `work` alone, which does the same thing `at_once` times. `prepare` runs before each try
    /// and makes the state that it starts from.
    fn time(
        &mut self,
        at_once: u64,
        mut prepare: impl FnMut(&mut OwnTables),
        mut work: impl FnMut(&mut OwnTables),
    ) -> Times {
        for time in self.times.iter_mut() {
            prepare(self.own);
            let start = time_stamp();
            work(self.own);
            *time = time_stamp() - start;
        }
        self.times.sort_unstable();
        Times {
            at_once,
            smallest: self.times[0],
            median: self.times[TRIES / 2],
            percentile_99: self.times[TRIES * 99 / 100],
        }
    }

    fn print(&self, name: fmt::Arguments, times: Times, empty: Times, exit: bool) {
        let cycles = |time| Tenths(time * 10 / times.at_once);
        let ns = |time| Tenths(time * 10_000_000 / self.cycles_per_ms / times.at_once);
        println!(
            "TIME {name} at_once={} tries={TRIES} cycles: smallest={} median={} p99={} empty={} ns: smallest={} median={} p99={} empty={} exit={}",
            times.at_once,
            cycles(times.smallest),
            cycles(times.median),
            cycles(times.percentile_99),
            cycles(empty.median),
            ns(times.smallest),
            ns(times.median),
            ns(times.percentile_99),
            ns(empty.median),
            if exit { "yes" } else { "no" },
        );
    }

    /// Each instruction alone.
    fn time_instructions(&mut self, empty: Times) -> Exits {
        // Without KVM the CPU is a program, and there is nothing to leave.
        let has_exits = cpu::is_virtual_machine() && !cpu::is_emulated();
        let cpuid = self.time(1, |_| {}, |_| cpu::leave_virtual_machine());
        self.print(format_args!("instruction=cpuid"), cpuid, empty, has_exits);
        // If it were left for reading the time, this would be about half.
        assert!(
            !has_exits || empty.smallest < cpuid.smallest / 3,
            "the virtual machine is left for reading the time"
        );
        let limit = if has_exits {
            (cpuid.smallest - empty.smallest) / 2
        } else {
            u64::MAX
        };

        let before = (read_register!("cr0"), read_register!("cr4"));
        let (mut cr0, mut cr4) = before;
        let cr3 = read_register!("cr3");
        let invlpg = self.exits("invlpg", empty, limit, || cpu::flush_page(PAGE));
        self.exits("write_cr3", empty, limit, || {
            // SAFETY: the value that is in it already.
            unsafe { write_register!("cr3", cr3) };
        });
        let read_cr0 = self.exits("read_cr0", empty, limit, || {
            read_register!("cr0");
        });
        let write_cr0 = self.exits("write_cr0_wp", empty, limit, || {
            cr0 ^= cpu::WRITE_PROTECT;
            // SAFETY: only WP changes, and no write in between relies on being stopped.
            unsafe { write_register!("cr0", cr0) };
        });
        let read_cr4 = self.exits("read_cr4", empty, limit, || {
            read_register!("cr4");
        });
        let write_cr4 = self.exits("write_cr4_pge", empty, limit, || {
            cr4 ^= cpu::GLOBAL_PAGES;
            // SAFETY: only PGE changes. What that removes is read from the tables again.
            unsafe { write_register!("cr4", cr4) };
        });
        assert!(
            (read_register!("cr0"), read_register!("cr4")) == before,
            "WP or PGE is not as it was"
        );
        Exits {
            invlpg,
            cr0: read_cr0 || write_cr0,
            cr4: read_cr4 || write_cr4,
        }
    }

    /// Times one instruction. Returns whether the virtual machine is left for it: the way out and
    /// back takes most of the time of `CPUID` and is about the same for all of them, so more than
    /// half of that is an exit. The smallest times are compared, because an interrupt of the host
    /// is an exit too.
    fn exits(&mut self, name: &str, empty: Times, limit: u64, mut work: impl FnMut()) -> bool {
        let times = self.time(1, |_| {}, |_| work());
        let exit = times.smallest.saturating_sub(empty.smallest) > limit;
        self.print(format_args!("instruction={name}"), times, empty, exit);
        if !exit {
            let times = self.time(AT_ONCE, |_| {}, |_| (0..AT_ONCE).for_each(|_| work()));
            self.print(format_args!("instruction={name}"), times, empty, exit);
        }
        exit
    }

    /// 4 KiB pages: mapped, made read-only, unmapped. Their page table is there all the time. The
    /// pages are global, as all of the kernel. Before the last two they are written, so that the CPU
    /// holds their translations.
    fn time_changes(&mut self, frame: u64, empty: Times, exits: &Exits) {
        let rows = || {
            [Told::Nothing, Told::Invlpg, Told::Cr4]
                .into_iter()
                .flat_map(|told| [(told, 1), (told, AT_ONCE)])
                // With an exit one change alone is long enough.
                .filter(|(told, at_once)| *at_once == 1 || !told.exit(exits))
        };
        for page in pages(AT_ONCE) {
            map(self.own, page, frame, true);
        }
        for (told, at_once) in rows() {
            let times = self.time(
                at_once,
                |own| pages(at_once).for_each(|page| unmap(own, page)),
                |own| {
                    for page in pages(at_once) {
                        map(own, page, frame, true);
                        told.carry_out(page);
                    }
                },
            );
            self.print_change("map", told, times, empty, exits);
        }
        for (told, at_once) in rows() {
            let times = self.time(
                at_once,
                |own| {
                    for page in pages(at_once) {
                        carry_out(set_write(own, page, true));
                        write_to(page);
                    }
                },
                |own| {
                    for page in pages(at_once) {
                        set_write(own, page, false).leave_old_translations();
                        told.carry_out(page);
                    }
                },
            );
            self.print_change("make_read_only", told, times, empty, exits);
        }
        for page in pages(AT_ONCE) {
            unmap(self.own, page);
        }
        for (told, at_once) in rows() {
            let times = self.time(
                at_once,
                |own| {
                    for page in pages(at_once) {
                        // The try before may have left the old translation.
                        cpu::flush_page(page);
                        map(own, page, frame, true);
                        write_to(page);
                    }
                },
                |own| {
                    for page in pages(at_once) {
                        take_out(own, page).leave_old_translations();
                        told.carry_out(page);
                    }
                },
            );
            self.print_change("unmap", told, times, empty, exits);
        }
        pages(AT_ONCE).for_each(cpu::flush_page);
    }

    fn print_change(&self, change: &str, told: Told, times: Times, empty: Times, exits: &Exits) {
        let way = if WRITE_PROTECT_OFF {
            "write_protect_off"
        } else {
            "window"
        };
        let name = match told {
            Told::Nothing => "nothing",
            Told::Invlpg => "invlpg",
            Told::Cr4 => "cr4_pge",
        };
        let exit = told.exit(exits);
        self.print(
            format_args!("way={way} change={change} told={name}"),
            times,
            empty,
            exit,
        );
    }

    /// Reads one word of each page, right after `CR3` was written and without that. The write itself
    /// is not in the time. With `order=free` the CPU may work on several reads at once, as far as it
    /// can. With `order=chain` each has to wait for the one before.
    fn time_reads(&mut self, empty: Times) {
        for pages in [1, 16, READ_PAGES_COUNT] {
            for (order, chain) in [("free", false), ("chain", true)] {
                for (after, write_cr3) in [("write_cr3", true), ("nothing", false)] {
                    let times = self.time(
                        1,
                        |_| {
                            if write_cr3 {
                                cpu::write_top_table_again();
                            }
                        },
                        |_| read_pages(pages, chain),
                    );
                    // Nothing in it leaves the virtual machine: all of these pages are mapped.
                    self.print(
                        format_args!("read_pages={pages} order={order} after={after}"),
                        times,
                        empty,
                        false,
                    );
                }
            }
        }
    }
}

impl Told {
    fn carry_out(self, page: u64) {
        match self {
            Told::Nothing => {}
            Told::Invlpg => cpu::flush_page(page),
            Told::Cr4 => cpu::flush_everything(),
        }
    }

    /// Whether the virtual machine is left for a change and this.
    fn exit(self, exits: &Exits) -> bool {
        WRITE_PROTECT_OFF && exits.cr0
            || match self {
                Told::Nothing => false,
                Told::Invlpg => exits.invlpg,
                Told::Cr4 => exits.cr4,
            }
    }
}

/// The pages that are changed.
fn pages(count: u64) -> impl Iterator<Item = u64> {
    (0..count).map(|index| PAGE + index * SMALL)
}

fn greatest_common_divisor(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

fn map(own: &mut OwnTables, page: u64, frame: u64, global: bool) {
    let rights = Rights {
        write: true,
        execute: false,
        global,
    };
    let (page, frame) = (virt(black_box(page)), PhysAddr::new(frame));
    own.change(|tables, frames| tables.map(frames, page, frame, PageSize::Small, rights))
        .unwrap();
}

fn set_write(own: &mut OwnTables, page: u64, write: bool) -> Flush {
    let rights = Rights {
        write,
        execute: false,
        global: true,
    };
    let page = virt(black_box(page));
    own.change(|tables, _| tables.set_rights(page, PageSize::Small, rights))
        .unwrap()
}

fn take_out(own: &mut OwnTables, page: u64) -> Flush {
    let page = virt(black_box(page));
    let (_, flush) = own
        .change(|tables, _| tables.unmap(page, PageSize::Small))
        .unwrap();
    flush
}

fn unmap(own: &mut OwnTables, page: u64) {
    carry_out(take_out(own, page));
}

fn write_to(page: u64) {
    // SAFETY: only for pages that are mapped and writable just then. Their frame belongs to this file.
    unsafe { (page as *mut u8).write_volatile(1) };
}

/// `count` is a power of two.
fn read_pages(count: u64, chain: bool) {
    let mut last = 0;
    for index in 0..count {
        // Not in the order of the addresses, so that the CPU cannot tell which page is next. And at
        // another distance from the start of each page: the same one would lead to few places in
        // the caches, and the words would push each other out. No division, it would take longer
        // than the read.
        let index = (index * 101) & (count - 1);
        let address = READ_PAGES + index * SMALL + index * 64 % SMALL;
        // The pages are filled with zeros, which the CPU does not know before it has read them.
        let address = if chain { address + last } else { address };
        // SAFETY: these pages are mapped for as long as the measurement runs.
        last = unsafe { (address as *const u64).read_volatile() };
    }
}

/// The CPU finishes all instructions before the first `LFENCE`, and starts none behind the second one
/// before the time is read. A write to memory is finished here, but may still wait to go into
/// the cache.
fn time_stamp() -> u64 {
    let (low, high): (u32, u32);
    // SAFETY: reads a counter. No `nomem`, so the compiler moves no access to memory over it.
    unsafe {
        asm!("lfence", "rdtsc", "lfence", out("eax") low, out("edx") high, options(nostack, preserves_flags));
    }
    u64::from(high) << 32 | u64::from(low)
}
