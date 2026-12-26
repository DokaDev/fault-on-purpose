// SPDX-License-Identifier: GPL-2.0-or-later
//! Registers of the CPU, and what kind of CPU it is.

use core::arch::asm;
use core::arch::x86_64::__cpuid;

/// Bit 31 of `ecx` in leaf 1: this is a virtual machine, and leaf 0x40000000 names it.
const HYPERVISOR: u32 = 1 << 31;

/// Bit of `CR4`.
pub const GLOBAL_PAGES: u64 = 1 << 7;
/// Bit of `CR0`.
pub const WRITE_PROTECT: u64 = 1 << 16;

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

#[cfg(feature = "measure")]
pub fn is_virtual_machine() -> bool {
    machine().is_some()
}

/// Whether QEMU runs without KVM, so that the CPU is a program.
pub fn is_emulated() -> bool {
    machine().is_some_and(|name| name.map(u32::to_le_bytes).as_flattened() == b"TCGTCGTCGTCG")
}

/// `CPUID`: a virtual machine is always left for it, because the host answers it. It is not among
/// what removes translations in docs/cpu-rules.md.
pub fn leave_virtual_machine() {
    __cpuid(0);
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

/// How many bits of a physical address the CPU supports.
pub fn physical_bits() -> u32 {
    __cpuid(0x8000_0008).eax & 0xff
}

/// Physical address of the top page table.
pub fn top_table() -> u64 {
    let cr3: u64;
    // SAFETY: reading cr3 changes nothing.
    unsafe { asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags)) };
    cr3 & 0x000f_ffff_ffff_f000
}

/// Loads other page tables and turns global pages on. The write to `CR3` removes all translations of
/// the old tables: they had no global pages, as `CR4.PGE` was off.
///
/// # Safety
/// `top` is the physical address of a top page table. Everything in use is mapped there as it was.
pub unsafe fn load_top_table(top: u64) {
    // SAFETY: the caller answers for the tables.
    unsafe { asm!("mov cr3, {}", in(reg) top, options(nostack, preserves_flags)) };
    set_global_pages(true);
}

/// Writes the same value to `CR3`. Removes all translations but the global ones.
pub fn write_top_table_again() {
    // SAFETY: the same tables stay in use. No `nomem`, as in `flush_page`.
    unsafe {
        asm!("mov {top}, cr3", "mov cr3, {top}", top = out(reg) _, options(nostack, preserves_flags));
    }
}

/// Removes the translation of one page, global or not. Enough for a 2 MiB page too.
pub fn flush_page(address: u64) {
    // SAFETY: the CPU reads the translation from the tables again when it needs it. No `nomem`, so
    // the compiler does not move a write to the tables behind it.
    unsafe { asm!("invlpg [{}]", in(reg) address, options(nostack, preserves_flags)) };
}

/// Removes all translations, the global ones too.
pub fn flush_everything() {
    set_global_pages(false);
    set_global_pages(true);
}

/// `CR4.PGE`: whether the global bit of an entry counts.
pub fn has_global_pages() -> bool {
    let cr4: u64;
    // SAFETY: reading cr4 changes nothing.
    unsafe { asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack, preserves_flags)) };
    cr4 & GLOBAL_PAGES != 0
}

/// Any change of `CR4.PGE` removes all translations.
fn set_global_pages(on: bool) {
    let mut cr4: u64;
    // SAFETY: only this bit changes. What it removes is read from the tables again.
    unsafe {
        asm!("mov {}, cr4", out(reg) cr4, options(nostack, preserves_flags));
        cr4 = if on {
            cr4 | GLOBAL_PAGES
        } else {
            cr4 & !GLOBAL_PAGES
        };
        asm!("mov cr4, {}", in(reg) cr4, options(nostack, preserves_flags));
    }
}

/// `CR0.WP`: whether read-only pages also bind the kernel.
pub fn set_write_protect(on: bool) {
    let mut cr0: u64;
    // SAFETY: only this bit changes. Without it writes go through that would fault with it, and
    // the kernel does not rely on such a fault.
    unsafe {
        asm!("mov {}, cr0", out(reg) cr0, options(nostack, preserves_flags));
        cr0 = if on {
            cr0 | WRITE_PROTECT
        } else {
            cr0 & !WRITE_PROTECT
        };
        asm!("mov cr0, {}", in(reg) cr0, options(nostack, preserves_flags));
    }
}
