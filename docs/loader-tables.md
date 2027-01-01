# Wrong accesses with the page tables of the loader

Output of `tools/boot.sh kvm 256` at commit 20ab2b9 on 2026-12-26, in short form. The machine is a virtual one with an AMD CPU, on a host that is virtual itself. "Promised" is what [boot-info.md](https://github.com/DokaDev/uefi-elf-loader/blob/main/docs/boot-info.md) of uefi-elf-loader says or what follows from it.

Exceptions: PF page fault, GP general protection, SS stack fault, DF double fault. After the colon the bits of the error code: P present, W write, I instruction fetch, 0 none.

| Access | Address | Promised | Came |
|---|---|---|---|
| null read | `0x0` | nothing said | PF:0, `cr2` on the address |
| null write | `0x0` | nothing said | PF:W, `cr2` on the address |
| null execute | `0x0` | nothing said | PF:I, `cr2` on the address |
| firmware read | `0xf9ec018` | nothing said | PF:0, `cr2` on the address |
| firmware write | `0xf9ec018` | nothing said | PF:W, `cr2` on the address |
| firmware execute | `0xf9ec018` | nothing said | PF:I, `cr2` on the address |
| low page read | `0xe36c000` | nothing said | goes through |
| low page write | `0xe36c000` | nothing said | PF:P+W, `cr2` on the address |
| low page execute | `0xe36c000` | nothing said | goes through |
| code write | `0xffffffff80000228` | PF:P+W | PF:P+W, `cr2` on the address |
| constant write | `0xffffffff80006000` | PF:P+W | PF:P+W, `cr2` on the address |
| code write direct | `0xffff80000e335228` | goes through | goes through |
| constant write direct | `0xffff80000e33b000` | goes through | goes through |
| data execute | `0xffffffff80008000` | PF:P+I | PF:P+I, `cr2` on the address |
| stack execute | `0xffffffff80019000` | PF:P+I | PF:P+I, `cr2` on the address |
| direct execute | `0xffff800000902000` | PF:P+I | PF:P+I, `cr2` on the address |
| behind image read | `0xffffffff80029000` | PF:0 | PF:0, `cr2` on the address |
| hole read | `0xffff8000000a0000` | PF:0 | PF:0, `cr2` on the address |
| gap read | `0xffffffff8000b000` | PF:0 | PF:0, `cr2` on the address |
| not canonical read | `0x800000000000` | GP:0 | GP:0, `cr2` not written |
| not canonical jump | `0x800000000000` | GP:0 | GP:0, `cr2` not written |
| not canonical read rbp | `0x800000000000` | SS:0 | SS:0, `cr2` not written |
| stack overflow | `0xffffffff8000bff8` | DF:0 | DF:0, `cr2` on the address |
| stack overflow own stack | `0xffffffff8000bff8` | PF:W | PF:W, `cr2` on the address |
| frame over guard | `0xffffffff8000aff8` | goes through | goes through |
| compiled frame over guard | `0xffffffff8000aff8` | nothing said | DF:0, `cr2` 0xffffffff8000b028 |
| direct stack overflow | `0xffff800000900ff8` | goes through | goes through |
| page table write | `0xffff80000e0a8009` | goes through | goes through |
| interrupt table write | `0xffff80000e33d30c` | goes through | goes through |
| segment table write | `0xffff80000e33d008` | goes through | goes through |
| constant write wp off | `0xffffffff80006000` | goes through | goes through |

Without KVM (TCG) two lines differ:

- not canonical jump: GP:0, saved instruction pointer is the address jumped to. With KVM: GP:0, saved instruction pointer is the instruction that made the access.
- not canonical read rbp: GP:0, saved instruction pointer is the instruction that made the access. With KVM: SS:0, saved instruction pointer is the instruction that made the access.

What the names mean:

- firmware: the system table of the firmware, at its physical address. low page: the first page of the lower half that is mapped at all. It holds the code with which the loader changes to its page tables.
- direct: the same memory at its second address, in the direct map.
- stack overflow: pushes until the page below a stack is reached. own stack: the page fault has a stack of its own, not only the double fault.
- frame over guard: one step of the stack pointer that is larger than the guard page, then a write. compiled: the same, but in a function made by the compiler.
- direct stack overflow: a stack that lies in the direct map, as the one the loader hands over does.
- wp off: with `CR0.WP` = 0.

Every write that went through was looked at from the other address and then undone.
