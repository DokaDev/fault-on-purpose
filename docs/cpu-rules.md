# CPU rules: x86_64, 4-level paging

Sources, both retrieved 2026-12-26. Nothing here was tried on a machine unless a line says so.

- **AMD**: [AMD64 Architecture Programmer's Manual, volume 2](https://docs.amd.com/api/khub/documents/LNBl5evreogi0r25VIFF2g/content), publication 24593, revision 3.46, October 2026.
- **Intel**: [Software Developer's Manual, volume 3A](https://cdrdv2.intel.com/v1/dl/getContent/671190), order 253668, revision 093, September 2026.

`§` is a section number. Lines starting with "Conclusion:" are not manual statements.

## Entry bits

An entry with P=0 is not checked; its other bits are free. A reserved bit set in an entry with P=1 gives a page fault. M is the physical address width, CPUID Fn8000_0008 EAX[7:0].

| Bit | PML4E | PDPTE to a directory | PDE to a table | PDE, 2 MiB page | PTE, 4 KiB page |
|---|---|---|---|---|---|
| 0, 1, 2 | P, R/W, U/S | same | same | same | same |
| 3, 4 | PWT, PCD | same | same | same | same |
| 5 | A | A | A | A | A |
| 6 | ignored | ignored | ignored | D | D |
| 7 | reserved | PS, 0 (1 = 1 GiB page) | PS, 0 | PS, 1 | **PAT** |
| 8 | Intel: ignored. **AMD: reserved** | ignored | ignored | G | G |
| 11:9 | free | free | free | free | free |
| 12 | address | address | address | **PAT** | address |
| 20:13 | address | address | address | reserved | address |
| M-1:21 | address | address | address | address | address |
| 51:M | reserved | reserved | reserved | reserved | reserved |
| 58:52 | free | free | free | free | free |
| 62:59 | free | free | free | protection key if enabled, else free | same |
| 63 | XD (AMD: NX); reserved if EFER.NXE=0 | same | same | same | same |

Sources: Intel §5.5.4, Tables 5-15, 5-17 to 5-20; §6.13.3. AMD §5.3.3, §5.3.4, §5.4.1.

- "Free": Intel says ignored, AMD says available to software. Intel reads bit 11 only in HLAT paging, AMD only in GAAT paging.
- AMD bit 8 of a PML4E: from the field labels of Figures 5-20 and 5-27. It was also seen: on an AMD CPU with KVM the first access through such an entry faults with the reserved bit, without KVM it does not ([test-environment.md](https://github.com/DokaDev/uefi-elf-loader/blob/main/docs/test-environment.md) of uefi-elf-loader).
- Protection keys: AMD applies them to user pages only (CR4.PKE); Intel also to supervisor pages (CR4.PKS). AMD §5.6.7, Intel §5.6.2.
- Conclusion: when a 2 MiB page is split, PDE bit 12 (PAT) has to move to PTE bit 7. PDE bit 7 (PS) copied into a PTE sets PAT.
- Conclusion: reserved on both vendors, whatever M is: PML4E bit 7, bits 20:13 of a 2 MiB PDE, bit 63 with NXE=0. Bit 51 works only if M < 52.
- In a virtual machine with nested paging, Linux KVM may not fault for address bits between the guest's M and the host's ([svm.c L5828-L5835](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/arch/x86/kvm/svm/svm.c#L5828-L5835), [vmx.c L6002](https://github.com/torvalds/linux/blob/a79543c10b2022bbe6bc557a4c2f945f3b959e9e/arch/x86/kvm/vmx/vmx.c#L6002)).

## Combining the levels

| Right | Rule over all levels of the walk |
|---|---|
| user page | U/S=1 in every entry; otherwise supervisor page |
| writable | R/W=1 in every entry |
| no execute | XD=1 in any entry |

| Supervisor access | Allowed when |
|---|---|
| data write, CR0.WP=1 | writable |
| data write, CR0.WP=0 | always (R/W ignored) |
| instruction fetch, EFER.NXE=1 | no XD at any level; with CR4.SMEP, also not a user page |
| data access to a user page, CR4.SMAP=1 | RFLAGS.AC=1 and the access is explicit |

Sources: Intel §5.6.1; AMD §5.6, §5.8.

- User-mode writes to read-only pages fault whatever CR0.WP is.
- With NXE=0 bit 63 is reserved: a set bit faults on every kind of access to the range. AMD §5.4.1, Intel §5.5.4.
- Intel allows CR4.CET=1 only with CR0.WP=1 (§5.1.3). Conclusion: CET has to be off before WP is cleared.

## Page fault

CR2 receives the linear address. The error code is pushed on the handler's stack. Intel §5.7 and §7.15 "Event 14"; AMD §8.2.15, §8.4.2.

| Bit | Name | 1 means |
|---|---|---|
| 0 | P | protection or reserved bit; 0 = a level was not present |
| 1 | W/R | the access was a write |
| 2 | U/S | the access was from user mode |
| 3 | RSVD | a reserved bit was set |
| 4 | I/D | instruction fetch |
| 5 | PK | protection key |
| 6 | SS | shadow stack access |
| 7 | | Intel: HLAT. AMD: GAAT |
| 15 | | Intel: SGX |
| 31 | | AMD: RMP |

- Bits 1 and 2 describe the access, not the cause.
- I/D: Intel sets it for a fetch if CR4.SMEP=1, or PAE and NXE are on. AMD defines it only with NXE=1 and PAE=1. With NXE=0 and SMEP=1 the two texts differ.
- RSVD comes with P=1. Intel §5.7 notes errata on some older processors that reported P=0 with RSVD=1.
- Intel: a second page fault overwrites CR2, so a handler saves it first. A protection fault may or may not set accessed flags.

## Non-canonical address

With 4-level paging, bits 63:47 must be equal. Intel §4.5; AMD §1.1.3, §5.3.1.

| Access | Exception, error code 0 |
|---|---|
| data access, not through the stack segment | #GP |
| push, pop, or an operand based on RSP or RBP | #SS |
| jump, call or return to such an address | #GP; Intel: saved RIP is the instruction that tried |

Sources: Intel §4.5.1, §4.5.2, §7.15 "Event 12"; AMD §8.2.13, §8.2.14 (Table 8-6).

- Conclusion: CR2 is not written, as this is no page fault.
- Conclusion: if RSP itself is non-canonical, the frame cannot be pushed, so without an IST entry this ends in a double fault.
- Intel LAM and AMD Upper Address Ignore relax the check when enabled (Intel §4.4, AMD §5.10).
- AMD does not say which RIP is saved for a bad jump. Seen with KVM on an AMD CPU: that of the jump. QEMU without KVM saves the address jumped to.
- QEMU without KVM raises #GP also for an operand based on RBP.
- QEMU without KVM reports a reserved bit without P in the error code.

## Old entries

**Kept.** TLBs hold translations with their combined rights and the dirty state. Separate caches may hold upper entries. Both may be filled speculatively, for any address that the current tables translate. Intel §5.10.2, §5.10.3; AMD §5.5.3.

- No translation is cached from an entry with P=0, a reserved bit set, or (before the CPU sets it) A=0.
- Upper entries may be cached even if nothing below them is present.
- Either kind may be dropped at any time. Absence of a fault and presence of a fault after a missing flush are both possible.

**What removes them.** Intel §5.10.4.1; AMD §5.5.2, §5.5.3.

| Operation (CR4.PCIDE=0) | Removes |
|---|---|
| INVLPG | the page's translation, global or not. Intel: also all upper-entry caches. AMD: all upper entries if EFER.TCE=0, only those leading to the page if 1 |
| write CR3 | all non-global translations. Global ones survive (Intel: may also be dropped) |
| change CR4.PGE | everything, global included |
| page fault | Intel: the entries for that address. AMD: the faulting entry and upper ones, then the walk is repeated before the fault is reported |

Global: G=1 in a leaf entry, with CR4.PGE=1.

**After a change.** Intel §5.10.4.2 to §5.10.4.4; AMD §5.5.3.

| Change | Flush | If not flushed |
|---|---|---|
| not present to present | none | nothing (if the earlier removal was flushed) |
| A from 0 to 1 | none | nothing |
| more rights: R/W 0→1, U/S 0→1, XD 1→0 | optional | Intel: at most one spurious fault per address (U/S case stated for SMEP=0). AMD: the hardware detects the change |
| fewer rights, or P 1→0 | required | old or new, unpredictable |
| other physical page | required | old or new |
| A or D from 1 to 0 | needed to see them set again | CPU may not set them |
| upper entry | required | see below |
| other page size | see below | both translations may be in use |

- Upper entry, Intel: INVLPG for each page under it, and at least once even if nothing under it is present; or write CR3 (only if no global pages under it); or change CR4.PGE.
- Upper entry, AMD: clear P and run INVLPG before modifying it, even if nothing under it is valid.
- Page size, Intel: translations of both sizes may exist. If the frame, the rights or another attribute change together with the size: clear P, flush, write the new entry. AMD: no statement found (text search).
- One INVLPG is enough for a 2 MiB page, also if the CPU keeps it as several small translations. That holds while the tables still map it as one page (Intel §5.10.4.1, §5.10.4.2, footnotes).
- Conclusion: a reserved bit newly set in a present entry behaves like removed rights: a cached translation may hide it.
- A kernel stack or table page must not be reused before the flush: stale translations can still write to it (Intel §5.10.4.4).

## Accessed and dirty

- The CPU sets A in every entry used by a translation, and D in the leaf entry on a write. It never clears them. Intel §5.8; AMD §5.4.1.
- A may be set by speculation. D is not set speculatively; AMD: it may rarely be set though no write took place. AMD §5.4.2.
- Intel: processors with CET never set D in an entry with R/W=0 (§5.8).
- Conclusion: a table mapped read-only still gets A and D updates. The walk addresses entries physically (Intel §5.5.4); the permission rules apply to accesses through linear addresses. No sentence stating this directly was found.
- Conclusion: software changing or clearing bits in such a table needs a writable mapping or CR0.WP=0. A comparison of table contents has to mask A and D.

## Exception on an unmapped stack

- In 64-bit mode the CPU aligns RSP to 16 and pushes SS, RSP, RFLAGS, CS, RIP and, for some vectors, an error code. Intel §7.14.2; AMD §8.9.3.
- A page fault while delivering a page fault gives a double fault (#DF): error code 0, saved CS:RIP undefined, no restart. A further fault while delivering #DF shuts the processor down. Intel §7.15 "Event 8", Tables 7-4, 7-5; AMD §8.2.9, Table 8-3.
- Intel: CR2 is updated even when the page fault turns into a double fault (§7.15 "Event 14", footnote). AMD: no statement found. Seen with KVM on an AMD CPU: it is updated there too.
- Interrupt stack table: seven stack pointers in the TSS. A gate with a non-zero 3-bit index loads that pointer unconditionally. Intel §7.14.5; AMD §8.9.4.
- AMD §8.9.4: a second exception on the same IST entry overwrites the first frame.
- Conclusion: stack overflow into a guard page arrives as #DF if only #DF has an IST entry, and as #PF with an error code if #PF has one. With #PF on an IST entry, a page fault inside its handler destroys the outer frame.
