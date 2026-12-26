# Plan

## Parts used

- The loader and the machine of [first-light](https://github.com/DokaDev/first-light), at a fixed commit.
- An allocator of [which-page-next](https://github.com/DokaDev/which-page-next), at a fixed commit, for the memory of the page tables.

## Wrong accesses

Each one is made twice: with the tables of the loader, then with the tables the kernel built itself. For each the kernel writes down whether the CPU stopped it, with which exception, error code and address.

| Access | Expected with own tables |
|---|---|
| read, write, execute at address 0, and at a low address the firmware used | page fault |
| write to the code of the kernel, write to its constants | page fault, write to a page that is present |
| the same two through the direct map | page fault |
| execute data, the stack, a page of the direct map | page fault, instruction fetch |
| read behind the end of the kernel image, in a gap between its segments, in a hole of the direct map | page fault, not present |
| an address that is not canonical | general protection, no address |
| run the stack over its end | page fault on a guard page, taken on another stack |
| read a page after it was unmapped, with and without telling the CPU | page fault only for certain if the CPU was told |
| write to a page after it was made read-only, with and without telling the CPU | the same |
| write to a read-only page while CR0.WP is off | goes through |
| an entry with a reserved bit set | page fault with the reserved bit in the error code |

An access that is expected to be stopped and is not counts as a failure, and so does the opposite. Accesses that may go either way are only recorded.

## Coming back

The kernel has to go on after each fault. Before the access it notes which exception it expects and where to go on. The handler compares, notes what really came, and returns to that place. An exception nobody expects ends the machine with an error.

A stack that ran over cannot take the exception. That one needs a stack of its own.

## Checks

- The code that builds and changes tables also runs as an ordinary program. There a second, slow page walk written from the manual says what each address leads to, and both are compared.
- Every run with KVM and without it. Without KVM the CPU is a program, and it need not keep old entries as long as a real one.
- Mistakes are put in on purpose, one at a time, to see whether the checks notice.

## Measurements

- Memory for page tables, for machines with 256 MiB and 5 GiB.
- Time to map, unmap and change one page, with and without telling the CPU.
- Time to switch to other tables.
