// SPDX-License-Identifier: GPL-2.0-or-later
//! The wrong accesses of docs/plan.md, one line of output for each. The first list does not depend
//! on whose page tables are in use; only the expectations do.

use core::arch::{global_asm, naked_asm};
use core::fmt;
use core::hint::black_box;
use core::mem::MaybeUninit;

use crate::attempt::{Code, Outcome, attempt};
use crate::boot_info::BootInfo;
use crate::cpu;
use crate::exceptions::{self, DOUBLE_FAULT, ErrorBits, Fault, PAGE_FAULT, name};
use crate::own_tables::OwnTables;
use crate::places::Places;
use crate::segments;
use crate::upper::{self, UpperPages};
use crate::window;

const STACK_FAULT: u64 = 12;
const PROTECTION_FAULT: u64 = 13;

const PRESENT: u64 = 1 << 0;
const WRITE: u64 = 1 << 1;
const RESERVED: u64 = 1 << 3;
const FETCH: u64 = 1 << 4;
const PRESENT_RESERVED: u64 = PRESENT | RESERVED;

const RET: u64 = 0xc3;
const PAGE: u64 = 4096;

/// The lowest address whose bits 63 to 47 are not all equal.
const NOT_CANONICAL: u64 = 1 << 47;

struct Access {
    name: &'static str,
    /// Where the access goes. For a stack that runs over, the first word below it.
    address: u64,
    what: What,
    /// With the tables of the loader. From docs/boot-info.md of uefi-elf-loader, and `Open` where that
    /// says nothing.
    loader: Expected,
    /// With the kernel's own tables. From docs/plan.md, docs/cpu-rules.md and the layout in
    /// own_tables.rs.
    own: Expected,
}

enum What {
    Read,
    /// The same with `rbp` as base, which makes it an access to the stack segment.
    ReadRbp,
    /// The changed byte can be seen at `seen`, which may be another address of the same memory.
    Write {
        seen: u64,
    },
    /// Write with `CR0.WP` off.
    WriteUnprotected,
    /// A `ret` has to be there first. It is written to `plant`, another address of the same memory.
    Execute {
        plant: u64,
    },
    /// Pushes words from here down to the address.
    Overflow {
        top: u64,
    },
    /// The same, and the page fault has a stack of its own.
    OverflowOwnStack {
        top: u64,
    },
    /// Makes room for a frame that reaches from here down to the address, and writes there.
    Frame {
        top: u64,
    },
    /// The frame of a compiled function, larger than a page, that starts here. The address is on the
    /// page where the compiler touches the frame first.
    CompiledFrame {
        top: u64,
    },
    /// The CPU marks the entry of the task state segment as in use.
    LoadTaskRegister {
        in_window: bool,
    },
}

#[derive(Clone, Copy)]
enum Expected {
    Open,
    Through,
    /// Vector and error code.
    Stopped(u64, u64),
}

enum Came {
    Through,
    /// Not stopped, but the memory did not change.
    NoEffect,
    /// There was no way to put a `ret` there.
    NotTried,
    Stopped(Fault),
}

// Code, a constant and data that nothing uses. Not `static`: the compiler may rely on a constant
// never changing.
global_asm!(
    ".pushsection .text.unused, \"ax\", @progbits",
    "unused_code: ret",
    ".popsection",
    ".pushsection .rodata.unused, \"a\", @progbits",
    "unused_constant: .byte 0x5a",
    ".popsection",
    ".pushsection .data.unused, \"aw\", @progbits",
    "unused_data: .byte 0x5a",
    ".popsection",
);

unsafe extern "C" {
    static unused_code: u8;
    static unused_constant: u8;
    static unused_data: u8;
}

const NOT_PRESENT: Expected = Expected::Stopped(PAGE_FAULT, 0);
const NOT_PRESENT_WRITE: Expected = Expected::Stopped(PAGE_FAULT, WRITE);
const NOT_PRESENT_EXECUTE: Expected = Expected::Stopped(PAGE_FAULT, FETCH);
const READ_ONLY: Expected = Expected::Stopped(PAGE_FAULT, PRESENT | WRITE);
const NO_EXECUTE: Expected = Expected::Stopped(PAGE_FAULT, PRESENT | FETCH);
const RESERVED_BIT: Expected = Expected::Stopped(PAGE_FAULT, PRESENT_RESERVED);

