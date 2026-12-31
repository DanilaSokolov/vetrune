#!/usr/bin/env bash
set -euo pipefail

# Build distribution packages from already-linked target binaries.
# Usage from the repository root:
#   linux/packages/build.sh /tmp/bin /tmp/dist 0.11.3 1 [deb|rpm|both]
# This script only creates packages and standalone installers. It never invokes a package manager,
# enables a display manager, edits host PAM policy, or strips executables.

if [[ $# -lt 4 || $# -gt 5 ]]; then
    echo "usage: $0 BIN_DIR DIST_DIR VERSION RELEASE [deb|rpm|both]" >&2
    exit 2
fi

bin_dir=$1
dist_dir=$2
version=$3
release=$4
format=${5:-both}
root=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd -P)

[[ -d "$bin_dir" ]] || { echo "binary directory does not exist: $bin_dir" >&2; exit 2; }
[[ "$version" =~ ^[0-9]+(\.[0-9]+)*$ ]] || { echo "invalid version: $version" >&2; exit 2; }
[[ "$release" =~ ^[0-9]+$ ]] || { echo "invalid release: $release" >&2; exit 2; }
case "$format" in
    deb|rpm|both) ;;
    *)
        echo "invalid format: $format (expected deb, rpm or both)" >&2
        exit 2
        ;;
esac
mkdir -p "$dist_dir"

for executable in desktop vetrune-compositor vetrune-viewer vetrune-diag lock-auth vetrune-power-helper; do
    [[ -x "$bin_dir/$executable" ]] || { echo "missing executable: $bin_dir/$executable" >&2; exit 2; }
done
[[ -f "$root/linux/org.vetrune.power.manage.policy" ]] || {
    echo "missing Polkit policy: linux/org.vetrune.power.manage.policy" >&2
    exit 2
}

pam_file() {
    local family=$1 name=$2 candidate
    for candidate in "$root/linux/pam/$family/$name" "$root/linux/pam/$family/$name.conf"; do
        if [[ -f "$candidate" ]]; then
            printf '%s\n' "$candidate"
            return 0
        fi
    done
    echo "missing PAM file for $family: linux/pam/$family/$name" >&2
    exit 2
}

work=$(mktemp -d "${TMPDIR:-/tmp}/vetrune-packages.XXXXXX")
trap 'rm -rf "$work"' EXIT HUP INT TERM

