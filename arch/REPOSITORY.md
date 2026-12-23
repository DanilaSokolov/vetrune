# Local Arch package and repository

The binary recipe currently repackages the last published x86_64 release of
Vetrune 0.7.1-1. The `vetrune-desktop-git` recipe tracks the 0.8.0 development
line. The binary recipe must not be advanced to 0.8.0 until the release asset
exists and its SHA-256 has been independently verified.

The package recipe is in
[`arch/aur/vetrune-desktop-bin`](aur/vetrune-desktop-bin). The release asset
is pinned to this SHA-256 digest:

```text
a69599372f87b045e9eef708f92778267ba8b6f5068de567a6ceb2c678353f96
```

## AUR preparation

After a stable tag is published, the Linux release workflow generates an
`aur-recipes-<version>-<revision>` artifact. It checks the package digest
against the verified build, runs `makepkg --verifysource` offline, and
includes both PKGBUILDs and their hidden `.SRCINFO` files. It does not
push to AUR. For a manual refresh, run
`arch/aur/refresh-recipes.sh --version 0.8.0 --binary-sha256 "$digest"`
from the repository root after verifying the released package.

Both recipes are staged here for review. Neither is published to the AUR by this change. [The Git package](aur/vetrune-desktop-git) builds the current GitHub `main` branch and calculates its version from Git tags. It does not include local changes until they reach that branch. [The binary package](aur/vetrune-desktop-bin) repackages the pinned release above. Install only one variant at a time.

To refresh and check both recipes on Arch, run as a regular user in a clean
build environment. This does not contact or publish to AUR.

```sh
cd arch/aur/vetrune-desktop-git
makepkg --printsrcinfo | diff -u .SRCINFO -
makepkg -s

cd ../..
aur/refresh-recipes.sh --check
```

Before publishing, check both packages in a clean chroot, compare their file lists and verify upgrades from the previous release. Submit each recipe and its generated `.SRCINFO` to its own AUR repository.

## Build the binary AUR package

Install the build tools with the normal system package manager. `makepkg` is
provided by `pacman`. The `base-devel` group supplies the usual build environment.

```sh
sudo pacman -Syu
sudo pacman -S --needed base-devel
cd /path/to/vetrune/arch/aur/vetrune-desktop-bin
makepkg --verifysource
makepkg --printsrcinfo > .SRCINFO
```

`makepkg --verifysource` must succeed before building. Do not replace it with
`--skipinteg`, `--skippgpcheck`, or another integrity bypass. This release
asset is pinned by SHA-256 in the PKGBUILD. An upstream release signature is not included.

For a normal local build, use a dedicated signing key already under your
control.

```sh
REPO_KEY_ID='<existing-dedicated-key-id>'
makepkg --syncdeps --cleanbuild --sign --key "$REPO_KEY_ID"
```

The resulting package and detached signature are
`vetrune-desktop-bin-0.7.1-1-x86_64.pkg.tar.zst` and its `.sig` file. Inspect
the result before installing it:

```sh
pacman -Qip ./vetrune-desktop-bin-0.7.1-1-x86_64.pkg.tar.zst
pacman -Qlp ./vetrune-desktop-bin-0.7.1-1-x86_64.pkg.tar.zst
```

The source is already an Arch package archive, so the PKGBUILD deliberately
sets `noextract` for it. `package()` uses `bsdtar` with the explicit `etc usr`
prefix list. This keeps the payload paths intact while excluding the source
archive's `.PKGINFO`, `.BUILDINFO`, and `.MTREE` files from the repack.

## Create a local signed repository

The recommended command is the checked-in
[`arch/repo/publish-signed.sh`](repo/publish-signed.sh) helper. It requires an
existing secret maintainer key and refuses to generate one. It signs the
package, verifies that detached signature, and calls `repo-add` with the same
explicit key. It does not upload anything or alter the system keyring.

```sh
arch/repo/publish-signed.sh \
  --name vetrune-local \
  --key '<full-existing-maintainer-fingerprint>' \
  --package ./vetrune-desktop-0.8.0-1-x86_64.pkg.tar.zst \
  --output "$HOME/.local/share/vetrune-repository"
```

