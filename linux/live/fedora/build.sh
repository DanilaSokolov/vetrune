#!/usr/bin/env bash
# Build a Fedora 44 x86_64 Live ISO with the Vetrune RPM.
# Usage: build.sh /absolute/path/to/vetrune-desktop-*.x86_64.rpm /absolute/output
#
# The build runs livemedia-creator in its QEMU install VM.  It never selects or
# mounts a host disk for installation.  Run it in a disposable Fedora build VM
# as root because Fedora's official mkksiso/livemedia-creator tools need loop,
# mount, and virtualization privileges.
set -Eeuo pipefail
umask 022

die() {
    printf 'vetrune-fedora-live: %s\n' "$*" >&2
    exit 1
}

need() {
    command -v "$1" >/dev/null 2>&1 || die "required Fedora tool is missing: $1"
}

[[ $# -eq 2 ]] || die 'usage: build.sh ABSOLUTE_RPM ABSOLUTE_OUTPUT_DIR'
rpm_path=$1
output_dir=$2

[[ $rpm_path = /* ]] || die 'RPM path must be absolute'
[[ $output_dir = /* ]] || die 'output directory must be absolute'
[[ -f $rpm_path ]] || die "RPM does not exist: $rpm_path"

[[ $(uname -m) == x86_64 ]] || die 'the builder must be x86_64'
for tool in sha256sum qemu-system-x86_64 curl createrepo_c find install mkksiso ksvalidator livemedia-creator rpm; do
    need "$tool"
done
[[ $EUID -eq 0 ]] || die 'run as root inside a disposable Fedora build VM'

rpm_arch=$(rpm -qp --qf '%{ARCH}' "$rpm_path") || die 'cannot inspect RPM metadata'
[[ $rpm_arch == x86_64 ]] || die "RPM architecture must be x86_64, got $rpm_arch"
rpm_name=$(rpm -qp --qf '%{NAME}' "$rpm_path") || die 'cannot inspect RPM name'
[[ $rpm_name == vetrune-desktop ]] || die "RPM name must be vetrune-desktop, got $rpm_name"

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
ks_path=$script_dir/vetrune-live.ks
desktop_path=$script_dir/vetrune-live-install.desktop
greetd_path=$script_dir/vetrune-live-greetd.toml
target_greetd_path=$script_dir/vetrune-target-greetd.toml
session_path=$script_dir/vetrune-live-session
[[ -r $ks_path && -r $desktop_path && -r $greetd_path && -r $target_greetd_path && -x $session_path ]] || die 'profile files are missing'
ksvalidator -v F44 "$ks_path" >/dev/null || die 'Kickstart validation failed'

mkdir -p -- "$output_dir"
work=$(mktemp -d "${TMPDIR:-/var/tmp}/vetrune-fedora-live.XXXXXX")
cleanup() {
    if [[ -f "$output_dir/vetrune-fedora-44-x86_64.iso.sha256" && ${done_ok:-0} == 1 ]]; then
        rm -rf -- "$work"
    else
        printf "Build directory retained: %s\\n" "$work" >&2
    fi
}
trap cleanup EXIT

fedora_base_url=${VETRUNE_FEDORA_BASEURL:-https://download.fedoraproject.org/pub/fedora/linux/releases/44/Everything/x86_64/os}
fedora_boot_iso=${VETRUNE_FEDORA_BOOT_ISO:-$fedora_base_url/images/boot.iso}
boot_iso=$work/Fedora-44-boot.iso
custom_boot_iso=$work/Fedora-44-vetrune-installer.iso
local_repo=$work/vetrune-local
result_dir=$work/result

printf 'Downloading official Fedora 44 x86_64 boot media\n'
if [[ $fedora_boot_iso == /* ]]; then
    install -m0644 -- "$fedora_boot_iso" "$boot_iso"
else
    curl --fail --location --retry 3 --retry-delay 2 --output "$boot_iso" "$fedora_boot_iso"
fi

mkdir -p -- "$local_repo" "$work/tmp"
install -m0644 -- "$rpm_path" "$local_repo/vetrune-desktop.rpm"
createrepo_c --update "$local_repo" >/dev/null

# mkksiso places the local repository and Vetrune Live configuration files at
# the root of the installer media mounted by the builder at /run/vetrune-media.
# The Kickstart is passed only to livemedia-creator below; it is deliberately
# not embedded a second time in this boot ISO.
mkksiso --add "$local_repo" --add "$desktop_path" --add "$greetd_path" \
    --add "$target_greetd_path" --add "$session_path" --volid VETRUNE-F44 \
    "$boot_iso" "$custom_boot_iso"

printf 'Building Fedora 44 x86_64 Live ISO with livemedia-creator\n'
livemedia-creator \
    --make-iso \
    --iso "$custom_boot_iso" \
    --ks "$ks_path" \
    --arch x86_64 --kernel-args vetrune_builder=1 \
    --ram 4096 \
    --vcpus 4 \
    --project Vetrune \
    --releasever 44 \
    --volid VETRUNE-F44 \
    --resultdir "$result_dir" \
    --tmp "$work/tmp" \
    --logfile "$work/livemedia.log" \
    --iso-only \
    --iso-name vetrune-fedora-44-x86_64.iso

iso_path=$(find "$result_dir" -type f -name 'vetrune-fedora-44-x86_64.iso' -print -quit)
[[ -n $iso_path && -s $iso_path ]] || die "livemedia-creator did not produce vetrune-fedora-44-x86_64.iso"
install -m0644 -- "$iso_path" "$output_dir/vetrune-fedora-44-x86_64.iso"
(cd "$output_dir" && sha256sum vetrune-fedora-44-x86_64.iso > vetrune-fedora-44-x86_64.iso.sha256)
done_ok=1
printf 'Created %s\n' "$output_dir/vetrune-fedora-44-x86_64.iso"