install_runtime() {
    local staging=$1 lock=$2 fingerprint=$3
    mkdir -p "$staging/usr/lib/vetrune/bin" "$staging/usr/lib/vetrune/themes/Iris" \
        "$staging/usr/lib/vetrune/share/applications" "$staging/usr/share/applications" \
        "$staging/usr/share/wayland-sessions" "$staging/usr/share/licenses/vetrune-desktop" \
        "$staging/usr/share/doc/vetrune-desktop" "$staging/usr/share/icons/hicolor/scalable/apps" \
        "$staging/usr/bin" "$staging/etc/pam.d"

    install -m 0755 "$bin_dir/desktop" "$staging/usr/lib/vetrune/bin/desktop"
    install -m 0755 "$bin_dir/vetrune-compositor" "$staging/usr/lib/vetrune/bin/vetrune-compositor"
    install -m 0755 "$bin_dir/vetrune-viewer" "$staging/usr/lib/vetrune/bin/vetrune-viewer"
    install -m 0755 "$bin_dir/vetrune-diag" "$staging/usr/lib/vetrune/bin/vetrune-diag"
    install -m 0755 "$bin_dir/lock-auth" "$staging/usr/lib/vetrune/lock-auth"
    install -m 0755 "$bin_dir/vetrune-power-helper" "$staging/usr/lib/vetrune/vetrune-power-helper"
    install -Dm 0644 "$root/linux/org.vetrune.power.manage.policy" \
        "$staging/usr/share/polkit-1/actions/org.vetrune.power.manage.policy"
    install -m 0755 "$root/linux-native.sh" "$staging/usr/lib/vetrune/linux-native.sh"
    install -m 0755 "$root/linux/session" "$staging/usr/lib/vetrune/session"
    install -m 0644 "$root/themes/Iris/theme.json" "$staging/usr/lib/vetrune/themes/Iris/theme.json"
    install -m 0644 "$root/src/vetrune.svg" "$staging/usr/share/icons/hicolor/scalable/apps/vetrune.svg"
    install -m 0644 "$root/share/icons/hicolor/scalable/apps/vetrune-print.svg" \
        "$staging/usr/share/icons/hicolor/scalable/apps/vetrune-print.svg"
    install -Dm644 "$root/share/systemd/user/vetrune-session.target" "$staging/usr/lib/systemd/user/vetrune-session.target"
    cp -a "$root/share/xdg-desktop-portal" "$staging/usr/share/"
    install -Dm644 "$root/share/xdg-desktop-portal/Vetrune" "$staging/etc/xdg/xdg-desktop-portal-wlr/Vetrune"
    cp -a "$root/share/vetrune/." "$staging/usr/lib/vetrune/share/vetrune/"
    find "$root/share/applications" -maxdepth 1 -type f -name '*.desktop' -exec \
        install -m 0644 {} "$staging/usr/share/applications/" \;
    find "$root/share/applications" -maxdepth 1 -type f -name '*.list' -exec \
        install -m 0644 {} "$staging/usr/lib/vetrune/share/applications/" \;
    install -m 0644 "$root/compositor/LICENSE-Smithay.txt" \
        "$staging/usr/share/licenses/vetrune-desktop/LICENSE-Smithay.txt"
    install -m 0644 "$root/LICENSE" "$staging/usr/share/licenses/vetrune-desktop/LICENSE"
    {
        cat "$root/LICENSE"
        printf '\nSmithay / Smallvil portions\n\n'
        cat "$root/compositor/LICENSE-Smithay.txt"
    } > "$staging/usr/share/doc/vetrune-desktop/copyright"
    chmod 0644 "$staging/usr/share/doc/vetrune-desktop/copyright"
    install -m 0644 "$lock" "$staging/etc/pam.d/vetrune-lock"
    install -m 0644 "$fingerprint" "$staging/etc/pam.d/vetrune-fingerprint"

    install -m 0755 "$root/linux/greeter" "$staging/usr/lib/vetrune/greeter"

    cat > "$staging/usr/share/wayland-sessions/vetrune.desktop" <<'SESSION'
[Desktop Entry]
Name=Vetrune Desktop
Comment=Vetrune Linux desktop session
Exec=/usr/lib/vetrune/session
TryExec=/usr/lib/vetrune/session
Type=Application
DesktopNames=Vetrune
Icon=vetrune
SESSION
    cat > "$staging/usr/bin/vetrune-desktop" <<'LAUNCHER'
#!/bin/sh
set -eu
exec /usr/lib/vetrune/session "$@"
LAUNCHER
    chmod 0755 "$staging/usr/bin/vetrune-desktop"

    for app in vetrune-files vetrune-settings vetrune-terminal vetrune-apps vetrune-store \
        vetrune-editor vetrune-monitor vetrune-calendar vetrune-notes vetrune-mail vetrune-print vetrune-teleport; do
        ln -s ../lib/vetrune/bin/desktop "$staging/usr/bin/$app"
    done
    ln -s ../lib/vetrune/bin/vetrune-diag "$staging/usr/bin/vetrune-diag"
}