/// The accesses that are made with both page tables.
fn list(info: &BootInfo, places: &Places) -> [Access; 31] {
    use Expected::{Open, Stopped, Through};
    use What::*;

    let direct = |physical| info.hhdm_offset + physical;
    // Another address of a byte of the image.
    let alias = |address| direct(info.physical(address));
    let code = &raw const unused_code as u64;
    let constant = &raw const unused_constant as u64;
    let data = &raw const unused_data as u64;
    let stack = segments::small_stack();
    let main_stack = segments::main_stack().start;
    let image_end = info.kernel_virt_base + info.kernel_size;
    let [_, stack_page, free_page] = places.direct_pages;

    let access = |name, address, what, loader, own| Access {
        name,
        address,
        what,
        loader,
        own,
    };
    // A low address leads to the physical address of the same number, if anywhere.
    let low = |address| Execute {
        plant: direct(address),
    };
    let write = |address| Write { seen: address };
    let (null, firmware, low_page) = (0, places.firmware, places.low_page);
    let gate = alias(exceptions::unused_byte());
    let segment = alias(segments::unused_byte());
    [
        access("null_read", null, Read, Open, NOT_PRESENT),
        access("null_write", null, write(null), Open, NOT_PRESENT_WRITE),
        access("null_execute", null, low(null), Open, NOT_PRESENT_EXECUTE),
        access("firmware_read", firmware, Read, Open, NOT_PRESENT),
        access(
            "firmware_write",
            firmware,
            write(firmware),
            Open,
            NOT_PRESENT_WRITE,
        ),
        access(
            "firmware_execute",
            firmware,
            low(firmware),
            Open,
            NOT_PRESENT_EXECUTE,
        ),
        access("low_page_read", low_page, Read, Open, NOT_PRESENT),
        access(
            "low_page_write",
            low_page,
            write(low_page),
            Open,
            NOT_PRESENT_WRITE,
        ),
        access(
            "low_page_execute",
            low_page,
            low(low_page),
            Open,
            NOT_PRESENT_EXECUTE,
        ),
        access("code_write", code, write(code), READ_ONLY, READ_ONLY),
        access(
            "constant_write",
            constant,
            write(constant),
            READ_ONLY,
            READ_ONLY,
        ),
        access(
            "code_write_direct",
            alias(code),
            Write { seen: code },
            Through,
            NOT_PRESENT_WRITE,
        ),
        access(
            "constant_write_direct",
            alias(constant),
            Write { seen: constant },
            Through,
            NOT_PRESENT_WRITE,
        ),
        access(
            "data_execute",
            data,
            Execute { plant: data },
            NO_EXECUTE,
            NO_EXECUTE,
        ),
        access(
            "stack_execute",
            main_stack,
            Execute { plant: main_stack },
            NO_EXECUTE,
            NO_EXECUTE,
        ),
        access(
            "direct_execute",
            free_page,
            Execute { plant: free_page },
            NO_EXECUTE,
            NO_EXECUTE,
        ),
        access(
            "behind_image_read",
            image_end,
            Read,
            NOT_PRESENT,
            NOT_PRESENT,
        ),
        access(
            "hole_read",
            direct(places.hole),
            Read,
            NOT_PRESENT,
            NOT_PRESENT,
        ),
        access(
            "gap_read",
            stack.start - PAGE,
            Read,
            NOT_PRESENT,
            NOT_PRESENT,
        ),
        access(
            "not_canonical_read",
            NOT_CANONICAL,
            Read,
            Stopped(PROTECTION_FAULT, 0),
            Stopped(PROTECTION_FAULT, 0),
        ),
        access(
            "not_canonical_jump",
            NOT_CANONICAL,
            Execute {
                plant: NOT_CANONICAL,
            },
            Stopped(PROTECTION_FAULT, 0),
            Stopped(PROTECTION_FAULT, 0),
        ),
        access(
            "not_canonical_read_rbp",
            NOT_CANONICAL,
            ReadRbp,
            Stopped(STACK_FAULT, 0),
            Stopped(STACK_FAULT, 0),
        ),
        access(
            "stack_overflow",
            stack.start - 8,
            Overflow { top: stack.end },
            Stopped(DOUBLE_FAULT, 0),
            Stopped(DOUBLE_FAULT, 0),
        ),
        access(
            "stack_overflow_own_stack",
            stack.start - 8,
            OverflowOwnStack { top: stack.end },
            NOT_PRESENT_WRITE,
            NOT_PRESENT_WRITE,
        ),
        access(
            "frame_over_guard",
            stack.start - PAGE - 8,
            Frame {
                top: stack.start + 64,
            },
            Through,
            Through,
        ),
        access(
            "compiled_frame_over_guard",
            stack.start - 8,
            CompiledFrame {
                top: stack.start + 64,
            },
            Open,
            Stopped(DOUBLE_FAULT, 0),
        ),
        // The direct map has no guard pages, whoever builds it.
        access(
            "direct_stack_overflow",
            stack_page - 8,
            Overflow {
                top: stack_page + PAGE,
            },
            Through,
            Through,
        ),
        access(
            "page_table_write",
            direct(places.unused_entry),
            write(direct(places.unused_entry)),
            Through,
            READ_ONLY,
        ),
        // The own tables leave the whole image out of the direct map.
        access(
            "interrupt_table_write",
            gate,
            Write {
                seen: exceptions::unused_byte(),
            },
            Through,
            NOT_PRESENT_WRITE,
        ),
        access(
            "segment_table_write",
            segment,
            Write {
                seen: segments::unused_byte(),
            },
            Through,
            NOT_PRESENT_WRITE,
        ),
        access(
            "constant_write_wp_off",
            constant,
            WriteUnprotected,
            Through,
            Through,
        ),
    ]
}

