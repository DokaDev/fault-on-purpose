// SPDX-License-Identifier: GPL-2.0-or-later
//! The tables of the library with everything they are compared with.

use page_table_protection::{
    DetachedTables, Error, Flush, Level, PageSize, PageTables, VirtAddr, Walk,
};

use crate::cpu::Cpu;
use crate::memory::Pool;
use crate::model::{Answer, Model, Request};
use crate::slow_walk::{Found, Tree, Way};

pub struct Machine {
    pub pool: Pool,
    pub tables: PageTables,
    pub model: Model,
    pub cpu: Cpu,
}

pub fn virt(address: u64) -> VirtAddr {
    VirtAddr::new(address).unwrap()
}

/// Same meaning? The library does not say which reserved bits it found, and nothing about U/S.
pub fn agree(walk: Walk, found: Found) -> bool {
    match (walk, found) {
        (Walk::NotPresent(level), Found::NotPresent(other)) => level as u32 == other,
        (Walk::ReservedBit(level), Found::Reserved(other, _)) => level as u32 == other,
        (Walk::GiantPage, Found::Page { size, .. }) => size == 1 << 30,
        (Walk::Page(page), found) => {
            let size = match page.size {
                PageSize::Small => 4 << 10,
                PageSize::Large => 2 << 20,
            };
            match found {
                Found::Page {
                    frame,
                    size: other,
                    write,
                    execute,
                    user: _,
                    global,
                } => {
                    (page.frame.get(), size) == (frame, other)
                        && page.rights.write == write
                        && page.rights.execute == execute
                        && page.rights.global == global
                }
                _ => false,
            }
        }
        _ => false,
    }
}

impl Machine {
    /// `frames` includes the one for the root. The first frame is at `base`.
    pub fn new(base: u64, frames: u64, physical_bits: u32, seed: u64) -> Self {
        let mut pool = Pool::new(base, frames, seed);
        let memory = pool.memory.direct_map();
        // SAFETY: the pool hands out frames of this memory only, and lives as long as the tables.
        let tables = unsafe { PageTables::new(memory, physical_bits, &mut pool) }.unwrap();
        let root = tables.root().get();
        Self {
            pool,
            tables,
            model: Model::new(physical_bits),
            cpu: Cpu::new(root, physical_bits),
        }
    }

    pub fn slow_walk(&self, address: u64) -> Found {
        let root = self.tables.root().get();
        Way::from_root(root).finish(&self.pool.memory, self.model.physical_bits, address)
    }

    /// Gives a request to the library only.
    pub fn send(&mut self, request: Request) -> Result<(Answer, Option<DetachedTables>), Error> {
        let Self { pool, tables, .. } = self;
        let free = pool.free();
        let mut answer = Answer {
            flush: Flush::Nothing,
            frame: None,
            detached: 0,
        };
        let mut detached = None;
        match request {
            Request::Map(address, phys, size, rights) => {
                let phys = page_table_protection::PhysAddr::new(phys);
                tables.map(pool, virt(address), phys, size, rights)?;
            }
            Request::Unmap(address, size) => {
                let (frame, flush) = tables.unmap(virt(address), size)?;
                (answer.frame, answer.flush) = (Some(frame), flush);
            }
            Request::SetRights(address, size, rights) => {
                answer.flush = tables.set_rights(virt(address), size, rights)?;
            }
            Request::ReplaceFrame(address, size, phys) => {
                let phys = page_table_protection::PhysAddr::new(phys);
                let (frame, flush) = tables.replace_frame(virt(address), size, phys)?;
                (answer.frame, answer.flush) = (Some(frame), flush);
            }
            Request::Split(address) => answer.flush = tables.split(pool, virt(address))?,
            Request::Detach(address) => {
                let before = tables.table_frames();
                let (frames, flush) = tables.detach_empty_tables(virt(address));
                assert_eq!((tables.table_frames(), pool.free()), (before, free));
                answer.flush = flush;
                detached = Some(frames);
            }
            Request::RestrictUpper(address, level, write, execute) => {
                answer.flush =
                    tables.experiment_restrict_upper(virt(address), level, write, execute)?;
            }
        }
        Ok((answer, detached))
    }

    /// Gives a request to the library and to the model and compares the answers. The CPU is told
    /// what the library says, and nothing more. True if the request was carried out.
    pub fn request(&mut self, request: Request, probes: &[u64]) -> bool {
        self.touch(probes);
        let free = self.pool.free();
        let expected = self.model.apply(request, free);
        let before = expected
            .is_err()
            .then(|| (self.pool.memory.content(), self.tables.table_frames()));
        let answer = self.send(request);
        // The CPU may be at work before the caller comes to the flush.
        self.touch(probes);
        match (answer, expected) {
            (Ok((mut answer, detached)), Ok(expected)) => {
                self.cpu.flush(&self.pool.memory, answer.flush);
                if let Some(detached) = detached {
                    // SAFETY: the CPU was told.
                    unsafe { self.tables.give_back(detached, &mut self.pool) };
                    answer.detached = self.pool.free() - free;
                }
                assert_eq!(answer, expected, "{request:x?}");
                true
            }
            (Err(error), Err(expected)) => {
                assert!(expected.contains(&error), "{request:x?}: {error:?}");
                assert_eq!(self.pool.free(), free, "{request:x?}: frames are gone");
                let (content, frames) = before.unwrap();
                assert_eq!(self.tables.table_frames(), frames);
                assert!(
                    self.pool.memory.content() == content,
                    "{request:x?}: refused, but something changed"
                );
                false
            }
            (answer, expected) => {
                let answer = answer.map(|(answer, _)| answer);
                panic!("{request:x?}: {answer:x?} instead of {expected:x?}")
            }
        }
    }

    fn touch(&mut self, addresses: &[u64]) {
        for address in addresses {
            self.cpu.touch(&self.pool.memory, *address);
        }
    }

    /// What the CPU could still find for this address, though the tables say something else.
    pub fn stale(&self, address: u64) -> Option<Found> {
        let now = self.slow_walk(address);
        let possible = self.cpu.possible(&self.pool.memory, address);
        possible.into_iter().find(|found| *found != now)
    }

    /// Both walks, the model and the CPU say the same.
    pub fn check(&self, address: u64) {
        let found = self.slow_walk(address);
        let walk = self.tables.walk(virt(address));
        assert!(agree(walk, found), "{address:x}: {walk:x?}, {found:x?}");
        let expected = self.model.look_up(address);
        assert_eq!(found, expected, "{address:x}");
        assert_eq!(self.stale(address), None, "{address:x}: now {found:x?}");
    }

    /// The tables contain the pages of the model and nothing else, and every frame that was taken
    /// is one table.
    pub fn check_tree(&self) {
        let root = self.tables.root().get();
        let tree = Tree::read(&self.pool.memory, self.model.physical_bits, root);
        assert!(
            tree.pages.iter().eq(self.model.pages.keys()),
            "other pages than expected"
        );
        let mut tables = tree.tables;
        tables.sort_unstable();
        assert!(
            tables.iter().eq(&self.pool.out),
            "a frame is lost, or used for two tables"
        );
        assert_eq!(self.tables.table_frames(), tables.len() as u64);
        assert_eq!(tables.len(), self.model.tables.len() + 1);
    }
}

/// All levels, the root first.
pub const LEVELS: [Level; 4] = [Level::Pml4, Level::Pdpt, Level::Pd, Level::Pt];
