# Existing kernels

Read from source, retrieved 2026-12-26. Nothing was built or run. Only the listed paths were searched; "not found" means not found there.

| Kernel | Commit | Commit date | Searched |
|---|---|---|---|
| Linux (x86_64) | [`a79543c`](https://github.com/torvalds/linux/tree/a79543c10b2022bbe6bc557a4c2f945f3b959e9e) | 2026-12-24 | `arch/x86`, `mm`, `kernel` |
| FreeBSD (amd64) | [`cf678ca`](https://github.com/freebsd/freebsd-src/tree/cf678cafceedbc4029c506edec5c6f793ea26655) | 2026-12-25 | `sys/amd64`, `sys/x86`, `sys/vm` |
| Redox (x86_64) | [`6b7804d`](https://gitlab.redox-os.org/redox-os/kernel/-/tree/6b7804d78110303cb58d7c983f32744abd1be1a6) | 2026-12-23 | `src`, `rmm` (not the boot loader) |
| SerenityOS (x86_64) | [`091b027`](https://github.com/SerenityOS/serenity/tree/091b027deb78b7944bb64656d0c5141f3c0b6fa2) | 2026-12-24 | `Kernel` |
| xv6 (**32-bit x86**, 2 levels) | [`eeb7b41`](https://github.com/mit-pdos/xv6-public/tree/eeb7b415dbcb12cc362d0783e41c3d1f44066b17) | 2020-08-10 | all |
| ToaruOS (x86_64), branch `master` | [`60b5450`](https://github.com/klange/toaruos/tree/60b54503807a38ae1f0692d44cf8b569301febbc) | 2026-10-25 | `kernel` |

## Summary

| Kernel | Reaches its tables | Code and constants writable elsewhere | Guard below kernel stack | Address 0, kernel only | Flush |
|---|---|---|---|---|---|
| Linux | direct map | no; temporary mapping for patching | yes, unmapped | unmapped | INVLPG, full above a limit |
| FreeBSD | direct map; recursive entry | no with 1 GiB page support; else not found | yes, unmapped | unmapped (conclusion) | INVLPG, INVPCID or CR4.PGE |
| Redox | direct map | depends on the loader (not checked) | none found | unmapped (conclusion) | INVLPG, CR3 |
| SerenityOS | temporary window per CPU | through the window only | none found | low 1 MiB unmapped at boot | INVLPG, CR3, IPI |
| xv6 | direct map | no | none | unmapped; user page under a process | CR3 only |
| ToaruOS | direct map (first 4 GiB, 2 MiB pages) | yes | yes, read-only page | unmapped | INVLPG |

## Linux

- Table pointers are physical addresses turned into direct map addresses: [pgtable.h L1007-L1011](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/arch/x86/include/asm/pgtable.h#L1007-L1011).
- `mark_rodata_ro` write-protects text and constants and sets no-execute after the text: [init_64.c L1359-L1388](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/arch/x86/mm/init_64.c#L1359-L1388). The same attribute change is applied to the other mapping of the same frames: [set_memory.c L1956-L2000](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/arch/x86/mm/pat/set_memory.c#L1956-L2000).
- Code patching writes through a temporary mapping in a separate address space: [alternative.c L2417-L2466](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/arch/x86/kernel/alternative.c#L2417-L2466).
- Thread stacks come from the virtual allocator, which adds a guard page: [fork.c L360](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/kernel/fork.c#L360), [vmalloc.c L3321-L3322](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/mm/vmalloc.c#L3321-L3322). #PF has no IST entry, #DF has one ([idt.c L71](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/arch/x86/kernel/idt.c#L71), [L103](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/arch/x86/kernel/idt.c#L103)); the #DF handler recognises the guard page ([traps.c L707-L708](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/arch/x86/kernel/traps.c#L707-L708)). Exception stacks have guards too ([cpu_entry_area.h L20-L33](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/arch/x86/include/asm/cpu_entry_area.h#L20-L33)).
- Early boot clears all top-level entries but the last: [head64.c L71-L76](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/arch/x86/kernel/head64.c#L71-L76).
- Ranges above 33 pages become a full flush; kernel ranges otherwise use INVLPG per page: [tlb.c L1380](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/arch/x86/mm/tlb.c#L1380), [L1485-L1524](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/arch/x86/mm/tlb.c#L1485-L1524). Global entries: INVPCID or toggling CR4.PGE ([L1616-L1640](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/arch/x86/mm/tlb.c#L1616-L1640)).
- Added rights may be left unflushed; the fault handler accepts the spurious fault: [fault.c L968-L989](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/arch/x86/mm/fault.c#L968-L989).

## FreeBSD

- Direct map: [pmap.c L1522-L1576](https://github.com/freebsd/freebsd-src/blob/cf678cafceedbc4029c506edec5c6f793ea26655/sys/amd64/amd64/pmap.c#L1522-L1576). A recursive PML4 entry is also installed: [L2065-L2068](https://github.com/freebsd/freebsd-src/blob/cf678cafceedbc4029c506edec5c6f793ea26655/sys/amd64/amd64/pmap.c#L2065-L2068).
- Text and constants are mapped read-only by 2 MiB pages ([L1714-L1749](https://github.com/freebsd/freebsd-src/blob/cf678cafceedbc4029c506edec5c6f793ea26655/sys/amd64/amd64/pmap.c#L1714-L1749)), and the direct map over them likewise inside `if (ndm1g > 0)` ([L1997-L2008](https://github.com/freebsd/freebsd-src/blob/cf678cafceedbc4029c506edec5c6f793ea26655/sys/amd64/amd64/pmap.c#L1997-L2008)). `ndm1g` is 0 without 1 GiB page support or below 1 GiB of memory; the direct map is then built read and write ([from L1960](https://github.com/freebsd/freebsd-src/blob/cf678cafceedbc4029c506edec5c6f793ea26655/sys/amd64/amd64/pmap.c#L1960-L1995)), and no later protection of it was found. CR0.WP: [machdep.c L365](https://github.com/freebsd/freebsd-src/blob/cf678cafceedbc4029c506edec5c6f793ea26655/sys/amd64/amd64/machdep.c#L365).
- One guard page per kernel stack, removed from the map: [param.h L140](https://github.com/freebsd/freebsd-src/blob/cf678cafceedbc4029c506edec5c6f793ea26655/sys/amd64/include/param.h#L140), [vm_glue.c L471-L487](https://github.com/freebsd/freebsd-src/blob/cf678cafceedbc4029c506edec5c6f793ea26655/sys/vm/vm_glue.c#L471-L487). #DF uses IST 1, #PF none: [machdep.c L1505-L1517](https://github.com/freebsd/freebsd-src/blob/cf678cafceedbc4029c506edec5c6f793ea26655/sys/amd64/amd64/machdep.c#L1505-L1517).
- Address 0: `create_pagetables` writes no PML4 entry 0 (searched `p4_p[0]`); conclusion: unmapped in the kernel's table.
- INVLPG for a page ([pmap.c L3263-L3265](https://github.com/freebsd/freebsd-src/blob/cf678cafceedbc4029c506edec5c6f793ea26655/sys/amd64/amd64/pmap.c#L3263-L3265)); everything: INVPCID, or CR4.PGE off and on ([L3395-L3421](https://github.com/freebsd/freebsd-src/blob/cf678cafceedbc4029c506edec5c6f793ea26655/sys/amd64/amd64/pmap.c#L3395-L3421), [cpufunc.h L503-L517](https://github.com/freebsd/freebsd-src/blob/cf678cafceedbc4029c506edec5c6f793ea26655/sys/amd64/include/cpufunc.h#L503-L517)).

## Redox

- Tables are reached through the direct map: [table.rs L40-L47](https://gitlab.redox-os.org/redox-os/kernel/-/blob/6b7804d78110303cb58d7c983f32744abd1be1a6/rmm/src/page/table.rs#L40-L47).
- The kernel builds its own tables: text read-only, constants read-only and no-execute, the rest read, write and no-execute, all global: [memory.rs L317-L333](https://gitlab.redox-os.org/redox-os/kernel/-/blob/6b7804d78110303cb58d7c983f32744abd1be1a6/src/startup/memory.rs#L317-L333). The direct map covers the areas reported free, read and write ([L439-L457](https://gitlab.redox-os.org/redox-os/kernel/-/blob/6b7804d78110303cb58d7c983f32744abd1be1a6/src/startup/memory.rs#L439-L457)). Whether the kernel image is left out of them is decided by the loader. CR0.WP setting: not found.
- A kernel stack is 16 pages taken from the direct map, no guard: [context.rs L600-L627](https://gitlab.redox-os.org/redox-os/kernel/-/blob/6b7804d78110303cb58d7c983f32744abd1be1a6/src/context/context.rs#L600-L627); a "stack guarding?" TODO is at [x86_64.rs L29](https://gitlab.redox-os.org/redox-os/kernel/-/blob/6b7804d78110303cb58d7c983f32744abd1be1a6/src/context/arch/x86_64.rs#L29). NMI, #DF and #MC have an IST stack: [idt.rs L299-L303](https://gitlab.redox-os.org/redox-os/kernel/-/blob/6b7804d78110303cb58d7c983f32744abd1be1a6/src/arch/x86_shared/idt.rs#L299-L303).
- Address 0: the kernel mappings are all in the upper half (conclusion).
- INVLPG per page; "flush all" rewrites CR3: [x86_64.rs L44-L53](https://gitlab.redox-os.org/redox-os/kernel/-/blob/6b7804d78110303cb58d7c983f32744abd1be1a6/rmm/src/arch/x86_64.rs#L44-L53). Conclusion: that leaves global entries, if CR4.PGE is on.

## SerenityOS

- Page tables are mapped one at a time into a per-CPU window, then INVLPG: [MemoryManager.cpp L1530-L1567](https://github.com/SerenityOS/serenity/blob/091b027deb78b7944bb64656d0c5141f3c0b6fa2/Kernel/Memory/MemoryManager.cpp#L1530-L1567). The same window can map any frame writable.
- Text and constants are made read-only, data and what follows no-execute: [L119-L134](https://github.com/SerenityOS/serenity/blob/091b027deb78b7944bb64656d0c5141f3c0b6fa2/Kernel/Memory/MemoryManager.cpp#L119-L134). Conclusion: constants stay executable on the multiboot path, which first maps every segment with flags `0x3` ([init.cpp L156-L164](https://github.com/SerenityOS/serenity/blob/091b027deb78b7944bb64656d0c5141f3c0b6fa2/Kernel/Prekernel/init.cpp#L156-L164)). EFI path not read. CR0.WP and NXE: [Processor.cpp L531-L542](https://github.com/SerenityOS/serenity/blob/091b027deb78b7944bb64656d0c5141f3c0b6fa2/Kernel/Arch/x86_64/Processor.cpp#L531-L542).
- A kernel stack is an ordinary kernel region ([Thread.cpp L46](https://github.com/SerenityOS/serenity/blob/091b027deb78b7944bb64656d0c5141f3c0b6fa2/Kernel/Tasks/Thread.cpp#L46)); the range allocator places a region at the start of a free window, adding no gap ([RegionTree.h](https://github.com/SerenityOS/serenity/blob/091b027deb78b7944bb64656d0c5141f3c0b6fa2/Kernel/Memory/RegionTree.h), `allocate_range_anywhere`). No assignment of an IST entry found in `Kernel/Arch/x86_64`.
- The first 1 MiB is unmapped at boot (multiboot): [init.cpp L241-L244](https://github.com/SerenityOS/serenity/blob/091b027deb78b7944bb64656d0c5141f3c0b6fa2/Kernel/Prekernel/init.cpp#L241-L244).
- INVLPG per page, CR3 rewrite for all, inter-processor interrupt for other CPUs: [Processor.cpp L790-L816](https://github.com/SerenityOS/serenity/blob/091b027deb78b7944bb64656d0c5141f3c0b6fa2/Kernel/Arch/x86_64/Processor.cpp#L790-L816).

## xv6

- All physical memory below `PHYSTOP` is mapped once at `KERNBASE`, and tables are reached there: [vm.c L40-L55](https://github.com/mit-pdos/xv6-public/blob/eeb7b415dbcb12cc362d0783e41c3d1f44066b17/vm.c#L40-L55).
- Text and constants are read-only in that single mapping: [L108-L115](https://github.com/mit-pdos/xv6-public/blob/eeb7b415dbcb12cc362d0783e41c3d1f44066b17/vm.c#L108-L115). CR0.WP: [entry.S L55](https://github.com/mit-pdos/xv6-public/blob/eeb7b415dbcb12cc362d0783e41c3d1f44066b17/entry.S#L55). No no-execute bit in this format.
- A kernel stack is one page from the allocator, no guard: [proc.c L94-L99](https://github.com/mit-pdos/xv6-public/blob/eeb7b415dbcb12cc362d0783e41c3d1f44066b17/proc.c#L94-L99).
- The kernel's own table has nothing at 0; a process table has user memory there ([vm.c L183-L193](https://github.com/mit-pdos/xv6-public/blob/eeb7b415dbcb12cc362d0783e41c3d1f44066b17/vm.c#L183-L193)). Conclusion: a null pointer in the kernel then reads user memory.
- No INVLPG (searched all sources); CR3 is rewritten ([vm.c L176](https://github.com/mit-pdos/xv6-public/blob/eeb7b415dbcb12cc362d0783e41c3d1f44066b17/vm.c#L176)).

## ToaruOS

- Physical addresses are ORed with the direct map base: [mmu.c L225-L227](https://github.com/klange/toaruos/blob/60b54503807a38ae1f0692d44cf8b569301febbc/kernel/arch/x86_64/mmu.c#L225-L227).
- The kernel image and the direct map are read and write, without no-execute: [L925-L940](https://github.com/klange/toaruos/blob/60b54503807a38ae1f0692d44cf8b569301febbc/kernel/arch/x86_64/mmu.c#L925-L940), [L1046-L1057](https://github.com/klange/toaruos/blob/60b54503807a38ae1f0692d44cf8b569301febbc/kernel/arch/x86_64/mmu.c#L1046-L1057), although CR0.WP is set ([L1031-L1043](https://github.com/klange/toaruos/blob/60b54503807a38ae1f0692d44cf8b569301febbc/kernel/arch/x86_64/mmu.c#L1031-L1043)).
- The lowest page of a kernel stack is made read-only: [process.c L436-L442](https://github.com/klange/toaruos/blob/60b54503807a38ae1f0692d44cf8b569301febbc/kernel/sys/process.c#L436-L442). The #DF and #PF gates use no IST ([idt.c L74-L80](https://github.com/klange/toaruos/blob/60b54503807a38ae1f0692d44cf8b569301febbc/kernel/arch/x86_64/idt.c#L74-L80)). Conclusion: an overflow cannot push its frame and ends in a triple fault.
- The low mapping is removed at init ([mmu.c L1059-L1060](https://github.com/klange/toaruos/blob/60b54503807a38ae1f0692d44cf8b569301febbc/kernel/arch/x86_64/mmu.c#L1059-L1060)); the one made for starting other CPUs leaves page 0 out ([L979-L980](https://github.com/klange/toaruos/blob/60b54503807a38ae1f0692d44cf8b569301febbc/kernel/arch/x86_64/mmu.c#L979-L980)).
- INVLPG and a shootdown: [L804-L810](https://github.com/klange/toaruos/blob/60b54503807a38ae1f0692d44cf8b569301febbc/kernel/arch/x86_64/mmu.c#L804-L810).
