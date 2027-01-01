# Plan

## Parts used

- The loader and the machine of [uefi-elf-loader](https://github.com/DokaDev/uefi-elf-loader), at a fixed commit.
- An allocator of [page-allocators](https://github.com/DokaDev/page-allocators), at a fixed commit, for the memory of the page tables.

## Wrong accesses

Each one is made twice: with the tables of the loader, then with the tables the kernel built itself. For each the kernel writes down whether the CPU stopped it, with which exception, error code and address.

| Access | Expected with own tables |
|---|---|
| read, write, execute at address 0, and at a low address the firmware used | page fault, not present |
| write to the code of the kernel, write to its constants | page fault, write to a page that is present |
| the same two through the direct map | page fault. Present if the second mapping stays and is read-only, not present if it is taken out |
| execute data, the stack, a page of the direct map | page fault, instruction fetch. Needs `EFER.NXE` |
| read behind the end of the kernel image, in a hole of the direct map, in a gap between segments if there is one | page fault, not present |
| read and jump at an address that is not canonical | general protection, error code 0, `CR2` not written |
| the same read with `RBP` as base | stack fault, error code 0 |
| run the stack over its end, only the double fault has a stack of its own | double fault, `CR2` holds the address on the guard page |
| the same, the page fault has a stack of its own too | page fault on the guard page |
| a stack frame larger than the guard page | not stopped: it lands behind the guard page. A function made by the compiler is stopped: it touches every page of a large frame on the way |
| write to a page table, the interrupt table and the segment table through the direct map | page fault if they are read-only there |
| write with `R/W` = 0 only in an upper level, execute with no execute only in an upper level | page fault |
| write to a read-only page with `CR0.WP` off | goes through |
| an entry with a reserved bit set, address never used before | page fault with the reserved bit in the error code. Bits 13 to 20 of a 2 MiB entry are reserved on every CPU |

Old entries. Each page is touched just before the change, for a write also written, so that the CPU may hold the entry:

| Change | CPU told | Expected |
|---|---|---|
| page unmapped, page made read-only, another page put there | yes | the new entry counts |
| the same three | no | either. Recorded |
| not present to present | no | works at once |
| read-only to writable | no | works, at most one fault first. Recorded |
| global page unmapped, only `CR3` written again | no | the old entry may stay. Recorded |
| 2 MiB page split into 4 KiB pages, one of them made read-only | no | either. Recorded |

An access that is expected to be stopped and is not counts as a failure, and so does the opposite. Accesses that may go either way are only recorded.

The rules behind the tables: [cpu-rules.md](cpu-rules.md). What other kernels do: [existing-kernels.md](existing-kernels.md).

## Coming back

The kernel has to go on after each fault. Before the access it notes the stack pointer and that an exception may come. The handler notes what came and goes on at a fixed place with that stack pointer; the comparison with what was expected happens there. An NMI or a machine check is never taken for a result. It does not use the saved instruction pointer, which is undefined after a double fault. An exception while no access is running ends the machine with an error.

A stack that ran over cannot take the exception, so the CPU has to switch to another one (interrupt stack table). For the double fault always; for the page fault only in one of the two tries, because a page fault inside its own handler would write over the first frame. The manuals do not promise that a program can go on after a double fault. Whether it works here is part of what is tried.

## Checks

- The code that builds and changes tables also runs as an ordinary program. There a second, slow page walk written from the manual says what each address leads to, and both are compared. The accessed and dirty bits are left out, the CPU writes them.
- Every run with KVM and without it. Without KVM the CPU is a program, and it need not keep old entries as long as a real one.
- Mistakes are put in on purpose, one at a time, to see whether the checks notice.

## Measurements

- Memory for page tables, for machines with 256 MiB and 5 GiB.
- Time to map, unmap and change one page, with and without telling the CPU.
- Time to switch to other tables.
