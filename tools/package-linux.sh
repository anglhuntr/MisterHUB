#!/bin/sh
# Packs a release build into a tar.gz for 64-bit Linux, with the udev rule that lets the
# signed-in user open the hub.
#   tools/package-linux.sh <version> <folder with MisterHUB and misterhub-cli> <output folder>
set -eu

version="$1"
bin="$2"
out="$3"
here="$(cd "$(dirname "$0")" && pwd)"

name="MisterHUB-$version-linux-x86_64"
dir="$out/$name"
rm -rf "$dir"
mkdir -p "$dir"
cp "$bin/MisterHUB" "$bin/misterhub-cli" "$dir/"
cp "$here/linux/70-misterhub.rules" "$here/linux/INSTALL.txt" "$dir/"
cp "$here/../README.md" "$here/../LICENSE-MIT" "$here/../LICENSE-APACHE" "$bin/THIRD-PARTY-NOTICES.txt" "$dir/"
chmod 755 "$dir/MisterHUB" "$dir/misterhub-cli"

tar -C "$out" -czf "$out/$name.tar.gz" "$name"
rm -rf "$dir"
echo "$out/$name.tar.gz"
