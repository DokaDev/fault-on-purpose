# page-table-protection

Research notes: the page tables of a kernel, and which wrong accesses they stop, x86_64.
Every protection is tried by breaking it: the kernel makes the wrong access and looks at what the CPU does.

2026-12-26: all of the plan is tried and measured, on one CPU. What is left open stands below.

## Questions

- The loader of [uefi-elf-loader](https://github.com/DokaDev/uefi-elf-loader) hands over page tables that work. Which wrong accesses do they let through?
- What has to be mapped differently so that each of them is stopped, and what does that cost in memory and time?
- How does a kernel reach its own page tables to change them?
- After a change the CPU may still use the old entry. When does that show, and what is needed so that it does not?
- How does a kernel get off the stack and the tables of the loader, so that their memory can be used?

Not looked at: programs outside the kernel, more than one CPU, the speed of 4 KiB against 2 MiB pages, moving pages to a disk.

## Known before the start

From the notes of uefi-elf-loader:

- There is no guard page below the stack. A stack that grows too far writes over whatever lies below it.
- The direct map contains the kernel too, read and write. Pages that are read-only at their own address can be written there.
- Low addresses may still be mapped, so reading through a null pointer may go unnoticed.
- The memory of the loader (stack, page tables, segment table) can only be used once the kernel has its own.

What is to be tried and how: [plan.md](docs/plan.md).

## From reading

- A stack that runs into a guard page does not end in a page fault. The CPU cannot push the page fault onto the same stack, and makes a double fault of it. The handler of that needs a stack of its own.
- After a change of an entry the CPU may use the old one or the new one until it is told. A page that was not mapped before needs nothing. Added rights need nothing either, but one access may still fault.
- Linux, FreeBSD and ToaruOS have a guard page below kernel stacks. In Redox, SerenityOS and xv6 none was found.
- Linux protects its code at the second address too. In ToaruOS code can be written at both.

Sources: [cpu-rules.md](docs/cpu-rules.md), [existing-kernels.md](docs/existing-kernels.md).

## From trying

With the tables of the loader, all of it: [loader-tables.md](docs/loader-tables.md).

- Stopped: null pointers, writing to code and constants at their own address, executing data and stacks, reading behind the image and in gaps.
- Not stopped: writing to code, constants, page tables, the interrupt table and the segment table through the direct map. One wrong pointer there can change what the kernel is or what it may do.
- Not stopped: running over the end of a stack that lies in the direct map. The stack the loader hands over is one of those.
- Address 0 is not mapped, but a page with code of the loader is still there in the lower half. It can be read and executed.
- A page left out between two segments of the kernel image is a guard page without any change of the tables: the loader does not map gaps.
- A stack frame larger than the guard page jumps over it and goes unnoticed. In a compiled function it is noticed, because the compiler touches every page on the way.
- After a double fault the kernel can go on, if it does not use the saved instruction pointer. The manuals do not promise that. Tried on one AMD CPU and in QEMU without KVM.
- QEMU without KVM is not the same as a CPU: for one address it raises another exception, and for a bad jump it saves another instruction pointer.
- 10 of the 31 accesses went through with the tables of the loader. With own tables 7 of these are stopped. Left are the step over the guard page, the stack in the direct map, and writing with `CR0.WP` off. Side by side: [own-tables.md](docs/own-tables.md).
- A read-only segment table is possible, but loading the task register writes to it. That needs a second, writable address.
- If the CPU is not told about a change, it goes on with the old entry nearly every time: 999 or 1000 of 1000. A page that was taken away can still be read. All of it: [old-entries.md](docs/old-entries.md).
- With KVM such a mistake can stay hidden. Whatever leaves the virtual machine, one character on the serial port for example, removes the old entries.
- With own tables nothing of the loader is needed any more. That gives back 2.6 MiB. After that every free page was written and read back, with 256 and with 2048 MiB, and the accesses came out the same.
- 53 single mistakes were put into the kernel, 45 were noticed with KVM. One of the others is a real gap: no check sees that the CPU is not told before the memory of old page tables is used for something else. All eight: [own-tables.md](docs/own-tables.md#mistakes-put-in).
- 54 single mistakes were put into the code for page tables, 53 were noticed. The one left: when a 2 MiB page is split, the new table is linked before it is filled. No test here can look at that moment.

## Measurements

On one AMD CPU with KVM, all of it: [measurements.md](docs/measurements.md).

- The page tables take 60 KiB for 256 MiB of memory and 68 KiB for 2048 MiB. Nearly all of it is mapped with 2 MiB pages.
- Changing one page takes 12 to 16 ns, and 38 to 43 ns together with telling the CPU.
- Writing `CR3` takes about 42 ns. The larger part comes later: 5 to 7 ns for each page that is read again, if each read waits for the one before.
- Changes of `CR0` and `CR4` leave the virtual machine, 7 to 9 µs each time. So removing all entries takes 29 µs here, and writing to read-only tables with `CR0.WP` off takes several hundred times as long as through a second address.

## Open

- What do the changes of `CR0` and `CR4` take without a virtual machine? Only then the two ways to write to read-only tables can be compared.
- How can a check see that the CPU was not told before the memory of old page tables is used for something else?
- One step over the guard page in hand-written code is not stopped. A larger gap only makes it less likely.
- Everything was tried on one AMD CPU and in QEMU without KVM. Other CPUs may keep old entries for a shorter or longer time.

## To repeat

Needs podman and make. `make check` runs the tests, `make boot` starts the kernel in QEMU, `tools/boot.sh tcg` does it without KVM. `make measure` counts and measures.

GPL-2.0-or-later.
