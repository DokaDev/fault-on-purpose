// SPDX-License-Identifier: GPL-2.0-or-later
//! The kernel's own segment table and task state segment. In 64-bit mode the latter is only a list
//! of stacks: a gate of the interrupt table can name one of seven, and the CPU changes to it
//! whatever the current stack is.

use core::arch::{asm, naked_asm};
use core::ops::Range;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use crate::attempt::{Outcome, attempt};
use crate::window::{writable, writable_address};

pub const CODE: u16 = 0x08;
const DATA: u16 = 0x10;
const TASK: u16 = 0x18;

/// Bit of a segment table entry: type 9 becomes type 11.
const TASK_IN_USE: u64 = 1 << 41;

/// Numbers of the stacks that only one exception uses.
pub const DOUBLE_FAULT_STACK: u8 = 1;
pub const PAGE_FAULT_STACK: u8 = 2;

/// Nothing, code, data, and two places for the task state segment. The accessed bits are set, so
/// that the CPU has no reason to write to the first three.
#[unsafe(link_section = ".cpu_tables")]
static SEGMENTS: [AtomicU64; 5] = [
    AtomicU64::new(0),
    AtomicU64::new(0x00af_9b00_0000_ffff),
    AtomicU64::new(0x00cf_9300_0000_ffff),
    AtomicU64::new(0),
    AtomicU64::new(0),
];

/// 104 bytes. In 32-bit words, because its 64-bit fields are not aligned.
#[unsafe(link_section = ".cpu_tables")]
static TASK_STATE: [AtomicU32; 26] = [const { AtomicU32::new(0) }; 26];

unsafe extern "C" {
    /// Set by link.ld, as the names below. Only the addresses mean something.
    static double_fault_stack_top: u8;
    static page_fault_stack_top: u8;
    static main_stack_bottom: u8;
    static main_stack_top: u8;
    static small_stack_bottom: u8;
    static small_stack_top: u8;
}

/// The operand of `lgdt` and `lidt`.
#[repr(C, packed)]
pub struct Table {
    limit: u16,
    address: u64,
}

impl Table {
    pub fn new<const LEN: usize>(entries: &'static [AtomicU64; LEN]) -> Table {
        Table {
            limit: size_of_val(entries) as u16 - 1,
            address: entries.as_ptr() as u64,
        }
    }
}

pub fn main_stack() -> Range<u64> {
    &raw const main_stack_bottom as u64..&raw const main_stack_top as u64
}

/// The page below the main stack. It is not mapped.
pub fn main_stack_guard() -> Range<u64> {
    let bottom = main_stack().start;
    bottom - 4096..bottom
}

/// A stack that is only there to run over its end. The page below it is not mapped, and the page
/// below that one is mapped and unused.
pub fn small_stack() -> Range<u64> {
    &raw const small_stack_bottom as u64..&raw const small_stack_top as u64
}

/// Address of a byte of the segment table that the CPU ignores: in the entry with number 0.
pub fn unused_byte() -> u64 {
    SEGMENTS.as_ptr() as u64
}

/// Address of a byte of the task state segment that the CPU ignores: its first word is reserved.
pub fn unused_task_byte() -> u64 {
    TASK_STATE.as_ptr() as u64
}

/// Address of the entry for the task state segment. `ltr` marks it as in use.
pub fn task_entry() -> u64 {
    SEGMENTS[3].as_ptr() as u64
}

/// Loads the task register again, with the segment table at its own address or in the window. The
/// task register keeps its old content if the CPU stops the write to the entry.
///
/// Returns what came, and whether the CPU marked the entry as in use.
pub fn load_task_register_again(in_window: bool) -> (Outcome, bool) {
    let entry = writable(&SEGMENTS[3]);
    // `ltr` refuses an entry that is in use already.
    entry.fetch_and(!TASK_IN_USE, Relaxed);
    let own = Table::new(&SEGMENTS);
    let table = Table {
        limit: own.limit,
        address: if in_window {
            writable_address(own.address)
        } else {
            own.address
        },
    };
    // SAFETY: both operands name the segment table in use. If the code is left at `ltr`, only the
    // table at its own address was loaded.
    let outcome = unsafe { attempt(load_task, &raw const table as u64, &raw const own as u64) };
    let marked = entry.fetch_or(TASK_IN_USE, Relaxed) & TASK_IN_USE != 0;
    (outcome, marked)
}

/// Loads the segment table from the first operand, then the task register, then the segment table
/// from the second operand.
#[unsafe(naked)]
unsafe extern "C" fn load_task(table: u64, own: u64) -> u64 {
    naked_asm!(
        "lgdt [rdi]",
        "mov eax, {task}",
        "ltr ax",
        "lgdt [rsi]",
        "ret",
        task = const TASK,
    )
}

pub fn start() {
    set_stack(DOUBLE_FAULT_STACK, &raw const double_fault_stack_top as u64);
    set_stack(PAGE_FAULT_STACK, &raw const page_fault_stack_top as u64);
    // There is no table of allowed ports: it would start behind the end of the segment.
    let size = size_of_val(&TASK_STATE) as u32;
    writable(&TASK_STATE[25]).store(size << 16, Relaxed);

    let base = TASK_STATE.as_ptr() as u64;
    // Present, type 9: a task state segment that is not in use yet.
    let low =
        u64::from(size - 1) | (base & 0xff_ffff) << 16 | 0x89 << 40 | (base >> 24 & 0xff) << 56;
    writable(&SEGMENTS[3]).store(low, Relaxed);
    writable(&SEGMENTS[4]).store(base >> 32, Relaxed);

    let table = Table::new(&SEGMENTS);
    // SAFETY: code and data have the numbers and the meaning they had with the loader, both tables
    // are static, and `retfq` takes the two values pushed before it.
    unsafe {
        asm!(
            "lgdt [{table}]",
            "push {code}",
            "lea {next}, [rip + 2f]",
            "push {next}",
            "retfq",
            "2:",
            "mov ss, {data:e}",
            "mov ds, {data:e}",
            "mov es, {data:e}",
            "lldt {none:x}",
            "ltr {task:x}",
            table = in(reg) &table,
            code = const CODE,
            next = out(reg) _,
            data = in(reg) u32::from(DATA),
            none = in(reg) 0_u32,
            task = in(reg) u32::from(TASK),
        );
    }
}

/// `number` counts from 1, as in the gates. The first stack is at offset 0x24.
fn set_stack(number: u8, top: u64) {
    let word = 0x24 / 4 + (usize::from(number) - 1) * 2;
    writable(&TASK_STATE[word]).store(top as u32, Relaxed);
    writable(&TASK_STATE[word + 1]).store((top >> 32) as u32, Relaxed);
}
