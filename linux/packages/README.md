# Vetrune Debian and Fedora packages

`build.sh` creates native package archives from binaries already compiled for
the target machine. From the repository root run the following command.

```sh
linux/packages/build.sh /tmp/bin /tmp/dist 0.11.3 1
```

Use the optional fifth argument to select the build format. `deb` creates the
Debian package and `Vetrune-Debian-...run`, `rpm` creates only the Fedora
package and `Vetrune-Fedora-...run`, and `both` (the default) creates both
sets.

The binary directory must contain the following x86_64 executables.

```text
desktop
vetrune-compositor
vetrune-viewer
vetrune-diag
vetrune-power-helper
lock-auth
```

With `both`, the output directory receives
`vetrune-desktop_0.11.3-1_amd64.deb` and
`vetrune-desktop-0.11.3-1.x86_64.rpm`. With `deb` or `rpm`, only the selected
archive and its standalone `.run` installer are created.

The Debian build needs `dpkg-deb`. The Fedora build needs `rpmbuild`. The RPM command
uses `--target x86_64`. Both package recipes disable automatic executable
stripping because the supplied binaries are final cross-compiled artifacts.

Each package installs the Vetrune Wayland session descriptor at
`/usr/share/wayland-sessions/vetrune.desktop`, the launcher
`/usr/bin/vetrune-desktop`, application launch links, the runtime under
`/usr/lib/vetrune`, GTK session files, themes, application metadata, the
Vetrune icon at `/usr/share/icons/hicolor/scalable/apps/vetrune.svg`, the
Vetrune and Smithay license notices, and `lock-auth` at `/usr/lib/vetrune/lock-auth` with mode 0755.

The following PAM profiles come from `linux/pam/debian/` and `linux/pam/fedora/`.

```text
vetrune-lock
vetrune-fingerprint
```

The script also accepts those files with a `.conf` suffix. They are installed
as `/etc/pam.d/vetrune-lock` and `/etc/pam.d/vetrune-fingerprint`, and are marked
as replaceable package configuration files. The package never enables a
display manager, changes the selected display manager, edits an existing PAM
stack, or installs the Arch-only fingerprint helper.

Runtime dependencies cover Wayland, seatd, libinput, DRM, Vulkan, Mesa, X11,
Xvfb helpers, DejaVu fonts, GTK/GSettings, DBus and PAM libraries. Fingerprint daemon
packages and PipeWire are optional suggestions.

## Graphical setup

For each selected format the build also creates a standalone x86_64 Linux
installer containing the Rust wizard and the corresponding package from the
same build.

- `Vetrune-Debian-0.11.3-1-x86_64.run` for Debian 13
- `Vetrune-Fedora-0.11.3-1-x86_64.run` for Fedora 44

Check the release digest separately before launching the installer. The
embedded SHA-256 detects damage to the package and does not authenticate the
publisher. Never run strip on the bundled files. Mark the appropriate file
executable and launch it from a regular graphical session without sudo.
A working polkit agent and pkexec are required for interactive authorization.
Choose your language, check the package, select optional fingerprint support,
review the plan and confirm. Setup runs APT or DNF for the local package and
its dependencies and checks the installed version and session file. For
offline or minimal systems use the native packages and make dependencies
available through the distribution's repositories.
