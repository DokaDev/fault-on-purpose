// SPDX-License-Identifier: GPL-2.0-or-later
//! Checks that a function goes on undisturbed after an exception in the middle of it.

use core::arch::naked_asm;

use crate::attempt::{Code, Outcome, attempt};
use crate::exceptions::name;
use crate::segments;

/// The code of each step and the vector that has to come, if any. All of them load wrong
/// values into the registers before the access.
const STEPS: [(&str, Code, Option<u64>); 11] = [
    ("page fault", wreck_and_read, Some(14)),
    ("page fault again", wreck_and_read, Some(14)),
    ("double fault", wreck_and_overflow, Some(8)),
    ("page fault after it", wreck_and_read, Some(14)),
    ("double fault", wreck_and_overflow, Some(8)),
    ("double fault again", wreck_and_overflow, Some(8)),
    ("no error code", wreck_and_ud2, Some(6)),
    ("nothing", wreck_and_return, None),
    ("breakpoint", wreck_and_int3, Some(3)),
    ("nothing after it", wreck_and_return, None),
    ("page fault at the end", wreck_and_read, Some(14)),
];

/// Enough to fill the small stack and to reach the page below it, but not the one after that.
const STACK_WORDS: u64 = 1025;

pub fn run() {
    let (stack, guard) = (segments::small_stack(), segments::main_stack_guard());
    for (step, code, vector) in STEPS {
        // Where the read goes or the stack starts.
        let address = if vector == Some(8) {
            stack.end
        } else {
            guard.start
        };
        let mut came = None;
        let changed = with_full_registers(&mut came, code, address);
        println!(
            "CHECK coming_back step=\"{step}\" came={} changed={changed:#x}",
            came.map_or("nothing", name)
        );
        assert!(came == vector, "another exception than {vector:?}");
        assert!(changed == 0, "registers are not what they were");
    }
}

/// The attempt in the middle of `with_full_registers`.
extern "C" fn in_the_middle(came: &mut Option<u64>, code: Code, address: u64) {
    // SAFETY: the code only touches registers, a page that is not mapped, or the small stack,
    // which nothing else uses.
    *came = match unsafe { attempt(code, address, STACK_WORDS) } {
        Outcome::Through(value) => {
            assert!(value == address, "the code returned {value:#x}");
            None
        }
        Outcome::Stopped(fault) => Some(fault.vector),
    };
}

/// Gives every register that a function has to keep, and a word on the stack, a value of its own,
/// calls `in_the_middle`, and returns the bits in which any of them differs afterwards. The
/// direction flag has to be clear again too.
#[unsafe(naked)]
extern "C" fn with_full_registers(came: &mut Option<u64>, code: Code, address: u64) -> u64 {
    naked_asm!(
        "push rbx",
        "push rbp",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        "push 0x17171717",
        "mov rbx, 0x11111111",
        "mov rbp, 0x12121212",
        "mov r12, 0x13131313",
        "mov r13, 0x14141414",
        "mov r14, 0x15151515",
        "mov r15, 0x16161616",
        "call {in_the_middle}",
        "pushfq",
        "pop rax",
        "and eax, 0x400",
        "xor rbx, 0x11111111",
        "or rax, rbx",
        "xor rbp, 0x12121212",
        "or rax, rbp",
        "xor r12, 0x13131313",
        "or rax, r12",
        "xor r13, 0x14141414",
        "or rax, r13",
        "xor r14, 0x15151515",
        "or rax, r14",
        "xor r15, 0x16161616",
        "or rax, r15",
        "pop rcx",
        "xor rcx, 0x17171717",
        "or rax, rcx",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop rbp",
        "pop rbx",
        "ret",
        in_the_middle = sym in_the_middle,
    )
}

/// Code for `attempt` that breaks every rule about registers, then does what is given.
macro_rules! wreck_and {
    ($name:ident: $($instruction:literal),+) => {
        #[unsafe(naked)]
        unsafe extern "C" fn $name(address: u64, words: u64) -> u64 {
            naked_asm!(
                "mov rbx, -1",
                "mov rbp, -1",
                "mov r12, -1",
                "mov r13, -1",
                "mov r14, -1",
                "mov r15, -1",
                "std",
                $($instruction),+
            )
        }
    };
}

wreck_and!(wreck_and_return: "mov rax, rdi", "ret");
wreck_and!(wreck_and_read: "mov al, [rdi]", "xor eax, eax", "ret");
wreck_and!(wreck_and_ud2: "ud2");
wreck_and!(wreck_and_int3: "int3");
wreck_and!(wreck_and_overflow: "mov r11, rsp", "mov rsp, rdi", "2:", "push rsi", "dec rsi", "jnz 2b", "mov rsp, r11", "ret");
