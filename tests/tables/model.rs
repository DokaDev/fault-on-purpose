// SPDX-License-Identifier: GPL-2.0-or-later
//! What the tables should contain: a map from address to page, and a list of the tables that must
//! exist. It says which answer a request should get.

use std::collections::BTreeMap;

use page_table_protection::{Error, Flush, Level, PageSize, PhysAddr, Rights, VirtAddr};

use crate::slow_walk::{Found, span};

#[derive(Clone, Copy, Debug)]
pub enum Request {
    Map(u64, u64, PageSize, Rights),
    Unmap(u64, PageSize),
    SetRights(u64, PageSize, Rights),
    ReplaceFrame(u64, PageSize, u64),
    Split(u64),
    Detach(u64),
    /// Write and execute.
    RestrictUpper(u64, Level, bool, bool),
}

/// What a request returns if it is carried out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Answer {
    pub flush: Flush,
    /// The frame that was mapped before.
    pub frame: Option<PhysAddr>,
    /// Tables taken out of the tree.
    pub detached: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct Page {
    pub phys: u64,
    pub size: PageSize,
    pub rights: Rights,
}

pub struct Model {
    pub physical_bits: u32,
    pub pages: BTreeMap<u64, Page>,
    /// Without the root: level of the table and the first address it is for. The value is what the
    /// entry that leads to it allows, write and execute.
    pub tables: BTreeMap<(u32, u64), (bool, bool)>,
}

/// The first address that a table of this level is for.
fn start_of_table(level: u32, virt: u64) -> u64 {
    virt - virt % span(level + 1)
}

impl Model {
    pub fn new(physical_bits: u32) -> Self {
        Self {
            physical_bits,
            pages: BTreeMap::new(),
            tables: BTreeMap::new(),
        }
    }

    fn has_table(&self, level: u32, virt: u64) -> bool {
        level == 4
            || self
                .tables
                .contains_key(&(level, start_of_table(level, virt)))
    }

    /// The page that contains the address, and its first address.
    pub fn page_at(&self, virt: u64) -> Option<(u64, Page)> {
        let (start, page) = self.pages.range(..=virt).next_back()?;
        (virt - start < page.size.bytes()).then_some((*start, *page))
    }

    /// What a walk should find.
    pub fn look_up(&self, virt: u64) -> Found {
        let Some((_, page)) = self.page_at(virt) else {
            let level = (1..=4).find(|level| self.has_table(*level, virt));
            return Found::NotPresent(level.unwrap());
        };
        let (mut write, mut execute) = (page.rights.write, page.rights.execute);
        for level in 1..4 {
            // A 2 MiB page has no table of level 1.
            if let Some(allowed) = self.tables.get(&(level, start_of_table(level, virt))) {
                write &= allowed.0;
                execute &= allowed.1;
            }
        }
        Found::Page {
            frame: page.phys,
            size: page.size.bytes(),
            write,
            execute,
            user: false,
            global: page.rights.global,
        }
    }

