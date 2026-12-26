/* SPDX-License-Identifier: GPL-2.0-or-later */
/* One segment for each set of permissions, and one for each stack. A segment starts on a page of
   its own. The loader does not map what lies between two segments (boot-info.md, section 4), so a
   page left out below a stack is its guard page. */
ENTRY(_start)

PHDRS
{
    text PT_LOAD FLAGS(5);
    rodata PT_LOAD FLAGS(4);
    data PT_LOAD FLAGS(6);
    below_small_stack PT_LOAD FLAGS(6);
    small_stack PT_LOAD FLAGS(6);
    double_fault_stack PT_LOAD FLAGS(6);
    page_fault_stack PT_LOAD FLAGS(6);
    main_stack PT_LOAD FLAGS(6);
}

SECTIONS
{
    . = 0xffffffff80000000;
    .text : { *(.text .text.*) } :text
    . = ALIGN(4096);
    .rodata : { *(.rodata .rodata.*) } :rodata
    . = ALIGN(4096);
    .data : { *(.data .data.*) *(.got .got.*) } :data
    .bss : { *(.bss .bss.*) } :data

    . = ALIGN(4096) + 4096;
    .below_small_stack (NOLOAD) : { . += 4K; } :below_small_stack
    . = ALIGN(4096) + 4096;
    .small_stack (NOLOAD) : { small_stack_bottom = .; . += 8K; small_stack_top = .; } :small_stack
    . = ALIGN(4096) + 4096;
    .double_fault_stack (NOLOAD) : { . += 16K; double_fault_stack_top = .; } :double_fault_stack
    . = ALIGN(4096) + 4096;
    .page_fault_stack (NOLOAD) : { . += 16K; page_fault_stack_top = .; } :page_fault_stack
    . = ALIGN(4096) + 4096;
    .main_stack (NOLOAD) : { main_stack_bottom = .; . += 64K; main_stack_top = .; } :main_stack

    /DISCARD/ : { *(.eh_frame .eh_frame_hdr) }
}
