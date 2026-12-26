# SPDX-License-Identifier: GPL-2.0-or-later
.PHONY: check test boot clean

# Everything except the boot.
check:
	tools/parts.sh
	./dev sh -c 'cargo fmt --check && \
	    cargo clippy --all-targets -- -D warnings && \
	    cargo build --lib --target x86_64-unknown-none && \
	    cargo test && \
	    cd kernel && cargo fmt --check && \
	    cargo clippy --target-dir /work/build/target-kernel -- -D warnings'

test:
	./dev cargo test

# In QEMU with the loader of first-light. Needs /dev/kvm.
boot:
	tools/boot.sh kvm 256

clean:
	rm -rf build
