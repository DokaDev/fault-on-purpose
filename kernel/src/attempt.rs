// SPDX-License-Identifier: GPL-2.0-or-later
//! Makes one access and comes back, whether the CPU stops it or not.
//!
//! `enter` saves the registers a function has to keep, notes the stack pointer and calls the code
//! that makes the access. After an exception the handler goes to `attempt_stopped` with the noted
//! stack pointer, and `enter` returns from there. So `enter` returns once either way, and the
//! compiler sees an ordinary call. Nothing the exception saved is needed to go on: after a double
//! fault the saved instruction pointer is undefined.
//!
//! There is no `iretq`. The CPU keeps no record of being in a handler, except for an NMI, and an
//! NMI is never taken for the result of an access.

use core::arch::{asm, naked_asm};
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::exceptions::{Fault, MACHINE_CHECK, NMI};

/// Makes the access. Gets both arguments of `attempt`; the result is only used if it returns.
pub type Code = unsafe extern "C" fn(u64, u64) -> u64;

pub enum Outcome {
    /// The code returned this value.
    Through(u64),
    Stopped(Fault),
}

/// The stack pointer to go on with. 0 while nobody expects an exception.
static NOTED: AtomicU64 = AtomicU64::new(0);

/// Vector, error code, `cr2` and `rip` of the last exception that was expected.
static CAUGHT: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Is in `cr2` before each access, to see whether the exception wrote to it. Nothing here uses
/// this address.
const NOT_WRITTEN: u64 = 0x1111_2222_3333;

/// # Safety
/// The caller answers for what happens if the access goes through. The code may be left at any
/// instruction, so it must not own anything or leave anything half changed. No attempt within
/// another one.
pub unsafe fn attempt(code: Code, first: u64, second: u64) -> Outcome {
    // SAFETY: only the page fault handler reads cr2, and none is running.
    unsafe { asm!("mov cr2, {}", in(reg) NOT_WRITTEN, options(nomem, nostack, preserves_flags)) };
    // SAFETY: the caller answers for the code.
    let returned = unsafe { enter(code, first, second) };
    if returned.stopped == 0 {
        return Outcome::Through(returned.value);
    }
    let [vector, error_code, cr2, rip] = CAUGHT.each_ref().map(|word| word.load(Relaxed));
    Outcome::Stopped(Fault {
        vector,
        error_code,
        cr2: Some(cr2).filter(|cr2| *cr2 != NOT_WRITTEN),
        rip,
    })
}

/// In `rax` and `rdx`.
#[repr(C)]
struct Returned {
    value: u64,
    stopped: u64,
}

/// Interrupts are off, so between noting the stack pointer and taking it back only the code can
/// cause an exception. The flags are saved because the code may be left with any of them changed.
/// Seven pushes after the return address: the stack is aligned to 16 for the call.
#[unsafe(naked)]
unsafe extern "C" fn enter(code: Code, first: u64, second: u64) -> Returned {
    naked_asm!(
        "push rbx",
        "push rbp",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        "pushfq",
        "mov rax, rdi",
        "mov rdi, rsi",
        "mov rsi, rdx",
        "mov [rip + {noted}], rsp",
        "call rax",
        "mov qword ptr [rip + {noted}], 0",
        "xor edx, edx",
        "2:",
        "popfq",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop rbp",
        "pop rbx",
        "ret",
        // From the exception entries, with the noted stack pointer in rax.
        ".global attempt_stopped",
        "attempt_stopped:",
        "mov rsp, rax",
        "mov edx, 1",
        "jmp 2b",
        noted = sym NOTED,
    )
}

/// Called at every exception. If an attempt is running, keeps the fault for it and returns the
/// stack pointer to go on with. From then on an exception is unexpected again, one in the handler
/// too. An NMI and a machine check come from outside, whatever the CPU was executing.
pub fn note(fault: &Fault) -> Option<u64> {
    if matches!(fault.vector, NMI | MACHINE_CHECK) {
        return None;
    }
    let stack = NOTED.swap(0, Relaxed);
    if stack == 0 {
        return None;
    }
    let cr2 = fault.cr2.unwrap_or(NOT_WRITTEN);
    for (word, value) in CAUGHT
        .iter()
        .zip([fault.vector, fault.error_code, cr2, fault.rip])
    {
        word.store(value, Relaxed);
    }
    Some(stack)
}
