# fault-on-purpose

Research notes: the page tables of a kernel, and which wrong accesses they stop, x86_64.
Every protection is tried by breaking it: the kernel makes the wrong access and looks at what the CPU does.

2026-12-26: started. Nothing built yet.

## Questions

- The loader of [first-light](https://github.com/DokaDev/first-light) hands over page tables that work. Which wrong accesses do they let through?
- What has to be mapped differently so that each of them is stopped, and what does that cost in memory and time?
- How does a kernel reach its own page tables to change them?
- After a change the CPU may still use the old entry. When does that show, and what is needed so that it does not?
- How does a kernel get off the stack and the tables of the loader, so that their memory can be used?

Not looked at: programs outside the kernel, more than one CPU, the speed of 4 KiB against 2 MiB pages, moving pages to a disk.

## Known before the start

From the notes of first-light:

- There is no guard page below the stack. A stack that grows too far writes over whatever lies below it.
- The direct map contains the kernel too, read and write. Pages that are read-only at their own address can be written there.
- Low addresses may still be mapped, so reading through a null pointer may go unnoticed.
- The memory of the loader (stack, page tables, segment table) can only be used once the kernel has its own.

What is to be tried and how: [plan.md](docs/plan.md).

GPL-2.0-or-later.