make_deb() {
    local staging=$work/deb-root
    local deb_lock deb_fingerprint
    deb_lock=$(pam_file debian vetrune-lock)
    deb_fingerprint=$(pam_file debian vetrune-fingerprint)
    install_runtime "$staging" "$deb_lock" "$deb_fingerprint"
    mkdir -p "$staging/DEBIAN"
    cat > "$staging/DEBIAN/control" <<CONTROL
Package: vetrune-desktop
Version: ${version}-${release}
Section: x11
Priority: optional
Architecture: amd64
Maintainer: Vetrune Desktop contributors
Depends: coreutils, sudo, apt, curl, ca-certificates, dbus-daemon, dbus-bin, at-spi2-core, udisks2, xdg-desktop-portal, xdg-desktop-portal-wlr, cage, libdrm2, libinput10, libseat1, libudev1, libxkbcommon0, libxkbcommon-x11-0, libx11-6, libxcursor1, libxi6, libxrandr2, libxtst6, xkb-data, libwayland-client0, libwayland-cursor0, libwayland-egl1, libegl1, libgl1, libgl1-mesa-dri, libvulkan1, mesa-vulkan-drivers | vulkan-icd, xauth, xdotool, xserver-xorg-core, xvfb, fonts-dejavu-core, util-linux, libglib2.0-0t64, libpam0g, libpam-modules, libpam-modules-bin, polkitd, pkexec, libpolkit-agent-1-0, xwayland, bluez, libspa-0.2-bluetooth, network-manager, network-manager-openvpn
Recommends: pulseaudio-utils, upower, grim, slurp
Suggests: pipewire, pipewire-pulse, wireplumber, pulseaudio, cups, cups-client, cups-ipp-utils, cups-filters, sane-utils, poppler-utils, power-profiles-daemon, iw, brightnessctl, fwupd, mesa-utils, wayland-utils, x11-utils, fonts-noto-cjk, fonts-symbola, orca, fprintd, libpam-fprintd, rclone (>= 1.60), fuse3, nfs-common, systemd
Description: Vetrune native Linux desktop session
 A Rust-based Wayland desktop session with a DRM/KMS compositor,
 native applications and selectable monitor configuration.
CONTROL
    printf '%s\n' /etc/pam.d/vetrune-lock /etc/pam.d/vetrune-fingerprint > "$staging/DEBIAN/conffiles"
    local output=$dist_dir/vetrune-desktop_${version}-${release}_amd64.deb
    local temporary=$work/vetrune-desktop.deb
    dpkg-deb --build --root-owner-group "$staging" "$temporary" >/dev/null
    mv -f "$temporary" "$output"
    printf 'built %s\n' "$output"
}

