// SPDX-License-Identifier: GPL-2.0-or-later
//! What the loader hands over: docs/boot-info.md v0.1 of uefi-elf-loader, sections 2 and 3.
//! Addresses are physical unless a comment says otherwise.

use core::mem::{align_of, offset_of, size_of};
use core::ops::Range;
use core::slice;

use crate::memory::Memory;

pub const MAGIC: u64 = 0xeea6_e7b4_1e72_6fd4;
pub const MAJOR: u16 = 0;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct BootInfo {
    pub magic: u64,
    pub major: u16,
    pub minor: u16,
    pub total_size: u32,
    pub flags: u64,
    /// Virtual address of physical address 0 in the direct map.
    pub hhdm_offset: u64,
    pub memmap_addr: u64,
    pub memmap_count: u64,
    pub memmap_stride: u64,
    pub fb_addr: u64,
    pub fb_size: u64,
    pub fb_width: u32,
    pub fb_height: u32,
    pub fb_pitch: u32,
    pub fb_bpp: u16,
    pub reserved0: u16,
    pub fb_red_mask: u32,
    pub fb_green_mask: u32,
    pub fb_blue_mask: u32,
    pub reserved1: u32,
    pub rsdp_addr: u64,
    pub kernel_phys_base: u64,
    /// Virtual address.
    pub kernel_virt_base: u64,
    pub kernel_size: u64,
    pub efi_system_table: u64,
    pub efi_memmap_addr: u64,
    pub efi_memmap_size: u64,
    pub efi_desc_size: u32,
    pub efi_desc_version: u32,
}

#[repr(C)]
pub struct MemoryRegion {
    pub base: u64,
    pub length: u64,
    /// Not an enum: a later loader may write values that are unknown here.
    pub kind: u32,
    pub reserved: u32,
}

pub const USABLE: u32 = 1;
/// Of the loader: BootInfo, the memory maps, the first stack, page tables, segment table.
pub const LOADER: u32 = 2;
pub const KERNEL: u32 = 3;

impl MemoryRegion {
    /// Kinds 1 to 6: all but Reserved, Unusable and what a later loader may add.
    pub fn in_direct_map(&self) -> bool {
        (USABLE..=6).contains(&self.kind)
    }

    pub fn range(&self) -> Range<u64> {
        self.base..self.base + self.length
    }
}

