#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C

# Build or update a local signed pacman repository from an already-built
# package. This script never creates keys, uploads artifacts, or changes the
# system pacman keyring. Pass an existing maintainer key explicitly.

usage() {
    cat >&2 <<'USAGE'
Usage:
  publish-signed.sh --key FULL_FINGERPRINT --package FILE --output DIRECTORY [--name vetrune]

The key must already exist in the caller's GnuPG secret keyring. The package
is copied into DIRECTORY, signed with that key, and indexed with repo-add.
USAGE
    exit 2
}

key=''
package=''
output=''
repo_name='vetrune'

while (($#)); do
    case "$1" in
        --key)
            (($# >= 2)) || usage
            key=$2
            shift 2
            ;;
        --package)
            (($# >= 2)) || usage
            package=$2
            shift 2
            ;;
        --output)
            (($# >= 2)) || usage
            output=$2
            shift 2
            ;;
        --name)
            (($# >= 2)) || usage
            repo_name=$2
            shift 2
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

[[ -n $key && -n $package && -n $output ]] || usage
[[ -f $package ]] || { echo "Package does not exist: $package" >&2; exit 1; }
[[ ! -L $package ]] || { echo "Package path must not be a symlink" >&2; exit 1; }
[[ $key =~ ^([[:xdigit:]]{40}|[[:xdigit:]]{64})$ ]] || {
    echo "--key must be a full 40- or 64-hex-character fingerprint" >&2
    exit 1
}
[[ $repo_name =~ ^[A-Za-z0-9._-]+$ ]] || { echo "Invalid repository name" >&2; exit 1; }

for command_name in gpg repo-add pacman sha256sum install cp cmp mktemp realpath awk grep; do
    command -v "$command_name" >/dev/null || {
        echo "Required command is missing: $command_name" >&2
        exit 1
    }
done

case "$package" in
    *.pkg.tar|*.pkg.tar.*) ;;
    *) echo "Not an Arch package archive: $package" >&2; exit 1 ;;
esac

[[ $output != / && $output != '' ]] || { echo "Refusing an unsafe repository path" >&2; exit 1; }
if [[ -e $output || -L $output ]]; then
    [[ -d $output && ! -L $output ]] || {
        echo "Repository output must be a real directory, not a symlink" >&2
        exit 1
    }
else
    mkdir -- "$output"
fi

# Require a secret key without printing its material or silently generating a
# replacement key. Only a full fingerprint is accepted.
key_fingerprints=$(gpg --batch --with-colons --list-secret-keys "$key" |
    awk -F: '$1 == "fpr" { print toupper($10) }')
if ! grep -F -x -q "${key^^}" <<<"$key_fingerprints"; then
    echo "No secret GPG key found for --key $key" >&2
    exit 1
fi

metadata=$(pacman -Qip -- "$package")
pkgname=$(awk -F: '$1 ~ /^[[:space:]]*Name[[:space:]]*$/ { sub(/^[[:space:]]*/, "", $2); print $2; exit }' <<<"$metadata")
[[ $pkgname == vetrune-desktop || $pkgname == vetrune-desktop-bin || $pkgname == vetrune-desktop-git ]] || {
    echo "Package metadata is not a Vetrune desktop package: ${pkgname:-unknown}" >&2
    exit 1
}

filename=${package##*/}
staged=$output/$filename
[[ ! -L $staged ]] || { echo "Refusing a symlink package target: $staged" >&2; exit 1; }
if [[ -e $staged ]] && ! cmp -s -- "$package" "$staged"; then
    echo "Refusing to overwrite a different package with the same filename: $staged" >&2
    exit 1
fi
if [[ "$(realpath -- "$package")" != "$(realpath -- "$staged" 2>/dev/null || true)" ]]; then
    install -m 0644 -- "$package" "$staged"
fi

signature=$staged.sig
[[ ! -L $signature ]] || { echo "Refusing a symlink signature target: $signature" >&2; exit 1; }

# Always create a fresh signature with the selected maintainer key. A .sig
# beside the input archive may have been made by an unrelated key and is not
# sufficient for this repository.
temporary_dir=$(mktemp -d "$output/.vetrune-sign.XXXXXX")
cleanup_temporary() {
    rm -f -- "$temporary_dir/package.sig" "$temporary_dir/package.sha256" \
        "$temporary_dir"/status.*
    rmdir -- "$temporary_dir" 2>/dev/null || true
}
trap cleanup_temporary EXIT
gpg --batch --no-tty --local-user "$key" --detach-sign \
    --output "$temporary_dir/package.sig" "$staged"
install -m 0644 -- "$temporary_dir/package.sig" "$signature"

verify_signature() {
    local sig=$1
    local signed_file=$2
    local status_file actual
    [[ -f $sig && ! -L $sig ]] || { echo "Missing signature: $sig" >&2; return 1; }
    status_file=$(mktemp "$temporary_dir/status.XXXXXX")
    if ! gpg --batch --status-fd=1 --verify "$sig" "$signed_file" >"$status_file" 2>/dev/null; then
        echo "Invalid signature: $sig" >&2
        return 1
    fi
    actual=$(awk '$1 == "[GNUPG:]" && $2 == "VALIDSIG" { print toupper($3); exit }' "$status_file")
    grep -F -x -q "$actual" <<<"$key_fingerprints" || {
        echo "Signature is not made by the selected maintainer key: $sig" >&2
        return 1
    }
}

verify_signature "$signature" "$staged"

database=$output/${repo_name}.db.tar.zst
database_signature=$database.sig
[[ ! -L $database && ! -L $database_signature ]] || {
    echo "Refusing a symlink repository database target" >&2
    exit 1
}
if [[ -e $database ]]; then
    verify_signature "$database_signature" "$database"
    repo-add --verify --sign --key "$key" --include-sigs "$database" "$staged"
else
    [[ ! -e $database_signature ]] || {
        echo "Found a database signature without its database: $database_signature" >&2
        exit 1
    }
    repo-add --sign --key "$key" --include-sigs "$database" "$staged"
fi
verify_signature "$database_signature" "$database"

checksum=$staged.sha256
[[ ! -L $checksum ]] || { echo "Refusing a symlink checksum target: $checksum" >&2; exit 1; }
(cd -- "$output" && sha256sum -- "$filename") > "$temporary_dir/package.sha256"
install -m 0644 -- "$temporary_dir/package.sha256" "$checksum"
echo "Published signed package to $output"
echo "Database: $database"
