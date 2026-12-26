// SPDX-License-Identifier: GPL-2.0-or-later
//! The interrupt table and what happens at an exception.

use core::arch::global_asm;
use core::fmt;
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::attempt;
use crate::machine;
use crate::segments::{self, Table};
use crate::window::writable;

const COUNT: usize = 32;
pub const NMI: u64 = 2;
pub const DOUBLE_FAULT: u64 = 8;
pub const PAGE_FAULT: u64 = 14;
pub const MACHINE_CHECK: u64 = 18;

/// Two words for each exception. There are no gates for interrupts: they stay off.
#[unsafe(link_section = ".cpu_tables")]
static GATES: [AtomicU64; COUNT * 2] = [const { AtomicU64::new(0) }; COUNT * 2];

const NAMES: [&str; COUNT] = [
    "DE", "DB", "NMI", "BP", "OF", "BR", "UD", "NM", "DF", "9", "TS", "NP", "SS", "GP", "PF", "15",
    "MF", "AC", "MC", "XM", "VE", "CP", "22", "23", "24", "25", "26", "27", "HV", "VC", "SX", "31",
];

/// Bits of the error code of a page fault. Bit 7 has another meaning on each of the two vendors.
const PAGE_FAULT_BITS: [(u32, &str); 10] = [
    (0, "P"),
    (1, "W"),
    (2, "U"),
    (3, "RSVD"),
    (4, "I"),
    (5, "PK"),
    (6, "SS"),
    (7, "BIT7"),
    (15, "SGX"),
    (31, "RMP"),
];

/// Bits of the other error codes. The number of a segment or gate starts at bit 3.
const SELECTOR_BITS: [(u32, &str); 3] = [(0, "EXT"), (1, "IDT"), (2, "TI")];

const REGISTERS: [&str; 15] = [
    "r15", "r14", "r13", "r12", "r11", "r10", "r9", "r8", "rdi", "rsi", "rbp", "rbx", "rdx", "rcx",
    "rax",
];

/// What an attempt keeps of an exception.
pub struct Fault {
    pub vector: u64,
    /// 0 for the exceptions without one.
    pub error_code: u64,
    /// `None` if the exception did not write to it.
    pub cr2: Option<u64>,
    /// Undefined for a double fault.
    pub rip: u64,
}

pub fn name(vector: u64) -> &'static str {
    NAMES[vector as usize]
}

/// What lies on the stack when `exception` is called, the same for all 32.
#[repr(C)]
struct Frame {
    /// In the order of `REGISTERS`.
    registers: [u64; 15],
    vector: u64,
    /// 0 for the exceptions without one.
    error_code: u64,
    rip: u64,
    cs: u64,
    rflags: u64,
    rsp: u64,
    ss: u64,
}

// The CPU pushes ss, rsp, rflags, cs, rip, and an error code for some exceptions. The entries push
// a 0 for the others, then the number. Every entry has 16 bytes. The CPU aligns the stack to 16
// before it pushes, and 22 words later it is aligned again, as a call needs it.
global_asm!(
    r#"
    .pushsection .text.exception_entries, "ax", @progbits
    .balign 16
exception_entries:
    .irp vector, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    .balign 16
    .if ({with_error_code} >> \vector) & 1 == 0
    push 0
    .endif
    push \vector
    jmp 2f
    .endr
    .balign 16
2:
    push rax
    push rcx
    push rdx
    push rbx
    push rbp
    push rsi
    push rdi
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15
    mov rdi, rsp
    mov rsi, cr2
    cld
    call {exception}
    jmp attempt_stopped
    .popsection
    "#,
    // 8, 10 to 14, 17, 21, 29, 30.
    with_error_code = const 0x6022_7d00_u32,
    exception = sym exception,
);

unsafe extern "C" {
    static exception_entries: u8;
}

pub fn start() {
    for vector in 0..COUNT as u64 {
        let stack = if vector == DOUBLE_FAULT {
            segments::DOUBLE_FAULT_STACK
        } else {
            0
        };
        set_gate(vector, stack);
    }
    let table = Table::new(&GATES);
    // SAFETY: the table is static and all gates lead to the entries above.
    unsafe {
        core::arch::asm!("lidt [{}]", in(reg) &table, options(readonly, nostack, preserves_flags));
    }
}

/// With a stack of its own, a page fault in the handler of a page fault writes over the first one.
pub fn set_page_fault_stack(own: bool) {
    set_gate(PAGE_FAULT, if own { segments::PAGE_FAULT_STACK } else { 0 });
}

/// Address of a byte of the interrupt table that the CPU ignores: in the last word of a gate.
pub fn unused_byte() -> u64 {
    GATES.as_ptr() as u64 + size_of_val(&GATES) as u64 - 4
}

/// `stack` is a number of a stack in the task state segment, or 0 to stay on the current one.
fn set_gate(vector: u64, stack: u8) {
    let entry = &raw const exception_entries as u64 + vector * 16;
    // An interrupt gate, present: interrupts stay off in the handler.
    let low = entry & 0xffff
        | u64::from(segments::CODE) << 16
        | u64::from(stack) << 32
        | 0x8e << 40
        | (entry >> 16 & 0xffff) << 48;
    let gate = vector as usize * 2;
    writable(&GATES[gate]).store(low, Relaxed);
    writable(&GATES[gate + 1]).store(entry >> 32, Relaxed);
}

/// Called by the entries. Returns the stack pointer an attempt goes on with. If there is none,
/// nobody expects the exception, and this ends the machine.
extern "C" fn exception(frame: &Frame, cr2: u64) -> u64 {
    let fault = Fault {
        vector: frame.vector,
        error_code: frame.error_code,
        cr2: Some(cr2),
        rip: frame.rip,
    };
    if let Some(stack) = attempt::note(&fault) {
        return stack;
    }
    println!(
        "\nEXCEPTION vector={} name={} error={:#x} bits={} cr2={cr2:#x} rip={:#x} rsp={:#x}",
        frame.vector,
        name(frame.vector),
        frame.error_code,
        ErrorBits(frame.vector, frame.error_code),
        frame.rip,
        frame.rsp,
    );
    print!(
        "REGISTERS cs={:#x} ss={:#x} rflags={:#x}",
        frame.cs, frame.ss, frame.rflags
    );
    for (name, value) in REGISTERS.iter().zip(frame.registers).rev() {
        print!(" {name}={value:#x}");
    }
    println!();
    if segments::main_stack_guard().contains(&cr2) {
        println!("STACK the main stack ran over its end");
    }
    machine::exit(machine::FAILURE)
}

/// Vector and error code. Printed as the names of the bits that are set, or 0.
pub struct ErrorBits(pub u64, pub u64);

impl fmt::Display for ErrorBits {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let ErrorBits(vector, code) = *self;
        let names: &[(u32, &str)] = if vector == PAGE_FAULT {
            &PAGE_FAULT_BITS
        } else {
            &SELECTOR_BITS
        };
        let mut rest = code;
        let mut separator = "";
        for (bit, name) in names {
            if code >> bit & 1 != 0 {
                write!(f, "{separator}{name}")?;
                separator = "+";
                rest &= !(1 << bit);
            }
        }
        match (rest, code) {
            (_, 0) => f.write_str("0"),
            (0, _) => Ok(()),
            _ => write!(f, "{separator}{rest:#x}"),
        }
    }
}