impl BootInfo {
    /// Stops the kernel if this is not a BootInfo it knows.
    ///
    /// # Safety
    /// `info` is the address the loader passed to the entry point.
    pub unsafe fn check(info: *const BootInfo) -> &'static BootInfo {
        // SAFETY: the address is mapped and aligned.
        let magic = unsafe { (*info).magic };
        assert!(magic == MAGIC, "BootInfo has magic {magic:#x}");
        // SAFETY: the magic is right, so this is a BootInfo, and `major` has the same place in all.
        let major = unsafe { (*info).major };
        assert!(major == MAJOR, "BootInfo has major version {major}");
        // SAFETY: as above, for this major version.
        let total_size = unsafe { (*info).total_size };
        assert!(
            total_size as usize >= size_of::<BootInfo>(),
            "BootInfo has {total_size} bytes"
        );
        // SAFETY: all fields lie within `total_size`, and nothing writes to them.
        let info = unsafe { &*info };
        let stride = info.memmap_stride;
        assert!(
            stride >= size_of::<MemoryRegion>() as u64 && stride.is_multiple_of(8),
            "memory map has a stride of {stride} bytes"
        );
        info
    }

    /// A copy of BootInfo and the memory map in memory of the kernel. The raw UEFI map is not copied,
    /// since nothing here reads it, and the copy says that there is none.
    pub fn copy(&'static self, memory: &mut Memory) -> &'static BootInfo {
        let map = self.memory_map();
        let size = size_of::<BootInfo>() + map.len();
        let start = memory.take(size.div_ceil(4096).next_power_of_two() as u64);
        let map_start = start + size_of::<BootInfo>() as u64;
        let copy = BootInfo {
            total_size: size_of::<BootInfo>() as u32,
            memmap_addr: map_start,
            efi_memmap_addr: 0,
            efi_memmap_size: 0,
            ..*self
        };
        let pointer = |physical| (self.hhdm_offset + physical) as *mut u8;
        // SAFETY: the pages were just taken, are large enough for both, and are never given back.
        // Nothing writes to them after this.
        unsafe {
            pointer(map_start).copy_from_nonoverlapping(map.as_ptr(), map.len());
            let place = pointer(start).cast::<BootInfo>();
            place.write(copy);
            &*place
        }
    }

    /// Physical address of a byte of the kernel image.
    pub fn physical(&self, address: u64) -> u64 {
        address - self.kernel_virt_base + self.kernel_phys_base
    }

    /// The whole pages that hold the framebuffer. Empty if there is none.
    pub fn framebuffer(&self) -> Range<u64> {
        let end = self.fb_addr + self.fb_size;
        self.fb_addr / 4096 * 4096..end.next_multiple_of(4096)
    }

    /// The memory map as the allocator reads it.
    pub fn memory_map(&'static self) -> &'static [u8] {
        let address = self.hhdm_offset + self.memmap_addr;
        let length = self.memmap_count * self.memmap_stride;
        // SAFETY: the loader promises these bytes in the direct map, and nothing writes to them.
        unsafe { slice::from_raw_parts(address as *const u8, length as usize) }
    }

    /// The memory map, sorted by address.
    pub fn regions(&'static self) -> impl Iterator<Item = &'static MemoryRegion> + Clone {
        (0..self.memmap_count).map(|index| {
            let address = self.hhdm_offset + self.memmap_addr + index * self.memmap_stride;
            // SAFETY: the loader promises this many entries at this distance in the direct map,
            // and nothing writes to them.
            unsafe { &*(address as *const MemoryRegion) }
        })
    }
}

const _: () = {
    assert!(size_of::<BootInfo>() == 168);
    assert!(align_of::<BootInfo>() == 8);
    assert!(offset_of!(BootInfo, magic) == 0);
    assert!(offset_of!(BootInfo, major) == 8);
    assert!(offset_of!(BootInfo, minor) == 10);
    assert!(offset_of!(BootInfo, total_size) == 12);
    assert!(offset_of!(BootInfo, flags) == 16);
    assert!(offset_of!(BootInfo, hhdm_offset) == 24);
    assert!(offset_of!(BootInfo, memmap_addr) == 32);
    assert!(offset_of!(BootInfo, memmap_count) == 40);
    assert!(offset_of!(BootInfo, memmap_stride) == 48);
    assert!(offset_of!(BootInfo, fb_addr) == 56);
    assert!(offset_of!(BootInfo, fb_size) == 64);
    assert!(offset_of!(BootInfo, fb_width) == 72);
    assert!(offset_of!(BootInfo, fb_height) == 76);
    assert!(offset_of!(BootInfo, fb_pitch) == 80);
    assert!(offset_of!(BootInfo, fb_bpp) == 84);
    assert!(offset_of!(BootInfo, reserved0) == 86);
    assert!(offset_of!(BootInfo, fb_red_mask) == 88);
    assert!(offset_of!(BootInfo, fb_green_mask) == 92);
    assert!(offset_of!(BootInfo, fb_blue_mask) == 96);
    assert!(offset_of!(BootInfo, reserved1) == 100);
    assert!(offset_of!(BootInfo, rsdp_addr) == 104);
    assert!(offset_of!(BootInfo, kernel_phys_base) == 112);
    assert!(offset_of!(BootInfo, kernel_virt_base) == 120);
    assert!(offset_of!(BootInfo, kernel_size) == 128);
    assert!(offset_of!(BootInfo, efi_system_table) == 136);
    assert!(offset_of!(BootInfo, efi_memmap_addr) == 144);
    assert!(offset_of!(BootInfo, efi_memmap_size) == 152);
    assert!(offset_of!(BootInfo, efi_desc_size) == 160);
    assert!(offset_of!(BootInfo, efi_desc_version) == 164);

    assert!(size_of::<MemoryRegion>() == 24);
    assert!(align_of::<MemoryRegion>() == 8);
    assert!(offset_of!(MemoryRegion, base) == 0);
    assert!(offset_of!(MemoryRegion, length) == 8);
    assert!(offset_of!(MemoryRegion, kind) == 16);
    assert!(offset_of!(MemoryRegion, reserved) == 20);
};
