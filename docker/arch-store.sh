#!/bin/sh
# Run as root only inside a disposable Vetrune Arch preview.
set -eu
test -f /.dockerenv
test -e /etc/arch-release
id demo >/dev/null
cd "$(dirname "$0")"
# On emulated x86_64, pacman's internal downloader may fail to initialize
# its syscall filter. Use the HTTPS transport only for this Docker preview.
if [ "${VETRUNE_EMULATED_X86:-0}" = 1 ] && ! grep -q '^XferCommand' /etc/pacman.conf; then
    sed -i '0,/^\[options\]$/s|^\[options\]$|[options]\nXferCommand = /usr/bin/curl -q --proto =https --retry 2 -fsSL -o %o -- %u|' /etc/pacman.conf
fi
pacman -S --needed --noconfirm -- core/sudo extra/pacman-contrib core/fakeroot core/curl
visudo -cf vetrune-store-arch.sudoers
install -o root -g root -m 0440 vetrune-store-arch.sudoers /etc/sudoers.d/vetrune-store
visudo -c
# Enable updates before switching to demo mode, including for open Store windows.
touch /etc/vetrune-arch-updates /etc/vetrune-demo
