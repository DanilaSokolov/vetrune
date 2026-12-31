#!/usr/bin/env bash
# Install Vetrune into an already mounted Arch target. Partitioning and mounting
# are intentionally owned by the caller's installer UI.
set -Eeuo pipefail
umask 022

die() { printf 'vetrune-arch-installer: %s\n' "$*" >&2; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || die "required command not found: $1"; }

[[ $EUID -eq 0 ]] || die 'run as root from an Arch live system'
[[ $# -ge 6 ]] || die 'usage: target.sh TARGET HOSTNAME USERNAME LOCALE TIMEZONE KERNEL [PACKAGE...]'

target=$1
host_name=$2
user_name=$3
locale_name=$4
zone_name=$5
kernel_name=$6
shift 6
extra_packages=("$@")
pkg_source=/usr/local/share/vetrune-live/vetrune-desktop.pkg.tar.zst

[[ $target = /* && $target != / ]] || die 'TARGET must be an absolute mounted path'
[[ -d $target && -w $target ]] || die "target is not writable: $target"
[[ -d $target/boot && -r $pkg_source ]] || die 'TARGET/boot or the Vetrune package is missing'
mountpoint -q "$target/boot" || die 'mount the EFI system partition at TARGET/boot first'
[[ $host_name =~ ^[A-Za-z0-9][A-Za-z0-9._-]{0,62}$ ]] || die 'invalid hostname'
[[ $user_name =~ ^[a-z_][a-z0-9_-]{0,31}$ ]] || die 'invalid username'
[[ $locale_name == en_US.UTF-8 || $locale_name == ru_RU.UTF-8 ]] || die 'locale must be en_US.UTF-8 or ru_RU.UTF-8'
[[ $zone_name != /* && $zone_name != *..* && -r "/usr/share/zoneinfo/$zone_name" ]] || die 'invalid timezone'
case "$kernel_name" in
    linux|linux-lts|linux-zen|linux-hardened|linux-rt|linux-rt-lts) ;;
    *) die 'invalid kernel' ;;
esac

declare -A seen_packages=()
(( ${#extra_packages[@]} <= 67 )) || die 'too many additional packages'
for package in "${extra_packages[@]}"; do
    [[ $package =~ ^[A-Za-z0-9][A-Za-z0-9@._+-]{0,127}$ ]] || die 'invalid additional package name'
    [[ $package =~ ^linux(-lts|-zen|-hardened|-rt|-rt-lts)?(-headers)?$ ]] && die 'kernel variants belong in KERNEL'
    [[ -z ${seen_packages[$package]+present} ]] || die 'duplicate additional package'
    seen_packages[$package]=1
done

fstype=$(findmnt -no FSTYPE --target "$target" 2>/dev/null || true)
[[ $fstype == ext4 || $fstype == btrfs ]] || die "target root must be ext4 or btrfs, detected ${fstype:-unknown}"
mountpoint -q "$target" || die 'expected a dedicated root mount'
[[ $(findmnt -no FSROOT --target "$target") == / ]] || die 'expected the filesystem root'
root_uuid=$(findmnt -no UUID --target "$target")
[[ $root_uuid =~ ^[[:xdigit:]-]{8,}$ ]] || die 'cannot determine target root UUID'

swap_uuid=${VETRUNE_SWAP_UUID:-}
if [[ -n $swap_uuid ]]; then
    [[ $swap_uuid =~ ^[[:xdigit:]]{8}-[[:xdigit:]]{4}-[[:xdigit:]]{4}-[[:xdigit:]]{4}-[[:xdigit:]]{12}$ ]] || die 'VETRUNE_SWAP_UUID is not a UUID'
    swap_source=$(blkid -U "$swap_uuid" 2>/dev/null || true)
    [[ -n $swap_source && $(blkid -s TYPE -o value "$swap_source" 2>/dev/null || true) == swap ]] || die 'VETRUNE_SWAP_UUID is not a swap filesystem UUID'
fi

for tool in pacstrap genfstab arch-chroot mountpoint findmnt blkid awk; do need "$tool"; done

# The secret remains in this shell's memory only. It is never an argument or
# environment value. The final chpasswd invocation receives it on stdin.
IFS= read -r user_password || die 'password was not supplied on stdin'
[[ -n $user_password && ${#user_password} -le 256 && $user_password != *$'\n'* && $user_password != *$'\r'* ]] || die 'password must be one non-empty line up to 256 characters'

pkg_target=$target/var/cache/pacman/pkg/vetrune-desktop.pkg.tar.zst
cleanup() {
    user_password=''
    rm -f -- "$pkg_target" 2>/dev/null || true
}
trap cleanup EXIT INT TERM

printf 'STAGE packages\n'
mkdir -p "$target/var/cache/pacman/pkg"
pacstrap_packages=(
    base "$kernel_name" linux-firmware systemd grub
    networkmanager networkmanager-openvpn sudo greetd cage dbus udisks2 libdrm libinput seatd
    coreutils util-linux xorg-server-xvfb xorg-xauth xdotool
    wayland libxkbcommon libxkbcommon-x11 libx11 libxcursor libxi libxrandr libxtst
    mesa libglvnd vulkan-icd-loader vulkan-swrast vulkan-tools mesa-utils
    fontconfig ttf-dejavu ttf-liberation glib2 librsvg
    btrfs-progs e2fsprogs dosfstools
    pipewire pipewire-pulse wireplumber libpulse alsa-utils
    bluez bluez-utils brightnessctl upower power-profiles-daemon iw
    xdg-desktop-portal-wlr grim slurp wayland-utils xorg-xdpyinfo noto-fonts noto-fonts-emoji noto-fonts-cjk
    xorg-xwayland xwayland-satellite pacman-contrib fakeroot
    polkit fprintd cups cups-filters sane poppler
)
pacstrap_packages+=("${extra_packages[@]}")
pacstrap -K "$target" "${pacstrap_packages[@]}"

install -m 0644 -- "$pkg_source" "$pkg_target"
genfstab -U "$target" | awk '$3 != "swap"' > "$target/etc/fstab.new"
if [[ -n $swap_uuid ]]; then
    printf 'UUID=%s none swap defaults 0 0\n' "$swap_uuid" >> "$target/etc/fstab.new"
fi
mv -f -- "$target/etc/fstab.new" "$target/etc/fstab"

printf 'STAGE configure\n'
arch-chroot "$target" /bin/bash -s -- "$host_name" "$user_name" "$locale_name" "$zone_name" "$kernel_name" "$root_uuid" "${VETRUNE_AUTO_BOOST:-0}" <<'CHROOT'
set -Eeuo pipefail
host_name=$1
user_name=$2
locale_name=$3
zone_name=$4
kernel_name=$5
root_uuid=$6

sed -i -E "s/^#($locale_name[[:space:]]+UTF-8)/\\1/" /etc/locale.gen
locale-gen
printf 'LANG=%s\n' "$locale_name" > /etc/locale.conf
ln -sfn "/usr/share/zoneinfo/$zone_name" /etc/localtime
printf '%s\n' "$host_name" > /etc/hostname
cat > /etc/hosts <<HOSTS
127.0.0.1 localhost
::1       localhost
127.0.1.1 $host_name.localdomain $host_name
HOSTS

if id "$user_name" >/dev/null 2>&1; then
    printf 'user already exists: %s\n' "$user_name" >&2
    exit 1
fi
useradd --create-home --shell /bin/bash --groups wheel "$user_name"
# First-login state belongs only to this installed account.
prefs="/home/$user_name/.config/vetrune"
group=$(id -gn "$user_name")
install -dm755 -o "$user_name" -g "$group" "/home/$user_name"/{Desktop,Documents,Downloads}
install -dm700 -o "$user_name" -g "$group" "/home/$user_name/.config" "$prefs"
printf 'pending:0\n' > "$prefs/tour"
printf '%s\n' "${locale_name:0:2}" > "$prefs/language"
chown "$user_name:$group" "$prefs/tour" "$prefs/language"
chmod 0600 "$prefs/tour" "$prefs/language"
if [[ $7 == 1 ]]; then
    printf '%s\n' '{"mode":"auto-boost","revision":0}' > "$prefs/power-profile"
    chown "$user_name:$group" "$prefs/power-profile"
    chmod 0600 "$prefs/power-profile"
fi
printf '%%wheel ALL=(ALL:ALL) ALL\n' > /etc/sudoers.d/10-vetrune-wheel
chmod 0440 /etc/sudoers.d/10-vetrune-wheel
passwd --lock root >/dev/null

# Runtime dependencies are in the pacstrap set. pacman validates the local
# package and installs it without allowing an untrusted remote path.
pacman -U --noconfirm --needed /var/cache/pacman/pkg/vetrune-desktop.pkg.tar.zst
rm -f /var/cache/pacman/pkg/vetrune-desktop.pkg.tar.zst

mkdir -p /usr/local/lib/vetrune
test -x /usr/lib/vetrune/greeter
ln -sfn /usr/lib/vetrune/session /usr/local/lib/vetrune/session

if ! id greeter >/dev/null 2>&1; then
    useradd --system --home-dir /var/lib/vetrune-greeter --create-home --shell /usr/bin/nologin greeter
fi
install -d -m 0755 /etc/greetd
cat > /etc/greetd/config.toml <<'GREETD'
[terminal]
vt = 1

[default_session]
command = "/usr/lib/vetrune/greeter"
user = "greeter"
GREETD
systemctl enable NetworkManager.service greetd.service
if [[ -f /usr/lib/systemd/system/cups.socket ]]; then
    systemctl enable cups.socket
fi
if pacman -Q bluez >/dev/null 2>&1; then
    systemctl enable bluetooth.service
fi

if grep -q GenuineIntel /proc/cpuinfo; then
    pacman -S --noconfirm --needed intel-ucode
elif grep -q AuthenticAMD /proc/cpuinfo; then
    pacman -S --noconfirm --needed amd-ucode
fi
# Include the installed CPU package in the initramfs on the first boot.
mkinitcpio -P

CHROOT

# Stream the password directly to PAM's chpasswd. It is absent from argv and
# the environment and is not written to installer logs.
printf '%s:%s\n' "$user_name" "$user_password" | arch-chroot "$target" chpasswd
user_password=''

printf 'STAGE bootloader\n'
# Keep the Live host's NVRAM untouched. The ESP is mounted at /boot.
assets=/usr/local/share/vetrune-live/grub
theme=/boot/grub/themes/vetrune
arch-chroot "$target" grub-install --target=x86_64-efi --efi-directory=/boot \
    --bootloader-id=Vetrune --removable --no-nvram
install -d "$target$theme"
install -m644 "$assets"/{vetrune.png,theme.txt} "$target$theme/"
arch-chroot "$target" grub-mkfont -s 20 -r 0x20-0x7e -o "$theme/regular.pf2" /usr/share/fonts/TTF/DejaVuSans.ttf
{
    cat "$assets/display.cfg"
    sed -e "s/@KERNEL@/$kernel_name/g" -e "s/@ROOT_UUID@/$root_uuid/g" "$assets/entries.cfg"
} > "$target/boot/grub/grub.cfg"
arch-chroot "$target" grub-script-check /boot/grub/grub.cfg

[[ -r $target/boot/vmlinuz-$kernel_name ]] || die 'installed kernel is missing'
[[ -r $target/boot/initramfs-$kernel_name.img ]] || die 'installed initramfs is missing'
[[ -r $target/boot/EFI/BOOT/BOOTX64.EFI ]] || die 'GRUB fallback loader is missing'
[[ -d $target/home/$user_name ]] || die 'user home directory is missing'
[[ -x $target/usr/bin/vetrune-desktop ]] || die 'Vetrune launcher is missing'
for path in usr/lib/vetrune/lock-auth usr/lib/vetrune/fingerprint-login usr/bin/pkexec; do
    [[ -x $target/$path ]] || die "Required authentication helper missing: $path"
done
for path in etc/pam.d/vetrune-lock etc/pam.d/vetrune-fingerprint usr/lib/security/pam_fprintd.so; do
    [[ -s $target/$path ]] || die "Required PAM profile or module missing: $path"
done
arch-chroot "$target" pacman -Q vetrune-desktop >/dev/null || die 'Vetrune package is not registered in pacman'

printf 'Vetrune Arch installation completed for %s\n' "$user_name"
