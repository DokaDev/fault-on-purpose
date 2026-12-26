/* SPDX-License-Identifier: GPL-2.0-or-later */
/* One segment for each set of permissions, one for the tables of the CPU, and one for each stack. A
   segment starts on a page of its own. The loader does not map what lies between two segments
   (boot-info.md, section 4), so a page left out below a stack is its guard page.

   The symbols around each segment are for image.rs, which gives the kernel's own page tables the
   same rights. Only the tables of the CPU become read-only there. */
ENTRY(_start)

PHDRS
{
    text PT_LOAD FLAGS(5);
    rodata PT_LOAD FLAGS(4);
    data PT_LOAD FLAGS(6);
    cpu_tables PT_LOAD FLAGS(6);
    below_small_stack PT_LOAD FLAGS(6);
    small_stack PT_LOAD FLAGS(6);
    double_fault_stack PT_LOAD FLAGS(6);
    page_fault_stack PT_LOAD FLAGS(6);
    main_stack PT_LOAD FLAGS(6);
}

SECTIONS
{
    . = 0xffffffff80000000;
    text_start = .;
    .text : { *(.text .text.*) } :text
    . = ALIGN(4096);
    text_end = .;
    rodata_start = .;
    .rodata : { *(.rodata .rodata.*) } :rodata
    . = ALIGN(4096);
    rodata_end = .;
    data_start = .;
    .data : { *(.data .data.*) *(.got .got.*) } :data
    .bss : { *(.bss .bss.*) } :data
    . = ALIGN(4096);
    data_end = .;
    cpu_tables_start = .;
    .cpu_tables : { *(.cpu_tables) } :cpu_tables
    . = ALIGN(4096);
    cpu_tables_end = .;

    . = ALIGN(4096) + 4096;
    .below_small_stack (NOLOAD) : { below_small_stack_start = .; . += 4K; below_small_stack_end = .; } :below_small_stack
    . = ALIGN(4096) + 4096;
    .small_stack (NOLOAD) : { small_stack_bottom = .; . += 8K; small_stack_top = .; } :small_stack
    . = ALIGN(4096) + 4096;
    .double_fault_stack (NOLOAD) : { double_fault_stack_bottom = .; . += 16K; double_fault_stack_top = .; } :double_fault_stack
    . = ALIGN(4096) + 4096;
    .page_fault_stack (NOLOAD) : { page_fault_stack_bottom = .; . += 16K; page_fault_stack_top = .; } :page_fault_stack
    . = ALIGN(4096) + 4096;
    .main_stack (NOLOAD) : { main_stack_bottom = .; . += 64K; main_stack_top = .; } :main_stack

    /DISCARD/ : { *(.eh_frame .eh_frame_hdr) }
}