The helper accepts only a full 40- or 64-character fingerprint. It always
creates a fresh detached signature with that key and does not reuse a `.sig`
next to the input archive. The manual commands below remain useful for
auditing the generated files.

`repo-add` is shipped by `pacman`. For package and database signature
verification, keep `pacman`, `archlinux-keyring`, and `gnupg` installed. The
Arch keyring is for official Arch packages; the local repository must use a
separate maintainer key. Do not generate a key as part of an unattended build,
and do not reuse an Arch master key or a key used for an unrelated project.

Use an existing dedicated key and verify its full fingerprint through two
independent channels before trusting it. The placeholder below is intentional:
replace it only with a fingerprint that the key owner has supplied and that
you have checked independently.

```sh
sudo pacman -S --needed pacman archlinux-keyring gnupg
REPO_KEY_ID='<existing-dedicated-key-id>'
EXPECTED_FINGERPRINT='<full-fingerprint-verified-out-of-band>'

# Import a key file obtained through a separately verified channel.
sudo pacman-key --add /path/to/repository-key.asc
gpg --show-keys --with-fingerprint /path/to/repository-key.asc
sudo pacman-key --finger "$REPO_KEY_ID"
# Compare both displayed full fingerprints with $EXPECTED_FINGERPRINT.
# Stop if they differ; do not locally trust the key.
sudo pacman-key --lsign-key "$REPO_KEY_ID"
```

Create a repository directory readable by the local pacman process and copy
the signed package and its `.sig` beside it:

```sh
repo_dir="$HOME/.local/share/vetrune-repository"
install -d -m 0755 "$repo_dir"
install -m 0644 ./vetrune-desktop-bin-0.7.1-1-x86_64.pkg.tar.zst* "$repo_dir/"
```

Create the initial signed database. `--include-sigs` embeds available package
signatures in the database; keep the detached package signature in the same
directory as well.

```sh
repo_db="$repo_dir/vetrune-local.db.tar.zst"
repo-add --sign --key "$REPO_KEY_ID" --include-sigs \
  "$repo_db" "$repo_dir/vetrune-desktop-bin-0.7.1-1-x86_64.pkg.tar.zst"
```

On later updates, verify the old database before replacing it and sign the new
one. Pass packages explicitly or ensure the glob contains only the intended
version; `repo-add` processes arguments in order.

```sh
repo-add --verify --sign --key "$REPO_KEY_ID" --include-sigs \
  "$repo_db" "$repo_dir"/vetrune-desktop-bin-*.pkg.tar.zst
```

If `repo-add --verify` reports an invalid database signature, stop and inspect
the key, database, and files. Do not remove `--verify` to force an update.

## Configure pacman without weakening verification

Add the repository before the official repositories if the local package is
intended to take precedence. Use an absolute `file://` URL; do not use a
network URL unless you deliberately operate and secure a server.

```ini
[vetrune-local]
SigLevel = Required TrustedOnly
Server = file:///home/<user>/.local/share/vetrune-repository
```

Replace `/home/<user>` with the actual absolute path. `Required` makes pacman
require valid signatures for both packages and repository databases;
`TrustedOnly` requires the signing key to be trusted in the pacman keyring.
After adding or updating the database, refresh and perform a full upgrade:

```sh
sudo pacman -Syu
pacman -Si vetrune-desktop-bin
```

Never use `SigLevel = Never`, `--nosignature`, `--skippgpcheck`, or an
untrusted key to make this repository work. If the repository key is rotated,
verify and locally sign the new fingerprint first, publish/use the new
signatures only after that check, and remove the old trust only after every
consumer has been migrated.

Official references: [Arch package creation](https://wiki.archlinux.org/title/Creating_packages),
[repo-add(8)](https://man.archlinux.org/man/repo-add.8),
[pacman.conf(5)](https://man.archlinux.org/man/pacman.conf.5.en), and
[Pacman package signing](https://wiki.archlinux.org/title/Pacman/Package_signing).
