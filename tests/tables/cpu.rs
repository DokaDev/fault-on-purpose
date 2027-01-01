// SPDX-License-Identifier: GPL-2.0-or-later
//! A CPU that keeps every translation and every upper entry it ever saw until it is told to drop
//! them. A real one may drop them at any time; this one is the worst that the manuals allow
//! (docs/cpu-rules.md, "Old entries"):
//! - It looks at addresses nobody used, at any time, also between a change and its flush.
//! - It goes on from an old upper entry with what is in memory now.
//! - It keeps a 2 MiB page as 512 small translations.
//! - `INVLPG` removes only the upper entries that lead to the address (AMD with `EFER.TCE` = 1).

use std::collections::BTreeMap;

use page_table_protection::Flush;

use crate::memory::Memory;
use crate::slow_walk::{Found, Way, entry_address, span};

const ACCESSED: u64 = 1 << 5;
const DIRTY: u64 = 1 << 6;

pub struct Cpu {
    root: u64,
    physical_bits: u32,
    /// By the first address of a 4 KiB piece.
    translations: BTreeMap<u64, Vec<Found>>,
    /// Old upper entries: by the level of the entry and the first address it is for, the place
    /// where the walk goes on.
    upper: BTreeMap<(u32, u64), Vec<Way>>,
}

fn keep<K: Ord, T: PartialEq>(map: &mut BTreeMap<K, Vec<T>>, key: K, value: T) {
    let values = map.entry(key).or_default();
    if !values.contains(&value) {
        values.push(value);
    }
}

fn start(virt: u64, size: u64) -> u64 {
    virt - virt % size
}

impl Cpu {
    pub fn new(root: u64, physical_bits: u32) -> Self {
        Self {
            root,
            physical_bits,
            translations: BTreeMap::new(),
            upper: BTreeMap::new(),
        }
    }

    /// Where a walk for this address may begin: at the root, or behind any upper entry kept.
    fn beginnings(&self, virt: u64) -> Vec<Way> {
        let kept = (2..=4).filter_map(|level| self.upper.get(&(level, start(virt, span(level)))));
        let mut ways = vec![Way::from_root(self.root)];
        ways.extend(kept.flatten());
        ways
    }

    /// Everything an access to this address could find.
    pub fn possible(&self, memory: &Memory, virt: u64) -> Vec<Found> {
        let mut found = self
            .translations
            .get(&start(virt, 4096))
            .cloned()
            .unwrap_or_default();
        for way in self.beginnings(virt) {
            found.push(way.finish(memory, self.physical_bits, virt));
        }
        found
    }

    /// Uses the address in every possible way and keeps what is found.
    pub fn touch(&mut self, memory: &Memory, virt: u64) {
        for mut way in self.beginnings(virt) {
            loop {
                let step = way.step(memory, self.physical_bits, virt);
                if let Ok(_) | Err(Found::Page { .. }) = step {
                    let entry = entry_address(way.table, way.level, virt);
                    let mut marks = ACCESSED;
                    if let Err(Found::Page { write: true, .. }) = step {
                        marks |= DIRTY;
                    }
                    memory.write(entry, memory.read(entry).unwrap() | marks);
                }
                match step {
                    Ok(next) => {
                        let first = start(virt, span(way.level));
                        keep(&mut self.upper, (way.level, first), next);
                        way = next;
                    }
                    Err(page @ Found::Page { .. }) => {
                        keep(&mut self.translations, start(virt, 4096), page);
                        break;
                    }
                    // Nothing is kept from an entry that is not present or has a reserved bit set.
                    Err(_) => break,
                }
            }
        }
    }

    pub fn flush(&mut self, memory: &Memory, flush: Flush) {
        match flush {
            Flush::Nothing => {}
            Flush::Address(virt) => self.invlpg(memory, virt.get()),
            Flush::Everything => {
                self.translations.clear();
                self.upper.clear();
            }
        }
    }

    fn invlpg(&mut self, memory: &Memory, virt: u64) {
        let now = Way::from_root(self.root).finish(memory, self.physical_bits, virt);
        for (piece, kept) in &mut self.translations {
            kept.retain(|found| {
                let Found::Page { size, .. } = *found else {
                    unreachable!()
                };
                // All pieces of a large page go, but only if the tables do not say by now that the
                // address is in a smaller one.
                let smaller_now = matches!(now, Found::Page { size: now, .. } if now < size);
                let reach = if smaller_now { 4096 } else { size };
                start(*piece, reach) != start(virt, reach)
            });
        }
        for level in 2..=4 {
            self.upper.remove(&(level, start(virt, span(level))));
        }
    }
}
