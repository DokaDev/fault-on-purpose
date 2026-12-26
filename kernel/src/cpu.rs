// SPDX-License-Identifier: GPL-2.0-or-later
//! Registers of the CPU, and what kind of CPU it is.

use core::arch::asm;
use core::arch::x86_64::__cpuid;

/// Bit 31 of `ecx` in leaf 1: this is a virtual machine, and leaf 0x40000000 names it.
const HYPERVISOR: u32 = 1 << 31;

/// The maker of the CPU, and of the virtual machine if there is one.
pub fn print() {
    let vendor = __cpuid(0);
    let version = __cpuid(1).eax;
    print!("CPU vendor=");
    print_text([vendor.ebx, vendor.edx, vendor.ecx]);
    print!(" version={version:#x} machine=");
    print_text(machine().unwrap_or_default());
    println!();
}

/// Whether QEMU runs without KVM, so that the CPU is a program.
pub fn is_emulated() -> bool {
    machine().is_some_and(|name| name.map(u32::to_le_bytes).as_flattened() == b"TCGTCGTCGTCG")
}

fn machine() -> Option<[u32; 3]> {
    let name = __cpuid(0x4000_0000);
    (__cpuid(1).ecx & HYPERVISOR != 0).then_some([name.ebx, name.ecx, name.edx])
}

fn print_text(words: [u32; 3]) {
    for byte in words.map(u32::to_le_bytes).as_flattened() {
        if *byte != 0 {
            print!("{}", char::from(*byte));
        }
    }
}

/// Physical address of the top page table.
pub fn top_table() -> u64 {
    let cr3: u64;
    // SAFETY: reading cr3 changes nothing.
    unsafe { asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags)) };
    cr3 & 0x000f_ffff_ffff_f000
}

/// `CR0.WP`: whether read-only pages also bind the kernel.
pub fn set_write_protect(on: bool) {
    const WP: u64 = 1 << 16;
    let mut cr0: u64;
    // SAFETY: only this bit changes. Without it writes go through that would fault with it, and
    // the kernel does not rely on such a fault.
    unsafe {
        asm!("mov {}, cr0", out(reg) cr0, options(nostack, preserves_flags));
        cr0 = if on { cr0 | WP } else { cr0 & !WP };
        asm!("mov cr0, {}", in(reg) cr0, options(nostack, preserves_flags));
    }
}
