// SPDX-License-Identifier: GPL-2.0-or-later
//! A second walk, written from docs/cpu-rules.md. It shares nothing with the library: addresses are
//! plain numbers, entries are the 8 bytes from memory, and each bit is looked at on its own.
//!
//! `EFER.NXE` counts as on. Bits 29 to 13 of a 1 GiB entry are not in cpu-rules.md: Intel volume
//! 3A, table 5-16.

use crate::memory::Memory;

/// Bytes for each entry of a table, by the number of the level. The root has level 4.
pub fn span(level: u32) -> u64 {
    match level {
        1 => 4096,
        2 => 4096 * 512,
        3 => 4096 * 512 * 512,
        4 => 4096 * 512 * 512 * 512,
        _ => unreachable!(),
    }
}

/// Where the entry for `virt` is in a table of this level.
pub fn entry_address(table: u64, level: u32, virt: u64) -> u64 {
    table + virt / span(level) % 512 * 8
}

fn bit(entry: u64, number: u32) -> bool {
    entry >> number & 1 == 1
}

/// The number that bits `first` to 51 make up, with the lower ones as 0.
fn address(entry: u64, first: u32) -> u64 {
    (first..52)
        .filter(|number| bit(entry, *number))
        .map(|number| 1 << number)
        .sum()
}

/// What one entry says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    NotPresent,
    /// The reserved bits that are set.
    Reserved(u64),
    Table(u64),
    /// Start of the page. Its size is the span of the level.
    Page(u64),
}

/// `m` is the number of physical address bits.
pub fn decode(entry: u64, level: u32, m: u32) -> Entry {
    if !bit(entry, 0) {
        return Entry::NotPresent;
    }
    let is_page = level == 1 || (level < 4 && bit(entry, 7));
    let is_reserved = |number: u32| match (level, number) {
        (4, 7 | 8) => true,
        (3, 13..=29) if is_page => true,
        (2, 13..=20) if is_page => true,
        (_, 12..=51) => number >= m,
        _ => false,
    };
    let reserved: u64 = (0..64)
        .filter(|number| bit(entry, *number) && is_reserved(*number))
        .map(|number| 1 << number)
        .sum();
    match (reserved, is_page, level) {
        (1.., _, _) => Entry::Reserved(reserved),
        (_, false, _) => Entry::Table(address(entry, 12)),
        (_, true, 1) => Entry::Page(address(entry, 12)),
        // Bit 12 is PAT in the entry of a larger page.
        (_, true, _) => Entry::Page(address(entry, 13)),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found {
    Page {
        frame: u64,
        size: u64,
        write: bool,
        execute: bool,
        user: bool,
        global: bool,
    },
    /// Level of the table whose entry ends the walk.
    NotPresent(u32),
    Reserved(u32, u64),
    /// A table of this level is at an address without memory.
    NoMemory(u32),
}

/// A place in the middle of a walk, with what the entries above it allow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Way {
    pub level: u32,
    pub table: u64,
    pub write: bool,
    pub execute: bool,
    pub user: bool,
}

impl Way {
    pub fn from_root(root: u64) -> Self {
        Self {
            level: 4,
            table: root,
            write: true,
            execute: true,
            user: true,
        }
    }

    /// Reads one entry. `Ok` is the next table, `Err` the end of the walk.
    pub fn step(self, memory: &Memory, m: u32, virt: u64) -> Result<Self, Found> {
        let Self { level, table, .. } = self;
        let entry = memory
            .read(entry_address(table, level, virt))
            .ok_or(Found::NoMemory(level))?;
        let write = self.write && bit(entry, 1);
        let user = self.user && bit(entry, 2);
        let execute = self.execute && !bit(entry, 63);
        match decode(entry, level, m) {
            Entry::NotPresent => Err(Found::NotPresent(level)),
            Entry::Reserved(bits) => Err(Found::Reserved(level, bits)),
            Entry::Table(table) => Ok(Self {
                level: level - 1,
                table,
                write,
                execute,
                user,
            }),
            Entry::Page(frame) => Err(Found::Page {
                frame,
                size: span(level),
                write,
                execute,
                user,
                global: bit(entry, 8),
            }),
        }
    }

    pub fn finish(mut self, memory: &Memory, m: u32, virt: u64) -> Found {
        loop {
            match self.step(memory, m, virt) {
                Ok(next) => self = next,
                Err(found) => return found,
            }
        }
    }
}

/// Everything a tree contains, found by reading all entries of all tables. An entry with a bit that
/// nobody asked for is an error: user mode, memory types, free bits.
#[derive(Default)]
pub struct Tree {
    /// The first address of each page.
    pub pages: Vec<u64>,
    /// Every table as often as an entry leads to it, the root included.
    pub tables: Vec<u64>,
}

impl Tree {
    pub fn read(memory: &Memory, m: u32, root: u64) -> Self {
        let mut tree = Self::default();
        tree.add(memory, m, root, 4, 0);
        tree
    }

    fn add(&mut self, memory: &Memory, m: u32, table: u64, level: u32, first: u64) {
        self.tables.push(table);
        for index in 0..512 {
            let mut virt = first + index * span(level);
            if level == 4 && index >= 256 {
                // Bits 63 to 48 repeat bit 47.
                virt += 0xffff << 48;
            }
            let entry = memory.read(entry_address(table, level, virt)).unwrap();
            match decode(entry, level, m) {
                Entry::NotPresent => assert_eq!(entry, 0, "level {level}, {virt:x}"),
                Entry::Reserved(bits) => panic!("reserved bits {bits:x} for {virt:x}"),
                Entry::Table(next) => {
                    only_bits(entry - next, &[0, 1, 5, 63]);
                    self.add(memory, m, next, level - 1, virt);
                }
                Entry::Page(frame) => {
                    let large = if level == 1 { 0 } else { 7 };
                    only_bits(entry - frame, &[0, 1, 5, 6, 8, 63, large]);
                    self.pages.push(virt);
                }
            }
        }
    }
}

fn only_bits(entry: u64, allowed: &[u32]) {
    let other = (0..64).find(|number| bit(entry, *number) && !allowed.contains(number));
    assert_eq!(other, None, "a bit nobody asked for in {entry:x}");
}
