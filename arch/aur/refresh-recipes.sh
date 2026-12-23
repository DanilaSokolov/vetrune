#!/usr/bin/env bash
set -euo pipefail

# Refresh and validate the recipes kept in this repository before an AUR
# submission. It does not contact AUR and never publishes anything.

usage() {
    cat >&2 <<'USAGE'
Usage:
  refresh-recipes.sh --version VERSION [--binary-sha256 HASH]
  refresh-recipes.sh --check

Without --binary-sha256, only the vetrune-desktop-git recipe is advanced.
The binary recipe is intentionally left at its last released checksum until
the corresponding GitHub release asset exists and its digest is verified.
USAGE
    exit 2
}

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo_root=$(cd -- "$script_dir/../.." && pwd)
git_recipe=$script_dir/vetrune-desktop-git/PKGBUILD
git_srcinfo=$script_dir/vetrune-desktop-git/.SRCINFO
bin_recipe=$script_dir/vetrune-desktop-bin/PKGBUILD
bin_srcinfo=$script_dir/vetrune-desktop-bin/.SRCINFO

version=''
binary_sha256=''
check_only=0
while (($#)); do
    case "$1" in
        --version)
            (($# >= 2)) || usage
            version=$2
            shift 2
            ;;
        --binary-sha256)
            (($# >= 2)) || usage
            binary_sha256=$2
            shift 2
            ;;
        --check)
            check_only=1
            shift
            ;;
        -h|--help)
            usage
            ;;
        *)
            echo "Unknown argument: $1" >&2
            usage
            ;;
    esac
done

for command_name in makepkg sed diff mktemp; do
    command -v "$command_name" >/dev/null || {
        echo "Required command is missing: $command_name" >&2
        exit 1
    }
done

if ((check_only)); then
    version=''
else
    [[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || {
        echo "Version must have the form X.Y.Z" >&2
        exit 1
    }
    [[ -z $binary_sha256 || $binary_sha256 =~ ^[[:xdigit:]]{64}$ ]] || {
        echo "--binary-sha256 must be a 64-character SHA-256 digest" >&2
        exit 1
    }
    expected=$(sed -n 's/^pkgver=//p' "$repo_root/arch/PKGBUILD")
    [[ $expected == "$version" ]] || {
        echo "Version $version does not match arch/PKGBUILD ($expected)" >&2
        exit 1
    }
    sed -i -E "s/^pkgver=.*/pkgver=$version/" "$git_recipe"
    if [[ -n $binary_sha256 ]]; then
        # A repackaged release needs the same runtime dependencies as its
        # tagged Arch package. Keep the pinned recipe intact on git-only updates.
        dependencies=$(sed -n '/^depends=(/ ,/^)/p' "$repo_root/arch/PKGBUILD")
        [[ $dependencies == 'depends=('*')' ]] || {
            echo "Missing runtime dependency list in arch/PKGBUILD" >&2
            exit 1
        }
        sed -i -e '/^depends=(/r /dev/stdin' -e '/^depends=(/,/^)/d' "$bin_recipe" <<<"$dependencies"
        sed -i -E "s/^pkgver=.*/pkgver=$version/" "$bin_recipe"
        sed -i -E "s/^sha256sums=\('[^']*'\)/sha256sums=('${binary_sha256}')/" "$bin_recipe"
    fi
fi

refresh_srcinfo() {
    local recipe=$1
    local srcinfo=$2
    local temporary
    temporary=$(mktemp)
    trap 'rm -f -- "$temporary"' RETURN
    (cd "$(dirname -- "$recipe")" && makepkg --printsrcinfo) >"$temporary"
    if ((check_only)); then
        [[ -f $srcinfo ]] && diff -u "$srcinfo" "$temporary" >/dev/null || {
            echo "Generated .SRCINFO is stale: $srcinfo" >&2
            return 1
        }
    elif [[ ! -f $srcinfo ]] || ! diff -u "$srcinfo" "$temporary" >/dev/null; then
        cp -- "$temporary" "$srcinfo"
    fi
}

refresh_srcinfo "$git_recipe" "$git_srcinfo"
if [[ -n $binary_sha256 || $check_only == 1 ]]; then
    refresh_srcinfo "$bin_recipe" "$bin_srcinfo"
fi

# A binary recipe without an explicitly supplied release digest must remain
# unchanged. This is the guard against publishing a made-up pre-release hash.
if [[ -z $binary_sha256 && $check_only == 0 ]]; then
    current_bin_version=$(sed -n 's/^pkgver=//p' "$bin_recipe")
    current_bin_hash=$(sed -n "s/^sha256sums=('\([^']*\)').*/\1/p" "$bin_recipe")
    [[ -n $current_bin_version && $current_bin_hash =~ ^[[:xdigit:]]{64}$ ]] || {
        echo "Binary recipe has no verified release checksum" >&2
        exit 1
    }
    echo "Updated git recipe to $version; binary recipe remains at $current_bin_version until its release SHA-256 is supplied."
fi

echo "AUR recipes are locally refreshed and validated. No AUR repository was contacted."
