# SPDX-License-Identifier: GPL-2.0-or-later
.PHONY: check test boot measure clean

# Everything except the boot.
check:
	tools/parts.sh
	./dev sh -c 'cargo fmt --check && \
	    cargo clippy --all-targets -- -D warnings && \
	    cargo build --lib --target x86_64-unknown-none && \
	    cargo test && \
	    cd kernel && cargo fmt --check && \
	    cargo clippy --target-dir /work/build/target-kernel -- -D warnings && \
	    cargo clippy --target-dir /work/build/target-kernel \
	        --features measure,write-protect-off -- -D warnings'

test:
	./dev cargo test

# In QEMU with the loader of uefi-elf-loader. Needs /dev/kvm.
boot:
	tools/boot.sh kvm 256

# Frames and times. Nothing else should run on the machine.
measure:
	tools/boot.sh kvm 256 measure
	tools/boot.sh kvm 256 measure,write-protect-off

clean:
	rm -rf build
