// SPDX-License-Identifier: GPL-2.0-or-later
//! Started by the loader of uefi-elf-loader. Makes wrong accesses one at a time and prints what the CPU
//! did with each, first with the page tables of the loader, then with its own. Then leaves QEMU.
#![no_std]
#![no_main]

#[macro_use]
mod machine;
mod accesses;
mod attempt;
mod boot_info;
mod check;
mod cpu;
mod exceptions;
mod image;
mod layout;
#[cfg(feature = "measure")]
mod measure;
mod memory;
mod old_entries;
mod own_tables;
mod places;
mod segments;
mod upper;
mod window;

use core::arch::naked_asm;
use core::hint::black_box;
use core::panic::PanicInfo;

use boot_info::BootInfo;
use memory::Memory;
use own_tables::OwnTables;
use places::Places;

/// Leaves the stack of the loader, which has no guard page. BootInfo stays in `rdi`.
#[unsafe(naked)]
#[unsafe(no_mangle)]
extern "C" fn _start(info: *const BootInfo) -> ! {
    naked_asm!(
        "lea rsp, [rip + main_stack_top]",
        "xor ebp, ebp",
        "call {main}",
        "ud2",
        main = sym main,
    )
}

extern "C" fn main(info: *const BootInfo) -> ! {
    machine::Serial::start();
    println!("\nKERNEL_START");
    segments::start();
    exceptions::start();
    // SAFETY: the loader passes the mapped, aligned address of BootInfo.
    let info = unsafe { BootInfo::check(info) };
    println!(
        "KERNEL virt={:#x} phys={:#x} size={:#x} direct_map={:#x}",
        info.kernel_virt_base, info.kernel_phys_base, info.kernel_size, info.hhdm_offset
    );
    cpu::print();
    for region in info.regions() {
        println!(
            "REGION base={:#014x} length={:#014x} kind={}",
            region.base, region.length, region.kind
        );
    }
    check::run();
    // SAFETY: nothing was taken from the free memory so far, and nobody else does.
    let mut memory = unsafe { Memory::start(info) };
    let places = Places::find(info, &mut memory);
    let mut success = accesses::run_with_loader(info, &places);

    let mut own = OwnTables::build(info, &mut memory);
    layout::compare_image(info, &own);
    own.load(info);
    layout::check(info, &own, true);
    let places = places.with_own_tables(info, &own);
    let frame = memory.take(1);
    success &= accesses::run_with_own("own", info, &places, &mut own, frame);
    success &= old_entries::run(info, &mut own, &mut memory);
    layout::check(info, &own, false);

    let info = info.copy(&mut memory);
    // SAFETY: the stack was left at `_start`, segment table and page tables are the kernel's own, and
    // from here on `info` is the copy. Nothing kept a reference to the old one.
    let pages = unsafe { memory.add_loader(info) };
    assert!(memory.has_everything(info), "free memory was forgotten");
    println!("LOADER_MEMORY pages={pages} KiB={}", pages * 4);
    println!("CHECK every_free_page pages={}", memory.use_every_page());
    success &= accesses::run_with_own("own_without_loader", info, &places, &mut own, frame);
    layout::check(info, &own, false);
    #[cfg(feature = "measure")]
    {
        measure::run(info, &mut own, &mut memory);
        layout::check(info, &own, false);
    }
    if cfg!(feature = "unexpected-read") {
        // SAFETY: not sound, and meant to be: nothing is mapped behind the image, and the report
        // of the page fault is what this feature is for.
        unsafe { ((info.kernel_virt_base + info.kernel_size) as *const u8).read_volatile() };
    }
    if cfg!(feature = "unexpected-overflow") {
        overflow(0);
    }
    machine::exit(if success {
        machine::SUCCESS
    } else {
        machine::FAILURE
    })
}

/// Calls itself until the main stack is full.
#[inline(never)]
#[allow(unconditional_recursion)]
fn overflow(depth: u64) -> u64 {
    black_box(overflow(black_box(depth) + 1)) + depth
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    println!("\nPANIC {info}");
    machine::exit(machine::FAILURE)
}
