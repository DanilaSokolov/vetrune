#!/usr/bin/env bash
# Run inside a clean x86_64 distribution container, with the checkout read-only
# at /source and an empty artifact directory mounted at /out.
set -euo pipefail
target=${1:?expected debian, fedora or arch}
[[ $(uname -m) == x86_64 && -f /source/Cargo.toml && -d /out ]]
case "$target" in
    debian)
        apt-get update
        DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
            build-essential pkg-config libxkbcommon-dev libseat-dev libinput-dev \
            libudev-dev libdrm-dev libpam0g-dev libwayland-dev dpkg-dev
        format=deb
        ;;
    fedora)
        dnf -y install cargo rust gcc gcc-c++ make pkgconf-pkg-config libxkbcommon-devel \
            libseat-devel libinput-devel systemd-devel libdrm-devel pam-devel \
            wayland-devel rpm-build tar bsdtar gzip findutils file
        format=rpm
        ;;
    arch)
        pacman -Syu --noconfirm --needed base-devel rust libxkbcommon libinput seatd \
            systemd-libs libdrm pam wayland git
        ;;
    *) echo "Unsupported distribution: $target" >&2; exit 2 ;;
esac

# Keep all generated files inside the container until validation succeeds.
mkdir -p /build/{arch,packages}
cd /build
cp -a /source/{Cargo.toml,Cargo.lock,LICENSE,src,ui,shared,share,locales,linux,linux-native.sh,themes,diagnostics} .
for crate in compositor viewer; do
    mkdir "$crate"
    cp -a "/source/$crate"/{Cargo.toml,Cargo.lock,src} "$crate/"
done
cp /source/compositor/LICENSE-Smithay.txt compositor/
cp -a /source/arch/{PKGBUILD,vetrune-arch.sh,vetrune-desktop,hooks} arch/
if [[ $target == arch ]]; then
    useradd -m builder
    chown -R builder:builder /build
    cd /build/arch
    # Dependencies for compilation were installed above. Do not install
    # display servers and the rest of the desktop runtime in the build image.
    runuser -u builder -- makepkg --nodeps --noconfirm --cleanbuild
    package=(vetrune-desktop-*-x86_64.pkg.tar.zst)
    pacman -Qip "${package[@]}"
    pacman -Qlp "${package[@]}" > /build/files
    mv "${package[@]}" /build/packages/
else
    version=$(sed -n 's/^pkgver=//p' arch/PKGBUILD)
    release=$(sed -n 's/^pkgrel=//p' arch/PKGBUILD)
    export CARGO_PROFILE_RELEASE_STRIP=symbols
    cargo build --release --locked
    cargo build --release --locked --manifest-path compositor/Cargo.toml --features drm --target-dir target
    cargo build --release --locked --manifest-path viewer/Cargo.toml --target-dir target
    rustc --edition=2024 -O -C strip=symbols linux/lock-auth.rs -o target/release/lock-auth
    bash /source/linux/packages/build.sh /build/target/release /build/packages "$version" "$release" "$format"
    /build/packages/*.run --check
    if [[ $format == deb ]]; then
        dpkg-deb --info /build/packages/*.deb
        dpkg-deb --contents /build/packages/*.deb > /build/files
    else
        rpm -qip /build/packages/*.rpm
        rpm -qlp /build/packages/*.rpm > /build/files
    fi
fi

for path in usr/lib/vetrune/bin/{desktop,vetrune-compositor,vetrune-viewer,vetrune-diag} \
    usr/lib/vetrune/lock-auth usr/lib/vetrune/vetrune-power-helper \
    usr/share/polkit-1/actions/org.vetrune.power.manage.policy \
    usr/share/wayland-sessions/vetrune.desktop \
    usr/lib/systemd/user/vetrune-session.target usr/lib/vetrune/share/vetrune/session-bus.sh \
    usr/share/licenses/vetrune-desktop/{LICENSE,LICENSE-Smithay.txt}; do
    grep -F "$path" /build/files >/dev/null || { echo "Missing package file: $path" >&2; exit 1; }
done
cd /build/packages
sha256sum ./* > SHA256SUMS
sha256sum -c SHA256SUMS
cp -a . /out/