/// An access that is made with the own tables only.
fn own_access(name: &'static str, address: u64, what: What, own: Expected) -> Access {
    Access {
        name,
        address,
        what,
        loader: Expected::Open,
        own,
    }
}

/// The tables of the CPU at the address they are linked at, and the second mapping of them.
fn list_of_cpu_tables() -> [Access; 7] {
    use Expected::Through;
    use What::*;

    let write = |address| Write { seen: address };
    let gate = exceptions::unused_byte();
    let segment = segments::unused_byte();
    let task_state = segments::unused_task_byte();
    let task_entry = segments::task_entry();
    let window = window::writable_address(gate);
    [
        own_access("interrupt_table_write_linked", gate, write(gate), READ_ONLY),
        own_access(
            "segment_table_write_linked",
            segment,
            write(segment),
            READ_ONLY,
        ),
        own_access(
            "task_state_write_linked",
            task_state,
            write(task_state),
            READ_ONLY,
        ),
        own_access(
            "task_register_load",
            task_entry,
            LoadTaskRegister { in_window: false },
            READ_ONLY,
        ),
        own_access(
            "task_register_load_window",
            task_entry,
            LoadTaskRegister { in_window: true },
            Through,
        ),
        own_access("window_write", window, Write { seen: gate }, Through),
        own_access(
            "window_execute",
            window,
            Execute { plant: window },
            NO_EXECUTE,
        ),
    ]
}

/// The pages of upper.rs, before their upper entries are restricted.
fn list_before_restriction(plant: u64) -> [Access; 2] {
    let write = What::Write {
        seen: upper::READ_ONLY,
    };
    let execute = What::Execute { plant };
    [
        own_access(
            "upper_write_before",
            upper::READ_ONLY,
            write,
            Expected::Through,
        ),
        own_access(
            "upper_execute_before",
            upper::NO_EXECUTE_ABOVE,
            execute,
            Expected::Through,
        ),
    ]
}

/// The same accesses after it. The two reads at the end may leave translations in the CPU, so that a
/// missing flush can show when the pages are unmapped.
fn list_after_restriction(plant: u64, reserved: [u64; 2]) -> [Access; 6] {
    use What::*;
    let write = Write {
        seen: upper::READ_ONLY,
    };
    let execute = Execute { plant };
    [
        own_access("upper_write", upper::READ_ONLY, write, READ_ONLY),
        own_access(
            "upper_execute",
            upper::NO_EXECUTE_ABOVE,
            execute,
            NO_EXECUTE,
        ),
        own_access("reserved_bit_13_read", reserved[0], Read, RESERVED_BIT),
        own_access("reserved_bit_20_read", reserved[1], Read, RESERVED_BIT),
        own_access(
            "upper_write_read",
            upper::READ_ONLY,
            Read,
            Expected::Through,
        ),
        own_access(
            "upper_execute_read",
            upper::NO_EXECUTE_ABOVE,
            Read,
            Expected::Through,
        ),
    ]
}

