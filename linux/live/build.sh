#!/usr/bin/env bash
# Common entry point for the three native x86_64 Live recipes.
set -euo pipefail
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
if [[ $# != 3 ]]; then
    echo "Usage: $0 {arch|debian|fedora} NATIVE_PACKAGE OUTPUT_DIRECTORY" >&2
    exit 2
fi
case "$1" in
    arch) recipe=$here/../../arch/live/build-iso.sh ;;
    debian|fedora) recipe=$here/$1/build.sh ;;
    *) echo 'Choose Arch Linux (arch), Debian (debian) or Fedora (fedora).' >&2; exit 2 ;;
esac
[[ -f $2 ]] || { echo "Missing package: $2" >&2; exit 2; }
exec bash "$recipe" "$(realpath -- "$2")" "$(realpath -m -- "$3")"
