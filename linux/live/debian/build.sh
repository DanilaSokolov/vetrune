#!/usr/bin/env bash
set -euo pipefail

usage() {
    printf 'Usage: %s /absolute/path/to/vetrune-desktop_..._amd64.deb /absolute/output-dir\n' "$0" >&2
}

die() {
    printf 'vetrune-debian-live: %s\n' "$*" >&2
    exit 1
}

[[ $# -eq 2 ]] || { usage; exit 2; }
[[ $EUID -eq 0 ]] || die 'run live-build as root on a Debian build machine'
deb=$1
output=$2
[[ $deb == /* && -f $deb ]] || die 'the package path must be absolute and point to an existing .deb'
[[ $output == /* ]] || die 'the output directory must be an absolute path'
[[ $(uname -m) == x86_64 ]] || die 'the builder must be x86_64'
command -v lb >/dev/null 2>&1 || die 'live-build (lb) is required'
command -v dpkg-deb >/dev/null 2>&1 || die 'dpkg-deb is required'
command -v sha256sum >/dev/null 2>&1 || die 'sha256sum is required'
command -v cargo >/dev/null 2>&1 || die 'cargo is required to build the native installer helper'

package_name=$(dpkg-deb -f "$deb" Package)
package_arch=$(dpkg-deb -f "$deb" Architecture)
package_version=$(dpkg-deb -f "$deb" Version)
[[ $package_name == vetrune-desktop ]] || die "expected package vetrune-desktop, got $package_name"
[[ $package_arch == amd64 ]] || die "expected amd64 package, got $package_arch"
[[ $package_version != *$'\n'* && $package_version != */* ]] || die 'invalid Debian package version'

mkdir -p "$output"
script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
project_root=$(CDPATH= cd -- "$script_dir/../../.." && pwd -P)
helper_source=$project_root/arch/live/installer
[[ -f $helper_source/Cargo.toml ]] || die "missing native installer source: $helper_source"

work=$(mktemp -d "${TMPDIR:-/tmp}/vetrune-debian-live.XXXXXX")
completed=0
cleanup() {
    if (( completed )); then
        rm -rf -- "$work"
    else
        printf 'vetrune-debian-live: keeping failed build directory: %s\n' "$work" >&2
    fi
}
trap cleanup EXIT

cp -a "$script_dir/config" "$work/config"
mkdir -p "$work/config/packages.chroot"
cp -f -- "$deb" "$work/config/packages.chroot/vetrune-desktop_${package_version}_amd64.deb"
mkdir -p "$work/config/includes.chroot/usr/local/lib/vetrune-live"
cargo build --release --locked --target-dir "$work/helper-target" --manifest-path "$helper_source/Cargo.toml"
helper_binary=$work/helper-target/release/vetrune-install-helper
[[ -x $helper_binary ]] || die "native installer helper was not built"
install -m0755 -- "$helper_binary" \
    "$work/config/includes.chroot/usr/local/lib/vetrune-live/vetrune-install-helper"

cd "$work"
lb config noauto \
    --mode debian \
    --distribution trixie \
    --architectures amd64 \
    --binary-images iso-hybrid \
    --archive-areas 'main contrib non-free non-free-firmware' \
    --debian-installer none \
    --memtest none \
    --apt-recommends true \
    --linux-packages linux-image \
    --bootappend-live 'boot=live components username=vetrune hostname=vetrune-live locales=en_US.UTF-8 keyboard-layouts=us' \
    --image-name vetrune-debian-13-amd64 \
    --iso-application 'Vetrune Debian Live' \
    --iso-publisher 'Vetrune Project' \
    --iso-preparer 'Vetrune live-build' \
    --iso-volume VETRUNE_13_AMD64
lb build noauto

mapfile -t isos < <(find "$work" -maxdepth 1 -type f \( -name '*.iso' -o -name '*.hybrid.iso' \) -print)
(( ${#isos[@]} == 1 )) || die "live-build must produce exactly one ISO, found ${#isos[@]}"
iso=${isos[0]}
install -m0644 -- "$iso" "$output/vetrune-debian-13-amd64.iso"
(cd "$output" && sha256sum vetrune-debian-13-amd64.iso > vetrune-debian-13-amd64.iso.sha256)
completed=1
printf 'created %s\n' "$output/vetrune-debian-13-amd64.iso"