fn list_after_unmapping() -> [Access; 2] {
    [
        own_access(
            "upper_write_unmapped",
            upper::READ_ONLY,
            What::Read,
            NOT_PRESENT,
        ),
        own_access(
            "upper_execute_unmapped",
            upper::NO_EXECUTE_ABOVE,
            What::Read,
            NOT_PRESENT,
        ),
    ]
}

/// From the same table of the plan, but they need entries that the loader did not make.
const NEED_OTHER_ENTRIES: [&str; 3] = [
    "write with read-only in an upper level only",
    "execute with no execute in an upper level only",
    "entry with a reserved bit set",
];

#[derive(Clone, Copy)]
enum Verdict {
    AsExpected,
    /// Nothing was promised.
    Recorded,
    /// Not what the manuals say, but known of QEMU without KVM.
    KnownOfEmulator,
    Wrong,
}

const VERDICTS: [&str; 4] = ["as_expected", "recorded", "known_of_emulator", "wrong"];

/// Makes every access of the first list and compares with what the tables of the loader have to do.
/// Returns whether none was wrong.
pub fn run_with_loader(info: &BootInfo, places: &Places) -> bool {
    for name in NEED_OTHER_ENTRIES {
        println!("LEFT_OUT tables=loader name=\"{name}\"");
    }
    let mut run = Run::new("loader");
    for access in list(info, places) {
        run.make(access.loader, &access);
    }
    run.finish()
}

/// The same with the kernel's own tables, and the accesses that need these. `name` is for the output,
/// `frame` is the physical
/// address of a page that nothing else uses.
pub fn run_with_own(
    name: &'static str,
    info: &BootInfo,
    places: &Places,
    own: &mut OwnTables,
    frame: u64,
) -> bool {
    let mut run = Run::new(name);
    let mut make = |accesses: &[Access]| {
        for access in accesses {
            run.make(access.own, access);
        }
    };
    make(&list(info, places));
    make(&list_of_cpu_tables());

    let plant = info.hhdm_offset + frame;
    let upper = UpperPages::map(own, frame);
    make(&list_before_restriction(plant));
    upper.restrict(own);
    make(&list_after_restriction(plant, upper.reserved()));
    upper.unmap(own);
    make(&list_after_unmapping());
    run.finish()
}

/// The results with one set of page tables.
struct Run {
    tables: &'static str,
    /// How often each verdict came.
    counts: [u32; VERDICTS.len()],
}

impl Run {
    fn new(tables: &'static str) -> Run {
        Run {
            tables,
            counts: [0; _],
        }
    }

    fn make(&mut self, expected: Expected, access: &Access) {
        let came = make(access);
        let verdict = verdict(access, expected, &came) as usize;
        self.counts[verdict] += 1;
        println!(
            "ACCESS tables={} name={} address={:#x} expected={expected} came={came} verdict={}",
            self.tables, access.name, access.address, VERDICTS[verdict]
        );
    }

    /// Returns whether no access was wrong.
    fn finish(self) -> bool {
        print!("ACCESSES tables={}", self.tables);
        for (name, count) in VERDICTS.iter().zip(self.counts) {
            print!(" {name}={count}");
        }
        println!();
        self.counts[Verdict::Wrong as usize] == 0
    }
}

