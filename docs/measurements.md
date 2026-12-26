# Measurements

`make measure` at commit 2036934 on 2026-12-26, with KVM on an AMD CPU, one core, nothing else running. Six boots for each way of writing the tables, and two more with 2048 MiB. Each number is the median of 10000 tries; where the boots differ, the smallest and the largest of the medians are given. All times in ns if nothing else is said.

## Memory for page tables

| Memory | Top level | Second | Third | Lowest | Together |
|---|---|---|---|---|---|
| 256 MiB | 1 | 3 | 4 | 7 | 15 frames, 60 KiB |
| 2048 MiB | 1 | 3 | 6 | 7 | 17 frames, 68 KiB |
| 5 GiB, calculated only | 1 | 3 | 9 | 7 | 20 frames, 80 KiB |

- The first two were counted in the tables in use, and calculated from the ranges that are mapped. Both ways give the same.
- For 5 GiB the calculation takes 2 GiB below 4 GiB and 3 GiB above, as [QEMU does it](https://github.com/qemu/qemu/blob/v10.0.0/hw/i386/pc_q35.c#L158-L159). Where the image lies there can change the number by a few.
- More memory costs little, because nearly all of the direct map is 2 MiB pages: one frame of the third level for each GiB.

## Time to change one page

A 4 KiB page. Its page table is there already, and the entries are in the caches. The page tables are written through the window, their second and writable address.

| Page | CPU told | 64 in a row, for each | One alone | 99 % of those are below |
|---|---|---|---|---|
| mapped | nothing | 15 to 16 | 30 to 40 | 40 to 50 |
| mapped | `INVLPG` | 42 to 43 | 60 to 70 | 60 to 80 |
| made read-only | nothing | 12 | 40 | 50 |
| made read-only | `INVLPG` | 39 to 40 | 70 | 70 to 110 |
| unmapped | nothing | 12 | 40 to 50 | 50 to 100 |
| unmapped | `INVLPG` | 38 to 43 | 70 | 70 to 90 |
| any of the three | everything, `CR4.PGE` off and on | - | 29000 to 35000, exits | 50000 to 76000, exits |

- The time counter moves in steps of 10 ns, and an empty try takes 20. That is in the numbers for one alone. For 64 in a row it hardly counts.
- Telling the CPU about one page takes about twice as long as the change itself.
- "exits" means that the virtual machine is left on the way. Such a number is mostly the way out and back, and says nothing about a CPU without a virtual machine.

## Two ways to write to read-only tables

| Way | One change, CPU told nothing |
|---|---|
| through the window | 30 to 50 |
| in the direct map, with `CR0.WP` off for the moment | 15200 to 18400, exits |

Here the window is faster by a factor of several hundred. All of that is the two writes to `CR0`: each leaves the virtual machine. What the second way takes without a virtual machine cannot be seen here.

## Instructions alone

| Instruction | Time | Leaves the virtual machine |
|---|---|---|
| `CR0` read | 1.5 to 2.3 | no |
| `INVLPG` | 26 to 33 | no |
| `CR3` written again | 41 to 45 | no |
| `CPUID` | 6200 to 8600 | yes, always |
| `CR4` read | 7200 to 7400 | yes |
| `CR4` written, PGE changed | 7200 to 8900 | yes |
| `CR0` written, WP changed | 7500 to 9400 | yes |

- Removing everything with `CR4.PGE` is four exits here: two times a read and a write. A kernel that remembers what is in `CR4` does not have to read it. That was not tried.
- How long an exit takes depends on the machine. Elsewhere it can be much shorter.

## After `CR3` was written

One word of each page is read, from pages that are not global. The write to `CR3` is not in the time.

| Pages | Order of the reads | `CR3` not written | After `CR3` | More for each page |
|---|---|---|---|---|
| 1 | - | 20 | 40 to 50 | 20 to 30 |
| 16 | each waits for the one before | 40 | 160 to 190 | 8 to 9 |
| 16 | the CPU may do several at once | 30 | 70 to 100 | 3 to 4 |
| 256 | each waits for the one before | 750 to 790 | 2000 to 2470 | 5 to 7 |
| 256 | the CPU may do several at once | 220 | 390 to 580 | 1 |

- Writing `CR3` is short. The larger part comes later, spread over the reads that need their translations again.
- `INVLPG` for two pages already takes longer than one write to `CR3`. But that also removes all other pages that are not global, and none of the global ones. All of this kernel is global.
- For 256 pages, each waiting for the one before, the boots fall into two groups: 2000 to 2080 in six of them, 2410 to 2470 in eight. The reason was not looked for.

## Mistakes put in

9 mistakes were put into the code that counts and measures, one at a time. 7 were noticed: `CR0.WP` left off or not turned off, PGE left off, two errors in the calculation, pages of the measurement left mapped. Not noticed: the frames of the measurement are not given back, and an `INVLPG` left out of a row. The second one shows only in the time of that row.
