// SPDX-License-Identifier: GPL-2.0-or-later
//! Reads page tables as they are in memory and compares every page with what should be there. The
//! list of what should be there is made again here, page by page, and not taken from the code that
//! maps ranges.

use core::ops::Range;

use page_table_protection::{DirectMap, PageSize, PhysAddr, Rights, Walk, walk};

use crate::boot_info::{BootInfo, KERNEL};
use crate::cpu;
use crate::image;
use crate::own_tables::{OwnTables, virt};
use crate::places::{ADDRESS, LARGE, PRESENT, Tables};
use crate::window;

const PAGE: u64 = 4096;

const WRITE: u64 = 1 << 1;
const GLOBAL: u64 = 1 << 8;
const NO_EXECUTE: u64 = 1 << 63;
/// Bits that no entry here has: user, the three for caching, and those free for software. PAT of a
/// 4 KiB page is `LARGE`, that of a 2 MiB page is in `ADDRESS` and makes the frame a wrong one.
const OTHER: u64 = 1 << 2 | 1 << 3 | 1 << 4 | 0b111 << 9 | 0x7ff << 52;

/// Compares the image in the own tables with the image in the tables of the loader, which got it
/// from the headers of the kernel file. Only the tables of the CPU may differ: they were writable.
pub fn compare_image(info: &BootInfo, own: &OwnTables) {
    let direct_map = DirectMap {
        offset: info.hhdm_offset,
    };
    let loader = PhysAddr::new(cpu::top_table());
    let mut pages = 0;
    for address in (info.kernel_virt_base..)
        .step_by(PAGE as usize)
        .take((info.kernel_size / PAGE) as usize)
    {
        // SAFETY: the tables of the loader are in its direct map, and only the CPU writes to them.
        let mut before = unsafe { walk(loader, direct_map, cpu::physical_bits(), virt(address)) };
        if let Walk::Page(page) = &mut before {
            pages += 1;
            page.rights.global = true;
            page.rights.write &= !image::cpu_tables().contains(&address);
        }
        let now = own.tables().walk(virt(address));
        let same = match (before, now) {
            (Walk::NotPresent(_), Walk::NotPresent(_)) => true,
            _ => before == now,
        };
        assert!(same, "{address:#x}: {before:x?} before, now {now:x?}");
    }
    println!("CHECK image_as_loader_mapped_it pages={pages} differences=0");
}

/// A page, or several that follow each other in both kinds of addresses with the same rights.
struct Stretch {
    start: u64,
    physical: u64,
    length: u64,
    page: PageSize,
    /// Over all levels.
    rights: Rights,
}

/// Goes through all of the own tables and compares. Prints what is mapped if `show` is set.
pub fn check(info: &'static BootInfo, own: &OwnTables, show: bool) {
    let tables = Tables {
        direct_map: info.hhdm_offset,
    };
    let mut mapped = 0;
    let mut last: Option<Stretch> = None;
    let mut look = |page: Stretch| {
        for offset in (0..page.length).step_by(PAGE as usize) {
            let address = page.start + offset;
            let found = Some((page.physical + offset, page.rights));
            let expected = expected(info, own, address);
            assert!(
                found == expected,
                "{address:#x}: {found:x?} instead of {expected:x?}"
            );
        }
        mapped += page.length / PAGE;
        if let Some(last) = &mut last
            && last.start + last.length == page.start
            && last.physical + last.length == page.physical
            && (last.page, last.rights) == (page.page, page.rights)
        {
            last.length += page.length;
        } else if let Some(last) = last.replace(page)
            && show
        {
            print(info, own, &last);
        }
    };
    for_each_page(&tables, own.root(), 39, 0, (true, true), &mut look);
    if let Some(last) = &last
        && show
    {
        print(info, own, last);
    }
    assert!(cpu::has_global_pages(), "CR4.PGE is off");
    // Every page found was expected, so the same number means that none is missing.
    let count = expected_pages(info, own);
    assert!(mapped == count, "{mapped} pages instead of {count}");
    let (used, free) = (own.table_frames(), own.free_frames());
    assert!(
        used + free == pages(own.block()),
        "{used} frames in use and {free} free, others are lost"
    );
    println!("CHECK layout pages={mapped} differences=0 tables={used}");
}