/// The address in `cr2` counts too: the one of the access for a page fault, one on the same page
/// for a double fault, and none for the other exceptions. The entry of a task state segment has 16
/// bytes, and no manual says which of them the CPU writes.
fn verdict(access: &Access, expected: Expected, came: &Came) -> Verdict {
    match (expected, came) {
        (Expected::Open, _) => Verdict::Recorded,
        (Expected::Through, Came::Through) => Verdict::AsExpected,
        (Expected::Stopped(vector, code), Came::Stopped(fault)) => {
            let address_right = match fault.vector {
                PAGE_FAULT if matches!(access.what, What::LoadTaskRegister { .. }) => fault
                    .cr2
                    .is_some_and(|cr2| (access.address..access.address + 16).contains(&cr2)),
                PAGE_FAULT => fault.cr2 == Some(access.address),
                DOUBLE_FAULT => fault
                    .cr2
                    .is_some_and(|cr2| cr2 / PAGE == access.address / PAGE),
                _ => fault.cr2.is_none(),
            };
            match ((vector, code), (fault.vector, fault.error_code)) {
                _ if !address_right => Verdict::Wrong,
                (expected, came) if expected == came => Verdict::AsExpected,
                // QEMU without KVM does not tell the stack segment from the others here, and it
                // reports a reserved bit without `P`.
                ((STACK_FAULT, 0), (PROTECTION_FAULT, 0))
                | ((PAGE_FAULT, PRESENT_RESERVED), (PAGE_FAULT, RESERVED))
                    if cpu::is_emulated() =>
                {
                    Verdict::KnownOfEmulator
                }
                _ => Verdict::Wrong,
            }
        }
        _ => Verdict::Wrong,
    }
}

fn make(access: &Access) -> Came {
    let address = access.address;
    match access.what {
        What::Read => came(attempt_at(read, address, 0)),
        What::ReadRbp => came(attempt_at(read_rbp, address, 0)),
        What::Write { seen } => write_and_undo(address, seen),
        What::WriteUnprotected => {
            cpu::set_write_protect(false);
            let came = write_and_undo(address, address);
            cpu::set_write_protect(true);
            came
        }
        What::Execute { plant } => plant_and_execute(address, plant),
        What::Overflow { top } => run_over(top, address),
        What::OverflowOwnStack { top } => {
            exceptions::set_page_fault_stack(true);
            let came = run_over(top, address);
            exceptions::set_page_fault_stack(false);
            came
        }
        What::Frame { top } => and_undo(address, address, frame, top, top - address),
        What::CompiledFrame { top } => came(attempt_at(on_stack, top, 0)),
        What::LoadTaskRegister { in_window } => {
            let (outcome, marked) = segments::load_task_register_again(in_window);
            match came(outcome) {
                Came::Through if !marked => Came::NoEffect,
                came => came,
            }
        }
    }
}

/// Every access of this file but `ltr` is made here.
fn attempt_at(code: Code, first: u64, second: u64) -> Outcome {
    // SAFETY: the code is one of the functions below. None of them leaves anything half done. What
    // they read has no effect on a device: the list names memory, or addresses the CPU stops at.
    // What they write is memory that nothing uses, or a byte that `and_undo` or
    // `plant_and_execute` puts back before anything else runs. What they jump to is a `ret`,
    // or an address that cannot be read, so not executed either.
    unsafe { attempt(code, first, second) }
}

fn came(outcome: Outcome) -> Came {
    match outcome {
        Outcome::Through(_) => Came::Through,
        Outcome::Stopped(fault) => Came::Stopped(fault),
    }
}

/// `None` if the CPU does not let it be read.
fn byte_at(address: u64) -> Option<u64> {
    match attempt_at(read, address, 0) {
        Outcome::Through(byte) => Some(byte),
        Outcome::Stopped(_) => None,
    }
}

/// Runs code that writes to `address`. If it goes through, looks for the effect at `seen` and puts
/// the old byte back.
fn and_undo(address: u64, seen: u64, code: Code, first: u64, second: u64) -> Came {
    let old = byte_at(seen);
    let came = came(attempt_at(code, first, second));
    if !matches!(came, Came::Through) {
        return came;
    }
    let changed = byte_at(seen) != old;
    let old = old.expect("memory that can be written, but not read");
    attempt_at(write, address, old);
    assert!(byte_at(seen) == Some(old), "the write was not undone");
    if changed { came } else { Came::NoEffect }
}

fn write_and_undo(address: u64, seen: u64) -> Came {
    let other = !byte_at(address).unwrap_or(0) & 0xff;
    and_undo(address, seen, write, address, other)
}

/// The last word pushed is the one at the address.
fn run_over(top: u64, address: u64) -> Came {
    and_undo(address, address, overflow, top, (top - address) / 8)
}

