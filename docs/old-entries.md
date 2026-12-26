# Old entries after a change

Output of `tools/boot.sh` with 256 MiB at commit a46ef62 on 2026-12-26, with KVM on an AMD CPU and without KVM (TCG). Each row is tried 1000 times, each time at another address: map a page, use it, change its entry, use it again. The numbers say how often the old entry still counted.

| Change | CPU told | Old entry, KVM | Old entry, TCG |
|---|---|---|---|
| page unmapped | what the change needs | 0 | 0 |
| page unmapped | only `CR3` written again | 0 | 0 |
| page unmapped | nothing | 1000 | 1000 |
| page made read-only | what the change needs | 0 | 0 |
| page made read-only | nothing | 1000 | 1000 |
| another page put there | what the change needs | 0 | 0 |
| another page put there | nothing | 1000 | 1000 |
| page mapped that was not there | nothing | 0 | 0 |
| read-only page made writable | nothing | 0 | 0 |
| global page unmapped | what the change needs | 0 | 0 |
| global page unmapped | only `CR3` written again | 1000 | 0 |
| global page unmapped | nothing, but `CPUID` executed | 0 | 1000 |
| 2 MiB page split, one part made read-only | what the change needs | 0 | 0 |
| 2 MiB page split, one part made read-only | nothing | 999 | 1000 |
| global page, upper entry made read-only | what the change needs | 0 | 0 |
| global page, upper entry made read-only | only `CR3` written again | 1000 | 0 |
| global page, upper entry made read-only | nothing | 1000 | 1000 |

- Without telling the CPU, the old entry counted nearly every time. A page that was taken away could still be read, and one that was made read-only could still be written.
- With what the change needs, the new entry counted every time.
- Two changes need nothing: a page that was not there before, and a right that is added. The manuals allow one fault for the second. None came.
- A global page survives writing `CR3`. That is what it is for, and why unmapping one needs `INVLPG`.
- When the entry above a global page changes, `INVLPG` for one address is not enough, because the upper entry is for many pages. The kernel changes `CR4.PGE` there.

## What the virtual machine hides

`CPUID` does not remove any entry by the manuals. In a virtual machine the host has to answer it, and here that alone removed everything, global pages too: 0 of 1000 with KVM. QEMU without KVM does not leave anything, and there the old entry counted 1000 times.

Each character on the serial port leaves the virtual machine too. That is why the forgotten flushes in [own-tables.md](own-tables.md) were not noticed with KVM. And a write to `CR4` leaves it as well, so with KVM the rows that change `CR4.PGE` do not show what removed the entry.

The numbers say that old entries survive. They do not say how often they would on a CPU without a virtual machine.

## Read before, or written before

In the table a page that loses the right to write was written just before. The same was tried once with pages that were only read before (KVM, CPU told nothing):

| Change | Old entry, written before | Old entry, only read before |
|---|---|---|
| page made read-only | 1000 | 0 |
| 2 MiB page split, one part made read-only | 999 | 0 |
| global page, upper entry made read-only | 1000 | 999 |

For the first write the CPU has to set the dirty bit in the entry of the page. It fits that it reads this entry again for that and sees the change, but not a change one level above. So a forgotten flush can stay hidden until the page is written twice.

Mistakes that stay hidden all the same: [own-tables.md](own-tables.md#mistakes-put-in).
