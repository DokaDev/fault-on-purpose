// SPDX-License-Identifier: GPL-2.0-or-later
//! The page tables the kernel builds itself. Every page in them is global.
//!
//! | From | What | Rights |
//! |---|---|---|
//! | `0` | nothing in the whole lower half | |
//! | start of the direct map | the regions of the memory map that boot-info.md names, and the framebuffer | read, write |
//! | | in it: the block with the page tables | read |
//! | | in it: the kernel image | not mapped |
//! | `window::START` | the page tables and the page with the tables of the CPU | read, write |
//! | `EXPERIMENTS` | nothing, except while an experiment runs | |
//! | the address it is linked at | the kernel image, each segment by itself | as in image.rs |
//!
//! The kernel image is taken out of the direct map as a whole. Read-only would be enough for code
//! and constants, but data and stacks would still be writable at a second address, and nobody
//! needs that address: everything in the image is used at the one it is linked at. The cost is the
//! same, 4 KiB pages around the image either way. The price is that code which goes through all of
//! physical memory has to leave out the image.
//!
//! The page tables stay in the direct map, read-only. So they can still be followed there, by
//! layout.rs for example, and `CR0.WP` off would be enough to write to them.

use core::ops::Range;

use page_table_protection::{
    DirectMap, Flush, Frames, Level, PageSize, PageTables, PhysAddr, Rights, VirtAddr,
};

use crate::boot_info::{BootInfo, KERNEL};
use crate::cpu;
use crate::image;
use crate::memory::Memory;
use crate::window;

/// Addresses for the pages of experiments.
pub const EXPERIMENTS: u64 = 0xffff_e000_0000_0000;

const SMALL: u64 = PageSize::Small.bytes();
const LARGE: u64 = PageSize::Large.bytes();

/// How many frames are kept for page tables, 2 MiB.
const FRAMES: u64 = LARGE / SMALL;

const READ: Rights = Rights {
    write: false,
    execute: false,
    global: true,
};
const READ_WRITE: Rights = Rights {
    write: true,
    ..READ
};

pub fn virt(address: u64) -> VirtAddr {
    VirtAddr::new(address).expect("an address that is canonical")
}

/// Frames for page tables, all from one block of 2 MiB. In the direct map the block is one 2 MiB page
/// that is read-only. With single frames from anywhere, a 2 MiB page would have to be split for
/// nearly each of them, and the split needs a frame for a table itself.
///
/// The block is not extended. It is enough for about 400 GiB of memory: one table for each GiB, and
/// some for the edges of the regions.
pub struct TableFrames {
    /// Physical address.
    block: u64,
    /// One bit for each frame, 1 if it is free.
    free: [u64; FRAMES as usize / 64],
}

impl TableFrames {
    fn new(memory: &mut Memory) -> TableFrames {
        TableFrames {
            block: memory.take(FRAMES),
            free: [u64::MAX; _],
        }
    }

    /// Physical addresses.
    pub fn block(&self) -> Range<u64> {
        self.block..self.block + LARGE
    }
}

// SAFETY: the block is memory from the allocator that is not given to anybody else. The bits say
// which frames of it are out. It can be written in the direct map of the loader, and in the window
// from the moment the own tables are loaded.
unsafe impl Frames for TableFrames {
    fn take(&mut self) -> Option<PhysAddr> {
        let word = self.free.iter().position(|bits| *bits != 0)?;
        let bit = self.free[word].trailing_zeros();
        self.free[word] &= !(1 << bit);
        let index = word as u64 * 64 + u64::from(bit);
        Some(PhysAddr::new(self.block + index * SMALL))
    }

    fn give_back(&mut self, frame: PhysAddr) {
        let index = (frame.get() - self.block) / SMALL;
        self.free[index as usize / 64] |= 1 << (index % 64);
    }
}

pub struct OwnTables {
    tables: PageTables,
    frames: TableFrames,
}

impl OwnTables {
    /// Builds the tables. The CPU does not use them yet.
    pub fn build(info: &'static BootInfo, memory: &mut Memory) -> OwnTables {
        let mut frames = TableFrames::new(memory);
        let direct_map = DirectMap {
            offset: info.hhdm_offset,
        };
        // SAFETY: the tables of the loader are in use, and in its direct map all memory from the
        // allocator can be read and written. `load` changes the address before that ends.
        let tables =
            unsafe { PageTables::new(direct_map, cpu::physical_bits(), &mut frames) }.unwrap();
        let mut own = OwnTables { tables, frames };
        let root = own.table_frames();

        for segment in image::segments() {
            let Range { start, end } = segment.pages;
            let frames = info.physical(start)..info.physical(end);
            own.map_range(start, frames, segment.rights);
        }
        let with_image = own.table_frames();

        let mut end = 0;
        while let Some(stretch) = next_stretch(info, end) {
            end = stretch.end;
            own.map_range(info.hhdm_offset + stretch.start, stretch, READ_WRITE);
        }
        assert!(
            info.hhdm_offset + end <= window::START && window::START + end <= EXPERIMENTS,
            "memory ends at {end:#x}, too high for this layout"
        );
        let block = own.frames.block();
        let block_page = virt(info.hhdm_offset + block.start);
        let flush = own.tables.set_rights(block_page, PageSize::Large, READ);
        // These tables are not in use yet, so the CPU holds nothing from them.
        flush.unwrap().leave_old_translations();
        let with_direct_map = own.table_frames();

        let cpu_tables = image::cpu_tables();
        let cpu_tables = info.physical(cpu_tables.start)..info.physical(cpu_tables.end);
        for frames in [block, cpu_tables] {
            own.map_range(window::START + frames.start, frames, READ_WRITE);
        }
        println!(
            "TABLES frames={} root={root} image={} direct_map={} window={} kept={FRAMES}",
            own.table_frames(),
            with_image - root,
            with_direct_map - with_image,
            own.table_frames() - with_direct_map,
        );
        own
    }

