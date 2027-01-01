#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
# Fetch the parts from other repositories into build/, each at a fixed commit.
# Runs on the host. Takes a repository from the directory beside this one, or from GitHub if there
# is none. Does nothing for a part that is already there.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)

fetch() {
    name=$1 commit=$2 clone=$root/build/$1
    [ "$(git -C "$clone" rev-parse HEAD 2>/dev/null)" != "$commit" ] || return 0
    rm -rf "$clone" "$clone.new"
    mkdir -p "$root/build"
    source=$root/../$name
    [ -d "$source/.git" ] || source=https://github.com/DokaDev/$name.git
    # No hard links: the container relabels every file it is given.
    git clone --quiet --no-hardlinks "$source" "$clone.new"
    git -C "$clone.new" checkout --quiet --detach "$commit"
    mv "$clone.new" "$clone"
}

fetch uefi-elf-loader 4ab9699d8d7c497251a4531d7e347cefcc15d7aa
fetch page-allocators 0355aa9da272bfac9362404f61c5b70270dda0e4
