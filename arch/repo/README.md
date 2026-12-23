# Signed Arch repository tooling

`publish-signed.sh` creates or updates a local pacman repository from a Vetrune
package. It is deliberately opt-in and uses an existing maintainer key. It
does not generate keys, alter `/etc/pacman.d/gnupg`, upload files, or modify a
remote repository.

Run it on Arch Linux with `pacman`, `repo-add` and `gnupg` installed:

```sh
chmod +x arch/repo/publish-signed.sh
arch/repo/publish-signed.sh \
  --key '<full-existing-maintainer-fingerprint>' \
  --package ./vetrune-desktop-0.8.1-1-x86_64.pkg.tar.zst \
  --output "$HOME/.local/share/vetrune-repository"
```

The helper accepts only a full 40- or 64-character fingerprint. The key must
already be in the caller's secret keyring. Confirm the full fingerprint
independently before trusting it in pacman. It always creates a fresh detached
signature with that key and does not reuse a `.sig` beside the input archive.
Configure the result
with an absolute `file://` URL and required verification:

```ini
[vetrune]
SigLevel = Required TrustedOnly
Server = file:///home/<user>/.local/share/vetrune-repository
```

Never lower `SigLevel` or use `--nosignature` to work around a bad signature.
The script verifies the detached package signature before calling `repo-add`
and signs the repository database with the same explicit key.
