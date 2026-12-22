#!/usr/bin/env bash
# Called only on the newly built, unpublished releng ISO. Preserve all
# partition offsets, the ESP size and the alternate systemd-boot menu.
set -euo pipefail
[[ $# == 1 && -f $1 && ! -L $1 && $1 == *.iso ]] || exit 2
iso=$1
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -f "$tmp/esp.img" "$tmp/BOOTX64.EFI" "$tmp/report"; rmdir "$tmp"' EXIT
LC_ALL=C xorriso -indev "$iso" -report_el_torito plain -report_system_area plain >"$tmp/report"
read -r num start < <(awk '/^El Torito boot img .* UEFI / {print $6, $NF; exit}' "$tmp/report")
blocks=$(awk -v n="$num" '/^El Torito img blks / && $6 == n {print $NF; exit}' "$tmp/report")
[[ $start =~ ^[1-9][0-9]*$ && $blocks =~ ^[1-9][0-9]*$ ]]
(( (start+blocks)*2048 <= $(stat -c %s "$iso") ))
uuid=$(blkid -p -s UUID -o value "$iso")
esp=$tmp/esp.img
dd if="$iso" of="$esp" bs=2048 skip="$start" count="$blocks" status=none
mdir -i "$esp" ::/arch/boot/x86_64/vmlinuz-linux ::/arch/boot/x86_64/initramfs-linux.img
"$here/build-live.sh" "$uuid" "$tmp/BOOTX64.EFI"
mren -i "$esp" ::/EFI/BOOT/BOOTX64.EFI ::/EFI/BOOT/VetruneLive.efi
mcopy -i "$esp" "$tmp/BOOTX64.EFI" ::/EFI/BOOT/BOOTX64.EFI
expected=$(sha256sum < "$tmp/BOOTX64.EFI")
actual=$(mcopy -i "$esp" ::/EFI/BOOT/BOOTX64.EFI - | sha256sum)
[[ $actual == "$expected" ]]
(( $(stat -c %s "$esp") == blocks*2048 ))
dd if="$esp" of="$iso" bs=2048 seek="$start" count="$blocks" conv=notrunc status=none