make_rpm() {
    local staging=$work/rpm-root
    local rpm_lock rpm_fingerprint
    rpm_lock=$(pam_file fedora vetrune-lock)
    rpm_fingerprint=$(pam_file fedora vetrune-fingerprint)
    install_runtime "$staging" "$rpm_lock" "$rpm_fingerprint"
    local top=$work/rpm-top
    mkdir -p "$top/SOURCES" "$top/SPECS" "$top/BUILD" "$top/BUILDROOT" "$top/RPMS" "$top/SRPMS"
    # Some emulated Fedora hosts lack the syscalls used by GNU tar on extraction.
    local archiver=tar
    if command -v bsdtar >/dev/null; then archiver=bsdtar; fi
    "$archiver" -C "$staging" -czf "$top/SOURCES/vetrune-runtime.tar.gz" .
    cat > "$top/SPECS/vetrune-desktop.spec" <<SPEC
Name:           vetrune-desktop
Version:        ${version}
Release:        ${release}%{?dist}
Summary:        Vetrune native Linux desktop session
License:        MIT
AutoReqProv:    no
%global __strip /bin/true
%global __os_install_post %{nil}
Source0:        vetrune-runtime.tar.gz

Requires:       coreutils
Requires:       sudo
Requires:       dnf5
Requires:       dbus-daemon
Requires:       at-spi2-core
Requires:       udisks2
Requires:       xdg-desktop-portal
Requires:       xdg-desktop-portal-wlr
Requires:       polkit
Requires:       polkit-libs
Requires:       cage
Requires:       libdrm
Requires:       libinput
Requires:       libseat.so.1()(64bit)
Requires:       systemd-libs
Requires:       libxkbcommon
Requires:       libX11
Requires:       libXcursor
Requires:       libXi
Requires:       libXrandr
Requires:       libXtst
Requires:       xkeyboard-config
Requires:       libwayland-client.so.0()(64bit)
Requires:       libwayland-cursor.so.0()(64bit)
Requires:       libwayland-egl.so.1()(64bit)
Requires:       libxkbcommon-x11.so.0()(64bit)
Requires:       libglvnd-egl
Requires:       libglvnd-glx
Requires:       mesa-libEGL
Requires:       mesa-libGL
Requires:       mesa-dri-drivers
Requires:       vulkan-loader
Requires:       mesa-vulkan-drivers
Requires:       xorg-x11-server-Xvfb
Requires:       xorg-x11-xauth
Requires:       dejavu-sans-fonts
Requires:       xdotool
Requires:       util-linux
Requires:       glib2
Requires:       pam
Requires:       libpam.so.0()(64bit)
Requires:       xorg-x11-server-Xwayland
Requires:       bluez
Requires:       NetworkManager
Requires:       NetworkManager-wifi
Requires:       NetworkManager-openvpn
Recommends:     pulseaudio-utils
Recommends:     upower
Suggests:       fprintd
Suggests:       fprintd-pam
Suggests:       fwupd
Suggests:       pipewire
Suggests:       pipewire-pulseaudio
Suggests:       wireplumber
Suggests:       pulseaudio
Suggests:       cups
Suggests:       cups-client
Suggests:       cups-filters
Suggests:       sane-backends
Suggests:       poppler-utils
Suggests:       power-profiles-daemon
Suggests:       tuned-ppd
Suggests:       rclone >= 1.60
Suggests:       fuse3
Suggests:       nfs-utils
Suggests:       systemd
Suggests:       iw
Suggests:       grim
Suggests:       slurp
Suggests:       wayland-utils
Suggests:       glx-utils
Suggests:       xdpyinfo
Suggests:       xwayland-satellite
Suggests:       orca

%description
Vetrune is a Rust-based Wayland desktop session with a DRM/KMS compositor,
native applications and selectable monitor configuration.

%prep
mkdir -p payload
${archiver} -xzf %{SOURCE0} -C payload

%build

%install
mkdir -p %{buildroot}
cp -a payload/. %{buildroot}/

%files
%defattr(-,root,root,-)
%config(noreplace) /etc/pam.d/vetrune-lock
%config(noreplace) /etc/pam.d/vetrune-fingerprint
/usr/bin/vetrune-*
/usr/lib/vetrune
/usr/share/applications/*
/usr/share/wayland-sessions/vetrune.desktop
/usr/share/polkit-1/actions/org.vetrune.power.manage.policy
%config(noreplace) /etc/xdg/xdg-desktop-portal-wlr/Vetrune
/usr/share/xdg-desktop-portal/Vetrune
/usr/share/xdg-desktop-portal/portals/vetrune.portal
/usr/share/xdg-desktop-portal/vetrune-portals.conf
/usr/lib/systemd/user/vetrune-session.target
/usr/share/icons/hicolor/scalable/apps/vetrune.svg
/usr/share/icons/hicolor/scalable/apps/vetrune-print.svg
%license /usr/share/licenses/vetrune-desktop/LICENSE
%license /usr/share/licenses/vetrune-desktop/LICENSE-Smithay.txt
/usr/share/doc/vetrune-desktop/copyright

%changelog
* $(LC_ALL=C date '+%a %b %d %Y') Vetrune Desktop contributors <vetrune@example.invalid> - ${version}-${release}
- Build native Vetrune session package.
SPEC
    local output=$dist_dir/vetrune-desktop-${version}-${release}.x86_64.rpm
    rpmbuild --target x86_64 --define "_topdir $top" --define '__strip /bin/true' \
        --define "_rpmdir $top/RPMS" --define "_srcrpmdir $top/SRPMS" \
        -bb "$top/SPECS/vetrune-desktop.spec" >/dev/null
    local built=$top/RPMS/x86_64/vetrune-desktop-${version}-${release}*.x86_64.rpm
    compgen -G "$built" >/dev/null || { echo "rpmbuild produced no x86_64 package" >&2; exit 1; }
    mv -f $built "$output"
    printf 'built %s\n' "$output"
}

if [[ "$format" == deb || "$format" == both ]]; then
    command -v dpkg-deb >/dev/null || { echo "dpkg-deb is required for deb output" >&2; exit 127; }
    make_deb
fi
if [[ "$format" == rpm || "$format" == both ]]; then
    command -v rpmbuild >/dev/null || { echo "rpmbuild is required for rpm output" >&2; exit 127; }
    make_rpm
fi

# Append the final local package after stripping the executable. Never
# strip or rewrite the resulting installer, which contains a data trailer.
if [[ "$format" == deb || "$format" == both ]]; then
    bash "$root/linux/packages/bundle.sh" "$bin_dir/desktop" \
        "$dist_dir/vetrune-desktop_${version}-${release}_amd64.deb" \
        "$dist_dir/Vetrune-Debian-${version}-${release}-x86_64.run"
fi
if [[ "$format" == rpm || "$format" == both ]]; then
    bash "$root/linux/packages/bundle.sh" "$bin_dir/desktop" \
        "$dist_dir/vetrune-desktop-${version}-${release}.x86_64.rpm" \
        "$dist_dir/Vetrune-Fedora-${version}-${release}-x86_64.run"
fi