    /// Carries the request out in the model. The error is a list if there is more than one reason
    /// to refuse, any of them is right. `free` is the number of frames left for tables.
    pub fn apply(&mut self, request: Request, free: usize) -> Result<Answer, Vec<Error>> {
        let flush_at = |virt| Flush::Address(VirtAddr::new(virt).unwrap());
        let mut answer = Answer {
            flush: Flush::Nothing,
            frame: None,
            detached: 0,
        };
        match request {
            Request::Map(virt, phys, size, rights) => {
                let mut errors = self.bad_frame(phys, size);
                match self.existing(virt, size) {
                    Ok(_) => errors.push(Error::AlreadyMapped),
                    Err(error) if error != Error::NotMapped => errors.push(error),
                    Err(_) => {}
                }
                let lowest = if size == PageSize::Small { 1 } else { 2 };
                let missing: Vec<u32> = (lowest..4)
                    .filter(|level| !self.has_table(*level, virt))
                    .collect();
                if errors.is_empty() && missing.len() > free {
                    errors.push(Error::NoFrame);
                }
                refuse(errors)?;
                for level in missing {
                    let start = start_of_table(level, virt);
                    self.tables.insert((level, start), (true, true));
                }
                self.pages.insert(virt, Page { phys, size, rights });
            }
            Request::Unmap(virt, size) => {
                let page = self.existing(virt, size).map_err(|error| vec![error])?;
                self.pages.remove(&virt);
                answer.frame = Some(PhysAddr::new(page.phys));
                answer.flush = flush_at(virt);
            }
            Request::SetRights(virt, size, rights) => {
                let page = self.existing(virt, size).map_err(|error| vec![error])?;
                self.pages.insert(virt, Page { rights, ..page });
                if rights != page.rights {
                    answer.flush = flush_at(virt);
                }
            }
            Request::ReplaceFrame(virt, size, phys) => {
                let mut errors = self.bad_frame(phys, size);
                let page = self.existing(virt, size);
                errors.extend(page.err());
                refuse(errors)?;
                let page = page.unwrap();
                self.pages.insert(virt, Page { phys, ..page });
                answer.frame = Some(PhysAddr::new(page.phys));
                if phys != page.phys {
                    answer.flush = flush_at(virt);
                }
            }
            Request::Split(virt) => {
                let large = self
                    .existing(virt, PageSize::Large)
                    .map_err(|error| vec![error])?;
                if free == 0 {
                    return Err(vec![Error::NoFrame]);
                }
                for offset in (0..span(2)).step_by(4096) {
                    let page = Page {
                        phys: large.phys + offset,
                        size: PageSize::Small,
                        rights: large.rights,
                    };
                    self.pages.insert(virt + offset, page);
                }
                self.tables.insert((1, virt), (true, true));
                answer.flush = Flush::Everything;
            }
            Request::Detach(virt) => {
                for level in 1..4 {
                    let start = start_of_table(level, virt);
                    let last = start + (span(level + 1) - 1);
                    let has_page = self.pages.range(start..=last).next().is_some();
                    let has_table = self
                        .tables
                        .keys()
                        .any(|(below, first)| *below < level && (start..=last).contains(first));
                    if !has_page && !has_table && self.tables.remove(&(level, start)).is_some() {
                        answer.detached += 1;
                        answer.flush = flush_at(virt);
                    }
                }
            }
            Request::RestrictUpper(virt, level, write, execute) => {
                let below = level as u32 - 1;
                let table = (below, virt - virt % span(level as u32));
                let Some(allowed) = self.tables.get_mut(&table) else {
                    return Err(vec![match self.page_at(virt) {
                        None => Error::NotMapped,
                        Some((_, page)) if page.size.bytes() == span(level as u32) => {
                            Error::NotUpper
                        }
                        Some(_) => Error::InsideLargePage,
                    }]);
                };
                if *allowed != (write, execute) {
                    *allowed = (write, execute);
                    answer.flush = Flush::Everything;
                }
            }
        }
        Ok(answer)
    }

    fn bad_frame(&self, phys: u64, size: PageSize) -> Vec<Error> {
        let mut errors = Vec::new();
        if !phys.is_multiple_of(size.bytes()) {
            errors.push(Error::NotAligned);
        }
        if phys >= 1 << self.physical_bits {
            errors.push(Error::PhysicalTooLarge);
        }
        errors
    }

    /// The page of this size that starts at the address.
    fn existing(&self, virt: u64, size: PageSize) -> Result<Page, Error> {
        if !virt.is_multiple_of(size.bytes()) {
            return Err(Error::NotAligned);
        }
        match self.page_at(virt) {
            Some((_, page)) if page.size == size => Ok(page),
            Some((_, page)) if page.size == PageSize::Large => Err(Error::InsideLargePage),
            _ if size == PageSize::Large && self.has_table(1, virt) => Err(Error::SmallPages),
            _ => Err(Error::NotMapped),
        }
    }
}

fn refuse(errors: Vec<Error>) -> Result<(), Vec<Error>> {
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}
