// SPDX-License-Identifier: GPL-2.0-or-later
//! Map, unmap, change, split.
//!
//! A table that becomes empty stays where it is. `detach_empty_tables` takes it out of the tree,
//! `give_back` returns the frame, and the flush lies between the two. Giving it back at once would
//! be wrong for two reasons:
//! - The CPU may hold the upper entry that led to the table until the flush. If somebody writes to
//!   the frame before that, the CPU reads those bytes as entries, for any address below the upper
//!   entry. A flush of the one address that was unmapped does not remove what it found.
//! - The experiments leave out flushes on purpose. They are to see the old entry of the page, not
//!   whatever the next owner of the frame wrote.
//!
//! The price is up to one frame for each 2 MiB that was in use once. The next page there needs no
//! new table.

use crate::entry::{ENTRIES, Entry, Kind, Slot};
use crate::{
    DirectMap, Error, Flush, Frames, Level, PageSize, PhysAddr, Rights, VirtAddr, Walk, walk,
};

/// One tree of tables. Dropping it leaves the tables as they are.
///
/// The functions are not marked unsafe, though they can take away memory that is in use: they only
/// write to the frames of the tables, which nobody else uses. What the entries say has an effect
/// from the moment the root is loaded into `CR3`. Whoever does that answers for all later changes.
/// `EFER.NXE` has to be on before that, otherwise bit 63 is reserved.
pub struct PageTables {
    root: PhysAddr,
    memory: DirectMap,
    physical_bits: u32,
    /// Includes the root and what was detached and not given back.
    table_frames: u64,
}

/// Tables that were taken out of the tree. They stay empty until they are given back, because the
/// CPU may still read them.
#[must_use = "the frames are lost unless they go to `PageTables::give_back`"]
#[derive(Debug, PartialEq, Eq)]
pub struct DetachedTables {
    /// At most one for each level below the root.
    frames: [Option<PhysAddr>; 3],
}

impl PageTables {
    /// An empty tree: only a root, nothing mapped. `physical_bits` is the number of physical
    /// address bits, CPUID Fn8000_0008 EAX[7:0].
    ///
    /// # Safety
    /// `memory` is the direct map that [`Frames`] speaks of: every frame handed out for these tables,
    /// now and later, can be read and written there for as long as they are used.
    pub unsafe fn new(
        memory: DirectMap,
        physical_bits: u32,
        frames: &mut impl Frames,
    ) -> Result<Self, Error> {
        if !(32..=52).contains(&physical_bits) {
            return Err(Error::BadPhysicalBits);
        }
        let root = frames.take().ok_or(Error::NoFrame)?;
        let tables = Self {
            root,
            memory,
            physical_bits,
            table_frames: 1,
        };
        tables.fill(root, |_| Entry::NONE);
        Ok(tables)
    }

    /// From now on the tables are read and written at another address. For a kernel that builds them
    /// where it can write to all memory, and makes their frames read-only there afterwards.
    ///
    /// # Safety
    /// As for `new`, also for the frames that are already in use.
    pub unsafe fn reach_tables_at(&mut self, memory: DirectMap) {
        self.memory = memory;
    }

    /// The value for `CR3`.
    pub fn root(&self) -> PhysAddr {
        self.root
    }

    /// Frames in use for tables, the root included. Detached tables count until they are given
    /// back.
    pub fn table_frames(&self) -> u64 {
        self.table_frames
    }

    pub fn walk(&self, virt: VirtAddr) -> Walk {
        // SAFETY: `new` asked for the direct map, and only `self` changes the tables.
        unsafe { walk(self.root, self.memory, self.physical_bits, virt) }
    }

