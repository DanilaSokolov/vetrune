# Vetrune application platform

This guide maps the desktop features to their Rust entry points. The [main README](../README.md) covers package installation, distribution builds and running the full desktop.

## Built-in applications

Files, Settings, Store, Monitor, Terminal, Editor, Calendar, Notes, Mail, the launcher and installers share Vetrune UI. Use `theme::init` at startup and refresh the palette on settings changes. The library provides surfaces, window controls, toolbar icons, toggles, dialogs and buttons. Applications retain their specialized views such as the terminal grid and CPU graphs. The greeter uses a separate dark theme.

[Wallpaper settings](../src/settings/wallpapers.rs) load 480 × 270 previews for the active collection. The [shell](../src/wallpapers.rs) loads the chosen JPEG and crops it to fill the primary display. Settings IDs 0–3 select the original gradients and 4 selects optional theme artwork. IDs 5–39 refer to the [bundled artwork](../share/vetrune/wallpapers/). Keep these IDs stable when adding new collections. The native compositor draws its default gradient on secondary outputs.

## Popular applications

The Store and Arch installer use [the same ranking code](../src/packages/popular.rs). [Arch Pkgstats](https://pkgstats.archlinux.de/methodology) measures package presence among participating systems. [Debian Popcon](https://popcon.debian.org/) provides the regular usage ranking. These are estimates from participating systems. No installed package list is uploaded. Local AppStream data identifies graphical applications when available. Minimal installations fall back to the Store categories.

The Store resolves up to 100 candidates against APT or pacman, then displays up to 24 results. The Arch installer uses the local ISO catalog and keeps all extra packages optional. AUR search is separate. The public feeds refresh in a background worker when opening the page with a missing or expired cache. Names are stored per distribution in `$XDG_CACHE_HOME/vetrune/popular` (default `~/.cache/vetrune/popular`) for 24 hours. If a request fails, the last successful list remains usable. Without a cache the page displays Featured.

## Explore the gallery

Run `cargo run --locked -- --ui-gallery` from the repository root or open **Applications → Development → Vetrune UI Gallery**. To run an isolated Debian preview with a separate home volume, use

```sh
VETRUNE_GALLERY=1 VETRUNE_PORT=6088 VETRUNE_LANGUAGE=en VETRUNE_RESOLUTION=1440x900 \
  docker compose -p vetrune-gallery -f compose.wayland.yaml up -d --build
```

Open [noVNC on localhost](http://127.0.0.1:6088/vnc.html?autoconnect=1&resize=scale). The preview uses software graphics and has no VNC password. Keep the port on loopback. Use `VETRUNE_LANGUAGE=ru` for Russian. To stop only this project and keep its home volume, run

```sh
docker compose -p vetrune-gallery -f compose.wayland.yaml down
```

[English screenshot](screenshots/ui-gallery.png) · [Russian screenshot](screenshots/ui-gallery-ru.png) · [Live Docker session](screenshots/ui-gallery-docker-ru.png)

The [gallery](../src/gallery.rs) uses the same widgets as the shell. Try changing the accent and zoom, toggling a control, copying an icon key and opening a dialog. Use Reset to return to the initial preview. Changes stay local to the gallery. The launcher entry is in [launcher.rs](../src/launcher.rs). The launch flag and session startup live in [main.rs](../src/main.rs).

## Build a Vetrune application

The [vetrune-ui crate](../ui/) contains the palette, widgets, vector glyphs and window controls. Keep desktop preferences and translations in the host application. Add shared controls to the library and an interactive example to the gallery. Register new localized strings in both [English](../locales/en/) and [Russian](../locales/ru/).

The [SDK](../sdk/README.md) generates a self-contained source tree. From the repository root, run

```sh
mkdir -p target
rustc --edition=2024 -O sdk/vetrune-sdk.rs -o target/vetrune-sdk
./target/vetrune-sdk new hello-vetrune
cd hello-vetrune
cargo run
```

The generator embeds the template and local UI sources at compile time. Rebuild it when either changes. Existing apps retain their own copy under `vendor/vetrune-ui`. Cargo fetches third-party crates on the first build.

## Accessibility

The shell and SDK use eframe with AccessKit enabled. Provide a keyboard-focusable response and meaningful widget information for custom-painted controls. Pass translated labels to `window::controls_with_labels`. The [desktop wrapper](../src/accessibility.rs) provides window actions, AT-SPI status and screen reader startup.

On Linux, open **Settings → Accessibility** to query or enable the accessibility bus. Install Orca and configure speech output on the host to hear announcements. Automatic startup is opt-in. The preference is stored in `$XDG_CONFIG_HOME/vetrune/orca-autostart`, with `~/.config` as the default configuration root. The Docker preview includes AT-SPI. It does not provide an audio bridge to the browser.

Check keyboard navigation by moving focus through the gallery with Tab and Shift+Tab. Toggle a switch with Space and verify the name, role and new state with a screen reader. An AccessKit tree check can verify the state change independently of speech. Further work includes auditing custom-painted views across all applications and checking announcements with Orca on a Linux session.

## Session services

The shell owns the panel, tray, launcher and permission windows. It uses Linux services for device access, authentication and media transport. The session does not require a GNOME or Plasma shell. Applications can still use their own toolkit and decorations.

- [Tray](../src/tray.rs) implements a StatusNotifierWatcher and host via zbus. The D-Bus names `org.kde.StatusNotifierItem` and `com.canonical.dbusmenu` are wire interfaces. The host handles activation, secondary activation, scrolling and top-level application menu entries. Nested menus and legacy XEmbed icons are outside this implementation.
- [Authentication](../src/polkit.rs) registers on the system bus for the login session that owns the shell. The agent checks the daemon's unique sender, accepts one challenge at a time and offers the Unix identities supplied by Polkit. A separate Wayland dialog uses libpolkit-agent-1 for the PAM conversation. The demo container skips registration. Full verification needs logind, a system bus, polkitd, a configured PAM stack and an interactive login.
- [Layer surfaces](../compositor/src/layers.rs) use wlr-layer-shell. Output selection, reserved space, pointer input and keyboard focus are separate from normal window management.
- [Fonts](../src/theme.rs) use outline fallbacks after the primary family, including compatible TTC faces. Install Noto Sans CJK and an outline emoji or symbol face for broader coverage. Fractional zoom is applied when sizing the window and its contents. The egui atlas is monochrome. Color emoji, LCD subpixel rendering and platform-specific hinting are still open work.

## Vetrune Nearby

Nearby is part of Linux Files. It requires no background daemon or cloud account. **Nearby devices** opens a search on one directly connected IPv4 interface. Use the network selector if the computer has several eligible links. A right-click on a local file, a drop onto the sidebar or **Choose file** selects a file. Choose **Send…** to offer it to one device.

- **Visibility.** Search alone does not advertise the computer as a receiver. **Receive files for 10 minutes** advertises the hostname, address, port and a fresh public key fingerprint. A green dot in the sidebar marks an active receiver. Closing the panel leaves reception on for the remaining time. Turn off the checkbox or close that Files window to stop listening. A new offer needs fresh consent even from the same computer.
- **Discovery.** The built-in DNS-SD service is `_vetrune-nearby._tcp.local` on UDP 5353. A separate UDP 39743 announcement uses IPv4 multicast and subnet broadcast. Entries expire after seven seconds without an announcement. TCP 39744 is bound to the selected local address and interface during reception. Guest Wi-Fi, firewalls and client isolation can block discovery or transfers. Nearby has no internet relay.
- **Consent.** Device names and discovery packets are untrusted. The sender pins the advertised key for the TLS 1.3 connection. Selecting a device discloses the sender name, filename and size to that endpoint before user confirmation. Compare the six digits generated locally from the TLS session on both screens. Decline if they differ or the request is unexpected. Each side has 60 seconds to decide. The official sender waits for both approvals before streaming file contents.
- **Files.** One regular file up to 4 GiB per transfer. No directories, symbolic links, Trash or Vetrune Places items. File data streams in bounded chunks. The receiver checks the length and SHA-256 before saving to `~/Downloads`. Files with the same name receive a numeric suffix. Incoming files are never opened automatically. **Show in Downloads** selects the saved file.
- **Verification.** Two Linux Files sessions in separate Debian containers on an internal Docker bridge exercised discovery, drag and drop, the context menu, matching codes, refusal, successful delivery, duplicate filenames and cancellation. Real Wi-Fi, interoperability with other mDNS implementations and suspend/resume still need physical testing.

## Vetrune Print

Launch `vetrune-print` or `vetrune-print /path/to/document.pdf`. A source build accepts `desktop --print [file]`. Printing always requires the **Print** button. **Ctrl+O** opens the native file chooser. **Ctrl+P** in Files uses the selected file. The editor sends up to 16 MiB of current text through a pipe to a private temporary document. Printing does not save edits to the source file.

| Distribution | Print and discovery | PDF preview | Scan |
| --- | --- | --- | --- |
| Arch Linux | `cups cups-filters` | `poppler` | `sane` |
| Debian | `cups cups-client cups-ipp-utils cups-filters` | `poppler-utils` | `sane-utils` |
| Fedora | `cups cups-client cups-filters` | `poppler-utils` | `sane-backends` |

- **Printers** reads configured CUPS queues. With a local spooler, start the CUPS service or enable socket activation. Check `lpstat -t` in the same user session. Add a driverless device by its `ipp://` or `ipps://` address, for example `ipps://office.local/ipp/print`. Use a queue name containing only ASCII letters, digits, dots, underscores and hyphens. **Find nearby** uses DNS-SD via `ippfind`, with `lpinfo -v` as a fallback when the tool is missing. Discovery depends on multicast support. Configure legacy USB printers and vendor drivers in CUPS first.
- **Print** supports PDF, JPEG, PNG and TXT. The preview shows document content, with the beginning of text files only. CUPS filters and the printer determine the actual output. Color, long-edge duplex, page ranges and paper settings depend on the queue and device. The default printer applies to the current user. CUPS access policy determines who can add, pause or remove printers and manage other users' jobs.
- **Print queue** refreshes automatically while open. Pausing a queue keeps its jobs pending. Holding a job pauses just that item. Removing a printer or cancelling a job requires confirmation.
- **Scan to PDF** enumerates SANE devices on demand. Check `scanimage -L` if the list is empty. Pick a supported resolution and color or grayscale mode. Scan one page at a time. Each page becomes a JPEG image on a portrait or landscape A4 sheet. The PDF has no OCR layer. Choose a new filename because existing documents are never overwritten. Temporary pages are removed when the document is cleared or the application exits normally.

### Print verification

An isolated Debian 13 session used CUPS with a loopback `ippeveprinter` and the SANE test backend. Checks covered printer addition by address, default selection and removal, a paused queue, job hold, release and cancellation, PDF delivery, and preview of unsaved editor text. Two pages in different color modes were reordered, saved, checked with `pdfinfo`, rendered with `pdftoppm` and reopened from Files. Physical output, network discovery across devices, hardware-specific scanner modes and the sandboxed Print portal remain unverified or pending. The Docker preview does not automatically expose the host's printers or scanners.

## Vetrune Places

Open **Files → Network folder** or press **Ctrl+K**. Network folders use the active Linux session. Install the optional helpers for the protocols you need.

| Distribution | SMB, SFTP and WebDAV | NFS |
| --- | --- | --- |
| Arch Linux | `rclone fuse3` | `nfs-utils` |
| Debian | `rclone fuse3` | `nfs-common` |
| Fedora | `rclone fuse3` | `nfs-utils` |

[SMB support](https://rclone.org/smb/) requires rclone 1.60 or later. The three [FUSE backends](https://rclone.org/commands/rclone_mount/) require access to `/dev/fuse` and `fusermount3`. The default unprivileged Docker preview lacks this device. NFS uses [systemd-mount](https://www.freedesktop.org/software/systemd/man/latest/systemd-mount.html) and the system authorization policy. NFS mounts use hard retries, so an operation can remain pending while a server is unreachable.

Enter the server and absolute folder path separately. SMB paths start with the share name. [SFTP](https://rclone.org/sftp/) requires a verified server key in `~/.ssh/known_hosts` and uses the SSH agent when the password is blank. WebDAV uses HTTPS and the system trust store. Only use servers and exports you trust.

Bookmarks in `$XDG_CONFIG_HOME/vetrune/places/` (default `~/.config/vetrune/places/`) contain the address, user, protocol, label and optional port or domain. Passwords are passed to rclone through standard input for encoding. The short-lived rclone configuration uses an unlinked file under `$XDG_RUNTIME_DIR`. A mount under `$XDG_RUNTIME_DIR/vetrune-places/` can be reopened from another Files window. Closing Files leaves connections available. Unpinning removes a bookmark. Disconnecting unmounts the share and returns affected tabs to Home.

Use **Refresh** after external changes. The column view falls back to a single list for network folders. Use Quick Look for images. Files skips automatic remote thumbnails and avoids cross-volume moves and local trash for network items. Copies may leave incomplete data at the destination after a failure. Verify the destination before removing an original elsewhere.

### Places verification

A Debian 13 arm64 QEMU guest ran local Samba, SFTP, HTTPS WebDAV and NFS servers on loopback. A temporary command-line entry point called the Files mount backend. All four mounted, listed a directory, read a sample file, wrote a different file verified on the server and unmounted. The three FUSE mounts used a regular account. NFS used administrator privileges. An occupied SFTP folder refused to unmount until released, then reconnected successfully. The separate Debian UI check covered the connection form, bookmark reopening and removal, and the missing FUSE error. Physical Wi-Fi loss, a graphical NFS authorization prompt, SSH agent login and recovery after suspend still need verification.

## Device controls

Vetrune 0.11.2 includes the following Settings pages. Use the installed `vetrune-settings` command with one option to open a page directly.

| Option | What to check | Linux service |
| --- | --- | --- |
| `--sound` | Switch output and microphone, then route an application. Check recording sources, ports and profiles under Advanced. | PulseAudio or PipeWire with the PulseAudio server and JSON-capable `pactl` |
| `--bluetooth` | Start discovery, pair a new device and check its group after disconnecting. Inspect trust and forget it under Details. | BlueZ over the system bus |
| `--wifi` | Scan, connect to a visible or hidden network, or disconnect. | NetworkManager and `nmcli` |
| `--network` | Add an Ethernet profile or edit an existing Wi-Fi or Ethernet profile. Reconnect to apply DNS, addresses and static routes. | NetworkManager and `nmcli` |
| `--vpn` | Import a WireGuard or OpenVPN file, edit DNS and default routes, then connect or disconnect. | NetworkManager and its OpenVPN plugin for OpenVPN |
| `--proxy` | Apply manual HTTP, HTTPS or SOCKS5 settings. Start a new terminal to inspect the resulting environment. | Vetrune session |

On Arch Linux install `networkmanager networkmanager-openvpn bluez bluez-utils libpulse`. For a PipeWire session include `pipewire-pulse wireplumber`. Debian and Fedora provide `pactl` in `pulseaudio-utils`. The NetworkManager OpenVPN package is `network-manager-openvpn` on Debian and `NetworkManager-openvpn` on Fedora. Device access and editing system connections remain subject to local permissions.

The VPN chooser accepts `.conf` and `.ovpn` files. Vetrune treats `.ovpn` as OpenVPN and checks the first 16 KiB of other files for a WireGuard interface section or common OpenVPN directives. If the format is unclear, choose it under **Advanced** before importing. The same section offers manual entry. For an existing profile, open **Edit → Advanced** to adjust DNS and default routes.

Import trusted VPN configurations only. NetworkManager stores the imported profile and may activate it immediately. Use a file when the configuration refers to other files by relative path. The optional OpenVPN connection password is passed to `nmcli` via standard input.

Proxy settings live in `$XDG_CONFIG_HOME/vetrune/proxy.json` (default `~/.config/vetrune/proxy.json`). Without a saved preference, applications inherit the login environment. Direct mode clears proxy variables for newly launched clients. A managed Vetrune login also updates D-Bus and systemd user activation. Applications with independent proxy settings may ignore these variables. Restart running clients. PAC files and embedded credentials are unsupported.

### Validation in isolation

The Debian container check used two virtual outputs and an active playback client on both PulseAudio and PipeWire with WirePlumber. Changing the stream level and moving playback to the second output were confirmed with `pactl`. The PulseAudio run also checked muting a recording stream. NetworkManager managed test profiles only. Two Ethernet profiles shared a name containing a colon. Changing DNS on one left the other profile and the existing IPv6 route unchanged. The WireGuard file chooser, profile import and DNS and default-route edits were checked against NetworkManager. A new terminal inherited the saved proxy variables.

A separate Debian UI check used simulated devices and command responses. It verified output and microphone selection after a device disappeared, filtering two Bluetooth devices with identical names, and the import type passed to `nmcli` for both kinds of `.conf` file. An unrecognized file triggered no import until a format was selected manually.

Hardware pairing, real Wi-Fi association, Bluetooth audio profiles, authenticated VPN traffic, proxy server connectivity and a managed login still need end-to-end verification.

## Removable storage

Starting with 0.8.1, the shell listens for UDisks2 events on the system bus. Automatic
mounting defaults to on for newly attached data volumes during an active,
unlocked Vetrune login. Existing drives are listed when Files starts.
Restarting the shell leaves manually unmounted drives alone. Live installation
sessions and nested previews skip automatic mounting.

The shell respects the [block device hints](https://storaged.org/doc/udisks2-api/latest/gdbus-org.freedesktop.UDisks2.Block.html)
and requests `nodev,nosuid,noexec` for automatic mounts without an interactive
authorization prompt. Use **Files** to mount a listed volume manually if
authorization is needed. Filesystem support depends on the host. Unlocking
encrypted media is outside this implementation.

Removal applies to the physical drive. Vetrune asks UDisks2 to
[unmount](https://storaged.org/doc/udisks2-api/latest/gdbus-org.freedesktop.UDisks2.Filesystem.html)
the mounted data volumes normally and checks the drive again before requesting
[power off or eject](https://storaged.org/doc/udisks2-api/latest/gdbus-org.freedesktop.UDisks2.Drive.html)
where supported. If any partition is busy, keep the drive connected, close
open files and terminal sessions using that drive, then retry. A failed
operation can leave some partitions unmounted.

## Login and activation

A packaged login uses the existing user bus when available. The compositor exports the real Wayland socket and the optional XWayland display and authority through [dbus-update-activation-environment](https://dbus.freedesktop.org/doc/dbus-update-activation-environment.1.html). The shell registers its portal backend before starting [vetrune-session.target](../share/systemd/user/vetrune-session.target). The target joins the graphical session and requests [XDG autostart](https://man.archlinux.org/man/systemd-xdg-autostart-generator.8.en). The tray and Polkit agent run in the shell. The compositor owns the clipboard.

The launcher stops its target on exit and clears the activation addresses only if the control socket still belongs to that session. A nested preview, a live session or a machine without a usable systemd user bus uses a private bus. A second login under the same UID also falls back to isolation when another graphical target is active. Autostart through the user manager is available only in the shared session.

```sh
systemctl --user status vetrune-session.target
systemctl --user show-environment | grep -E '^(WAYLAND_DISPLAY|DISPLAY|XDG_CURRENT_DESKTOP|XDG_SESSION_TYPE)='
systemctl --user list-dependencies xdg-desktop-autostart.target
```

## Desktop Portal

Settings → Appearance → Application appearance selects light, dark or the active theme’s surface brightness. The [Settings backend](../src/portal/settings.rs) publishes color scheme, accent and normal contrast. It emits [SettingChanged](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.impl.portal.Settings.html) for changed keys. The GTK theme includes dark CSS variants. Session defaults prefer Wayland for Qt and request automatic Ozone selection for Electron. Existing overrides take precedence. Applications decide whether to honor these preferences.

```sh
gdbus call --session --dest org.freedesktop.portal.Desktop \
  --object-path /org/freedesktop/portal/desktop \
  --method org.freedesktop.portal.Settings.ReadOne org.freedesktop.appearance color-scheme
```

## Graphics telemetry

Settings → System Information lists detected adapters. System Monitor → GPU samples once per second while the tab is visible. The graph leaves gaps when no counter is available. A sleeping adapter is skipped before querying clocks and sensors. Linux uses DRM, PCI IDs and hwmon. AMD drivers can expose [VRAM counters](https://docs.kernel.org/gpu/amdgpu/driver-misc.html) and GPU busy percentage. On Intel i915 the chart shows the busiest engine if the kernel permits PMU access. Other Intel drivers may have no counter. The proprietary NVIDIA path uses [nvidia-smi](https://docs.nvidia.com/deploy/nvidia-smi/index.html) with a timeout and skips the command when an NVIDIA device is suspended.

On macOS, the Docker launcher passes the host model and GPU core count. With Rust installed, an on-demand local relay reads device utilization and system memory in use by the GPU. These figures include all applications on the Mac. They do not imply GPU passthrough. The relay exits with the container.

## Portal services

[The Linux session backend](../src/portal.rs) owns `org.freedesktop.impl.portal.desktop.vetrune` while the shell runs. Third-party applications should call `org.freedesktop.portal.FileChooser` on `org.freedesktop.portal.Desktop`. The session requires D-Bus, `xdg-desktop-portal` and the [Vetrune descriptors](../share/xdg-desktop-portal/) installed under `/usr/share/xdg-desktop-portal`. Select the session with `XDG_CURRENT_DESKTOP=Vetrune`. Restart the session after installing descriptors.

Vetrune also provides the Access interface for permission prompts. The ScreenCast and Screenshot interfaces use [xdg-desktop-portal-wlr](https://man.archlinux.org/man/xdg-desktop-portal-wlr.5.en) with PipeWire, WirePlumber and grim. The installed chooser command runs the [Vetrune display picker](../src/portal/share.rs). Files under `/etc/xdg/xdg-desktop-portal-wlr` configure the backend. Existing per-user portal configurations can override the packaged defaults.

Output capture uses a shared-memory copy. It is unavailable on the lock screen, in the remote layer viewer and on outputs without readback support. The compositor limits the screencopy global to recognized local backend executables. This check cannot isolate programs running under the same user. Set `VETRUNE_SCREENCOPY=0` before login to disable the global. OBS, browser streaming, cursor capture and mixed GPU layouts need further validation.

Each request starts a separate [Rust dialog](../src/portal/chooser.rs). The backend checks the portal caller, tracks cancellation by request path and passes options and results over private pipes. OpenFile supports multiple files and directories. SaveFile and SaveFiles return destinations after confirmation. The calling application writes the files. Filters, choices and local file URIs are supported. The portal frontend handles sandbox permissions.

Inspect the backend and frontend from a terminal inside the session.

```sh
for service in org.freedesktop.impl.portal.desktop.vetrune org.freedesktop.portal.Desktop
do
  gdbus introspect --session --dest "$service" --object-path /org/freedesktop/portal/desktop
done
```

Run `cargo run --locked --example portal` inside the Linux session. The [example client](../examples/portal.rs) uses the public FileChooser interface and waits for a file URI or cancellation. It does not read or write the selected file. Check overwrite confirmation separately from a client using SaveFile. The Docker preview lacks a FUSE document mount, so sandboxed file grants need a native session. A terminal command that exits immediately after receiving a request handle may close its own request. The backend preserves `parent_window` and `modal` through the native chooser process. Wayland parents are imported through xdg-foreign and centered by the compositor. X11 parent identifiers still need a native X11 transient implementation. Other portal interfaces depend on installed fallback backends.

References include the [FileChooser backend interface](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.impl.portal.FileChooser.html) and [portal selection rules](https://flatpak.github.io/xdg-desktop-portal/docs/portals.conf.html).

[Screenshot of the file chooser in Docker](screenshots/portal-docker-ru.png)

## Renderer

The [wgpu renderer](../viewer/src/render.rs) serves the Metal and Vulkan paths. [Layer decoding](../shared/wire.rs) keeps the base revision and changed rectangle for incremental frames. The GPU upload uses the rectangle only when the cached texture has the matching base revision. A missed revision forces a full upload. This metadata is local to the decoder and leaves the wire layout unchanged.

A scene without a glass pass can release the full-size temporary RGBA texture. Its nominal payload is 31.64 MiB at 3840 × 2160 and 56.25 MiB at 5120 × 2880. These figures are width × height × four bytes. Actual driver allocation and frame time require GPU measurements.

Run these checks on Linux from the repository root.

```sh
cargo check --locked --workspace
cargo check --locked --manifest-path compositor/Cargo.toml --features drm
cargo check --locked --manifest-path viewer/Cargo.toml
```

For runtime validation, feed a recorded layer stream to `vetrune-viewer --check` on each GPU backend. Check moving windows, skipped frame revisions and transitions between glass and opaque scenes. Confirm memory behavior on a physical Vulkan device separately from the browser preview.

## Validation record

In the Debian ARM64 Docker preview, a noVNC session displayed the Russian gallery at 1440 × 900. AT-SPI reported the gallery process, Russian control names and the change in checked state of the Notifications switch. The Rust example received the selected temporary file URI through the public OpenFile request. When a short-lived client disconnected, the frontend sent Request.Close. The SaveFile and SaveFiles signatures were inspected. End-to-end saving, audible Orca output and document grants to sandboxed applications still require verification.

The macOS viewer rendered a three-layer 1440 × 900 frame on Apple M4 Pro with Metal readback. Linux x86-64 compilation checks covered the desktop, the DRM/KMS compositor and the Vulkan viewer. Hardware Vulkan performance and power consumption remain unmeasured.
