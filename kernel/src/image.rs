// SPDX-License-Identifier: GPL-2.0-or-later
//! The segments of the kernel image, and the rights each of them gets in the kernel's own page
//! tables. What lies between two segments is not mapped.

use core::ops::Range;

use page_table_protection::Rights;

pub struct Segment {
    pub name: &'static str,
    /// Virtual addresses of whole pages.
    pub pages: Range<u64>,
    pub rights: Rights,
}

unsafe extern "C" {
    /// Set by link.ld, as all names below. Only the addresses mean something.
    static text_start: u8;
    static text_end: u8;
    static rodata_start: u8;
    static rodata_end: u8;
    static data_start: u8;
    static data_end: u8;
    static cpu_tables_start: u8;
    static cpu_tables_end: u8;
    static below_small_stack_start: u8;
    static below_small_stack_end: u8;
    static small_stack_bottom: u8;
    static small_stack_top: u8;
    static double_fault_stack_bottom: u8;
    static double_fault_stack_top: u8;
    static page_fault_stack_bottom: u8;
    static page_fault_stack_top: u8;
    static main_stack_bottom: u8;
    static main_stack_top: u8;
}

const READ: Rights = Rights {
    write: false,
    execute: false,
    global: true,
};
const READ_EXECUTE: Rights = Rights {
    execute: true,
    ..READ
};
const READ_WRITE: Rights = Rights {
    write: true,
    ..READ
};

pub fn segments() -> [Segment; 9] {
    macro_rules! segment {
        ($name:literal, $start:ident..$end:ident, $rights:ident) => {
            Segment {
                name: $name,
                pages: &raw const $start as u64..&raw const $end as u64,
                rights: $rights,
            }
        };
    }
    [
        segment!("text", text_start..text_end, READ_EXECUTE),
        segment!("rodata", rodata_start..rodata_end, READ),
        segment!("data", data_start..data_end, READ_WRITE),
        segment!("cpu_tables", cpu_tables_start..cpu_tables_end, READ),
        segment!(
            "below_small_stack",
            below_small_stack_start..below_small_stack_end,
            READ_WRITE
        ),
        segment!(
            "small_stack",
            small_stack_bottom..small_stack_top,
            READ_WRITE
        ),
        segment!(
            "double_fault_stack",
            double_fault_stack_bottom..double_fault_stack_top,
            READ_WRITE
        ),
        segment!(
            "page_fault_stack",
            page_fault_stack_bottom..page_fault_stack_top,
            READ_WRITE
        ),
        segment!("main_stack", main_stack_bottom..main_stack_top, READ_WRITE),
    ]
}

/// The segment with the interrupt table, the segment table and the task state segment.
pub fn cpu_tables() -> Range<u64> {
    &raw const cpu_tables_start as u64..&raw const cpu_tables_end as u64
}
