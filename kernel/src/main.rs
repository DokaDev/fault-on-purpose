// SPDX-License-Identifier: GPL-2.0-or-later
//! Started by the loader of first-light. Prints the memory map and leaves QEMU.
#![no_std]
#![no_main]

#[macro_use]
mod machine;
mod boot_info;

use core::panic::PanicInfo;

use boot_info::BootInfo;

/// The loader enters with the stack as after a call, so an ordinary function can be the entry.
#[unsafe(no_mangle)]
extern "C" fn _start(info: *const BootInfo) -> ! {
    machine::Serial::start();
    println!("\nKERNEL_START");
    // SAFETY: the loader passes the mapped, aligned address of BootInfo.
    let info = unsafe { BootInfo::check(info) };
    println!(
        "KERNEL virt={:#x} phys={:#x} size={:#x} direct_map={:#x}",
        info.kernel_virt_base, info.kernel_phys_base, info.kernel_size, info.hhdm_offset
    );
    for region in info.regions() {
        println!(
            "REGION base={:#014x} length={:#014x} kind={}",
            region.base, region.length, region.kind
        );
    }
    machine::exit(machine::SUCCESS)
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    println!("\nPANIC {info}");
    machine::exit(machine::FAILURE)
}
