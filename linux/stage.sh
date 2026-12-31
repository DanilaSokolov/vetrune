#!/bin/sh
# Assemble a relocatable staging directory, never modify /etc or system services.
set -eu
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Linux ] || { echo "Build on Linux for the target architecture." >&2; exit 1; }
out=${1:-"$PWD/target/vetrune-linux"}
[ ! -e "$out" ] || { echo "Choose a new staging directory: $out already exists" >&2; exit 2; }
if [ -z "${VETRUNE_BIN_DIR:-}" ]; then
    cargo build --release --locked
    cargo build --release --locked --features drm --manifest-path compositor/Cargo.toml
    cargo build --release --locked --manifest-path viewer/Cargo.toml
fi
mkdir -p "$out/share/applications" "$out/bin" "$out/themes/Iris" "$out/arch"
cp -R share/systemd share/vetrune share/xdg-desktop-portal "$out/share/"
install -m644 share/applications/* "$out/share/applications/"
install -m644 themes/Iris/theme.json "$out/themes/Iris/"
install -m755 arch/vetrune-arch.sh "$out/arch/"
install -m755 "${VETRUNE_BIN_DIR:-target/release}/desktop" "$out/bin/"
install -m755 "${VETRUNE_BIN_DIR:-compositor/target/release}/vetrune-compositor" "$out/bin/"
install -m755 "${VETRUNE_BIN_DIR:-viewer/target/release}/vetrune-viewer" "$out/bin/"
install -m755 "${VETRUNE_BIN_DIR:-target/release}/vetrune-diag" "$out/bin/"
install -m755 linux/greeter linux/session linux-native.sh "$out/"
install -m644 linux/greetd.toml.example LICENSE compositor/LICENSE-Smithay.txt GPU.md "$out/"
install -m644 arch/README.md "$out/arch/"
printf 'Staged in %s\n' "$out"
