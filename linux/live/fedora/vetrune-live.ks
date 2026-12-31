# Vetrune Fedora 44 x86_64 Live image profile.
#
# This kickstart is consumed only by livemedia-creator's QEMU build VM.  The
# installation launcher in the resulting Live session starts Anaconda without
# a kickstart, so language, storage layout/filesystem, account, and final
# confirmation remain interactive.

graphical
lang en_US.UTF-8
keyboard --xlayouts='us'
timezone UTC --utc
selinux --enforcing
firewall --enabled
network --bootproto=dhcp --device=link --activate

# The build VM is the only disk touched by this profile.  livemedia-creator
# creates it; the build script never uses --no-virt and never selects a host
# block device.  These directives are not used by the desktop installer.
# Lorax 44 attaches its x86_64 disk with QEMU's default IDE controller.
# Reject any accidental invocation outside the temporary builder VM.
%pre --erroronfail
set -eu
grep -qw 'vetrune_builder=1' /proc/cmdline
grep -q 'QEMU HARDDISK' /sys/block/sda/device/model
mkdir -p /run/vetrune-media
mount -o ro /dev/disk/by-label/VETRUNE-F44 /run/vetrune-media
%end
ignoredisk --only-use=sda
zerombr
clearpart --all --initlabel --drives=sda
part / --size=16384 --fstype=ext4
bootloader --location=mbr --boot-drive=sda
rootpw --lock --iscrypted !

# Fedora Everything is the primary package source.  build.sh adds the local
# Vetrune repository to the temporary boot ISO at this fixed path.
url --url=https://download.fedoraproject.org/pub/fedora/linux/releases/44/Everything/x86_64/os/
repo --name=vetrune-local --baseurl=file:///run/vetrune-media/vetrune-local

%packages
@core

# The standard Fedora Live scripts create/configure the temporary Live user
# at boot.  No account or password is baked into this image by this profile.
livesys-scripts
kernel
dracut-config-generic
dracut-live
grub2-efi-x64
grub2-pc
grub2-pc-modules
shim-x64

greetd
greetd-selinux
cage
anaconda
anaconda-live
anaconda-gui
anaconda-webui
NetworkManager
NetworkManager-wifi
NetworkManager-openvpn
udisks2
alsa-utils
pulseaudio-utils
bluez
dbus-daemon
fontconfig
glibc-langpack-en
glibc-langpack-ru
mesa-dri-drivers
mesa-vulkan-drivers
polkit
pipewire
pipewire-pulseaudio
sudo
wireplumber
cups
cups-client
cups-filters
sane-backends
poppler-utils
xorg-x11-server-Xwayland
dejavu-sans-fonts

vetrune-desktop

-dracut-config-rescue
%end

# These files belong to the Live root, not to the installed target. Keep the
# copy in --nochroot: /run/vetrune-media is the mounted build media path and
# must not be assumed to exist inside the installation chroot.
%post --nochroot --erroronfail
set -eux
install -Dm0644 /run/vetrune-media/vetrune-live-install.desktop \
    /mnt/sysroot/usr/share/applications/vetrune-live-install.desktop
install -Dm0644 /run/vetrune-media/vetrune-live-greetd.toml \
    /mnt/sysroot/etc/greetd/config.toml
install -Dm0644 /run/vetrune-media/vetrune-target-greetd.toml \
    /mnt/sysroot/usr/local/lib/vetrune-live/target-greetd.toml
install -Dm0755 /run/vetrune-media/vetrune-live-session \
    /mnt/sysroot/usr/local/lib/vetrune-live/session
install -d -m0755 /mnt/sysroot/etc/systemd/system/greetd.service.d
cat > /mnt/sysroot/etc/systemd/system/greetd.service.d/vetrune-live.conf <<'DROPIN'
[Unit]
After=livesys.service livesys-late.service
DROPIN
if ! grep -q '^greeter:' /mnt/sysroot/etc/passwd; then
    chroot /mnt/sysroot useradd --system --home-dir /var/lib/vetrune-greeter \
        --create-home --shell /usr/sbin/nologin greeter
fi
systemctl --root=/mnt/sysroot enable livesys.service livesys-late.service \
    greetd.service NetworkManager.service
%end

%post --erroronfail
set -eux

# livesys-scripts owns the temporary Live user. greetd's initial session was
# installed by the --nochroot block above and is confined to the Live marker.
systemctl enable greetd.service NetworkManager.service
systemctl set-default graphical.target

# Anaconda loads post-scripts from this directory when the Live installer is
# launched without a Kickstart.  The percent signs are emitted by printf so
# the outer Kickstart parser does not treat these lines as its own sections.
install -d -m0755 /usr/share/anaconda/post-scripts
printf '%s\n' \
    '%post --nochroot --erroronfail' \
    '/usr/lib/vetrune/bin/desktop --apply-live-plan /mnt/sysroot' \
    'install -d -m0755 /mnt/sysroot/etc/greetd' \
    'install -m0644 /usr/local/lib/vetrune-live/target-greetd.toml /mnt/sysroot/etc/greetd/config.toml' \
    'rm -f /mnt/sysroot/usr/local/lib/vetrune-live/session /mnt/sysroot/usr/local/lib/vetrune-live/target-greetd.toml /mnt/sysroot/etc/systemd/system/greetd.service.d/vetrune-live.conf' \
    'if ! grep -q "^greeter:" /mnt/sysroot/etc/passwd; then chroot /mnt/sysroot useradd --system --home-dir /var/lib/vetrune-greeter --create-home --shell /usr/sbin/nologin greeter; fi' \
    'systemctl --root=/mnt/sysroot enable greetd.service' \
    '%end' \
    > /usr/share/anaconda/post-scripts/95-vetrune.ks
chmod 0644 /usr/share/anaconda/post-scripts/95-vetrune.ks

# Live media must not carry a persistent host fstab; dracut supplies the
# writable overlay and the installer creates a new fstab for its target.
: > /etc/fstab
passwd -l root || true
%end

shutdown
