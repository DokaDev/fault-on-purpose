# Wrong accesses with the kernel's own page tables

Output of `tools/boot.sh kvm 256` at commit f0922aa on 2026-12-26, in short form. Machine, names and error codes as in [loader-tables.md](loader-tables.md). The expectations were written down before the first run, and all 48 came true.

## Layout

| From | What | Rights |
|---|---|---|
| `0` | nothing in the lower half | |
| `0xffff800000000000` | direct map: usable memory, what the loader and the firmware left, the framebuffer | read, write |
| | in it: the 2 MiB block with the page tables | read |
| | in it: the kernel image | not mapped |
| `0xffffc00000000000` | window: the page tables and the page with the tables of the CPU, a second time | read, write |
| `0xffffe00000000000` | pages of the experiments | |
| `0xffffffff80000000` | kernel image, each segment by itself, a page left out below each stack | code: read, execute. constants, tables of the CPU: read. the rest: read, write |

"Tables of the CPU" are the interrupt table, the segment table and the task state segment. With 256 MiB the page tables take 15 frames: 1 for the top, 3 for the image, 8 for the direct map, 3 for the window. With 2048 MiB it is 17, because nearly all of the direct map is large pages. After loading them the kernel walks through all of them and compares each page with a list that is made separately.

Decisions:

- The image is left out of the direct map as a whole. Read-only would do for code and constants, but data and stacks could still be written at a second address, and nothing needs that address.
- The kernel writes to its page tables through the window. The other way is to turn `CR0.WP` off for a moment. Then every read-only page can be written, by everything that runs in that moment.
- The frames for page tables come from one block of 2 MiB. Single frames would split a large page of the direct map nearly each time, and each split needs a frame itself.

## The same accesses with both tables

| Access | Tables of the loader | Own tables |
|---|---|---|
| null read | PF:0 | PF:0 |
| null write | PF:W | PF:W |
| null execute | PF:I | PF:I |
| firmware read | PF:0 | PF:0 |
| firmware write | PF:W | PF:W |
| firmware execute | PF:I | PF:I |
| low page read | goes through | **PF:0** |
| low page write | PF:P+W | **PF:W** |
| low page execute | goes through | **PF:I** |
| code write | PF:P+W | PF:P+W |
| constant write | PF:P+W | PF:P+W |
| code write direct | goes through | **PF:W** |
| constant write direct | goes through | **PF:W** |
| data execute | PF:P+I | PF:P+I |
| stack execute | PF:P+I | PF:P+I |
| direct execute | PF:P+I | PF:P+I |
| behind image read | PF:0 | PF:0 |
| hole read | PF:0 | PF:0 |
| gap read | PF:0 | PF:0 |
| not canonical read | GP:0 | GP:0 |
| not canonical jump | GP:0 | GP:0 |
| not canonical read rbp | SS:0 | SS:0 |
| stack overflow | DF:0 | DF:0 |
| stack overflow own stack | PF:W | PF:W |
| frame over guard | goes through | goes through |
| compiled frame over guard | DF:0 | DF:0 |
| direct stack overflow | goes through | goes through |
| page table write | goes through | **PF:P+W** |
| interrupt table write | goes through | **PF:W** |
| segment table write | goes through | **PF:W** |
| constant write wp off | goes through | goes through |

Still going through:

- frame over guard: one step over the guard page in hand-written code. Page tables cannot stop that. A larger gap makes it less likely.
- direct stack overflow: the direct map has no gaps. A stack does not belong there.
- constant write wp off: that is what the bit is for.

## Only with the own tables

| Access | Came |
|---|---|
| interrupt table write linked | PF:P+W |
| segment table write linked | PF:P+W |
| task state write linked | PF:P+W |
| task register load | PF:P+W |
| task register load window | goes through |
| window write | goes through |
| window execute | PF:P+I |
| upper write before | goes through |
| upper execute before | goes through |
| upper write | PF:P+W |
| upper execute | PF:P+I |
| reserved bit 13 read | PF:P+RSVD |
| reserved bit 20 read | PF:P+RSVD |
| upper write read | goes through |
| upper execute read | goes through |
| upper write unmapped | PF:0 |
| upper execute unmapped | PF:0 |

- linked: at the address in the kernel image. window: through the second mapping. A wrong pointer that leads into the window is not stopped. That is its price.
- task register load: `ltr` marks the entry in the segment table as in use. That is a write like any other, and a page fault if the table is read-only. The manuals do not say which byte is written. `cr2` was that of byte 5 of the entry with KVM, of byte 4 without.
- upper: the entry of the page allows everything, only the entry one level above does not. before: the same access while the upper entry still allows it. unmapped: after the page was taken away.
- reserved bit: an entry of a 2 MiB page with bit 13 or 20 set.

Without KVM (TCG) the two differences of loader-tables.md are there again, and one more: for a reserved bit the error code is RSVD without P. The manuals say that P is set with it. Intel names older processors that left it out.

## Mistakes put in

53 mistakes were put into the kernel one at a time, at commit a465c01, with KVM. 45 were noticed: rights that are too wide, a guard page that is mapped, regions left out, tables of the loader still in use, `INVLPG` forgotten or given the wrong address, and more. The other eight:

| Mistake | Why it is not noticed |
|---|---|
| the CPU not told before the frames of tables are given back | nothing here uses such a frame again soon enough |
| the CPU not told when a try is cleaned up, for a small and for a large page | the next `INVLPG` for the address follows anyway |
| `CR4` written without changing PGE | the write leaves the virtual machine, and that alone removes everything. Noticed without KVM |
| the library asks for too little after a split | an `INVLPG` for the same address follows. Noticed by the tests of the library |
| the library asks for too little after a change of an upper entry | the page that is looked at is the one that is flushed. Noticed by the tests of the library |
| the global pages of a try are not global, a page is not written before it loses the right | they change rows that are only recorded: [old-entries.md](old-entries.md) |

The first one is a real gap. An old entry of an upper level could lead the CPU into a frame that holds something else by then.