    /// Changes from the tables of the loader to these. Code, stack, interrupt table, segment table
    /// and task state segment are in the image, which has the same addresses in both. The serial
    /// port is not reached through memory.
    pub fn load(&mut self, info: &BootInfo) {
        // SAFETY: `layout::compare_image` found the image as the loader mapped it, and `build`
        // mapped the direct map at the same place. Nothing else is in use.
        unsafe { cpu::load_top_table(self.root()) };
        window::open(info);
        // SAFETY: the window and the direct map both have the whole block that the frames come from.
        // Where it is read-only, `window::change` makes the write possible.
        unsafe { self.tables.reach_tables_at(window::page_tables(info)) };
    }

    /// Changes the tables while they are in use.
    pub fn change<R>(&mut self, write: impl FnOnce(&mut PageTables, &mut TableFrames) -> R) -> R {
        window::change(|| write(&mut self.tables, &mut self.frames))
    }

    /// Writes the entry of the page directory for this address. It must not lead to a table.
    pub fn write_directory_entry(&mut self, address: u64, entry: u64) {
        const PRESENT: u64 = 1 << 0;
        const LARGE_PAGE: u64 = 1 << 7;
        assert!(entry & PRESENT == 0 || entry & LARGE_PAGE != 0);
        let written = self.change(|tables, _| {
            // SAFETY: checked above: not a way to a table.
            unsafe { tables.experiment_write_raw(virt(address), Level::Pd, entry) }
        });
        let (_, flush) = written.expect("a page directory for the address");
        carry_out(flush);
    }

    /// Takes the tables that lead to this address and map nothing out of use.
    pub fn remove_empty_tables(&mut self, address: u64) {
        self.change(|tables, frames| {
            let (detached, flush) = tables.detach_empty_tables(virt(address));
            carry_out(flush);
            // SAFETY: they come from these tables, and the CPU was told.
            unsafe { tables.give_back(detached, frames) };
        });
    }

    pub fn tables(&self) -> &PageTables {
        &self.tables
    }

    /// Physical address.
    pub fn root(&self) -> u64 {
        self.tables.root().get()
    }

    pub fn table_frames(&self) -> u64 {
        self.tables.table_frames()
    }

    pub fn free_frames(&self) -> u64 {
        self.frames
            .free
            .iter()
            .map(|bits| u64::from(bits.count_ones()))
            .sum()
    }

    /// Physical addresses of the block that the tables lie in.
    pub fn block(&self) -> Range<u64> {
        self.frames.block()
    }

    /// Maps whole pages in a row, with 2 MiB pages where both addresses allow it.
    fn map_range(&mut self, start: u64, physical: Range<u64>, rights: Rights) {
        let mut frame = physical.start;
        while frame < physical.end {
            let address = start + (frame - physical.start);
            let fits = (frame | address).is_multiple_of(LARGE) && physical.end - frame >= LARGE;
            let size = if fits {
                PageSize::Large
            } else {
                PageSize::Small
            };
            self.tables
                .map(
                    &mut self.frames,
                    virt(address),
                    PhysAddr::new(frame),
                    size,
                    rights,
                )
                .unwrap_or_else(|error| panic!("{address:#x} to {frame:#x}: {error:?}"));
            frame += size.bytes();
        }
    }
}

/// The first stretch of physical memory at or behind `from` that belongs in the direct map. Regions
/// that touch are joined, so a 2 MiB page can reach over the border between them.
pub fn next_stretch(info: &'static BootInfo, from: u64) -> Option<Range<u64>> {
    let parts = || {
        info.regions()
            .filter(|region| region.in_direct_map() && region.kind != KERNEL)
            .map(|region| region.range())
            .chain([info.framebuffer()])
    };
    let start = parts()
        .filter(|part| part.end > from)
        .map(|part| part.start.max(from))
        .min()?;
    let mut end = start;
    while let Some(part) = parts().find(|part| part.start <= end && part.end > end) {
        end = part.end;
    }
    Some(start..end)
}

/// Tells the CPU what the library says it has to be told.
pub fn carry_out(flush: Flush) {
    match flush {
        Flush::Nothing => {}
        Flush::Address(page) => cpu::flush_page(page.get()),
        Flush::Everything => cpu::flush_everything(),
    }
}
