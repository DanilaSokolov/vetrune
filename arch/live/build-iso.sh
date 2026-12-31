#!/usr/bin/env bash
# Build an Arch Linux Vetrune live installer image. This only assembles an ISO.
set -euo pipefail

die() { printf 'build-iso.sh: %s\n' "$*" >&2; exit 1; }
usage() {
    printf 'usage: %s PACKAGE OUTPUT_DIRECTORY\n' "$0" >&2
    printf '       %s --help\n' "$0" >&2
}
if (( $# == 1 )) && [[ $1 == --help || $1 == -h ]]; then
    usage
    exit 0
fi
if (( $# != 2 )); then
    usage
    exit 2
fi
package_path=$1
output_path=$2
script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
[ "$(id -u)" -eq 0 ] || die 'run on an Arch Linux build host as root'
[ -r /etc/arch-release ] || die 'the build host is not Arch Linux'
for command_name in readelf mkarchiso repo-add bsdtar pacman grub-mkstandalone grub-mkfont grub-script-check mcopy mren mdir xorriso blkid; do
    command -v "$command_name" >/dev/null 2>&1 || die "missing command: $command_name"
done
[ -f "$package_path" ] || die "package does not exist: $package_path"

package_name=$(bsdtar -xOf "$package_path" .PKGINFO | awk -F ' = ' '$1 == "pkgname" { print $2; exit }')
package_arch=$(bsdtar -xOf "$package_path" .PKGINFO | awk -F ' = ' '$1 == "arch" { print $2; exit }')
[ "$package_name" = vetrune-desktop ] || die "expected vetrune-desktop, got $package_name"
[ "$package_arch" = x86_64 ] || die "this ISO targets x86_64, got $package_arch"
helper="$script_dir/installer/target/release/vetrune-install-helper"
[ -x "$helper" ] || die 'first build the x86_64 Live helper with cargo build --release --locked --manifest-path live/installer/Cargo.toml'
LC_ALL=C readelf -h "$helper" | grep -q 'Advanced Micro Devices X86-64' || die 'expected an x86_64 installer helper'
for required_file in target.sh vetrune-install.desktop live-profile.sh grub/{vetrune.png,theme.txt,display.cfg,entries.cfg,live.cfg,build-live.sh,brand-iso.sh}; do
    [ -r "$script_dir/$required_file" ] || die "missing $script_dir/$required_file"
done

profile_root=/usr/share/archiso/configs/releng
[ -d "$profile_root" ] || die "missing archiso profile: $profile_root"
package_path=$(CDPATH= cd -- "$(dirname -- "$package_path")" && pwd -P)/$(basename -- "$package_path")
output_path=$(mkdir -p -- "$output_path" && CDPATH= cd -- "$output_path" && pwd -P)
case "$output_path" in
    *[[:space:]]*) die 'OUTPUT_DIRECTORY must not contain whitespace' ;;
esac
[ -x "$output_path" ] || die 'OUTPUT_DIRECTORY must be traversable by the alpm build user'
build_root=$(mktemp -d "$output_path/.vetrune-archiso.XXXXXXXX")
profile="$build_root/profile"
work_dir="$build_root/work"
build_ok=0
cleanup() {
    # Never recursively remove a failed build tree while archiso may still
    # have an airootfs or work directory mounted below it.
    if [ "$build_ok" -ne 1 ] || { command -v findmnt >/dev/null 2>&1 && findmnt -R "$build_root" -n >/dev/null 2>&1; }; then
        printf 'build-iso.sh: build workspace retained because mounts remain: %s\n' "$build_root" >&2
        return
    fi
    rm -rf -- "$build_root"
}
trap cleanup EXIT
cp -a -- "$profile_root" "$profile"
mkdir -p -- "$work_dir"
chmod 0755 "$build_root" "$profile" "$work_dir"

live_share="$profile/airootfs/usr/local/share/vetrune-live"
live_lib="$profile/airootfs/usr/local/lib/vetrune-live"
local_repo="$profile/repo"
mkdir -p -- "$live_share" "$live_lib" "$local_repo" \
    "$profile/airootfs/usr/share/applications" \
    "$profile/airootfs/usr/lib/sysusers.d" \
    "$profile/airootfs/etc/sudoers.d" \
    "$profile/airootfs/etc/systemd/system/getty@tty1.service.d" \
    "$profile/airootfs/etc/systemd/system/multi-user.target.wants" \
    "$profile/airootfs/etc/ssh/sshd_config.d"
chmod 0755 "$local_repo" "$live_share"
# Archive the official repository metadata for browsing before network setup.
LC_ALL=C pacman -Ss --color never '.' | awk '
    /^[^[:space:]]/ { show = ($0 ~ /^(core|extra)\//) }
    show { print }
' > "$live_share/catalog.txt"
test -s "$live_share/catalog.txt" || die "Missing pacman repository metadata"
chmod 0644 "$live_share/catalog.txt"

# Keep the runtime pacman.conf separate. The profile-level file below gains a
# temporary builder repository, while this copy remains valid in the ISO.
if [ -r "$profile/airootfs/etc/pacman.conf" ]; then
    cp -a -- "$profile/airootfs/etc/pacman.conf" "$profile/pacman.conf.runtime"
else
    cp -a -- "$profile/pacman.conf" "$profile/pacman.conf.runtime"
fi
awk '
    /^\[options\]$/ { print; print "LocalFileSigLevel = Optional"; next }
    { print }
' "$profile/pacman.conf.runtime" > "$profile/pacman.conf.runtime.new"
mv -- "$profile/pacman.conf.runtime.new" "$profile/pacman.conf.runtime"

# Remove root autologin supplied by releng before adding the live user.
find "$profile/airootfs/etc/systemd/system/getty@tty1.service.d" \
    -type f -iname '*autologin*' -delete

# releng intentionally ships an empty root password for rescue use. Keep the
# live session unprivileged and require the installer sudo rule instead.
shadow_file="$profile/airootfs/etc/shadow"
if [ -f "$shadow_file" ]; then
    shadow_new=$(mktemp "$profile/airootfs/etc/shadow.XXXXXXXX")
    awk -F: 'BEGIN { OFS = ":" } $1 == "root" && $2 == "" { $2 = "!" } { print }' \
        "$shadow_file" > "$shadow_new"
    chmod --reference="$shadow_file" "$shadow_new"
    chown --reference="$shadow_file" "$shadow_new"
    mv -- "$shadow_new" "$shadow_file"
fi

# The local repository is used while mkarchiso installs vetrune-desktop. The
# archive is also retained in the final ISO for offline repair.
package_file=$(basename -- "$package_path")
cp -L -- "$package_path" "$local_repo/$package_file"
cp -L -- "$package_path" "$live_share/vetrune-desktop.pkg.tar.zst"
repo-add --remove "$local_repo/vetrune-local.db.tar.gz" "$local_repo/$package_file"
chmod 0644 "$local_repo"/* "$live_share/vetrune-desktop.pkg.tar.zst"

cat >> "$profile/pacman.conf" <<EOF

[vetrune-local]
SigLevel = Never
Server = file://$local_repo
EOF

# archiso's automatic RAM copy unmounts the boot medium on larger machines.
# The installer checks that mount as part of its Live-only safety gate.
find "$profile" -type f \
    \( -name '*.conf' -o -name '*.cfg' \) -exec sed -i -E \
    '/archisobasedir=/ { /copytoram=/! s/archisobasedir=/copytoram=n archisobasedir=/; }' {} +
packages_file="$profile/packages.x86_64"
touch "$packages_file"
required_packages=(
    vetrune-desktop arch-install-scripts efibootmgr dosfstools parted
    util-linux e2fsprogs btrfs-progs networkmanager networkmanager-openvpn polkit sudo udisks2 xorg-server-xvfb
    hwdata xorg-xauth xorg-xwayland xwayland-satellite xdotool cage dbus wayland libdrm libinput seatd mesa vulkan-icd-loader
    libxkbcommon-x11 vulkan-swrast vulkan-intel vulkan-radeon vulkan-nouveau vulkan-tools mesa-utils fontconfig
    pipewire pipewire-pulse wireplumber libpulse
    bluez bluez-utils brightnessctl upower power-profiles-daemon iw
    xdg-desktop-portal-wlr grim slurp wayland-utils xorg-xdpyinfo noto-fonts noto-fonts-emoji noto-fonts-cjk
    pacman-contrib fakeroot glib2 cups cups-filters sane poppler
)
for package in "${required_packages[@]}"; do
    if ! awk -v wanted="$package" '$1 == wanted { found=1 } END { exit !found }' "$packages_file"; then
        printf '%s\n' "$package" >> "$packages_file"
    fi
done

install -d "$live_share/grub"
install -m644 "$script_dir"/grub/{vetrune.png,theme.txt,display.cfg,entries.cfg} "$live_share/grub/"
cp -L -- "$helper" "$live_lib/vetrune-install-helper"
cp -L -- "$script_dir/target.sh" "$live_lib/target.sh"
cp -L -- "$script_dir/vetrune-install.desktop" \
    "$profile/airootfs/usr/share/applications/vetrune-install.desktop"
chmod 0555 "$live_lib/vetrune-install-helper" "$live_lib/target.sh"
chmod 0444 "$profile/airootfs/usr/share/applications/vetrune-install.desktop"

cat > "$profile/airootfs/usr/lib/sysusers.d/vetrune-live.conf" <<'SYSUSERS'
u live 1000 "Vetrune Live" /home/live /bin/bash
m live video
m live render
m live audio
m live input
SYSUSERS
mkdir -p -- "$profile/airootfs/home/live"
install -m 0644 "$script_dir/live-profile.sh" "$profile/airootfs/home/live/.bash_profile"

# The live user has no wheel or storage membership. This single sudo command
# has an empty argument specification, so sudo rejects every argument.
cat > "$profile/airootfs/etc/sudoers.d/vetrune-arch-install" <<'SUDOERS'
live ALL=(root) NOPASSWD: /usr/local/lib/vetrune-live/vetrune-install-helper ""
SUDOERS
chmod 0440 "$profile/airootfs/etc/sudoers.d/vetrune-arch-install"

cat > "$profile/airootfs/etc/systemd/system/getty@tty1.service.d/20-vetrune-live.conf" <<'GETTY'
[Service]
ExecStart=
ExecStart=-/sbin/agetty --autologin live --noclear %I $TERM
GETTY
ln -sfn /usr/lib/systemd/system/NetworkManager.service \
    "$profile/airootfs/etc/systemd/system/multi-user.target.wants/NetworkManager.service"
rm -f "$profile/airootfs/etc/systemd/system/multi-user.target.wants/dhcpcd.service" \
    "$profile/airootfs/etc/systemd/system/multi-user.target.wants/systemd-networkd.service"
find "$profile/airootfs/etc/systemd/system" -type l \
    \( -name 'dhcpcd.service' -o -name 'systemd-networkd.service' \) -delete
for unit in sshd.service iwd.service systemd-networkd.service \
    systemd-networkd.socket systemd-networkd-wait-online.service; do
    find "$profile/airootfs/etc/systemd/system" -type l -name "$unit" -delete
    rm -f "$profile/airootfs/etc/systemd/system/$unit"
    ln -s /dev/null "$profile/airootfs/etc/systemd/system/$unit"
done
cat > "$profile/airootfs/etc/ssh/sshd_config.d/vetrune-live.conf" <<'SSH'
PermitRootLogin no
SSH

# Current archiso profiles apply this associative array after copying airootfs.
cat >> "$profile/profiledef.sh" <<'PROFILEDEF'
file_permissions["/usr/local/lib/vetrune-live/vetrune-install-helper"]="0:0:555"
file_permissions["/usr/local/lib/vetrune-live/target.sh"]="0:0:555"
file_permissions["/usr/share/applications/vetrune-install.desktop"]="0:0:444"
file_permissions["/usr/local/share/vetrune-live/vetrune-desktop.pkg.tar.zst"]="0:0:444"
file_permissions["/home/live"]="1000:1000:755"
file_permissions["/home/live/.bash_profile"]="1000:1000:644"
file_permissions["/etc/sudoers.d/vetrune-arch-install"]="0:0:440"
PROFILEDEF

install -m 0644 "$profile/pacman.conf.runtime" "$profile/airootfs/etc/pacman.conf"
rm -f "$profile/pacman.conf.runtime"

mkdir -p "$build_root/images"
mkarchiso -v -w "$work_dir" -o "$build_root/images" "$profile"
images=("$build_root/images/"*.iso)
[[ ${#images[@]} == 1 && -f ${images[0]} ]] || die 'expected one releng ISO'
"$script_dir/grub/brand-iso.sh" "${images[0]}"
mv -- "${images[0]}" "$output_path/"
build_ok=1
printf 'Live ISO written to %s\n' "$output_path"
