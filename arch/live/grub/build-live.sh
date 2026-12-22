#!/usr/bin/env bash
# Provide the x64 EFI entry for a releng ESP. Preserve systemd-boot as
# EFI/BOOT/VetruneLive.efi for speech, memory tests and firmware setup.
set -euo pipefail
cd "$(dirname "$0")"
[[ $# == 2 && $1 =~ ^[0-9-]+$ && $2 == /* ]] || exit 2
tmp=$(mktemp -d)
trap 'rm -f "$tmp/grub.cfg" "$tmp/regular.pf2"; rmdir "$tmp"' EXIT
grub-mkfont -s 20 -r 0x20-0x7e -o "$tmp/regular.pf2" /usr/share/fonts/TTF/DejaVuSans.ttf
{ cat display.cfg; sed "s/@ISO_UUID@/$1/g" live.cfg; } >"$tmp/grub.cfg"
grub-script-check "$tmp/grub.cfg"
grub-mkstandalone -O x86_64-efi -o "$2" --locales="" --fonts="" --themes="" \
    --modules="part_gpt part_msdos fat iso9660 search search_fs_file chain linux" \
    "boot/grub/grub.cfg=$tmp/grub.cfg" \
    "boot/grub/themes/vetrune/regular.pf2=$tmp/regular.pf2" \
    "boot/grub/themes/vetrune/theme.txt=theme.txt" \
    "boot/grub/themes/vetrune/vetrune.png=vetrune.png"
