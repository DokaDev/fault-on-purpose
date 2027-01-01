#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
# Build the kernel, start it in QEMU with the loader of uefi-elf-loader, print the serial output:
#   tools/boot.sh [kvm|tcg] [MiB] [feature of the kernel]
# Runs on the host. Exit status 0 only if the kernel reported success.
set -eu
accel=${1:-kvm} memory=${2:-256} features=${3:-}
case $accel in
    kvm) cpu=host limit=30 ;;
    tcg) cpu=max limit=120 ;;
    *) echo "usage: tools/boot.sh [kvm|tcg] [MiB] [feature of the kernel]" >&2; exit 2 ;;
esac
root=$(cd "$(dirname "$0")/.." && pwd)
loader=$root/build/uefi-elf-loader

"$root/tools/parts.sh"
# shellcheck disable=SC2016
"$root/dev" sh -c 'cd kernel &&
    cargo build --release --features "$1" --target-dir /work/build/target-kernel' sh "$features"
mkdir -p "$loader/build"
cp "$root/build/target-kernel/x86_64-unknown-none/release/kernel" "$loader/build/kernel.elf"
cd "$loader"
./dev sh -c 'zig build loader &&
    tools/mkimage.sh build/kernel.img zig-out/bin/BOOTX64.efi build/kernel.elf'

# The same virtual machine as in tests/machine.py of uefi-elf-loader.
status=0
# shellcheck disable=SC2016
./dev sh -c 'cp /usr/share/OVMF/OVMF_VARS_4M.fd /tmp/vars.fd
    exec timeout -k 5 "$4" qemu-system-x86_64 -machine q35 -accel "$1" -cpu "$2" -m "$3" \
        -smp 2 -nodefaults -vga std -display none -no-reboot \
        -drive if=pflash,format=raw,unit=0,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd \
        -drive if=pflash,format=raw,unit=1,file=/tmp/vars.fd \
        -drive format=raw,snapshot=on,file=build/kernel.img \
        -serial stdio -device isa-debug-exit,iobase=0xf4,iosize=0x04' \
    sh "$accel" "$cpu" "$memory" "$limit" </dev/null >build/kernel.log || status=$?

# The firmware moves the cursor and clears the screen.
sed 's/\x1b\[[0-9;?=]*[A-Za-z]//g; s/\r//g' build/kernel.log
if [ "$status" -ne 33 ]; then
    echo "boot.sh: QEMU ended with status $status, 33 is success" >&2
    exit 1
fi