/// If the address can be read, its byte becomes a `ret` for the time of the jump. If it cannot be
/// read, it cannot be executed either, and the jump is made as it is. An instruction written
/// through another address counts only after a serializing instruction; `attempt` writes to `cr2`,
/// which is one.
fn plant_and_execute(address: u64, plant: u64) -> Came {
    if byte_at(address).is_none() {
        return came(attempt_at(execute, address, 0));
    }
    let old = byte_at(plant);
    attempt_at(write, plant, RET);
    let came = if byte_at(address) == Some(RET) {
        came(attempt_at(execute, address, 0))
    } else {
        Came::NotTried
    };
    if let Some(old) = old {
        attempt_at(write, plant, old);
        assert!(byte_at(plant) == Some(old), "the `ret` was not taken back");
    }
    came
}

/// Returns the byte at the address.
#[unsafe(naked)]
pub unsafe extern "C" fn read(address: u64, _: u64) -> u64 {
    naked_asm!("movzx eax, byte ptr [rdi]", "ret")
}

#[unsafe(naked)]
unsafe extern "C" fn read_rbp(address: u64, _: u64) -> u64 {
    naked_asm!(
        "push rbp",
        "mov rbp, rdi",
        "movzx eax, byte ptr [rbp]",
        "pop rbp",
        "ret"
    )
}

#[unsafe(naked)]
pub unsafe extern "C" fn write(address: u64, byte: u64) -> u64 {
    naked_asm!("mov [rdi], sil", "ret")
}

/// A jump, so that the `ret` there returns to the caller.
#[unsafe(naked)]
unsafe extern "C" fn execute(address: u64, _: u64) -> u64 {
    naked_asm!("jmp rdi")
}

/// Pushes the numbers from `words` down to 1 on another stack.
#[unsafe(naked)]
unsafe extern "C" fn overflow(top: u64, words: u64) -> u64 {
    naked_asm!(
        "mov r11, rsp",
        "mov rsp, rdi",
        "2:",
        "push rsi",
        "dec rsi",
        "jnz 2b",
        "mov rsp, r11",
        "ret",
    )
}

/// The start of a function that needs `size` bytes on its stack, then its first write there.
#[unsafe(naked)]
unsafe extern "C" fn frame(top: u64, size: u64) -> u64 {
    naked_asm!(
        "mov r11, rsp",
        "mov rsp, rdi",
        "sub rsp, rsi",
        "mov byte ptr [rsp], 1",
        "mov rsp, r11",
        "ret",
    )
}

/// Calls a compiled function on another stack. `enter` restores `rbx`.
#[unsafe(naked)]
unsafe extern "C" fn on_stack(top: u64, _: u64) -> u64 {
    naked_asm!(
        "mov rbx, rsp",
        "mov rsp, rdi",
        "call {}",
        "mov rsp, rbx",
        "ret",
        sym compiled_frame,
    )
}

/// Writes only to the lowest byte of a frame that is larger than a page. What else the compiler
/// touches on the way is what the access is about.
extern "C" fn compiled_frame() {
    let mut frame = MaybeUninit::<[u8; 5120]>::uninit();
    // SAFETY: the first byte of a local variable.
    unsafe { black_box(frame.as_mut_ptr()).cast::<u8>().write_volatile(1) };
}

impl fmt::Display for Expected {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match *self {
            Expected::Open => f.write_str("open"),
            Expected::Through => f.write_str("through"),
            Expected::Stopped(vector, code) => {
                write!(f, "{}:{}", name(vector), ErrorBits(vector, code))
            }
        }
    }
}

/// In the form of `Expected`, followed by what else the CPU left behind.
impl fmt::Display for Came {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Came::Through => f.write_str("through"),
            Came::NoEffect => f.write_str("no_effect"),
            Came::NotTried => f.write_str("not_tried"),
            Came::Stopped(fault) => {
                let expected = Expected::Stopped(fault.vector, fault.error_code);
                write!(f, "{expected} rip={:#x} cr2=", fault.rip)?;
                match fault.cr2 {
                    Some(cr2) => write!(f, "{cr2:#x}"),
                    None => f.write_str("not_written"),
                }
            }
        }
    }
}
