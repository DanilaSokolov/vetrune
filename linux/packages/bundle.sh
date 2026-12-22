#!/usr/bin/env bash
set -euo pipefail

# Append one native package to an x86_64 desktop ELF. The backend reads the
# ASCII trailer to extract the exact byte range and checksum; the setup marker
# is deliberately the final 16 bytes for the launcher fast-path.
if [[ $# -ne 3 ]]; then
    printf 'usage: %s DESKTOP_ELF PACKAGE_DEB_OR_RPM OUTPUT_RUN\n' "$0" >&2
    exit 2
fi

desktop=$1
package=$2
output=$3

[[ -f "$desktop" && -x "$desktop" ]] || {
    printf 'desktop ELF is missing or not executable: %s\n' "$desktop" >&2
    exit 2
}
[[ -f "$package" ]] || {
    printf 'package is missing: %s\n' "$package" >&2
    exit 2
}

hex_bytes() {
    od -An -tx1 -N "$2" -j "$3" "$1" | tr -d ' \n'
}

[[ "$(hex_bytes "$desktop" 4 0)" == 7f454c46 ]] || {
    printf 'desktop is not an ELF file\n' >&2
    exit 2
}
[[ "$(hex_bytes "$desktop" 1 4)" == 02 ]] || {
    printf 'desktop ELF is not 64-bit\n' >&2
    exit 2
}
[[ "$(hex_bytes "$desktop" 1 5)" == 01 ]] || {
    printf 'desktop ELF is not little-endian\n' >&2
    exit 2
}
[[ "$(hex_bytes "$desktop" 2 18)" == 3e00 ]] || {
    printf 'desktop ELF is not x86_64\n' >&2
    exit 2
}

package_magic=$(hex_bytes "$package" 8 0)
case "$package_magic" in
    213c617263683e0a) kind=deb ;;
    edabeedb*) kind=rpm ;;
    *)
        printf 'package is neither a Debian archive nor an RPM: %s\n' "$package" >&2
        exit 2
        ;;
esac

command -v sha256sum >/dev/null 2>&1 || {
    printf 'sha256sum is required\n' >&2
    exit 127
}

size_of() {
    if stat -c '%s' "$1" >/dev/null 2>&1; then
        stat -c '%s' "$1"
    else
        stat -f '%z' "$1"
    fi
}

desktop_size=$(size_of "$desktop")
package_size=$(size_of "$package")
read -r digest _ < <(sha256sum "$package")
[[ "$digest" =~ ^[[:xdigit:]]{64}$ ]] || {
    printf 'sha256sum returned an invalid digest\n' >&2
    exit 1
}
digest=${digest,,}

output_dir=$(CDPATH= cd -- "$(dirname -- "$output")" && pwd -P)
output_name=$(basename -- "$output")
tmp=$(mktemp "$output_dir/.${output_name}.XXXXXX")
cleanup() {
    rm -f -- "$tmp"
}
trap cleanup EXIT HUP INT TERM

cat -- "$desktop" "$package" > "$tmp"
printf 'VETRUNE_PAYLOAD_01\n%s\n%s\n%s\n' \
    "$desktop_size" "$package_size" "$digest" >> "$tmp"
printf 'VETRUNE_SETUP_01' >> "$tmp"
chmod 0755 "$tmp"
mv -f -- "$tmp" "$output_dir/$output_name"
trap - EXIT HUP INT TERM
printf 'built %s (%s)\n' "$output_dir/$output_name" "$kind"
