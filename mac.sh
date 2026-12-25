#!/bin/sh
set -eu
cd "$(dirname "$0")"
compose_mac() { docker compose -p "${VETRUNE_PROJECT:-vetrune-mac}" -f compose.mac.yaml "$@"; }
fonts=/System/Library/Fonts
local_fonts=local-fonts
mkdir -p "$local_fonts"
if test ! -e "$local_fonts/UI.ttf" && test -r "$fonts/SFNS.ttf"; then
  cp "$fonts/SFNS.ttf" "$local_fonts/UI.ttf"
fi
if test ! -e "$local_fonts/Mono.ttf" && test -r "$fonts/SFNSMono.ttf"; then
  cp "$fonts/SFNSMono.ttf" "$local_fonts/Mono.ttf"
fi
test -r "$local_fonts/UI.ttf" && test -r "$local_fonts/Mono.ttf"
icon_tmp=$(mktemp -d)
trap 'rm -rf "$icon_tmp"' EXIT INT TERM
mkdir "$icon_tmp/folders"
tools/export-folder-icons.sh "$icon_tmp/folders"
export VETRUNE_HOST_MODEL="$(/usr/sbin/sysctl -n hw.model)"
export VETRUNE_HOST_CHIP="$(/usr/sbin/sysctl -n machdep.cpu.brand_string)"
export VETRUNE_HOST_MEMORY="$(/usr/sbin/sysctl -n hw.memsize)"
export VETRUNE_HOST_CORES="$(/usr/sbin/sysctl -n hw.physicalcpu)"
# Pass the adapter description and screen size. Keep display IDs and EDIDs on the host.
if /usr/sbin/system_profiler SPDisplaysDataType -json >"$icon_tmp/displays.json"; then
  VETRUNE_HOST_GPU=$(/usr/bin/plutil -extract SPDisplaysDataType.0.sppci_model raw -o - "$icon_tmp/displays.json" 2>/dev/null || true)
  VETRUNE_HOST_GPU_CORES=$(/usr/bin/plutil -extract SPDisplaysDataType.0.sppci_cores raw -o - "$icon_tmp/displays.json" 2>/dev/null || true)
  # Retina can report the panel, backing buffer and logical size separately.
  # Prefer panel pixels. Older macOS versions without jq retain the fallback.
  if [ -z "${VETRUNE_HOST_RESOLUTION:-}" ] && [ -x /usr/bin/jq ]; then
    VETRUNE_HOST_RESOLUTION=$(/usr/bin/jq -r '
      [.SPDisplaysDataType[]?.spdisplays_ndrvs[]?] as $screens
      | (first($screens[] | select(.spdisplays_main == "spdisplays_yes")) // $screens[0])
      | first((.spdisplays_pixelresolution, ._spdisplays_pixelresolution,
               ._spdisplays_pixels, .spdisplays_pixels, ._spdisplays_resolution,
               .spdisplays_resolution)
              | strings | capture("(?<w>[0-9]+) *[xX×] *(?<h>[0-9]+)")
              | select((.w|tonumber) >= 1024 and (.w|tonumber) <= 5120
                   and (.h|tonumber) >= 720 and (.h|tonumber) <= 2880)
              | "\(.w)x\(.h)")
    ' "$icon_tmp/displays.json" 2>/dev/null || true)
  fi
  export VETRUNE_HOST_GPU VETRUNE_HOST_GPU_CORES VETRUNE_HOST_RESOLUTION
fi
compose_mac up -d --build
COPYFILE_DISABLE=1 tar --no-xattrs -cf - -C "$local_fonts" UI.ttf Mono.ttf -C "$icon_tmp" folders | compose_mac exec -T wayland sh -ec '
cd /usr/local/share/fonts/custom
test "$(stat -f -c %T .)" = tmpfs
rm -f .ready Apps.png apps/*.png folders/*.png
tar xf -
test -s UI.ttf && test -s Mono.ttf
touch .ready'

# The relay sleeps until a client requests a sample and exits with the container.
if [ -n "${VETRUNE_HOST_GPU:-}" ] && command -v rustc >/dev/null; then
  mkdir -p target
  if rustc --edition 2024 docker/mac-gpu.rs -o target/vetrune-mac-gpu; then
    target/vetrune-mac-gpu "$(compose_mac ps -q wayland)" </dev/null >target/mac-gpu.log 2>&1 &
  fi
fi