/// Calls `look` for each page below a table, in the order of the addresses. `shift` is the number of
/// address bits below the index into the table, `start` the first address the table is for, and
/// `allowed` what the levels above allow: write and execute.
fn for_each_page(
    tables: &Tables,
    table: u64,
    shift: u32,
    start: u64,
    allowed: (bool, bool),
    look: &mut impl FnMut(Stretch),
) {
    for index in 0..512 {
        let entry = tables.entry(table, index);
        if entry & PRESENT == 0 {
            continue;
        }
        assert!(entry & OTHER == 0, "{entry:#x} in the table at {table:#x}");
        let write = allowed.0 && entry & WRITE != 0;
        let execute = allowed.1 && entry & NO_EXECUTE == 0;
        let mut address = start + (index << shift);
        if shift == 39 && index >= 256 {
            // Bits 63 to 48 are the same as bit 47.
            address |= 0xffff << 48;
        }
        let page = match shift {
            12 if entry & LARGE == 0 => PageSize::Small,
            21 if entry & LARGE != 0 => PageSize::Large,
            39 | 30 | 21 if entry & LARGE == 0 => {
                let below = entry & ADDRESS;
                for_each_page(tables, below, shift - 9, address, (write, execute), look);
                continue;
            }
            _ => panic!("{entry:#x} in the table at {table:#x}"),
        };
        look(Stretch {
            start: address,
            physical: entry & ADDRESS,
            length: page.bytes(),
            page,
            rights: Rights {
                write,
                execute,
                global: entry & GLOBAL != 0,
            },
        });
    }
}

/// Physical address and rights of the page that should be at this address, if any.
fn expected(info: &'static BootInfo, own: &OwnTables, address: u64) -> Option<(u64, Rights)> {
    let rights = |write| Rights {
        write,
        execute: false,
        global: true,
    };
    if address >= info.kernel_virt_base {
        let segment = image::segments()
            .into_iter()
            .find(|segment| segment.pages.contains(&address))?;
        Some((info.physical(address), segment.rights))
    } else if address >= window::START {
        let physical = address - window::START;
        (own.block().contains(&physical) || cpu_tables(info).contains(&physical))
            .then_some((physical, rights(true)))
    } else {
        let physical = address.checked_sub(info.hhdm_offset)?;
        in_direct_map(info, physical).then(|| (physical, rights(!own.block().contains(&physical))))
    }
}

fn in_direct_map(info: &'static BootInfo, physical: u64) -> bool {
    let region = info
        .regions()
        .find(|region| region.range().contains(&physical));
    info.framebuffer().contains(&physical)
        || region.is_some_and(|region| region.in_direct_map() && region.kind != KERNEL)
}

fn pages(range: Range<u64>) -> u64 {
    (range.end - range.start) / PAGE
}

fn expected_pages(info: &'static BootInfo, own: &OwnTables) -> u64 {
    let image: u64 = image::segments()
        .map(|segment| pages(segment.pages))
        .iter()
        .sum();
    let regions: u64 = info
        .regions()
        .filter(|region| region.in_direct_map() && region.kind != KERNEL)
        .map(|region| pages(region.range()))
        .sum();
    // A page of the framebuffer that is in a region too was counted with the region.
    let framebuffer = info.framebuffer().step_by(PAGE as usize).filter(|page| {
        !info
            .regions()
            .any(|region| region.in_direct_map() && region.range().contains(page))
    });
    let window = pages(own.block()) + pages(cpu_tables(info));
    image + regions + framebuffer.count() as u64 + window
}

/// Physical addresses.
fn cpu_tables(info: &BootInfo) -> Range<u64> {
    let pages = image::cpu_tables();
    info.physical(pages.start)..info.physical(pages.end)
}

fn print(info: &BootInfo, own: &OwnTables, stretch: &Stretch) {
    let name = if stretch.start >= info.kernel_virt_base {
        image::segments()
            .into_iter()
            .find(|segment| segment.pages.contains(&stretch.start))
            .map_or("unknown", |segment| segment.name)
    } else if stretch.start >= window::START {
        "window"
    } else if own.block().contains(&stretch.physical) {
        "page_tables"
    } else {
        "direct_map"
    };
    let mark = |on, letter| if on { letter } else { '-' };
    println!(
        "MAPPED from={:#x} length={:#x} physical={:#x} page={} rights=r{}{}{} name={name}",
        stretch.start,
        stretch.length,
        stretch.physical,
        match stretch.page {
            PageSize::Small => "4K",
            PageSize::Large => "2M",
        },
        mark(stretch.rights.write, 'w'),
        mark(stretch.rights.execute, 'x'),
        mark(stretch.rights.global, 'g'),
    );
}
