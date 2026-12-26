// SPDX-License-Identifier: GPL-2.0-or-later
//! Changes that a kernel does not need. The experiments use them to see what the CPU does.

use crate::entry::{Entry, Kind, Slot};
use crate::{Error, Flush, Level, PageTables, VirtAddr};

impl PageTables {
    /// Sets the rights of the upper entry for `virt` in the table of this level. They hold for
    /// everything below it, in addition to the rights of each page. `true` for both is what `map`
    /// writes.
    ///
    /// AMD asks to clear an upper entry and to flush before it is changed. That would unmap
    /// everything below it for a moment. Here it changes in one write.
    pub fn experiment_restrict_upper(
        &mut self,
        virt: VirtAddr,
        level: Level,
        write: bool,
        execute: bool,
    ) -> Result<Flush, Error> {
        let slot = self.slot_at(virt, level)?;
        match self.kind(slot, level) {
            Kind::NotPresent => return Err(Error::NotMapped),
            Kind::ReservedBit => return Err(Error::ReservedBit),
            Kind::Page => return Err(Error::NotUpper),
            Kind::Table(..) => {}
        }
        let old = self.read(slot);
        let new = old.with_upper_rights(write, execute);
        if new == old {
            return Ok(Flush::Nothing);
        }
        self.write(slot, new);
        // The translations of all pages below hold the combined rights.
        Ok(Flush::Everything)
    }

    /// The entry for `virt` in the table of this level, as it is in memory. The CPU sets bit 5
    /// (accessed) and bit 6 (dirty) on its own.
    pub fn raw_entry(&self, virt: VirtAddr, level: Level) -> Result<u64, Error> {
        Ok(self.read(self.slot_at(virt, level)?).0)
    }

    /// Writes any value as the entry for `virt` in the table of this level, and returns the old
    /// one. The table has to exist, otherwise the error is `NotMapped`.
    ///
    /// Tables below an entry that is overwritten are not given back and still count as used. They
    /// are in the tree again once the old value is.
    ///
    /// # Safety
    /// If the CPU would take the value for a way to a table, there is a table of this tree. It is
    /// in the tree at one place only by the time another function changes something.
    pub unsafe fn experiment_write_raw(
        &mut self,
        virt: VirtAddr,
        level: Level,
        value: u64,
    ) -> Result<(u64, Flush), Error> {
        let slot = self.slot_at(virt, level)?;
        let old = self.read(slot);
        let was_usable = !matches!(self.kind(slot, level), Kind::NotPresent | Kind::ReservedBit);
        self.write(slot, Entry(value));
        let flush = if old.0 == value || !was_usable {
            Flush::Nothing
        } else if level == Level::Pt {
            Flush::Address(virt)
        } else {
            Flush::Everything
        };
        Ok((old.0, flush))
    }

    fn slot_at(&self, virt: VirtAddr, level: Level) -> Result<Slot, Error> {
        match self.descend(virt, level)? {
            (slot, reached) if reached == level => Ok(slot),
            _ => Err(Error::NotMapped),
        }
    }
}