    /// Needs no flush: the CPU keeps nothing about an entry that is not present. This holds only if
    /// the flush for what was mapped there before was carried out.
    pub fn map(
        &mut self,
        frames: &mut impl Frames,
        virt: VirtAddr,
        phys: PhysAddr,
        size: PageSize,
        rights: Rights,
    ) -> Result<(), Error> {
        self.check_frame(phys, size)?;
        if !virt.is_start_of(size) {
            return Err(Error::NotAligned);
        }
        let target = Level::of(size);
        let (slot, level) = self.descend(virt, target)?;
        match self.kind(slot, level) {
            Kind::NotPresent => {}
            Kind::ReservedBit => return Err(Error::ReservedBit),
            Kind::Table(..) => return Err(Error::SmallPages),
            Kind::Page => return Err(Error::AlreadyMapped),
        }

        // The levels without a table, from the bottom up. All frames are taken before the first
        // write, so there is nothing to undo in the tables if one is missing.
        let levels = &Level::UPWARDS[target as usize - 1..level as usize - 1];
        let mut taken = [PhysAddr::new(0); 3];
        for count in 0..levels.len() {
            let Some(frame) = frames.take() else {
                for frame in &taken[..count] {
                    frames.give_back(*frame);
                }
                return Err(Error::NoFrame);
            };
            taken[count] = frame;
        }

        let mut entry = Entry::page(phys, size, rights);
        for (table, level) in taken.into_iter().zip(levels) {
            self.fill(table, |_| Entry::NONE);
            self.write(Slot::of(table, *level, virt), entry);
            entry = Entry::table(table);
            self.table_frames += 1;
        }
        // The only write to a table the CPU can already see.
        self.write(slot, entry);
        Ok(())
    }

    /// Returns the frame that was mapped. It must not be used for something else before the flush.
    pub fn unmap(&mut self, virt: VirtAddr, size: PageSize) -> Result<(PhysAddr, Flush), Error> {
        let (slot, entry) = self.page(virt, size)?;
        self.write(slot, Entry::NONE);
        Ok((entry.frame(size), Flush::Address(virt)))
    }

    pub fn set_rights(
        &mut self,
        virt: VirtAddr,
        size: PageSize,
        rights: Rights,
    ) -> Result<Flush, Error> {
        let (slot, entry) = self.page(virt, size)?;
        Ok(self.change(slot, entry, entry.with_rights(rights), virt))
    }

    /// Puts another frame at the same address, with the same rights. Returns the old frame, which
    /// must not be used for something else before the flush.
    ///
    /// The accessed and dirty bits stay too, so afterwards they may tell of the old frame.
    pub fn replace_frame(
        &mut self,
        virt: VirtAddr,
        size: PageSize,
        phys: PhysAddr,
    ) -> Result<(PhysAddr, Flush), Error> {
        self.check_frame(phys, size)?;
        let (slot, entry) = self.page(virt, size)?;
        let flush = self.change(slot, entry, entry.with_frame(phys, size), virt);
        Ok((entry.frame(size), flush))
    }

    /// Turns a 2 MiB page into 512 pages of 4 KiB with the same frames and rights.
    ///
    /// The old translation still leads to the right place, but until it is gone the CPU may hold
    /// both sizes for one address. `Address` would not be enough: the CPU may keep a 2 MiB page as
    /// many small translations, and `INVLPG` removes all of them only as long as the tables still
    /// have the large page.
    ///
    /// The entry goes from page to table in one write. Intel asks for a cleared entry and a flush in
    /// between only if the frame or the rights change together with the size (§5.10.4.2). Clearing
    /// it would unmap 2 MiB for a moment, and this code or its stack may be there.
    pub fn split(&mut self, frames: &mut impl Frames, virt: VirtAddr) -> Result<Flush, Error> {
        let (slot, large) = self.page(virt, PageSize::Large)?;
        let table = frames.take().ok_or(Error::NoFrame)?;
        self.fill(table, |index| large.small_part(index));
        self.write(slot, Entry::table(table));
        self.table_frames += 1;
        Ok(Flush::Everything)
    }

    /// Takes the tables on the way to `virt` out of the tree if nothing is mapped in them. The root
    /// stays. The frames go back with `give_back`, after the flush.
    ///
    /// One address is enough for the flush: it removes the upper entries that lead to it, and those
    /// are the ones cleared here.
    pub fn detach_empty_tables(&mut self, virt: VirtAddr) -> (DetachedTables, Flush) {
        let mut frames = [None; 3];
        // From the bottom up: without its last table, the table above may be empty too.
        for (frame, level) in frames.iter_mut().zip(&Level::UPWARDS[1..]) {
            if let Ok((slot, reached)) = self.descend(virt, *level)
                && reached == *level
                && let Kind::Table(table, _) = self.kind(slot, reached)
                && self.is_empty(table)
            {
                self.write(slot, Entry::NONE);
                *frame = Some(table);
            }
        }
        let flush = if frames == [None; 3] {
            Flush::Nothing
        } else {
            Flush::Address(virt)
        };
        (DetachedTables { frames }, flush)
    }

    /// # Safety
    /// The tables were detached from `self`, and the flush that came with them was carried out.
    /// Otherwise the CPU may read as entries what the next owner writes to the frames.
    pub unsafe fn give_back(&mut self, tables: DetachedTables, frames: &mut impl Frames) {
        for frame in tables.frames.into_iter().flatten() {
            frames.give_back(frame);
            self.table_frames -= 1;
        }
    }

    fn check_frame(&self, phys: PhysAddr, size: PageSize) -> Result<(), Error> {
        if !phys.is_start_of(size) {
            return Err(Error::NotAligned);
        }
        if phys.get() >> self.physical_bits != 0 {
            return Err(Error::PhysicalTooLarge);
        }
        Ok(())
    }

    /// Follows `virt` down to the entry at level `target`. If an entry above it is not present, the
    /// way ends there. Returns the entry reached and its level.
    pub(crate) fn descend(&self, virt: VirtAddr, target: Level) -> Result<(Slot, Level), Error> {
        let mut table = self.root;
        let mut level = Level::Pml4;
        loop {
            let slot = Slot::of(table, level, virt);
            if level == target {
                return Ok((slot, level));
            }
            match self.kind(slot, level) {
                Kind::NotPresent => return Ok((slot, level)),
                Kind::ReservedBit => return Err(Error::ReservedBit),
                Kind::Page => return Err(Error::InsideLargePage),
                Kind::Table(next, below) => (table, level) = (next, below),
            }
        }
    }

    /// The entry that maps the page of this size at `virt`.
    fn page(&self, virt: VirtAddr, size: PageSize) -> Result<(Slot, Entry), Error> {
        if !virt.is_start_of(size) {
            return Err(Error::NotAligned);
        }
        let (slot, level) = self.descend(virt, Level::of(size))?;
        match self.kind(slot, level) {
            Kind::NotPresent => Err(Error::NotMapped),
            Kind::ReservedBit => Err(Error::ReservedBit),
            Kind::Table(..) => Err(Error::SmallPages),
            Kind::Page => Ok((slot, self.read(slot))),
        }
    }

    /// Writes the entry of a page if it is a new one. If the CPU sets the accessed or dirty bit after
    /// `old` was read, that is lost. Nothing here depends on these bits.
    fn change(&mut self, slot: Slot, old: Entry, new: Entry, virt: VirtAddr) -> Flush {
        if new == old {
            return Flush::Nothing;
        }
        self.write(slot, new);
        Flush::Address(virt)
    }

    fn is_empty(&self, table: PhysAddr) -> bool {
        (0..ENTRIES).all(|index| !self.read(Slot::nth(table, index)).is_present())
    }

    fn fill(&self, table: PhysAddr, entry: impl Fn(usize) -> Entry) {
        for index in 0..ENTRIES {
            self.write(Slot::nth(table, index), entry(index));
        }
    }

    pub(crate) fn kind(&self, slot: Slot, level: Level) -> Kind {
        self.read(slot).kind(level, self.physical_bits)
    }

    pub(crate) fn read(&self, slot: Slot) -> Entry {
        // SAFETY: every slot is in a table of this tree, whose frame came from `Frames`, and `new`
        // asked for the direct map.
        unsafe { slot.read(self.memory) }
    }

    pub(crate) fn write(&self, slot: Slot, entry: Entry) {
        // SAFETY: as in `read`. `Frames` promises that nobody else uses the frame.
        unsafe { slot.write(self.memory, entry) }
    }
}
